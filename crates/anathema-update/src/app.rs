//! Self-update of Anathema.app: a signed `app-vX.Y.Z` release is unpacked next to the installed
//! bundle, checked, swapped in, and kept only if the new app says it started.
//!
//! /Applications is admin writable, so nothing this root process runs comes from there: the new app
//! is unpacked and tried in the root only work folder, and the installed helper lives in
//! /Library/Anathema, replaced from that folder once the new app has started.

use crate::manifest::{self, Manifest};
use crate::revoked::Channel;
use crate::state::*;
use crate::updater::{copy_in, fe, private_dir, read_request, Outcome, Updater};
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

pub const BUNDLE_ID: &str = "net.summyt.anathema";
const BUNDLE: &str = "Anathema.app";
const UNPACKED_MAX: u64 = 512 * 1024 * 1024;
const ENTRIES_MAX: usize = 4000;
const CHECK_TIMEOUT: Duration = Duration::from_secs(60);
const DID_NOT_START: &str = "The new version of the app did not start, so the previous one was put back.";

/// Runs `<exe> --self-check`. Behind a trait so tests decide the result.
pub trait Runner {
    fn self_check(&self, exe: &Path, timeout: Duration) -> Result<(), String>;

    /// The renames of the swap, so tests can make one of them fail.
    fn rename(&self, from: &Path, to: &Path) -> std::io::Result<()> {
        fs::rename(from, to)
    }

    /// Trades two folders in one step: after a power cut each name holds one of the two, whole.
    fn exchange(&self, a: &Path, b: &Path) -> std::io::Result<()> {
        exchange(a, b)
    }

    /// The installed app's folder becomes root's alone. Behind the trait because tests are not root.
    fn lock_folder(&self, dir: &Path) -> std::io::Result<()> {
        lock_folder(dir, 0, 0)
    }

    /// The end of an update, so tests can see what is still there at that moment.
    fn remove_pending(&self, pending: &Path) -> std::io::Result<()> {
        fs::remove_file(pending)
    }
}

pub struct ProcessRunner;

/// Who may ask the helper for something: root, or a member of the admin group.
#[cfg(target_os = "macos")]
pub fn admin_or_root(uid: u32) -> bool {
    // libSystem's membership API: unlike the group file it knows directory service accounts
    extern "C" {
        fn mbr_uid_to_uuid(id: u32, uuid: *mut u8) -> libc::c_int;
        fn mbr_gid_to_uuid(id: u32, uuid: *mut u8) -> libc::c_int;
        fn mbr_check_membership(user: *const u8, group: *const u8, is_member: *mut libc::c_int) -> libc::c_int;
    }
    const ADMIN_GID: u32 = 80;
    let (mut user, mut group, mut member) = ([0u8; 16], [0u8; 16], 0);
    // SAFETY: two 16 byte uuid_t buffers and an int, as the functions expect
    uid == 0
        || unsafe {
            mbr_uid_to_uuid(uid, user.as_mut_ptr()) == 0
                && mbr_gid_to_uuid(ADMIN_GID, group.as_mut_ptr()) == 0
                && mbr_check_membership(user.as_ptr(), group.as_ptr(), &mut member) == 0
                && member != 0
        }
}

/// Development hosts only (the helper ships for macOS): root, or whoever runs it.
#[cfg(all(unix, not(target_os = "macos")))]
pub fn admin_or_root(uid: u32) -> bool {
    // SAFETY: no arguments, cannot fail
    uid == 0 || uid == unsafe { libc::geteuid() }
}

#[cfg(not(unix))]
pub fn admin_or_root(uid: u32) -> bool {
    uid == 0
}

/// Who may turn features on: root.
#[cfg(target_os = "macos")]
pub fn root_only(uid: u32) -> bool {
    uid == 0
}

/// Development hosts only: root, or whoever runs it.
#[cfg(not(target_os = "macos"))]
pub fn root_only(uid: u32) -> bool {
    admin_or_root(uid)
}

