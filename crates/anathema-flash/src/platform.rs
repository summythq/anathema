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

/// Windows PowerShell as this program starts it, listing drives included: the system's own program with the system's
/// own modules and no others, and without the session's .NET profiler variables. Nothing it runs depends on the settings
/// of the person's own PowerShell.
#[cfg(windows)]
pub fn powershell(script: &str) -> std::process::Command {
    let modules = system_exe("WindowsPowerShell\\v1.0\\Modules");
    let mut c = std::process::Command::new(system_exe("WindowsPowerShell\\v1.0\\powershell.exe"));
    // nor on what the session says about .NET, which PowerShell runs on
    for runtime in ["COR", "CORECLR"] {
        for setting in ["ENABLE_PROFILING", "PROFILER", "PROFILER_PATH", "PROFILER_PATH_32", "PROFILER_PATH_64"] {
            c.env_remove(format!("{runtime}_{setting}"));
        }
    }
    // said twice: PowerShell may add folders of its own to what it is started with
    c.env("PSModulePath", &modules).args(["-NoProfile", "-NonInteractive", "-Command"]).arg(format!("$env:PSModulePath='{}'; {script}", modules.replace('\'', "''")));
    c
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

/// Apple's own way for a program without rights to get an open drive: it asks for the password itself and hands back the
/// descriptor. macOS judges who may touch a removable drive by the program responsible for the process: started from the
/// app, that is the app and the permission the person gave it. A root shell of `osascript` is nobody's, and is refused.
#[cfg(target_os = "macos")]
pub const AUTHOPEN: &str = "/usr/libexec/authopen";

/// The password dialog was cancelled, or what was typed did not give the right.
#[cfg(target_os = "macos")]
#[derive(Debug)]
pub struct NotAuthorized(pub String);

#[cfg(target_os = "macos")]
impl std::fmt::Display for NotAuthorized {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

#[cfg(target_os = "macos")]
impl std::error::Error for NotAuthorized {}

/// `path` open for reading and writing, by `program` (`AUTHOPEN`; tests have stand-ins). It gets a unix socket as its
/// standard output and sends over it two bytes, the errno, and on success the descriptor. A refusal of the open comes
/// back as that errno.
#[cfg(target_os = "macos")]
pub fn open_authorized(program: &std::path::Path, path: &std::path::Path) -> std::io::Result<std::fs::File> {
    use std::io;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::net::UnixStream;
    use std::process::{Command, Stdio};
    let (ours, theirs) = UnixStream::pair()?;
    // O_RDWR; the command, and with it our copy of their end, is gone after this line, so a helper that dies ends the read
    let child = Command::new(program).args(["-stdoutpipe", "-o", "2"]).arg(path).stdin(Stdio::null()).stdout(Stdio::from(OwnedFd::from(theirs))).stderr(Stdio::piped()).spawn()?;
    let mut data = [0u8; 2];
    let mut control = [0u64; 8];
    let mut io_vec = libc::iovec { iov_base: data.as_mut_ptr().cast(), iov_len: data.len() };
    let mut message: libc::msghdr = unsafe { std::mem::zeroed() };
    message.msg_iov = &mut io_vec;
    message.msg_iovlen = 1;
    message.msg_control = control.as_mut_ptr().cast();
    message.msg_controllen = std::mem::size_of_val(&control) as _;
    let got = loop {
        let n = unsafe { libc::recvmsg(ours.as_raw_fd(), &mut message, 0) };
        if n >= 0 || io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
            break n;
        }
    };
    let mut file = None;
    if got >= 0 {
        let header = unsafe { libc::CMSG_FIRSTHDR(&message) };
        if !header.is_null() && unsafe { (*header).cmsg_level == libc::SOL_SOCKET && (*header).cmsg_type == libc::SCM_RIGHTS } {
            let fd = unsafe { std::ptr::read_unaligned(libc::CMSG_DATA(header).cast::<i32>()) };
            unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) };
            file = Some(unsafe { std::fs::File::from_raw_fd(fd) });
        }
    }
    drop(ours);
    let end = child.wait_with_output()?;
    if let Some(f) = file {
        // as `open_for_write` does
        unsafe { libc::fcntl(f.as_raw_fd(), libc::F_NOCACHE, 1) };
        return Ok(f);
    }
    let said = String::from_utf8_lossy(&end.stderr).trim().to_string();
    if said.contains("AuthorizationCreate failed") || said.contains("AuthorizationCopyRights failed") {
        return Err(io::Error::other(NotAuthorized(said)));
    }
    let errno = i32::from(u16::from_be_bytes(data));
    Err(if got == 2 && errno != 0 { io::Error::from_raw_os_error(errno) } else { io::Error::other(format!("{} gave no drive ({}): {said}", program.display(), end.status)) })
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
        use std::os::unix::fs::FileTypeExt;
        let kind = f.metadata()?.file_type();
        // a drive knows no F_FULLFSYNC (ENOTTY), which `sync_all` is here too: fsync, then DKIOCSYNCHRONIZECACHE
        if kind.is_char_device() || kind.is_block_device() {
            if unsafe { libc::fsync(f.as_raw_fd()) } != 0 {
                return Err(std::io::Error::last_os_error());
            }
            if unsafe { libc::ioctl(f.as_raw_fd(), 0x2000_6416) } != 0 {
                let e = std::io::Error::last_os_error();
                // some sticks have no such command; what was written is read back and compared in any case
                if !matches!(e.raw_os_error(), Some(libc::ENOTSUP | libc::ENOTTY)) {
                    return Err(e);
                }
            }
            return Ok(());
        }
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

