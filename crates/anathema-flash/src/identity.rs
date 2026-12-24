//! Which drive is it? A name ("sdb", "disk4", "PhysicalDrive2") goes to whatever is plugged in next, so a name alone
//! must never decide what is erased. A drive is known by its serial number, model, size and its `attachment`: a value the
//! system gives a drive when it appears and does not give to another one. The same facts are read in two ways, from the
//! listing a person picks from and from the handle that is written through, and `flow` compares them before the first
//! byte. The drive is also not opened by its name, but by a path that belongs to it (`path_of`).

use std::fs::File;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Identity {
    /// as the drive reports it; empty when it reports none
    pub serial: String,
    /// Linux: `diskseq`. macOS: the I/O registry entry of the drive. Windows: the device GUID and how often its media was
    /// changed. Empty when the system does not say. On Linux and macOS it is new with every plug-in. On Windows it is not:
    /// the GUID is made from the drive's own id where it has one (`STORAGE_DEVICE_NUMBER_EX`, whose `Flags` say when it
    /// is random instead), and the count starts again with the device, so the same stick plugged in again, or another
    /// with the same serial number, can have the same value (seen on Windows 11). The count only tells cards in one
    /// reader apart. A swap on Windows is caught by `flow::Held` instead.
    pub attachment: String,
    pub size: u64,
    pub model: String,
}

/// Serial and attachment in one word of hex digits, which needs no quoting on any command line. The apps pass it from
/// the `disk` event to `write --identity` unread.
pub fn token(serial: &str, attachment: &str) -> String {
    format!("{serial}\u{1f}{attachment}").bytes().map(|b| format!("{b:02x}")).collect()
}

/// (serial, attachment)
pub fn from_token(t: &str) -> Option<(String, String)> {
    if !t.is_ascii() || t.len() % 2 != 0 {
        return None;
    }
    let bytes: Option<Vec<u8>> = (0..t.len()).step_by(2).map(|i| u8::from_str_radix(&t[i..i + 2], 16).ok()).collect();
    let text = String::from_utf8(bytes?).ok()?;
    let (s, a) = text.split_once('\u{1f}')?;
    Some((s.into(), a.into()))
}

/// A serial number as it is compared. One digit repeated ("0000000000") is what cheap drives report instead of one, so
/// it counts as none.
pub fn clean_serial(s: &str) -> String {
    let s: String = s.chars().filter(|c| !c.is_control()).collect();
    let s = s.trim();
    match s.chars().next() {
        Some(first) if s.chars().any(|c| c != first) => s.into(),
        _ => String::new(),
    }
}

#[cfg(target_os = "linux")]
pub use linux::{of_handle, of_sysfs, path_of};

#[cfg(target_os = "linux")]
mod linux {
    use super::*;
    use std::path::Path;

    fn read(p: &Path) -> String {
        std::fs::read_to_string(p).map(|s| s.trim().to_string()).unwrap_or_default()
    }

    /// From a drive's folder in sysfs (`/sys/block/sdb` or `/sys/dev/block/8:16`).
    pub fn of_sysfs(dir: &Path) -> Identity {
        let device = std::fs::canonicalize(dir.join("device")).unwrap_or_default();
        // the USB device the drive hangs on; a card reader's number is the reader's, the same for each of its slots
        let serial = match device.ancestors().find(|a| a.join("idVendor").exists()) {
            Some(usb) => read(&usb.join("serial")),
            None => Some(read(&device.join("serial"))).filter(|s| !s.is_empty()).unwrap_or_else(|| read(&device.join("wwid"))),
        };
        Identity {
            serial: clean_serial(&serial),
            attachment: read(&dir.join("diskseq")),
            size: read(&dir.join("size")).parse::<u64>().unwrap_or(0) * 512,
            model: format!("{} {}", read(&device.join("vendor")), read(&device.join("model"))).trim().to_string(),
        }
    }

