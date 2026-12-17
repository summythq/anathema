//! Image files that only take the space of what is written. Linux and macOS file systems leave unwritten ranges of a
//! `set_len` file as holes by themselves; NTFS allocates and zero-fills up to the highest write unless the file is
//! marked sparse first, which turns a 28 GiB container with 15 GB of data into 28 GiB on disk and a long zero fill.

use std::fs::File;

/// Marks `f` sparse where the file system needs to be told (Windows). Call it before `set_len` and the first write.
#[cfg(windows)]
pub fn mark(f: &File) -> std::io::Result<()> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::System::Ioctl::FSCTL_SET_SPARSE;
    use windows_sys::Win32::System::IO::DeviceIoControl;
    let mut ret = 0u32;
    // no input buffer means "set the flag" (FILE_SET_SPARSE_BUFFER defaults to TRUE)
    let ok = unsafe { DeviceIoControl(f.as_raw_handle() as _, FSCTL_SET_SPARSE, std::ptr::null(), 0, std::ptr::null_mut(), 0, &mut ret, std::ptr::null_mut()) };
    if ok == 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(not(windows))]
pub fn mark(_f: &File) -> std::io::Result<()> {
    Ok(())
}

/// Bytes the file really occupies, where the platform says (for tests and logs).
pub fn allocated(f: &File) -> Option<u64> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        return f.metadata().ok().map(|m| m.blocks() * 512);
    }
    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Storage::FileSystem::{FileStandardInfo, GetFileInformationByHandleEx, FILE_STANDARD_INFO};
        let mut info: FILE_STANDARD_INFO = unsafe { std::mem::zeroed() };
        let ok = unsafe { GetFileInformationByHandleEx(f.as_raw_handle() as _, FileStandardInfo, &mut info as *mut _ as *mut _, std::mem::size_of::<FILE_STANDARD_INFO>() as u32) };
        return (ok != 0).then_some(info.AllocationSize as u64);
    }
    #[allow(unreachable_code)]
    None
}

#[cfg(test)]
mod tests {
    use std::io::{Seek, SeekFrom, Write};

    #[test]
    fn a_large_image_with_little_data_stays_small() {
        let p = std::env::temp_dir().join(format!("anathema-sparse-{}", std::process::id()));
        let mut f = std::fs::OpenOptions::new().read(true).write(true).create(true).truncate(true).open(&p).unwrap();
        super::mark(&f).unwrap();
        f.set_len(4 << 30).unwrap();
        f.seek(SeekFrom::Start((4 << 30) - 4096)).unwrap();
        f.write_all(&[1u8; 4096]).unwrap();
        f.seek(SeekFrom::Start(1 << 20)).unwrap();
        f.write_all(&[2u8; 4096]).unwrap();
        f.sync_all().unwrap();
        assert_eq!(f.metadata().unwrap().len(), 4 << 30);
        let used = super::allocated(&f).expect("allocation size");
        // a few clusters (NTFS sparse units are 64 KiB), never the full 4 GiB
        assert!(used < 16 << 20, "{used} bytes allocated");
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            assert_ne!(f.metadata().unwrap().file_attributes() & 0x200, 0, "FILE_ATTRIBUTE_SPARSE_FILE");
        }
        drop(f);
        std::fs::remove_file(&p).unwrap();
    }
}