impl Runner for ProcessRunner {
    fn self_check(&self, exe: &Path, timeout: Duration) -> Result<(), String> {
        let mut child = Command::new(exe)
            .arg("--self-check")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("could not start: {e}"))?;
        let start = Instant::now();
        loop {
            match child.try_wait().map_err(fe)? {
                Some(s) if s.success() => return Ok(()),
                Some(s) => return Err(s.to_string()),
                None if start.elapsed() >= timeout => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err("no answer in time".into());
                }
                None => std::thread::sleep(Duration::from_millis(50)),
            }
        }
    }
}

// ------------------------------------------------------------------ unpack

#[cfg(unix)]
fn set_mode(p: &Path, mode: u32) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(p, fs::Permissions::from_mode(mode))
}
#[cfg(not(unix))]
fn set_mode(_: &Path, _: u32) -> std::io::Result<()> {
    Ok(())
}

#[cfg(unix)]
fn make_symlink(to: &str, at: &Path) -> std::io::Result<()> {
    std::os::unix::fs::symlink(to, at)
}
#[cfg(not(unix))]
fn make_symlink(_: &str, _: &Path) -> std::io::Result<()> {
    Err(std::io::Error::from(std::io::ErrorKind::Unsupported))
}

/// Creates `dir` unless it is already a real directory. A symlink there is never followed.
fn ensure_dir(dir: &Path) -> Result<(), String> {
    match fs::symlink_metadata(dir) {
        Ok(md) if md.is_dir() => Ok(()),
        Ok(_) => Err(format!("{} is in the way", dir.display())),
        Err(_) => {
            fs::create_dir(dir).map_err(fe)?;
            set_mode(dir, 0o755).map_err(fe)
        }
    }
}

/// Follows `link` (relative to `root`) the way the kernel would, and says whether it ever leaves.
fn stays_inside(root: &Path, link: &[String]) -> bool {
    let mut at: Vec<String> = Vec::new();
    let mut todo: VecDeque<String> = link.iter().cloned().collect();
    let mut hops = 0;
    while let Some(part) = todo.pop_front() {
        match part.as_str() {
            "" | "." => {}
            ".." => {
                if at.pop().is_none() {
                    return false;
                }
            }
            _ => {
                at.push(part);
                let Ok(to) = fs::read_link(root.join(at.join("/"))) else { continue };
                hops += 1;
                let Some(to) = to.to_str().filter(|t| !t.starts_with('/') && hops <= 40) else { return false };
                at.pop();
                for c in to.split('/').rev() {
                    todo.push_front(c.to_string());
                }
            }
        }
    }
    true
}