    /// The path in `/dev/disk` that belongs to this drive and not to its name: `by-diskseq`, which is never given out
    /// again, else the `by-id` link with its serial number. Without udev there is only the name.
    pub fn path_of(links: &Path, name: &str, id: &Identity) -> String {
        let leads_here = |p: &Path| std::fs::canonicalize(p).is_ok_and(|t| t.file_name().is_some_and(|f| f == name));
        let seq = links.join("by-diskseq").join(&id.attachment);
        if !id.attachment.is_empty() && leads_here(&seq) {
            return seq.display().to_string();
        }
        // udev writes what is not plain text in a serial number as `_`
        let plain: String = id.serial.chars().map(|c| if c.is_ascii_alphanumeric() || "#+-.:=@_".contains(c) { c } else { '_' }).collect();
        let mut by_id: Vec<_> = std::fs::read_dir(links.join("by-id")).map(|d| d.flatten().map(|e| e.path()).collect()).unwrap_or_default();
        by_id.retain(|p| !plain.is_empty() && p.to_string_lossy().contains(&plain) && leads_here(p));
        by_id.sort();
        by_id.first().map_or_else(|| format!("/dev/{name}"), |p| p.display().to_string())
    }

    /// Of the drive behind an open handle. Size and `diskseq` come from the handle itself.
    pub fn of_handle(f: &File) -> Result<Identity, String> {
        use std::os::fd::AsRawFd;
        use std::os::unix::fs::{FileTypeExt, MetadataExt};
        let m = f.metadata().map_err(|e| e.to_string())?;
        if !m.file_type().is_block_device() {
            return Err("it is not a drive".into());
        }
        let ask = |request: u64| -> std::io::Result<u64> {
            let mut v = 0u64;
            if unsafe { libc::ioctl(f.as_raw_fd(), request as _, &mut v) } != 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(v)
        };
        let dir = format!("/sys/dev/block/{}:{}", libc::major(m.rdev()), libc::minor(m.rdev()));
        let mut id = of_sysfs(Path::new(&dir));
        // BLKGETSIZE64
        id.size = ask(0x8008_1272).map_err(|e| format!("asking for its size: {e}"))?;
        // BLKGETDISKSEQ; a kernel without it (before 5.15) has no `diskseq` in sysfs either
        id.attachment = match ask(0x8008_1280) {
            Ok(n) => n.to_string(),
            Err(e) if id.attachment.is_empty() && matches!(e.raw_os_error(), Some(libc::ENOTTY) | Some(libc::EINVAL)) => String::new(),
            Err(e) => return Err(format!("asking which drive it is: {e}")),
        };
        Ok(id)
    }
}

/// The parts of `ioreg -a` that say which drive is which. Plain data in, so it is tested on every system.
#[cfg(any(target_os = "macos", test))]
pub mod ioreg {
    use plist::Value;

    #[derive(Debug, Clone, Default, PartialEq)]
    pub struct Media {
        /// "disk4"
        pub name: String,
        pub major: u64,
        pub minor: u64,
        /// the registry entry: never used again while the Mac runs
        pub entry: u64,
        pub serial: String,
    }

    /// Every whole drive in the output of `ioreg -a -l -r -c CLASS`. `serial` is of the USB device nearest above it.
    pub fn media(v: &Value) -> Vec<Media> {
        let mut out = Vec::new();
        walk(v, "", &mut out);
        out
    }

