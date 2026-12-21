//! The few things that differ by operating system.

use std::path::PathBuf;

/// A program of the Windows system folder by full path: the writer runs elevated and must never start a tool by bare
/// name, which could be one planted in the current folder.
#[cfg(windows)]
pub fn system_exe(rel: &str) -> String {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;
    let mut buf = [0u16; 260];
    let n = unsafe { GetSystemDirectoryW(buf.as_mut_ptr(), buf.len() as u32) } as usize;
    let dir = if n == 0 || n >= buf.len() { PathBuf::from("C:\\Windows\\System32") } else { PathBuf::from(std::ffi::OsString::from_wide(&buf[..n])) };
    dir.join(rel).display().to_string()
}

/// Where the downloaded image is kept: the user's cache folder, passed explicitly because an elevated process has
/// another home.
pub fn default_cache() -> PathBuf {
    #[cfg(windows)]
    let base = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(std::env::temp_dir).join("Anathema");
    #[cfg(target_os = "macos")]
    let base = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(std::env::temp_dir).join("Library/Caches/Anathema");
    #[cfg(all(unix, not(target_os = "macos")))]
    let base = std::env::var_os("XDG_CACHE_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))
        .unwrap_or_else(std::env::temp_dir)
        .join("anathema");
    base.join("flash")
}

/// Does writing need an administrator prompt? Not when this process is one already, and not in a debug build driving a
/// plain file (`ANATHEMA_FLASH_FAKE_DISK`).
pub fn needs_elevation() -> bool {
    #[cfg(debug_assertions)]
    if std::env::var_os("ANATHEMA_FLASH_FAKE_DISK").is_some_and(|v| !v.is_empty()) {
        return false;
    }
    !is_elevated()
}

/// Is this process root (Unix) or an elevated administrator (Windows)?
pub fn is_elevated() -> bool {
    #[cfg(unix)]
    {
        unsafe { libc::geteuid() == 0 }
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::Shell::IsUserAnAdmin;
        unsafe { IsUserAnAdmin() != 0 }
    }
}

/// Opens a drive (or a file standing in for one) for writing. A block device is opened exclusively where the system
/// allows it, so a drive that is still mounted is refused instead of written under its feet.
pub fn open_for_write(path: &std::path::Path, is_device: bool) -> std::io::Result<std::fs::File> {
    let mut o = std::fs::OpenOptions::new();
    o.read(true).write(true);
    #[cfg(target_os = "linux")]
    if is_device {
        use std::os::unix::fs::OpenOptionsExt;
        o.custom_flags(libc::O_EXCL | libc::O_SYNC);
    }
    #[cfg(windows)]
    if is_device {
        use std::os::windows::fs::OpenOptionsExt;
        // FILE_FLAG_WRITE_THROUGH, and share with everyone so the volume manager does not hold the drive open
        o.custom_flags(0x8000_0000).share_mode(3);
    }
    let f = o.open(path)?;
    #[cfg(target_os = "macos")]
    if is_device {
        use std::os::fd::AsRawFd;
        // the raw device is not cached already; this keeps it that way
        unsafe { libc::fcntl(f.as_raw_fd(), libc::F_NOCACHE, 1) };
    }
    let _ = is_device;
    Ok(f)
}

/// Makes Windows let go of the volumes on a drive and removes its partition table. Everything goes through `f`, whose
/// drive was checked to be the one picked, and not through a disk number, which can belong to another drive by now.
/// Returns the volume handles, which keep Windows from mounting them again until the write is over.
#[cfg(windows)]
pub fn clear(f: &std::fs::File, volumes: &[String]) -> std::io::Result<Vec<std::fs::File>> {
    use crate::identity::ioctl;
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::System::Ioctl as io;
    // STORAGE_DEVICE_NUMBER: DeviceType, DeviceNumber, PartitionNumber
    let number = |f: &std::fs::File| ioctl(f, io::IOCTL_STORAGE_GET_DEVICE_NUMBER, &[], 12).map(|b| b.get(..8).map(<[u8]>::to_vec));
    let drive = number(f)?;
    let mut held = Vec::new();
    for v in volumes.iter().filter_map(|v| v.get(..2)) {
        let Ok(vol) = std::fs::OpenOptions::new().read(true).write(true).share_mode(3).open(format!("\\\\.\\{v}")) else { continue };
        // the letter, too, may have moved to another drive
        if drive.is_none() || number(&vol).ok() != Some(drive.clone()) {
            continue;
        }
        // a window still open on it can keep the lock away for a moment; the dismount works without
        for _ in 0..10 {
            if ioctl(&vol, io::FSCTL_LOCK_VOLUME, &[], 0).is_ok() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
        ioctl(&vol, io::FSCTL_DISMOUNT_VOLUME, &[], 0)?;
        held.push(vol);
    }
    ioctl(f, io::IOCTL_DISK_DELETE_DRIVE_LAYOUT, &[], 0)?;
    ioctl(f, io::IOCTL_DISK_UPDATE_PROPERTIES, &[], 0)?;
    Ok(held)
}

/// Best effort: asks the system not to answer reads from memory it already holds.
pub fn drop_cache(f: &std::fs::File, is_device: bool) {
    #[cfg(target_os = "linux")]
    {
        use std::os::fd::AsRawFd;
        unsafe {
            libc::posix_fadvise(f.as_raw_fd(), 0, 0, libc::POSIX_FADV_DONTNEED);
            if is_device {
                // BLKFLSBUF: drop the buffers of the block device
                libc::ioctl(f.as_raw_fd(), 0x1261 as _, 0);
            }
        }
    }
    #[cfg(target_os = "macos")]
    {
        use std::os::fd::AsRawFd;
        unsafe { libc::fcntl(f.as_raw_fd(), libc::F_NOCACHE, 1) };
    }
    let _ = (f, is_device);
}

/// Makes the data reach the drive: fsync, and on macOS the full flush that fsync alone does not do.
pub fn flush_to_media(f: &std::fs::File) -> std::io::Result<()> {
    #[cfg(target_os = "macos")]
    {
        use std::os::fd::AsRawFd;
        if unsafe { libc::fcntl(f.as_raw_fd(), libc::F_FULLFSYNC) } == 0 {
            return Ok(());
        }
    }
    f.sync_all()
}

/// Asks the system to look at the new partitions of a drive that was written raw (best effort).
pub fn reread_table(f: &std::fs::File) {
    #[cfg(target_os = "linux")]
    {
        use std::os::fd::AsRawFd;
        // BLKRRPART
        unsafe { libc::ioctl(f.as_raw_fd(), 0x125F as _, 0) };
    }
    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::System::{Ioctl::IOCTL_DISK_UPDATE_PROPERTIES, IO::DeviceIoControl};
        let mut n = 0u32;
        unsafe { DeviceIoControl(f.as_raw_handle() as _, IOCTL_DISK_UPDATE_PROPERTIES, std::ptr::null(), 0, std::ptr::null_mut(), 0, &mut n, std::ptr::null_mut()) };
    }
    let _ = f;
}