/// Unpacks the `Anathema.app/` tree of `tar` as `dest`, which must not exist yet.
pub fn unpack(tar: &Path, dest: &Path) -> Result<(), String> {
    let mut archive = tar::Archive::new(fs::File::open(tar).map_err(fe)?);
    fs::create_dir(dest).map_err(fe)?;
    set_mode(dest, 0o755).map_err(fe)?;
    let mut links: Vec<Vec<String>> = Vec::new();
    let (mut count, mut total) = (0usize, 0u64);
    for entry in archive.entries().map_err(fe)? {
        let mut entry = entry.map_err(fe)?;
        count += 1;
        if count > ENTRIES_MAX {
            return Err(format!("more than {ENTRIES_MAX} entries"));
        }
        let kind = entry.header().entry_type();
        let raw = String::from_utf8(entry.path_bytes().into_owned()).map_err(|_| "a name is not text".to_string())?;
        let bad = || format!("{raw:?} is not allowed");
        let name = if kind.is_dir() { raw.strip_suffix('/').unwrap_or(&raw) } else { &raw };
        let mut parts: Vec<String> = name.split('/').map(String::from).collect();
        if parts[0] != BUNDLE || parts.iter().any(|p| p.is_empty() || p == "." || p == "..") {
            return Err(bad());
        }
        parts.remove(0);
        if parts.is_empty() {
            if kind.is_dir() {
                continue;
            }
            return Err(bad());
        }
        let mut path = dest.to_path_buf();
        for p in &parts[..parts.len() - 1] {
            path.push(p);
            ensure_dir(&path)?;
        }
        path.push(&parts[parts.len() - 1]);
        // no setuid, setgid or sticky, no group or other write
        let mode = entry.header().mode().map_err(fe)? & 0o755;
        match kind {
            tar::EntryType::Directory => {
                ensure_dir(&path)?;
                set_mode(&path, mode | 0o700).map_err(fe)?;
            }
            tar::EntryType::Regular => {
                let size = entry.size();
                total = total.saturating_add(size);
                if total > UNPACKED_MAX {
                    return Err("larger than 512 MiB".into());
                }
                // create_new: neither an existing file nor a symlink is ever written to
                let mut out = fs::OpenOptions::new().write(true).create_new(true).open(&path).map_err(|e| format!("{raw}: {e}"))?;
                if std::io::copy(&mut entry, &mut out).map_err(fe)? != size {
                    return Err(format!("{raw} is cut short"));
                }
                set_mode(&path, mode | 0o600).map_err(fe)?;
            }
            tar::EntryType::Symlink => {
                let to = entry.link_name_bytes().and_then(|b| String::from_utf8(b.into_owned()).ok()).ok_or_else(bad)?;
                if to.is_empty() {
                    return Err(bad());
                }
                make_symlink(&to, &path).map_err(|e| format!("{raw}: {e}"))?;
                links.push(parts);
            }
            _ => return Err(format!("{raw} is not a file, folder or symlink")),
        }
    }
    // only now, when every link exists, can chains of them be followed
    if links.iter().any(|l| !stays_inside(dest, l)) {
        return Err("a symlink leads outside the app".into());
    }
    Ok(())
}

// -------------------------------------------------------------------- apply

/// The atomic exchange of two entries. Neither parent folder is reached through a symlink in its last part:
/// /Applications is admin writable.
#[cfg(any(target_os = "macos", all(target_os = "linux", target_env = "gnu")))]
pub fn exchange(a: &Path, b: &Path) -> std::io::Result<()> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::OpenOptionsExt;
    use std::os::unix::io::AsRawFd;
    let split = |p: &Path| {
        let (Some(dir), Some(name)) = (p.parent(), p.file_name()) else { return Err(std::io::Error::from(std::io::ErrorKind::InvalidInput)) };
        let dir = fs::OpenOptions::new().read(true).custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW).open(dir)?;
        Ok((dir, CString::new(name.as_bytes())?))
    };
    let ((ad, an), (bd, bn)) = (split(a)?, split(b)?);
    // SAFETY: two open folders and two NUL terminated names that live through the call
    #[cfg(target_os = "macos")]
    let r = unsafe { libc::renameatx_np(ad.as_raw_fd(), an.as_ptr(), bd.as_raw_fd(), bn.as_ptr(), libc::RENAME_SWAP) };
    // SAFETY: the same
    #[cfg(target_os = "linux")]
    let r = unsafe { libc::renameat2(ad.as_raw_fd(), an.as_ptr(), bd.as_raw_fd(), bn.as_ptr(), libc::RENAME_EXCHANGE) };
    if r == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

/// Elsewhere nothing is installed; the helper only ships for macOS.
#[cfg(not(any(target_os = "macos", all(target_os = "linux", target_env = "gnu"))))]
pub fn exchange(_: &Path, _: &Path) -> std::io::Result<()> {
    Err(std::io::Error::from(std::io::ErrorKind::Unsupported))
}

/// The app folder stays through updates, so one that belongs to a person (dragged in or replaced by hand) would
/// stay theirs, and any program of theirs could trade `Contents` later. Owner, mode 0755 and no ACL, all on the
/// opened folder: a symlink there is refused.
#[cfg(unix)]
pub fn lock_folder(dir: &Path, uid: u32, gid: u32) -> std::io::Result<()> {
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    let f = fs::OpenOptions::new().read(true).custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW).open(dir)?;
    std::os::unix::fs::fchown(&f, Some(uid), Some(gid))?;
    f.set_permissions(fs::Permissions::from_mode(0o755))?;
    #[cfg(target_os = "macos")]
    remove_acl(&f)?;
    Ok(())
}