    fn walk(v: &Value, serial: &str, out: &mut Vec<Media>) {
        if let Some(a) = v.as_array() {
            a.iter().for_each(|x| walk(x, serial, out));
            return;
        }
        let Some(d) = v.as_dictionary() else { return };
        let text = |k: &str| d.get(k).and_then(Value::as_string);
        let num = |k: &str| d.get(k).and_then(Value::as_unsigned_integer);
        let own = match text("USB Serial Number").or_else(|| text("kUSBSerialNumberString")) {
            Some(s) => super::clean_serial(s),
            // a USB device without a number: the one of the hub above is not its own. Only the device itself counts: the
            // mass storage driver objects below it carry `idVendor` and no number
            None if d.contains_key("idVendor") && text("IOObjectClass").is_none_or(|c| matches!(c, "IOUSBHostDevice" | "IOUSBDevice")) => String::new(),
            None => serial.to_string(),
        };
        if let (Some(name), Some(true), Some(major), Some(minor), Some(entry)) =
            (text("BSD Name"), d.get("Whole").and_then(Value::as_boolean), num("BSD Major"), num("BSD Minor"), num("IORegistryEntryID"))
        {
            match out.iter_mut().find(|m| m.entry == entry) {
                Some(m) if m.serial.is_empty() => m.serial = own.clone(),
                Some(_) => {}
                None => out.push(Media { name: name.into(), major, minor, entry, serial: own.clone() }),
            }
        }
        if let Some(c) = d.get("IORegistryEntryChildren") {
            walk(c, &own, out);
        }
    }
}

#[cfg(target_os = "macos")]
pub use mac::{attached, of_handle, path_of};

#[cfg(target_os = "macos")]
mod mac {
    use super::ioreg::{media, Media};
    use super::*;

    /// The drives attached now.
    pub fn attached() -> Result<Vec<Media>, String> {
        let ask = |class: &str| -> Result<Vec<plist::Value>, String> {
            let out = crate::disks::output("/usr/sbin/ioreg", &["-a", "-l", "-r", "-c", class])?;
            if out.iter().all(u8::is_ascii_whitespace) {
                return Ok(Vec::new()); // nothing of that class
            }
            let v = plist::Value::from_reader(std::io::Cursor::new(out)).map_err(|e| format!("reading ioreg: {e}"))?;
            Ok(v.into_array().unwrap_or_default())
        };
        let mut all = ask("IOUSBHostDevice")?;
        all.extend(ask("IOMedia")?);
        Ok(media(&plist::Value::Array(all)))
    }

    /// macOS has no device path with a serial number in it. The registry entry is what never goes to another drive, so the
    /// name it has at this moment is looked up from that.
    pub fn path_of(attachment: &str) -> Result<String, String> {
        let m = attached()?.into_iter().find(|m| format!("{:x}", m.entry) == attachment).ok_or("it is not attached any more")?;
        Ok(format!("/dev/r{}", m.name))
    }

    /// Of the drive behind an open handle (`/dev/rdisk4`): its device number finds the registry entry.
    pub fn of_handle(f: &File) -> Result<Identity, String> {
        use std::os::fd::AsRawFd;
        use std::os::unix::fs::{FileTypeExt, MetadataExt};
        let m = f.metadata().map_err(|e| e.to_string())?;
        if !m.file_type().is_char_device() && !m.file_type().is_block_device() {
            return Err("it is not a drive".into());
        }
        let (major, minor) = (m.rdev() >> 24 & 0xff, m.rdev() & 0xff_ffff);
        let found = attached()?.into_iter().find(|x| (x.major, x.minor) == (major, minor)).ok_or("it is not attached any more")?;
        let model = crate::disks::media_name(&found.name)?;
        // asked last: a drive that was pulled answers no more, so what was looked up above is this drive
        let (mut block, mut count) = (0u32, 0u64);
        let ok = unsafe { libc::ioctl(f.as_raw_fd(), 0x4004_6418 /* DKIOCGETBLOCKSIZE */, &mut block) == 0 && libc::ioctl(f.as_raw_fd(), 0x4008_6419 /* DKIOCGETBLOCKCOUNT */, &mut count) == 0 };
        if !ok {
            return Err(format!("asking for its size: {}", std::io::Error::last_os_error()));
        }
        Ok(Identity { serial: found.serial, attachment: format!("{:x}", found.entry), size: block as u64 * count, model })
    }
}

