//! Putting a translated app where the original was, and taking it back.
//!
//! The daemon runs as root on folders users can write to, so nothing is edited where it lies. The
//! app is cloned into a root-only folder, changed there, and exchanged with the live app in one
//! rename. The exchange leaves the original in our folder, which is what undo puts back.
//!
//! The clone still holds whatever symlinks the app's author put there, so root never opens a file
//! by path: every folder on the way is opened with `O_NOFOLLOW`, and a file that is written is
//! removed and made anew with `O_EXCL`.

use crate::scan;
use std::ffi::CString;
use std::fs::File;
use std::io::{self, Write};
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{fchown, MetadataExt, PermissionsExt};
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

/// An APFS clone of a whole app: instant, shares the disk blocks, keeps modes and (for root)
/// owners. Fails across volumes, which leaves such an app untouched. `from` is opened first, so
/// what is cloned is the folder at that path and not one a swapped parent link leads to.
#[cfg(target_vendor = "apple")]
pub fn clone_tree(from: &Path, to: &Path) -> io::Result<()> {
    let from = open_dir(from)?;
    let (dir, name) = parent_of(to)?;
    check(unsafe { libc::fclonefileat(from.as_raw_fd(), dir.as_raw_fd(), name.as_ptr(), 0) }.into())
}

/// Only for the tests on other systems.
#[cfg(not(target_vendor = "apple"))]
pub fn clone_tree(from: &Path, to: &Path) -> io::Result<()> {
    open_dir(from)?;
    copy_tree(from, to)
}

#[cfg(not(target_vendor = "apple"))]
fn copy_tree(from: &Path, to: &Path) -> io::Result<()> {
    let m = std::fs::symlink_metadata(from)?;
    if m.is_dir() {
        std::fs::create_dir(to)?;
        for e in std::fs::read_dir(from)? {
            let e = e?;
            copy_tree(&e.path(), &to.join(e.file_name()))?;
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

/// The folder holding `p`, opened without following any link, and `p`'s name in it.
fn parent_of(p: &Path) -> io::Result<(File, CString)> {
    let (Some(dir), Some(name)) = (p.parent(), p.file_name()) else {
        return Err(io::Error::other("no parent folder"));
    };
    Ok((open_dir(dir)?, cstr(name.as_bytes())?))
}

fn open_at(dir: &File, name: &CString, flags: libc::c_int, mode: libc::c_uint) -> io::Result<File> {
    let fd = unsafe { libc::openat(dir.as_raw_fd(), name.as_ptr(), flags | libc::O_NOFOLLOW | libc::O_CLOEXEC, mode) };
    check(fd.into())?;
    Ok(unsafe { File::from_raw_fd(fd) })
}

/// Opens a regular file for reading, refusing a link anywhere in its (canonical) path.
pub fn open_read(path: &Path) -> io::Result<File> {
    let (dir, name) = parent_of(path)?;
    let f = open_at(&dir, &name, libc::O_RDONLY | libc::O_NONBLOCK, 0)?;
    if !f.metadata()?.is_file() {
        return Err(io::Error::other("not a regular file"));
    }
    Ok(f)
}

/// Makes `path` a new file holding `data`. Whatever was there is removed first, so a link is
/// replaced and never written through, and a link on the way to it is an error.
pub fn write_new(path: &Path, data: &[u8], uid: u32, gid: u32, mode: u32) -> io::Result<()> {
    let (dir, name) = parent_of(path)?;
    let gone = check(unsafe { libc::unlinkat(dir.as_raw_fd(), name.as_ptr(), 0) }.into());
    if let Err(e) = gone {
        if e.kind() != io::ErrorKind::NotFound {
            return Err(e);
        }
    }
    let mut f = open_at(&dir, &name, libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL, 0o600)?;
    f.write_all(data)?;
    fchown(&f, Some(uid), Some(gid))?;
    // never hand a set-id bit to a file we generated
    f.set_permissions(std::fs::Permissions::from_mode(mode & 0o777))
}

/// Makes the folder `path` if it is missing. A link or a file in its place is an error.
pub fn make_dir(path: &Path, uid: u32, gid: u32) -> io::Result<()> {
    let (dir, name) = parent_of(path)?;
    let made = check(unsafe { libc::mkdirat(dir.as_raw_fd(), name.as_ptr(), 0o755) }.into());
    let new = match made {
        Ok(()) => true,
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => false,
        Err(e) => return Err(e),
    };
    let d = open_at(&dir, &name, libc::O_RDONLY | libc::O_DIRECTORY, 0)?;
    if new {
        fchown(&d, Some(uid), Some(gid))?;
    }
    Ok(())
}

/// Exchanges two directory entries in one step. Both paths must be canonical.
pub fn swap(a: &Path, b: &Path) -> io::Result<()> {
    let ((ad, an), (bd, bn)) = (parent_of(a)?, parent_of(b)?);
    #[cfg(target_vendor = "apple")]
    let r: libc::c_long = unsafe { libc::renameatx_np(ad.as_raw_fd(), an.as_ptr(), bd.as_raw_fd(), bn.as_ptr(), libc::RENAME_SWAP) }.into();
    #[cfg(not(target_vendor = "apple"))]
    let r: libc::c_long = unsafe { libc::syscall(libc::SYS_renameat2, ad.as_raw_fd(), an.as_ptr(), bd.as_raw_fd(), bn.as_ptr(), 2u32) };
    check(r)
}

/// Puts `output` in the place of `file` (inside our clone), keeping its owner and permissions.
pub fn replace(file: &Path, output: &Path) -> io::Result<()> {
    let old = open_read(file)?.metadata()?;
    write_new(file, &std::fs::read(output)?, old.uid(), old.gid(), old.mode())
}

/// One entry of an app: path, size, inode, mode, and modification and change times.
pub type Stamp = (PathBuf, u64, u64, u32, [i64; 4]);

/// What the app looked like, to notice an update or a copy still running while we worked.
/// Links and folders count too, and the change time catches a file rewritten with its old date.
pub fn fingerprint(app: &Path) -> io::Result<Vec<Stamp>> {
    fn add(app: &Path, path: &Path, out: &mut Vec<Stamp>) -> io::Result<()> {
        let m = std::fs::symlink_metadata(path)?;
        let times = [m.mtime(), m.mtime_nsec(), m.ctime(), m.ctime_nsec()];
        out.push((path.strip_prefix(app).unwrap_or(path).to_path_buf(), m.len(), m.ino(), m.mode(), times));
        if m.is_dir() {
            for e in std::fs::read_dir(path)? {
                add(app, &e?.path(), out)?;
            }
        }
        Ok(())
    }
    let mut out = vec![];
    add(app, app, &mut out)?;
    out.sort();
    Ok(out)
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
