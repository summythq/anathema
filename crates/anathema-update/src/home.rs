//! Brings each account's home to what macOS 27.3 gives a new account, once per account: the home and its Library are private to
//! their owner, Public and its Drop Box stay reachable for the other accounts, and the standard folders are there with their
//! access control lists (which the installer can't write).
//!
//! It runs as root inside a folder the user controls, so every step goes from an open folder to the next name without
//! following links. A mode is changed only where it is exactly what our installer set, nothing else is touched, and
//! nothing below these folders is looked at.

use crate::state::{log_line, write_atomic, Paths};
use anathema_rootapply::home::{Folder, HOME_FOLDERS, HOME_MODE};
use std::collections::BTreeSet;
use std::ffi::{CStr, CString};
use std::fs::File;
use std::io::{Error, ErrorKind, Result};
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::fs::MetadataExt;
use std::path::Path;

/// The account the installer made; people's accounts count up from it, macOS's own are below.
pub const FIRST_UID: u32 = 501;
/// The mode the installer set before this repair existed, and a program that makes a folder; only a folder with exactly this mode is changed.
const OLD_MODE: u32 = 0o755;
/// The folders the repair may close: private on a new home of macOS 27.3. The installers up to 0.1.2 made none of the last six,
/// so the first program that wanted one made it, some of them open to everybody (Pictures at the first login, where the photo
/// library goes). Whoever opened one on purpose can't be told apart: it is closed this once, never again, and the log names it.
/// Others with the old mode were made by the user or a program and stay as they are.
const OURS: &[&str] = &["Library", "Library/Caches", "Library/Preferences", "Desktop", "Documents", "Downloads", "Movies", "Music", "Pictures"];
/// Folders a new home gets. The others come with the first login or don't matter to anyone.
const RESTORED: &[&str] = &["Desktop", "Documents", "Downloads", "Movies", "Music", "Pictures", "Public", "Public/Drop Box"];

fn dir_flags() -> i32 {
    libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC
}

fn open_at(dir: &File, name: &CStr, flags: i32, mode: u32) -> Result<File> {
    let fd = unsafe { libc::openat(dir.as_raw_fd(), name.as_ptr(), flags, mode as libc::c_uint) };
    if fd < 0 {
        return Err(Error::last_os_error());
    }
    Ok(unsafe { File::from_raw_fd(fd) })
}

fn check(rc: i32) -> Result<()> {
    if rc == 0 {
        Ok(())
    } else {
        Err(Error::last_os_error())
    }
}

fn mode_of(f: &File) -> Result<u32> {
    Ok(f.metadata()?.mode() & 0o7777)
}

fn set_mode(f: &File, mode: u32) -> Result<()> {
    check(unsafe { libc::fchmod(f.as_raw_fd(), mode as libc::mode_t) })
}

fn cstr(s: &str) -> Result<CString> {
    CString::new(s).map_err(|_| ErrorKind::InvalidInput.into())
}

/// Opens `path` below `home`, one name at a time.
fn walk(home: &File, path: &str) -> Result<File> {
    let mut at = home.try_clone()?;
    for name in path.split('/') {
        at = open_at(&at, &cstr(name)?, dir_flags(), 0)?;
    }
    Ok(at)
}

/// Makes a folder of a new home. It stays root's and closed until it is complete.
fn create(home: &File, f: &Folder, uid: u32) -> Result<File> {
    let gid = home.metadata()?.gid();
    let (parent, name) = f.path.rsplit_once('/').unwrap_or(("", f.path));
    let parent = if parent.is_empty() { home.try_clone()? } else { walk(home, parent)? };
    let name = cstr(name)?;
    check(unsafe { libc::mkdirat(parent.as_raw_fd(), name.as_ptr(), 0o700) })?;
    let d = open_at(&parent, &name, dir_flags(), 0)?;
    if f.localized {
        let l = open_at(&d, c".localized", libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC, 0o644)?;
        set_mode(&l, 0o644)?;
        check(unsafe { libc::fchown(l.as_raw_fd(), uid, gid) })?;
    }
    check(unsafe { libc::fchown(d.as_raw_fd(), uid, gid) })?;
    set_mode(&d, f.mode)?;
    Ok(d)
}