#[cfg(not(unix))]
pub fn lock_folder(_: &Path, _: u32, _: u32) -> std::io::Result<()> {
    Err(std::io::Error::from(std::io::ErrorKind::Unsupported))
}

/// An empty ACL in place of whatever is there.
#[cfg(target_os = "macos")]
fn remove_acl(f: &fs::File) -> std::io::Result<()> {
    use std::os::unix::io::AsRawFd;
    const ACL_TYPE_EXTENDED: libc::c_int = 0x100;
    extern "C" {
        fn acl_init(count: libc::c_int) -> *mut libc::c_void;
        fn acl_set_fd_np(fd: libc::c_int, acl: *mut libc::c_void, kind: libc::c_int) -> libc::c_int;
        fn acl_free(obj: *mut libc::c_void) -> libc::c_int;
    }
    // SAFETY: an open folder, and an ACL that is freed once after its only use
    unsafe {
        let acl = acl_init(0);
        if acl.is_null() {
            return Err(std::io::Error::last_os_error());
        }
        let r = acl_set_fd_np(f.as_raw_fd(), acl, ACL_TYPE_EXTENDED);
        let e = std::io::Error::last_os_error();
        acl_free(acl);
        if r == 0 {
            Ok(())
        } else {
            Err(e)
        }
    }
}

/// Before the exchange: the new files are on the drive, not only their names.
fn flush(file: &Path) {
    #[cfg(target_os = "macos")]
    // SAFETY: no arguments, cannot fail
    unsafe {
        libc::sync()
    };
    // on macOS this is F_FULLFSYNC, which also empties the drive's own cache
    let _ = fs::File::open(file).and_then(|f| f.sync_all());
}

/// The app folder itself stays (the Dock knows it by that), so its time says that something in it changed.
fn touch(dir: &Path) {
    let _ = fs::File::open(dir).and_then(|f| f.set_modified(std::time::SystemTime::now()));
}

/// (CFBundleIdentifier, CFBundleShortVersionString) of a bundle's Info.plist, binary or XML.
fn info(app: &Path) -> Option<(String, String)> {
    let mut o = fs::OpenOptions::new();
    o.read(true);
    #[cfg(unix)]
    {
        // a FIFO there must not hang the helper
        use std::os::unix::fs::OpenOptionsExt;
        o.custom_flags(libc::O_NONBLOCK);
    }
    let f = o.open(app.join("Contents/Info.plist")).ok()?;
    if !f.metadata().ok()?.is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    f.take(1 << 20).read_to_end(&mut bytes).ok()?;
    let v = plist::Value::from_reader(std::io::Cursor::new(bytes)).ok()?;
    let d = v.as_dictionary()?;
    let get = |k: &str| d.get(k).and_then(|v| v.as_string()).unwrap_or("").to_string();
    Some((get("CFBundleIdentifier"), get("CFBundleShortVersionString")))
}