/// Size and logical sector size of an open drive, asked of the handle itself so that it is the drive being written. A
/// plain file standing in for a drive has its length and 512-byte sectors.
pub fn geometry(f: &std::fs::File) -> std::io::Result<(u64, u64)> {
    let m = f.metadata();
    if let Ok(m) = &m {
        if m.is_file() {
            return Ok((m.len(), 512));
        }
    }
    #[cfg(target_os = "linux")]
    {
        use std::os::fd::AsRawFd;
        let (mut size, mut sector) = (0u64, 0i32);
        // BLKGETSIZE64, BLKSSZGET
        if unsafe { libc::ioctl(f.as_raw_fd(), 0x8008_1272_u32 as _, &mut size) } != 0 || unsafe { libc::ioctl(f.as_raw_fd(), 0x1268 as _, &mut sector) } != 0 {
            return Err(std::io::Error::last_os_error());
        }
        return Ok((size, sector as u64));
    }
    #[cfg(target_os = "macos")]
    {
        use std::os::fd::AsRawFd;
        let (mut sector, mut count) = (0u32, 0u64);
        // DKIOCGETBLOCKSIZE, DKIOCGETBLOCKCOUNT
        if unsafe { libc::ioctl(f.as_raw_fd(), 0x4004_6418, &mut sector) } != 0 || unsafe { libc::ioctl(f.as_raw_fd(), 0x4008_6419, &mut count) } != 0 {
            return Err(std::io::Error::last_os_error());
        }
        return Ok((count.saturating_mul(sector as u64), sector as u64));
    }
    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::System::{Ioctl::{DISK_GEOMETRY_EX, IOCTL_DISK_GET_DRIVE_GEOMETRY_EX}, IO::DeviceIoControl};
        // room for the partition and detection data that follow the two fields read here
        let mut buf = [0u64; 32];
        let mut n = 0u32;
        let ok = unsafe { DeviceIoControl(f.as_raw_handle() as _, IOCTL_DISK_GET_DRIVE_GEOMETRY_EX, std::ptr::null(), 0, buf.as_mut_ptr().cast(), std::mem::size_of_val(&buf) as u32, &mut n, std::ptr::null_mut()) };
        if ok == 0 {
            return Err(std::io::Error::last_os_error());
        }
        let g = unsafe { &*buf.as_ptr().cast::<DISK_GEOMETRY_EX>() };
        return Ok((g.DiskSize as u64, g.Geometry.BytesPerSector as u64));
    }
    #[allow(unreachable_code)]
    Err(std::io::ErrorKind::Unsupported.into())
}

/// Bytes a new file in `dir` may still take.
pub fn free_space(dir: &std::path::Path) -> std::io::Result<u64> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        let c = std::ffi::CString::new(dir.as_os_str().as_bytes())?;
        let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
        if unsafe { libc::statvfs(c.as_ptr(), &mut s) } != 0 {
            return Err(std::io::Error::last_os_error());
        }
        #[allow(clippy::unnecessary_cast)] // the types differ by system
        Ok((s.f_bavail as u64).saturating_mul(s.f_frsize as u64))
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
        let w: Vec<u16> = dir.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
        let mut free = 0u64;
        if unsafe { GetDiskFreeSpaceExW(w.as_ptr(), &mut free, std::ptr::null_mut(), std::ptr::null_mut()) } == 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(free)
    }
}

/// A new random GPT partition id (version 4) from the system's generator.
pub fn random_guid() -> std::io::Result<[u8; 16]> {
    let mut b = [0u8; 16];
    #[cfg(unix)]
    std::io::Read::read_exact(&mut std::fs::File::open("/dev/urandom")?, &mut b)?;
    #[cfg(windows)]
    {
        use windows_sys::Win32::Security::Cryptography::{BCryptGenRandom, BCRYPT_USE_SYSTEM_PREFERRED_RNG};
        let status = unsafe { BCryptGenRandom(std::ptr::null_mut(), b.as_mut_ptr(), b.len() as u32, BCRYPT_USE_SYSTEM_PREFERRED_RNG) };
        if status != 0 {
            return Err(std::io::Error::other(format!("no random numbers from Windows ({status:#x})")));
        }
    }
    // the first three fields of a GUID are stored little endian, so the version is in byte 7
    b[7] = (b[7] & 0x0F) | 0x40;
    b[8] = (b[8] & 0x3F) | 0x80;
    Ok(b)
}
