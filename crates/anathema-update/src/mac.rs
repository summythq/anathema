//! macOS side: the boot-uuid from the IORegistry and the /dev/disk devices.

use crate::blockdev::{Aligned, Dev};
use crate::esp::DiskSource;
use core_foundation::base::{kCFAllocatorDefault, CFType, TCFType};
use core_foundation::data::CFData;
use core_foundation::string::{CFString, CFStringRef};
use std::ffi::CString;
use std::os::raw::c_char;

#[link(name = "IOKit", kind = "framework")]
extern "C" {
    fn IORegistryEntryFromPath(main_port: u32, path: *const c_char) -> u32;
    fn IORegistryEntryCreateCFProperty(
        entry: u32,
        key: CFStringRef,
        allocator: core_foundation::base::CFAllocatorRef,
        options: u32,
    ) -> core_foundation::base::CFTypeRef;
    fn IOObjectRelease(object: u32) -> i32;
}

/// `boot-uuid` of IODeviceTree:/chosen (our loader sets it from xargs.txt).
pub fn chosen_boot_uuid() -> Result<String, String> {
    let path = CString::new("IODeviceTree:/chosen").unwrap();
    // SAFETY: plain IOKit calls; the entry is released and the property follows the create rule.
    unsafe {
        let entry = IORegistryEntryFromPath(0, path.as_ptr());
        if entry == 0 {
            return Err("Could not read the boot information of this Mac.".into());
        }
        let key = CFString::new("boot-uuid");
        let raw = IORegistryEntryCreateCFProperty(entry, key.as_concrete_TypeRef(), kCFAllocatorDefault, 0);
        IOObjectRelease(entry);
        if raw.is_null() {
            return Err("This Mac did not record which volume it booted from.".into());
        }
        let v = CFType::wrap_under_create_rule(raw);
        if let Some(d) = v.downcast::<CFData>() {
            let b = d.bytes();
            let end = b.iter().position(|&c| c == 0).unwrap_or(b.len());
            return Ok(String::from_utf8_lossy(&b[..end]).trim().to_string());
        }
        if let Some(s) = v.downcast::<CFString>() {
            return Ok(s.to_string().trim().to_string());
        }
        Err("The boot volume record has an unexpected type.".into())
    }
}

/// `released`: anathema-started's mount of the boot partition is off, and it has to be told to put it back.
#[derive(Default)]
pub struct MacDisks {
    released: std::sync::atomic::AtomicBool,
}

impl Drop for MacDisks {
    fn drop(&mut self) {
        if *self.released.get_mut() {
            // launchctl kill is refused here, even to root
            let _ = std::process::Command::new("/usr/bin/pkill").args(["-USR1", "-f", "anathema-started run"]).status();
        }
    }
}

impl DiskSource for MacDisks {
    fn settle(&self, path: &str) -> std::io::Result<()> {
        use std::os::fd::AsRawFd;
        /// sys/disk.h, _IO('d', 22): the drive keeps writes in its own cache
        const DKIOCSYNCHRONIZECACHE: libc::c_ulong = 0x2000_6416;
        let f = std::fs::OpenOptions::new().read(true).write(true).open(path)?;
        // /dev/diskN goes through the kernel's buffers, whoever wrote: without this they go out later, in any order, and
        // the drive is told to keep what it has not got yet
        // SAFETY: an open descriptor
        if unsafe { libc::fsync(f.as_raw_fd()) } != 0 {
            return Err(std::io::Error::last_os_error());
        }
        // SAFETY: an open descriptor, and a request without an argument
        if unsafe { libc::ioctl(f.as_raw_fd(), DKIOCSYNCHRONIZECACHE) } == 0 {
            return Ok(());
        }
        let e = std::io::Error::last_os_error();
        // a drive without a cache
        if matches!(e.raw_os_error(), Some(libc::ENOTTY | libc::ENOTSUP)) { Ok(()) } else { Err(e) }
    }
    fn whole_disks(&self) -> Vec<String> {
        // the kernel lets nobody open the block device of a mounted partition, not even to read (spec_open)
        let hold = "/private/var/run/anathema-esp";
        if std::process::Command::new("/sbin/umount").arg(hold).stderr(std::process::Stdio::null()).status().is_ok_and(|s| s.success()) {
            self.released.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        (0..32).map(|n| format!("/dev/disk{n}")).filter(|p| std::path::Path::new(p).exists()).collect()
    }
    fn partition_path(&self, disk: &str, number: usize) -> String {
        format!("{disk}s{number}")
    }
    fn open(&self, path: &str, write: bool, len: Option<u64>) -> std::io::Result<Box<dyn Dev>> {
        let f = std::fs::OpenOptions::new().read(true).write(write).open(path)?;
        Ok(Box::new(Aligned::new(f, Some(len.unwrap_or(1 << 62)))?))
    }
}