/// Removes whatever is at `p` without following a symlink.
pub(crate) fn clear(p: &Path) -> std::io::Result<()> {
    match fs::symlink_metadata(p) {
        Ok(md) if md.is_dir() => fs::remove_dir_all(p),
        Ok(_) => fs::remove_file(p),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

struct AppPaths {
    app: PathBuf,
    /// the app that was replaced, kept in the root only work folder
    prev: PathBuf,
    marker: PathBuf,
}

impl AppPaths {
    fn new(p: &Paths) -> Self {
        AppPaths {
            app: p.applications().join(BUNDLE),
            prev: p.work().join("app-previous"),
            marker: p.requests().join(".launched"),
        }
    }

    /// The app as it was before the update to `version`, or false when nothing had been changed yet. The app
    /// folder stays where it is and only its `Contents` is traded back, so the Dock's icon stays the same one.
    fn restore_previous(&self, runner: &dyn Runner, version: &str) -> std::io::Result<bool> {
        fs::symlink_metadata(&self.prev)?;
        if fs::symlink_metadata(&self.app).is_err() {
            fs::rename(&self.prev, &self.app)?;
            return Ok(true);
        }
        // prev still holds the new app: the exchange never happened
        let changed = info(&self.prev).is_none_or(|i| i.1 != version);
        if changed {
            runner.exchange(&self.app.join("Contents"), &self.prev.join("Contents"))?;
            touch(&self.app);
        }
        let _ = clear(&self.prev);
        Ok(changed)
    }
}

impl Updater<'_> {
    pub fn apply_app(&self, staged: &str) -> Outcome {
        let mut version = String::new();
        self.log(&format!("app update requested, staged at {staged}"));
        self.set("working", "apply-app", "", "verify", 0.0, "Checking the update.");
        match self.apply_app_inner(staged, &mut version) {
            Ok(msg) => {
                self.log(&format!("app update done: {msg}"));
                self.set("done", "apply-app", &version, "check", 1.0, &msg);
                Outcome::Done
            }
            Err(msg) => {
                self.log(&format!("app update failed: {msg}"));
                self.set("failed", "apply-app", &version, "verify", 0.0, &msg);
                Outcome::Failed
            }
        }
    }

    fn apply_app_inner(&self, staged: &str, version: &mut String) -> Result<String, String> {
        let staged = Path::new(staged);
        let (m, incoming) = self.signed_manifest(staged)?;
        *version = m.version.clone();
        if m.kind.as_deref() != Some("app") {
            return Err("This update is not an app update.".into());
        }
        let p = AppPaths::new(&self.paths);
        let installed = match fs::read_to_string(self.paths.app_version()) {
            Ok(v) => v.trim().to_string(),
            Err(_) => info(&p.app).map(|i| i.1).ok_or("The installed app could not be read.")?,
        };
        // the only good copy of the app must not make way for another one
        if self.paths.app_pending().exists() && p.prev.exists() {
            return Err("Restart your Mac before installing another update.".into());
        }
        manifest::check_applies(&m, &installed)?;
        self.check_revoked(staged, &incoming, Channel::App, &m.version)?;

        let wd = self.paths.work().join("app");
        let _ = fs::remove_dir_all(&wd);
        private_dir(&wd).map_err(fe)?;
        let _ = fs::remove_dir_all(&incoming);
        let result = self.unpack_and_swap(&m, staged, &wd, &p, &installed);
        let _ = fs::remove_dir_all(&wd);
        if let Err(e) = result {
            self.drop_kept(&m.version);
            return Err(e);
        }
        self.await_launch(&p, &m.version)?;
        Ok(format!("Anathema {} is running.", m.version))
    }

    /// The new helper waits here until the new app has started.
    fn kept_helper(&self, version: &str) -> PathBuf {
        self.paths.work().join(format!("helper-{version}"))
    }

    /// The same for the driver manager's program. An app without one leaves the installed one as it is.
    fn kept_driver(&self, version: &str) -> PathBuf {
        self.paths.work().join(format!("driver-{version}"))
    }

    fn drop_kept(&self, version: &str) {
        let _ = fs::remove_file(self.kept_helper(version));
        let _ = fs::remove_file(self.kept_driver(version));
    }

    fn install_helper(&self, version: &str) {
        // only where the installer has put one: without its launch daemon it would be a program nobody starts
        if self.paths.driver_manager().exists() {
            match fs::read(self.kept_driver(version)) {
                Ok(b) => {
                    if let Err(e) = write_atomic(&self.paths.driver_manager(), &b, 0o755) {
                        self.log(&format!("could not install the new driver manager: {e}"));
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => self.log(&format!("could not read the new driver manager: {e}")),
            }
        }
        let kept = self.kept_helper(version);
        let installed = fs::read(&kept).and_then(|bytes| write_atomic(&self.paths.helper(), &bytes, 0o755));
        if let Err(e) = installed {
            // the old helper stays and can still install the next update
            self.log(&format!("could not install the new helper: {e}"));
        }
        self.drop_kept(version);
        self.record_app_version(version);
    }

    fn record_app_version(&self, version: &str) {
        if let Err(e) = write_atomic(&self.paths.app_version(), format!("{version}\n").as_bytes(), 0o600) {
            self.log(&format!("could not record the app version: {e}"));
        }
    }

    fn launched(&self, p: &AppPaths) -> Option<String> {
        Some(String::from_utf8_lossy(&read_request(&p.marker, self.owner_ok)?).trim().to_string())
    }

    fn unpack_and_swap(&self, m: &Manifest, staged: &Path, wd: &Path, p: &AppPaths, installed: &str) -> Result<(), String> {
        let (f, version) = (&m.files[0], m.version.as_str());
        self.set("working", "apply-app", version, "copy", 0.2, "Copying the update files.");
        let (sha, size) = copy_in(staged, &f.name, &wd.join(&f.name), f.size)?;
        if size != f.size || sha != f.sha256 {
            return Err(format!("{} does not match the signed manifest.", f.name));
        }

        self.set("working", "apply-app", version, "write", 0.4, "Unpacking the new app.");
        let unpacked = wd.join(BUNDLE);
        unpack(&wd.join(&f.name), &unpacked).map_err(|e| format!("The app in this update could not be unpacked: {e}."))?;
        match info(&unpacked) {
            Some((id, v)) if id == BUNDLE_ID && v == version => {}
            _ => return Err("The app in this update is not the one that was announced.".into()),
        }
        self.set("working", "apply-app", version, "check", 0.6, "Trying the new app.");
        let driver = unpacked.join("Contents/MacOS/anathema-driver");
        let is_there = |exe: &str| fs::symlink_metadata(unpacked.join("Contents/MacOS").join(exe)).is_ok_and(|m| m.is_file());
        let has_driver = is_there("anathema-driver");
        // older apps have neither of the last two
        for exe in ["Anathema", "anathema-update-helper", "anathema-driver", "anathema-flash"].into_iter().enumerate().filter(|(i, exe)| *i < 2 || is_there(exe)).map(|(_, exe)| exe) {
            self.runner
                .self_check(&unpacked.join("Contents/MacOS").join(exe), CHECK_TIMEOUT)
                .map_err(|e| format!("The new app failed its self check ({exe}: {e})."))?;
        }

        self.set("working", "apply-app", version, "swap", 0.8, "Switching to the new version.");
        let not_placed = |e: std::io::Error| format!("The new app could not be put in place: {e}.");
        fs::copy(unpacked.join("Contents/MacOS/anathema-update-helper"), self.kept_helper(version)).map_err(not_placed)?;
        if has_driver {
            fs::copy(&driver, self.kept_driver(version)).map_err(not_placed)?;
        }
        // before anything is moved: from here on only root can change what is in it
        self.runner.lock_folder(&p.app).map_err(not_placed)?;
        // cleared before the pending file exists: a previous app found with one is always from this swap
        clear(&p.prev).map_err(not_placed)?;
        clear(&p.marker).map_err(fe)?;
        let pending = serde_json::to_vec(&json!({"version": version, "previous": installed, "session": self.session})).map_err(fe)?;
        write_atomic(&self.paths.app_pending(), &pending, 0o644).map_err(fe)?;
        // /Library and /Applications share the data volume. The new app waits in prev, then one atomic
        // exchange of `Contents` puts it in place and leaves the old one there: at no moment is there half an app.
        let swapped = self.runner.rename(&unpacked, &p.prev).and_then(|_| {
            flush(&p.prev.join("Contents/Info.plist"));
            self.runner.exchange(&p.app.join("Contents"), &p.prev.join("Contents")).inspect_err(|_| {
                let _ = clear(&p.prev);
            })
        });
        swapped.map_err(|e| {
            let _ = self.runner.remove_pending(&self.paths.app_pending());
            not_placed(e)
        })?;
        touch(&p.app);
        Ok(())
    }

    /// Waits for the new app to write its version; without that the old one comes back.
    fn await_launch(&self, p: &AppPaths, version: &str) -> Result<(), String> {
        self.set("relaunch", "apply-app", version, "check", 1.0, "Opening the new version.");
        let start = Instant::now();
        let started = loop {
            if self.launched(p).as_deref() == Some(version) {
                break true;
            }
            if start.elapsed() >= self.launch_wait {
                break false;
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        if started {
            self.install_helper(version);
        } else {
            self.drop_kept(version);
            if let Err(e) = p.restore_previous(self.runner, version) {
                // app-pending.json stays, so a later run still knows
                self.log(&format!("could not restore the app: {e}"));
                let _ = clear(&p.marker);
                return Err("The new version of the app did not start, and the previous one could not be put back.".into());
            }
        }
        let _ = self.runner.remove_pending(&self.paths.app_pending());
        // last: with the pending file and no marker, the next boot would take a good app for one that never started
        let _ = clear(&p.marker);
        if started {
            Ok(())
        } else {
            Err(DID_NOT_START.into())
        }
    }

    /// With nothing queued: finish or undo a swap that was cut short, and always take the marker away,
    /// or launchd would start the helper for it again and again.
    pub fn recover_app(&self) {
        let p = AppPaths::new(&self.paths);
        let pending: Option<Value> = fs::read(self.paths.app_pending()).ok().and_then(|b| serde_json::from_slice(&b).ok());
        if let Some(version) = pending.as_ref().and_then(|v| v["version"].as_str()) {
            if fs::symlink_metadata(&p.app).is_err() {
                match fs::rename(&p.prev, &p.app) {
                    Ok(()) => {
                        self.log(&format!("put the previous app back after an interrupted update to {version}"));
                        self.drop_kept(version);
                        let _ = self.runner.remove_pending(&self.paths.app_pending());
                    }
                    Err(e) => self.log(&format!("could not restore the app: {e}")),
                }
            } else if self.launched(&p).as_deref() == Some(version) {
                self.log(&format!("app {version} started"));
                self.install_helper(version);
                let _ = self.runner.remove_pending(&self.paths.app_pending());
            } else if pending.as_ref().and_then(|v| v["session"].as_str()).is_some_and(|s| !s.is_empty() && !self.session.is_empty() && s != self.session) {
                self.give_up_on(&p, version);
            }
        }
        self.seed_app_version(&p);
        if let Err(e) = clear(&p.marker) {
            self.log(&format!("could not remove {}: {e}", p.marker.display()));
        }
    }

    /// The Mac restarted and the new app never said it started: nobody is waiting for it any more.
    fn give_up_on(&self, p: &AppPaths, version: &str) {
        const UNCHANGED: &str = "The app update was interrupted, so nothing was changed.";
        let message = if fs::symlink_metadata(&p.prev).is_err() {
            // cut short before the new app was made ready
            UNCHANGED
        } else {
            match p.restore_previous(self.runner, version) {
                Ok(true) => DID_NOT_START,
                Ok(false) => UNCHANGED,
                Err(e) => {
                    self.log(&format!("could not restore the app: {e}"));
                    return;
                }
            }
        };
        self.log(&format!("app update to {version} given up after a restart"));
        self.drop_kept(version);
        let _ = self.runner.remove_pending(&self.paths.app_pending());
        self.set("failed", "apply-app", version, "verify", 0.0, message);
    }

    /// Images from before the version was recorded. Never while an update waits for its new app.
    fn seed_app_version(&self, p: &AppPaths) {
        if self.paths.app_pending().exists() || self.paths.app_version().exists() {
            return;
        }
        if let Some((_, v)) = info(&p.app).filter(|i| manifest::parse_version(&i.1).is_some()) {
            self.record_app_version(&v);
        }
    }
}
