//! Putting a translated app where the original was, and taking it back.
//!
//! The daemon runs as root on folders users can write to, so nothing is edited where it lies. The
//! app is cloned into a root-only folder, changed there, and exchanged with the live app in one
//! rename. The exchange leaves the original in our folder, which is what undo puts back.

use crate::scan;
use std::ffi::CString;
use std::fs::File;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Component, Path, PathBuf};

fn cstr(b: &[u8]) -> io::Result<CString> {
    CString::new(b).map_err(|_| io::Error::other("NUL in a path"))
}

fn check(r: libc::c_long) -> io::Result<()> {
    if r == -1 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

/// An APFS clone: instant, shares the disk blocks, keeps modes and (for root) owners.
/// Fails across volumes, which leaves such an app untouched.
#[cfg(target_vendor = "apple")]
pub fn clone_tree(from: &Path, to: &Path) -> io::Result<()> {
    const CLONE_NOFOLLOW: u32 = 1;
    let (f, t) = (cstr(from.as_os_str().as_bytes())?, cstr(to.as_os_str().as_bytes())?);
    check(unsafe { libc::clonefile(f.as_ptr(), t.as_ptr(), CLONE_NOFOLLOW) }.into())
}

/// Only for the tests on other systems.
#[cfg(not(target_vendor = "apple"))]
pub fn clone_tree(from: &Path, to: &Path) -> io::Result<()> {
    let m = std::fs::symlink_metadata(from)?;
    if m.is_dir() {
        std::fs::create_dir(to)?;
        for e in std::fs::read_dir(from)? {
            let e = e?;
            clone_tree(&e.path(), &to.join(e.file_name()))?;
        }
        std::fs::set_permissions(to, m.permissions())
    } else if m.is_symlink() {
        std::os::unix::fs::symlink(std::fs::read_link(from)?, to)
    } else {
        std::fs::copy(from, to).map(drop)
    }
}

/// Opens a directory one component at a time, refusing every symlink on the way, so a user
/// can't redirect the exchange by swapping a parent folder for a link.
fn open_dir(dir: &Path) -> io::Result<File> {
    let flags = libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC;
    let mut at = File::open("/")?;
    for c in dir.components() {
        let name = match c {
            Component::RootDir => continue,
            Component::Normal(n) => cstr(n.as_bytes())?,
            _ => return Err(io::Error::other("path is not canonical")),
        };
        let fd = unsafe { libc::openat(at.as_raw_fd(), name.as_ptr(), flags) };
        check(fd.into())?;
        at = unsafe { File::from_raw_fd(fd) };
    }
    Ok(at)
}

/// Exchanges two directory entries in one step. Both paths must be canonical.
pub fn swap(a: &Path, b: &Path) -> io::Result<()> {
    let split = |p: &Path| -> io::Result<(File, CString)> {
        let (Some(dir), Some(name)) = (p.parent(), p.file_name()) else {
            return Err(io::Error::other("no parent folder"));
        };
        Ok((open_dir(dir)?, cstr(name.as_bytes())?))
    };
    let ((ad, an), (bd, bn)) = (split(a)?, split(b)?);
    #[cfg(target_vendor = "apple")]
    let r: libc::c_long = unsafe { libc::renameatx_np(ad.as_raw_fd(), an.as_ptr(), bd.as_raw_fd(), bn.as_ptr(), libc::RENAME_SWAP) }.into();
    #[cfg(not(target_vendor = "apple"))]
    let r: libc::c_long = unsafe { libc::syscall(libc::SYS_renameat2, ad.as_raw_fd(), an.as_ptr(), bd.as_raw_fd(), bn.as_ptr(), 2u32) };
    check(r)
}

/// Puts `output` in the place of `file` (inside our clone), keeping its owner and permissions.
pub fn replace(file: &Path, output: &Path) -> io::Result<()> {
    let old = std::fs::symlink_metadata(file)?;
    std::fs::remove_file(file)?;
    std::fs::copy(output, file)?;
    std::os::unix::fs::lchown(file, Some(old.uid()), Some(old.gid()))?;
    // never hand a set-id bit to a file we generated
    std::fs::set_permissions(file, std::fs::Permissions::from_mode(old.mode() & 0o777))
}

/// What the app looked like, to notice an update or a copy still running while we worked.
pub fn fingerprint(app: &Path) -> io::Result<Vec<(PathBuf, u64, i64, i64)>> {
    let mut files = vec![];
    scan::walk(app, &mut files)?;
    files.sort();
    files
        .into_iter()
        .map(|f| {
            let m = std::fs::symlink_metadata(&f)?;
            Ok((f.strip_prefix(app).unwrap_or(&f).to_path_buf(), m.len(), m.mtime(), m.mtime_nsec()))
        })
        .collect()
}

/// Anything a browser or Mail downloaded. Those need the trust check before they are rewritten.
#[cfg(target_vendor = "apple")]
pub fn quarantined(app: &Path) -> io::Result<bool> {
    let marked = |p: &Path| -> io::Result<bool> {
        let p = cstr(p.as_os_str().as_bytes())?;
        let n = unsafe { libc::getxattr(p.as_ptr(), c"com.apple.quarantine".as_ptr(), std::ptr::null_mut(), 0, 0, libc::XATTR_NOFOLLOW) };
        Ok(n >= 0)
    };
    let mut files = vec![app.to_path_buf()];
    scan::walk(app, &mut files)?;
    for f in files {
        if marked(&f)? {
            return Ok(true);
        }
    }
    Ok(false)
}

#[cfg(not(target_vendor = "apple"))]
pub fn quarantined(_app: &Path) -> io::Result<bool> {
    Ok(false)
}