/// The access control lists of a new home: nobody deletes the standard folders by accident, and what others drop into
/// the Drop Box belongs to the user as well. A folder that has a list already keeps it.
#[cfg(target_os = "macos")]
mod acl {
    use super::*;
    use std::ffi::{c_char, c_int, c_void};
    extern "C" {
        fn acl_get_fd_np(fd: c_int, kind: c_int) -> *mut c_void;
        fn acl_set_fd_np(fd: c_int, acl: *mut c_void, kind: c_int) -> c_int;
        fn acl_from_text(text: *const c_char) -> *mut c_void;
        fn acl_free(p: *mut c_void) -> c_int;
        fn mbr_uid_to_uuid(uid: libc::uid_t, uuid: *mut u8) -> c_int;
    }
    const EXTENDED: c_int = 0x100;
    const KEEP: &str = "group:ABCDEFAB-CDEF-ABCD-EFAB-CDEF0000000C:everyone:12:deny:delete\n";

    pub fn add(d: &File, path: &str, uid: u32) -> Result<bool> {
        // macOS gives Movies none
        if path == "Movies" {
            return Ok(false);
        }
        let old = unsafe { acl_get_fd_np(d.as_raw_fd(), EXTENDED) };
        if !old.is_null() {
            unsafe { acl_free(old) };
            return Ok(false);
        }
        let mut text = format!("!#acl 1\n{KEEP}");
        if path == "Public/Drop Box" {
            let mut u = [0u8; 16];
            let rc = unsafe { mbr_uid_to_uuid(uid, u.as_mut_ptr()) };
            if rc != 0 {
                return Err(Error::from_raw_os_error(rc));
            }
            let h: String = u.iter().enumerate().map(|(i, b)| format!("{}{b:02X}", if [4, 6, 8, 10].contains(&i) { "-" } else { "" })).collect();
            text += &format!(
                "user:{h}::{uid}:allow,file_inherit,directory_inherit:read,write,execute,delete,append,delete_child,readattr,writeattr,readextattr,writeextattr,readsecurity,writesecurity,chown\n"
            );
        }
        let text = cstr(&text)?;
        let acl = unsafe { acl_from_text(text.as_ptr()) };
        if acl.is_null() {
            return Err(Error::last_os_error());
        }
        let done = check(unsafe { acl_set_fd_np(d.as_raw_fd(), acl, EXTENDED) });
        unsafe { acl_free(acl) };
        done.map(|_| true)
    }
}

#[cfg(not(target_os = "macos"))]
mod acl {
    pub fn add(_: &super::File, _: &str, _: u32) -> super::Result<bool> {
        Ok(false)
    }
}

/// What was changed, one entry per folder, and what could not be.
#[derive(Default, Debug, PartialEq)]
pub struct Report {
    pub changed: Vec<String>,
    pub failed: Vec<String>,
}