#[cfg(windows)]
pub use win::{comes_out, ioctl, of_handle, of_path, removable_media};

#[cfg(windows)]
mod win {
    use super::*;
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::System::{Ioctl as io, IO::DeviceIoControl};

    /// One control request; what it returned.
    pub fn ioctl(f: &File, code: u32, input: &[u8], room: usize) -> std::io::Result<Vec<u8>> {
        // u64s, so that the structures in it are aligned
        let mut out = vec![0u64; room.div_ceil(8)];
        let mut n = 0u32;
        let i = if input.is_empty() { std::ptr::null() } else { input.as_ptr() };
        let o = if room == 0 { std::ptr::null_mut() } else { out.as_mut_ptr() };
        if unsafe { DeviceIoControl(f.as_raw_handle() as _, code, i as _, input.len() as u32, o as _, room as u32, &mut n, std::ptr::null_mut()) } == 0 {
            return Err(std::io::Error::last_os_error());
        }
        let mut b: Vec<u8> = out.iter().flat_map(|x| x.to_ne_bytes()).collect();
        b.truncate(n as usize);
        Ok(b)
    }

    fn u32_at(b: &[u8], at: usize) -> Option<u32> {
        Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
    }

    /// Of the drive behind an open handle. Every question here is one that a handle without any access may ask, so the
    /// listing (no administrator) and the writer get the same answers.
    pub fn of_handle(f: &File) -> Result<Identity, String> {
        // DISK_GEOMETRY_EX: DiskSize follows the 24 bytes of DISK_GEOMETRY
        let g = ioctl(f, io::IOCTL_DISK_GET_DRIVE_GEOMETRY_EX, &[], 256).map_err(|e| format!("asking for its size: {e}"))?;
        let size = g.get(24..32).and_then(|b| b.try_into().ok()).map(u64::from_le_bytes).ok_or("its size is missing")?;
        // STORAGE_PROPERTY_QUERY: StorageDeviceProperty, PropertyStandardQuery. SerialNumberOffset is at byte 24 of the
        // STORAGE_DEVICE_DESCRIPTOR that comes back.
        let d = ioctl(f, io::IOCTL_STORAGE_QUERY_PROPERTY, &[0u8; 12], 4096).map_err(|e| format!("asking for its serial number: {e}"))?;
        let text = |offset_at: usize| -> String {
            match u32_at(&d, offset_at) {
                Some(at) if at != 0 && (at as usize) < d.len() => d[at as usize..].iter().take_while(|b| **b != 0).map(|b| *b as char).collect(),
                _ => String::new(),
            }
        };
        // VendorIdOffset and ProductIdOffset
        let model = format!("{} {}", text(12).trim(), text(16).trim()).trim().to_string();
        // STORAGE_DEVICE_NUMBER_EX (Windows 10 1803): DeviceGuid at byte 20. Windows makes up a random one for a drive
        // without an id of its own and for two that claim the same.
        let guid = ioctl(f, io::IOCTL_STORAGE_GET_DEVICE_NUMBER_EX, &[], 40).ok().and_then(|b| b.get(20..36).map(<[u8]>::to_vec)).filter(|g| g.iter().any(|b| *b != 0));
        // another card in the same reader keeps the reader's GUID, so the count of media changes goes with it
        let changes = ioctl(f, io::IOCTL_STORAGE_CHECK_VERIFY2, &[], 4).ok().and_then(|b| u32_at(&b, 0));
        let attachment = match (guid, changes) {
            (Some(g), Some(n)) => format!("{}.{n}", g.iter().map(|b| format!("{b:02x}")).collect::<String>()),
            _ => String::new(),
        };
        Ok(Identity { serial: clean_serial(&text(24)), attachment, size, model })
    }