/// Repairs the home at `path`, a folder directly below `users`, if it belongs to `uid`.
pub fn repair(users: &Path, name: &str, uid: u32) -> Result<Report> {
    let mut r = Report::default();
    let home = open_at(&File::open(users)?, &cstr(name)?, dir_flags(), 0)?;
    if home.metadata()?.uid() != uid {
        return Err(Error::other("it belongs to someone else"));
    }
    // first of all: with the home closed the rest is out of reach
    if mode_of(&home)? == OLD_MODE {
        set_mode(&home, HOME_MODE)?;
        r.changed.push(format!("~ {OLD_MODE:o} -> {HOME_MODE:o}"));
    }
    for f in HOME_FOLDERS {
        let one = || -> Result<Option<String>> {
            let d = match walk(&home, f.path) {
                Err(e) if e.kind() == ErrorKind::NotFound && RESTORED.contains(&f.path) => {
                    let d = create(&home, f, uid)?;
                    acl::add(&d, f.path, uid)?;
                    return Ok(Some(format!("~/{} made", f.path)));
                }
                Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
                d => d?,
            };
            if d.metadata()?.uid() != uid {
                return Ok(None);
            }
            let mut what = None;
            if mode_of(&d)? == OLD_MODE && OURS.contains(&f.path) {
                set_mode(&d, f.mode)?;
                what = Some(format!("~/{} {OLD_MODE:o} -> {:o}", f.path, f.mode));
            }
            // one that differs is as the user or a program wants it
            let standard = RESTORED.contains(&f.path) || matches!(f.path, "Library" | "Library/Preferences" | "Library/Compositions" | "Library/Favorites" | "Library/Input Methods");
            if standard && mode_of(&d)? == f.mode {
                acl::add(&d, f.path, uid)?;
            }
            Ok(what)
        };
        match one() {
            Ok(Some(w)) => r.changed.push(w),
            Ok(None) => {}
            Err(e) => r.failed.push(format!("~/{}: {e}", f.path)),
        }
    }
    if mode_of(&home)? == HOME_MODE {
        if let Err(e) = acl::add(&home, "", uid) {
            r.failed.push(format!("~: {e}"));
        }
    }
    Ok(r)
}

/// Runs [`repair_once`] for every account from `first` up that owns a folder in /Users.
pub fn repair_all(paths: &Paths, first: u32, home_of: &dyn Fn(u32) -> Option<String>) {
    let Ok(dir) = std::fs::read_dir(paths.users()) else { return };
    // the entry's own metadata: a link counts as a link, not as the folder it leads to
    let owners: BTreeSet<u32> = dir.flatten().filter_map(|e| e.metadata().ok()).filter(|m| m.is_dir() && m.uid() >= first).map(|m| m.uid()).collect();
    for uid in owners {
        repair_once(paths, uid, home_of);
    }
}

/// Runs [`repair`] on an account's home unless that account's has been done. `home_of` gives an account's home.
pub fn repair_once(paths: &Paths, uid: u32, home_of: &dyn Fn(u32) -> Option<String>) {
    let marker = paths.home_repaired(uid);
    if marker.exists() {
        return;
    }
    // without an account (or before directory services answer) the next start tries again
    let Some(home) = home_of(uid) else { return };
    let Some(name) = home.strip_prefix("/Users/").filter(|n| !n.is_empty() && !n.contains('/') && !n.starts_with('.') && !n.eq_ignore_ascii_case("Shared")) else {
        log_line(paths, &format!("home rights: account {uid} has no home of its own in /Users, left alone"));
        let _ = write_atomic(&marker, b"1\n", 0o644);
        return;
    };
    match repair(&paths.users(), name, uid) {
        Ok(r) => {
            let what = if r.changed.is_empty() { "nothing to change".to_string() } else { r.changed.join(", ") };
            log_line(paths, &format!("home rights of {name}: {what}"));
            for f in &r.failed {
                log_line(paths, &format!("home rights of {name}: not done: {f}"));
            }
            // Library is the one that matters: with it open, try again at the next start
            if !r.failed.iter().any(|f| f.starts_with("~/Library:")) {
                if let Err(e) = write_atomic(&marker, b"1\n", 0o644) {
                    log_line(paths, &format!("could not write {}: {e}", marker.display()));
                }
            }
        }
        Err(e) => log_line(paths, &format!("home rights of {name}: {e}")),
    }
}

/// The home in an account's record.
pub fn home_of(uid: u32) -> Option<String> {
    let mut pw: libc::passwd = unsafe { std::mem::zeroed() };
    let mut buf = vec![0 as libc::c_char; 16 * 1024];
    let mut found = std::ptr::null_mut();
    let rc = unsafe { libc::getpwuid_r(uid, &mut pw, buf.as_mut_ptr(), buf.len(), &mut found) };
    if rc != 0 || found.is_null() || pw.pw_dir.is_null() {
        return None;
    }
    unsafe { CStr::from_ptr(pw.pw_dir) }.to_str().ok().map(String::from)
}