    /// Opened without access to what is on it, which needs no administrator.
    fn look(path: &str) -> std::io::Result<File> {
        use std::os::windows::fs::OpenOptionsExt;
        std::fs::OpenOptions::new().access_mode(0).share_mode(3).open(path)
    }

    /// Of the drive at a device path.
    pub fn of_path(path: &str) -> Result<Identity, String> {
        of_handle(&look(path).map_err(|e| e.to_string())?)
    }

    /// Can the drive be taken out, or plugged in while the PC runs? Byte 4 (MediaRemovable) and byte 6 (DeviceHotplug)
    /// of STORAGE_HOTPLUG_INFO. None when it does not answer.
    pub fn comes_out(path: &str) -> Option<bool> {
        let h = ioctl(&look(path).ok()?, io::IOCTL_STORAGE_GET_HOTPLUG_INFO, &[], 8).ok()?;
        Some(*h.get(4)? != 0 || *h.get(6)? != 0)
    }

    /// RemovableMedia, byte 10 of the drive's STORAGE_DEVICE_DESCRIPTOR. None when it does not answer.
    pub fn removable_media(path: &str) -> Option<bool> {
        let d = ioctl(&look(path).ok()?, io::IOCTL_STORAGE_QUERY_PROPERTY, &[0u8; 12], 4096).ok()?;
        d.get(10).map(|b| *b != 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_token_comes_back_as_it_was() {
        for (s, a) in [("4C530001\"%& '", "17"), ("", "9"), ("x", ""), ("", "")] {
            let t = token(s, a);
            assert!(!t.is_empty() && t.bytes().all(|b| b.is_ascii_hexdigit()), "{t}");
            assert_eq!(from_token(&t), Some((s.to_string(), a.to_string())));
        }
        for bad in ["", "1", "zz", "41", "\u{e9}"] {
            assert_eq!(from_token(bad), None, "{bad}");
        }
    }

    #[test]
    fn filler_is_not_a_serial_number() {
        assert_eq!(clean_serial("  AB12\0 "), "AB12");
        for none in ["", "   ", "0", "0000000000000000", "\0\0"] {
            assert_eq!(clean_serial(none), "");
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_usb_drive_is_read_from_sysfs() {
        use std::fs;
        let t = tempfile::tempdir().unwrap();
        let usb = t.path().join("devices/usb1/1-2");
        let scsi = usb.join("1-2:1.0/host4/target4:0:0/4:0:0:0");
        let block = scsi.join("block/sdb");
        fs::create_dir_all(&block).unwrap();
        fs::write(t.path().join("devices/usb1/idVendor"), "1d6b\n").unwrap();
        fs::write(t.path().join("devices/usb1/serial"), "the hub\n").unwrap();
        fs::write(usb.join("idVendor"), "0781\n").unwrap();
        fs::write(block.join("size"), "2048\n").unwrap();
        fs::write(block.join("diskseq"), "17\n").unwrap();
        fs::write(scsi.join("vendor"), "SanDisk \n").unwrap();
        fs::write(scsi.join("model"), "Ultra           \n").unwrap();
        std::os::unix::fs::symlink(&scsi, block.join("device")).unwrap();
        // no number of its own: the hub's is not taken for it
        assert_eq!(of_sysfs(&block), Identity { serial: String::new(), attachment: "17".into(), size: 1 << 20, model: "SanDisk Ultra".into() });
        fs::write(usb.join("serial"), "4C530001\n").unwrap();
        assert_eq!(of_sysfs(&block).serial, "4C530001");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_drive_is_opened_by_a_path_of_its_own() {
        use std::{fs, os::unix::fs::symlink};
        let t = tempfile::tempdir().unwrap();
        let (links, dev) = (t.path().join("disk"), t.path().join("sdb"));
        fs::create_dir_all(links.join("by-diskseq")).unwrap();
        fs::create_dir_all(links.join("by-id")).unwrap();
        fs::write(&dev, "").unwrap();
        fs::write(t.path().join("sdc"), "").unwrap();
        let id = Identity { serial: "4C 53".into(), attachment: "17".into(), ..Default::default() };
        assert_eq!(path_of(&links, "sdb", &id), "/dev/sdb");
        let by_id = links.join("by-id/usb-SanDisk_Ultra_4C_53-0:0");
        symlink(t.path().join("sdc"), &by_id).unwrap();
        assert_eq!(path_of(&links, "sdb", &id), "/dev/sdb", "the link leads to another drive");
        fs::remove_file(&by_id).unwrap();
        symlink(&dev, &by_id).unwrap();
        assert_eq!(path_of(&links, "sdb", &id), by_id.display().to_string());
        let seq = links.join("by-diskseq/17");
        symlink(&dev, &seq).unwrap();
        assert_eq!(path_of(&links, "sdb", &id), seq.display().to_string());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_plain_file_is_no_drive() {
        assert!(of_handle(&tempfile::tempfile().unwrap()).is_err());
    }

    /// Made by hand after the documented keys; not a capture from a Mac.
    /// What a Mac says about a USB drive: the storage driver between the device and its media has `idVendor` too.
    #[test]
    fn the_storage_driver_does_not_hide_the_serial() {
        let xml = r#"<?xml version="1.0"?><plist version="1.0"><array><dict><key>IOObjectClass</key><string>IOUSBHostDevice</string>
            <key>idVendor</key><integer>1</integer><key>USB Serial Number</key><string>DD56</string><key>IORegistryEntryChildren</key><array>
            <dict><key>IOObjectClass</key><string>IOUSBMassStorageDriverNub</string><key>idVendor</key><integer>1</integer>
            <key>IORegistryEntryChildren</key><array><dict><key>IOObjectClass</key><string>IOMedia</string><key>BSD Name</key><string>disk4</string>
            <key>Whole</key><true/><key>BSD Major</key><integer>1</integer><key>BSD Minor</key><integer>9</integer>
            <key>IORegistryEntryID</key><integer>77</integer></dict></array></dict></array></dict></array></plist>"#;
        let got = ioreg::media(&plist::Value::from_reader(std::io::Cursor::new(xml)).unwrap());
        assert_eq!((got.len(), got[0].name.as_str(), got[0].serial.as_str()), (1, "disk4", "DD56"));
    }

    #[test]
    fn the_mac_registry_gives_each_drive_its_own_serial() {
        let disk = |name: &str, minor: u32, entry: u32, whole: bool| {
            format!("<dict><key>BSD Name</key><string>{name}</string><key>BSD Major</key><integer>1</integer><key>BSD Minor</key><integer>{minor}</integer><key>IORegistryEntryID</key><integer>{entry}</integer><key>Whole</key><{whole}/></dict>")
        };
        let usb = |serial: &str, inside: &str| format!("<dict><key>idVendor</key><integer>1</integer>{serial}<key>IORegistryEntryChildren</key><array>{inside}</array></dict>");
        let sn = |s: &str| format!("<key>USB Serial Number</key><string>{s}</string>");
        let xml = format!(
            "<?xml version=\"1.0\"?><plist version=\"1.0\"><array>{}{}{}</array></plist>",
            usb(&sn("HUB1"), &(usb(&sn("AAA1"), &(disk("disk4", 8, 100, true) + &disk("disk4s1", 9, 101, false))) + &usb("", &disk("disk5", 12, 200, true)))),
            disk("disk0", 0, 50, true),
            disk("disk4", 8, 100, true),
        );
        let got = ioreg::media(&plist::Value::from_reader(std::io::Cursor::new(xml)).unwrap());
        let short: Vec<_> = got.iter().map(|m| (m.name.as_str(), m.minor, m.entry, m.serial.as_str())).collect();
        assert_eq!(short, [("disk4", 8, 100, "AAA1"), ("disk5", 12, 200, ""), ("disk0", 0, 50, "")]);
    }
}
