//! apply / rollback / confirm, and the request queue. The helper trusts nothing in a request
//! except what it can verify: a correctly signed, newer update, or undoing the last one.

use crate::app::{clear, ProcessRunner, Runner};
use crate::blockdev::Dev;
use crate::esp::EspOpener;
use crate::manifest::{self, Manifest};
use crate::revoked::Channel;
use crate::state::*;
use crate::trustlist;
use anathema_xboot::update::{is_ours, knows_two_places, spare_stays, started_from, LOADER, OWN_LOADER};
use ed25519_dalek::VerifyingKey;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

pub(crate) type Fs = fatfs::FileSystem<Box<dyn Dev>>;
type Root<'a> = fatfs::Dir<'a, Box<dyn Dev>>;

pub(crate) const PENDING: &str = "anathema/update-pending";
/// the linked kext collection, which carries the install's trust cache (trustlist.rs)
pub(crate) const KEXT_COLLECTION: &str = "anathema/xkc.bin";
/// written by the loader after it put the old files back (anathema-xboot update.rs)
const ROLLED_BACK: &str = "anathema/update-rolled-back";
/// "undoing" in the record: not the user's undo, but an update that was not installed whole
const CUT: &str = "cut";
/// The pending file of the last good update, kept beside its `.prev` files: the loader goes back to them when it finds
/// the kext collection damaged later on (anathema-xboot update.rs). On a fresh install it names the installer's spare
/// copy of the collection, and then it stays until an update brings another one ([`drop_record`]).
const UNDO: &str = "anathema/update-undo";
pub(crate) const SPOOL_MAX: u64 = 64 * 1024;

pub struct Updater<'a> {
    pub paths: Paths,
    pub key: VerifyingKey,
    pub esp: &'a dyn EspOpener,
    /// this boot's id: an update is confirmed by a later boot, never by the one that installed it
    pub session: String,
    /// the running macOS build (kern.osversion), empty when unknown
    pub build: String,
    /// the loader place this start came from, None when the loader did not say
    pub started_from: Option<&'static str>,
    pub runner: &'a dyn Runner,
    /// how long the new app has to say it started
    pub launch_wait: Duration,
    /// whether a request or marker owned by this user id counts
    pub owner_ok: &'a dyn Fn(u32) -> bool,
    /// whether the file that turns features on counts when this user id owns it
    pub features_owner_ok: &'a dyn Fn(u32) -> bool,
    /// called before each change to the volume an update of programs makes: the tests cut the power there
    pub before_write: &'a dyn Fn(),
}

#[cfg(target_os = "macos")]
fn sysctl_text(name: &std::ffi::CStr) -> String {
    // kern.bootargs is up to 1024 bytes
    let mut buf = [0u8; 2048];
    let mut len = buf.len();
    // SAFETY: a NUL terminated name, and a buffer with its length
    let r = unsafe { libc::sysctlbyname(name.as_ptr(), buf.as_mut_ptr().cast(), &mut len, std::ptr::null_mut(), 0) };
    if r != 0 {
        return String::new();
    }
    String::from_utf8_lossy(&buf[..len.min(buf.len())]).trim_end_matches('\0').to_string()
}

#[cfg(target_os = "macos")]
fn boot_session() -> String {
    sysctl_text(c"kern.bootsessionuuid")
}

#[cfg(target_os = "macos")]
fn os_build() -> String {
    sysctl_text(c"kern.osversion")
}

#[cfg(target_os = "macos")]
fn boot_args() -> String {
    sysctl_text(c"kern.bootargs")
}

#[cfg(not(target_os = "macos"))]
fn boot_session() -> String {
    String::new()
}

#[cfg(not(target_os = "macos"))]
fn os_build() -> String {
    String::new()
}

#[cfg(not(target_os = "macos"))]
fn boot_args() -> String {
    String::new()
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum Outcome {
    Done,
    Failed,
    /// confirm with nothing pending
    Nothing,
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

pub(crate) fn sha_hex(b: &[u8]) -> String {
    hex(&Sha256::digest(b))
}

pub(crate) fn fe<E: std::fmt::Display>(e: E) -> String {
    e.to_string()
}

pub(crate) fn exists(root: &Root, path: &str) -> Result<bool, String> {
    match root.open_file(path) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(format!("{path}: {e}")),
    }
}

pub(crate) fn remove_if(root: &Root, path: &str) -> Result<(), String> {
    if exists(root, path)? {
        root.remove(path).map_err(|e| format!("remove {path}: {e}"))?;
    }
    Ok(())
}

/// Removes [`UNDO`] when `targets` are replaced or put back, but for the installer's spare copy, which stays unless they
/// include the collection or the kernel. True: it stayed.
fn drop_record<'a>(root: &Root, targets: impl Iterator<Item = &'a str>) -> Result<bool, String> {
    if !exists(root, UNDO)? {
        return Ok(false);
    }
    let mut record = Vec::new();
    root.open_file(UNDO).map_err(fe)?.take(SPOOL_MAX).read_to_end(&mut record).map_err(fe)?;
    if spare_stays(&record, targets) {
        return Ok(true);
    }
    remove_if(root, UNDO)?;
    Ok(false)
}

pub(crate) fn sha_of_esp_file(root: &Root, path: &str) -> Result<String, String> {
    let mut f = root.open_file(path).map_err(|e| format!("{path}: {e}"))?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 16];
    loop {
        let n = f.read(&mut buf).map_err(fe)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(hex(&h.finalize()))
}

/// A file of the boot partition, if it is all there. Cut off while it was removed, it can keep its name and size.
pub(crate) fn whole(root: &Root, p: &str) -> Option<Vec<u8>> {
    // seeking to the end would say how much is left of it, the folder says how much there was
    let (dir, name) = p.rsplit_once('/')?;
    let entry = root.open_dir(dir).ok()?.iter().flatten().find(|e| e.is_file() && e.file_name().eq_ignore_ascii_case(name))?;
    let mut b = Vec::new();
    entry.to_file().read_to_end(&mut b).ok()?;
    (b.len() as u64 == entry.len()).then_some(b)
}

/// `to` must be a file nothing depends on: it is gone until the copy is whole.
pub(crate) fn copy_checked(root: &Root, from: &str, to: &str) -> Result<(), String> {
    let data = whole(root, from).ok_or_else(|| format!("{from} cannot be read"))?;
    remove_if(root, to)?;
    let mut f = root.create_file(to).map_err(|e| format!("create {to}: {e}"))?;
    f.write_all(&data).map_err(|e| format!("write {to}: {e}"))?;
    f.flush().map_err(fe)?; // only now it has its size
    drop(f);
    if whole(root, to).as_ref() != Some(&data) {
        return Err(format!("{to} did not read back correctly"));
    }
    Ok(())
}

fn holds_ours(root: &Root, path: &str) -> Result<bool, String> {
    if !exists(root, path)? {
        return Ok(false);
    }
    let mut data = Vec::new();
    root.open_file(path).map_err(|e| format!("{path}: {e}"))?.read_to_end(&mut data).map_err(fe)?;
    Ok(is_ours(&data))
}

/// Where a new loader goes. [`OWN_LOADER`] when ours is there, else [`LOADER`]; with ours in both, the one this system
/// started from, or both when that is not known. Nothing of another system at [`LOADER`] is ever chosen.
fn loader_places(root: &Root, started: Option<&str>) -> Result<Vec<&'static str>, String> {
    let own = holds_ours(root, OWN_LOADER)?;
    let fallback = holds_ours(root, LOADER)?;
    // an old copy beside it that is not ours would be lost by the next swap
    let prev = format!("{LOADER}.prev");
    let foreign_prev = exists(root, &prev)? && !holds_ours(root, &prev)?;
    let places = match (own, fallback) {
        (true, true) if started == Some(OWN_LOADER) => vec![OWN_LOADER],
        (true, true) if started == Some(LOADER) => vec![LOADER],
        (true, true) if !foreign_prev => vec![OWN_LOADER, LOADER],
        (true, _) => vec![OWN_LOADER],
        (false, false) if exists(root, LOADER)? => {
            return Err(format!(
                "{LOADER} on the boot partition belongs to another system and Anathema's own boot loader was not found, so this update cannot be installed. Nothing was changed."
            ))
        }
        (false, _) => vec![LOADER],
    };
    if foreign_prev && places.contains(&LOADER) {
        return Err(format!(
            "{prev} on the boot partition belongs to another system, and installing this update would delete it. Move that file somewhere else first. Nothing was changed."
        ));
    }
    Ok(places)
}

pub(crate) fn open_fs(esp: &dyn EspOpener) -> Result<Fs, String> {
    let dev = esp.open()?;
    fatfs::FileSystem::new(dev, fatfs::FsOptions::new()).map_err(|e| format!("Could not read the boot partition: {e}"))
}

/// Copy `src_dir/name` into `dst` (opened without following symlinks), hashing on the way.
/// Fails when the file is not a regular file or grows past `max`.
pub(crate) fn copy_in(src_dir: &Path, name: &str, dst: &Path, max: u64) -> Result<(String, u64), String> {
    let src = src_dir.join(name);
    let mut o = fs::OpenOptions::new();
    o.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // non blocking: a FIFO there must not hang the helper
        o.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let mut f = o.open(&src).map_err(|_| format!("The update is missing {name}, or it is not a plain file."))?;
    let md = f.metadata().map_err(fe)?;
    if !md.is_file() {
        return Err(format!("{name} in the update is not a plain file."));
    }
    let mut out = fs::OpenOptions::new().write(true).create_new(true).open(dst).map_err(fe)?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    let mut total = 0u64;
    loop {
        let n = f.read(&mut buf).map_err(fe)?;
        if n == 0 {
            break;
        }
        total += n as u64;
        if total > max {
            return Err(format!("{name} in the update is bigger than it should be."));
        }
        h.update(&buf[..n]);
        out.write_all(&buf[..n]).map_err(fe)?;
    }
    out.sync_all().map_err(fe)?;
    Ok((hex(&h.finalize()), total))
}

#[cfg(unix)]
pub(crate) fn private_dir(p: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    fs::DirBuilder::new().recursive(true).mode(0o700).create(p)
}
#[cfg(not(unix))]
pub(crate) fn private_dir(p: &Path) -> std::io::Result<()> {
    fs::create_dir_all(p)
}

struct Target {
    path: String,
}

impl Target {
    fn new(p: &str) -> Self {
        Target { path: p.to_string() }
    }
    fn new_(&self) -> String {
        format!("{}.new", self.path)
    }
    fn prev(&self) -> String {
        format!("{}.prev", self.path)
    }
    fn absent(&self) -> String {
        format!("{}.prev-absent", self.path)
    }
    /// the copy of the installed file, until this update is recorded: under its last name it would pass for the last one's
    fn prev_new(&self) -> String {
        format!("{}.prev.new", self.path)
    }
}

impl<'a> Updater<'a> {
    pub fn new(root: impl Into<PathBuf>, key: VerifyingKey, esp: &'a dyn EspOpener) -> Self {
        Updater { paths: Paths::new(root), key, esp, session: boot_session(), build: os_build(), started_from: started_from(&boot_args()), runner: &ProcessRunner, launch_wait: Duration::from_secs(120), owner_ok: &crate::app::admin_or_root, features_owner_ok: &crate::app::root_only, before_write: &|| {} }
    }

    pub(crate) fn set(&self, state: &'static str, action: &'static str, version: &str, step: &'static str, progress: f64, msg: &str) {
        write_status(
            &self.paths,
            &Status { state, action, version: version.into(), message: msg.into(), step, progress, at: now_rfc3339() },
        );
    }

    pub(crate) fn log(&self, m: &str) {
        log_line(&self.paths, m);
    }

    // ---------------------------------------------------------------- apply

    pub fn apply(&self, staged: &str) -> Outcome {
        self.mend();
        let mut version = String::new();
        self.log(&format!("apply requested, staged at {staged}"));
        self.set("working", "apply", "", "verify", 0.0, "Checking the update.");
        match self.apply_inner(staged, &mut version) {
            Ok(msg) => {
                self.log(&format!("apply done: {msg}"));
                self.set("done", "apply", &version, "check", 1.0, &msg);
                Outcome::Done
            }
            Err(msg) => {
                self.log(&format!("apply failed: {msg}"));
                self.set("failed", "apply", &version, "verify", 0.0, &msg);
                Outcome::Failed
            }
        }
    }

    /// Copies manifest.json and its signature into the root-only work folder, then checks and reads them.
    pub(crate) fn signed_manifest(&self, staged: &Path) -> Result<(Manifest, PathBuf), String> {
        if !staged.is_absolute() {
            return Err("The update location is not valid.".into());
        }
        let work = self.paths.work();
        private_dir(&work).map_err(fe)?;
        let incoming = work.join("incoming");
        let _ = fs::remove_dir_all(&incoming);
        private_dir(&incoming).map_err(fe)?;

        // the manifest and its signature first: nothing else is copied until they check out
        copy_in(staged, "manifest.json", &incoming.join("manifest.json"), manifest::MANIFEST_MAX)?;
        copy_in(staged, "manifest.json.sig", &incoming.join("manifest.json.sig"), 4096)?;
        let mbytes = fs::read(incoming.join("manifest.json")).map_err(fe)?;
        let sig = fs::read(incoming.join("manifest.json.sig")).map_err(fe)?;
        manifest::verify_signature(&mbytes, &sig, &self.key).map_err(|e| format!("This update is not trusted: {e}."))?;
        let m = manifest::parse(&mbytes).map_err(|e| format!("This update is not valid: {e}."))?;
        Ok((m, incoming))
    }

    fn apply_inner(&self, staged: &str, version: &mut String) -> Result<String, String> {
        let staged = Path::new(staged);
        if !staged.is_absolute() {
            return Err("The update location is not valid.".into());
        }
        self.settle_programs()?;
        let install = read_install(&self.paths)?;
        let installed = install["system"].as_str().unwrap().to_string();

        let (m, incoming) = self.signed_manifest(staged)?;
        *version = m.version.clone();
        if m.kind.is_some() {
            return Err("This update is not a system update.".into());
        }
        manifest::check_applies(&m, &installed)?;
        // its files are made for that build: on this one they could leave a Mac that does not start
        if let Some(mac) = m.macos.as_ref().filter(|mac| mac.build != self.build) {
            return Err(format!(
                "This update is for macOS {} ({}), and this Mac runs a different build. It can only be installed with Anathema Installer.",
                mac.version, mac.build
            ));
        }
        self.check_revoked(staged, &incoming, Channel::System, &m.version)?;

        let work = self.paths.work();
        let wd = work.join(&m.version);
        let _ = fs::remove_dir_all(&wd);
        fs::rename(&incoming, &wd).map_err(fe)?;
        let result = self.apply_files(&m, staged, &wd, &install, &installed);
        let _ = fs::remove_dir_all(&wd);
        result
    }

    fn apply_files(&self, m: &Manifest, staged: &Path, wd: &Path, install: &Value, installed: &str) -> Result<String, String> {
        let n = m.files.len() as f64;
        // 1. copy out of the user's folder into the root-only work dir, hashing as we go
        for (i, f) in m.files.iter().enumerate() {
            self.set("working", "apply", &m.version, "copy", 0.05 + 0.25 * i as f64 / n, "Copying the update files.");
            let (sha, size) = copy_in(staged, &f.name, &wd.join(&f.name), f.size)?;
            if size != f.size || sha != f.sha256 {
                return Err(format!("{} does not match the signed manifest.", f.name));
            }
        }

        // 2. the boot partition
        let fs = open_fs(self.esp)?;
        // its pending file and undo files are still needed, so nothing may be written over them
        if exists(&fs.root_dir(), PENDING)? {
            return Err("Restart your Mac before installing another update.".into());
        }
        // one target per file, two for a loader that goes to both places. `from` is each one's file.
        let (mut targets, mut from, mut loaders) = (Vec::new(), Vec::new(), Vec::new());
        for (i, f) in m.files.iter().enumerate() {
            if f.target == manifest::PROGRAMS_TARGET {
                continue; // for the volume, once this update has started (programs.rs)
            }
            let path = manifest::esp_path(&f.target)?;
            let places = if path == LOADER {
                let new = fs::read(wd.join(&f.name)).map_err(fe)?;
                if !is_ours(&new) {
                    return Err("The boot loader in this update is not Anathema's. Nothing was changed.".into());
                }
                loaders = loader_places(&fs.root_dir(), self.started_from)?;
                if loaders.contains(&OWN_LOADER) && !knows_two_places(&new) {
                    return Err("The boot loader in this update is too old for a shared boot partition. Nothing was changed.".into());
                }
                loaders.clone()
            } else {
                vec![path]
            };
            for p in places {
                targets.push(Target::new(p));
                from.push(i);
            }
        }
        let programs = m.files.iter().find(|f| f.target == manifest::PROGRAMS_TARGET).map(|f| wd.join(&f.name));
        let mut plan = None;
        // this install's list of system programs is inside the installed xkc.bin: an update's has none
        let mut want: Vec<String> = m.files.iter().map(|f| f.sha256.clone()).collect();
        for (i, f) in m.files.iter().enumerate() {
            if f.target == manifest::PROGRAMS_TARGET {
                continue;
            }
            let path = manifest::esp_path(&f.target)?;
            if !path.eq_ignore_ascii_case(KEXT_COLLECTION) || !exists(&fs.root_dir(), path)? {
                continue;
            }
            let mut old = Vec::new();
            fs.root_dir().open_file(path).map_err(fe)?.read_to_end(&mut old).map_err(fe)?;
            let staged_kc = wd.join(&f.name);
            let mut new = fs::read(&staged_kc).map_err(fe)?;
            match trustlist::carry(&old, &mut new) {
                Ok(trustlist::Carried::List(n)) => {
                    self.set("working", "apply", &m.version, "copy", 0.3, "Checking the programs of this Mac.");
                    plan = self.plan(&m.version, programs.as_deref(), &old).map_err(|e| {
                        self.log(&format!("programs: {e}"));
                        format!("This update does not fit this Mac's programs ({e}). Nothing was changed.")
                    })?;
                    if let Some(p) = &plan {
                        trustlist::put(&mut new, &p.list)?;
                    }
                    fs::write(&staged_kc, &new).map_err(fe)?;
                    want[i] = sha_hex(&new);
                    self.log(&format!("trust cache: {n} bytes carried into the new {path}"));
                }
                Ok(trustlist::Carried::Nothing) => self.log(&format!("trust cache: none in the installed {path}")),
                Err(e) => {
                    self.log(&format!("trust cache: {e}"));
                    return Err("This update cannot keep this Mac's list of system programs. Nothing was changed.".into());
                }
            }
        }
        if programs.is_some() && plan.is_none() {
            return Err("This update cannot keep this Mac's list of system programs. Nothing was changed.".into());
        }
        let total: u64 = from.iter().map(|&i| m.files[i].size).sum();
        let st = fs.stats().map_err(fe)?;
        let free = st.free_clusters() as u64 * st.cluster_size() as u64;
        if free < total + (1 << 20) {
            return Err("There is not enough free space on the boot partition for this update.".into());
        }

        if let Some(p) = &plan {
            self.begin(p)?;
        }
        let old_applied = fs::read(self.paths.applied()).ok();
        let record = install_after_apply(install, &m.version, &m.files.iter().map(|f| (f.component.clone(), m.version.clone())).collect::<Vec<_>>());
        let mut swap_started = false;
        let r = self.write_new(&fs, m, &want, wd, &targets, &from, &loaders, installed, &record, &mut swap_started);
        let r = match r {
            Ok(()) => fs.unmount().map_err(fe),
            Err(e) => {
                drop(fs);
                Err(e)
            }
        };
        let r = r.and_then(|_| targets.iter().try_for_each(|t| self.put_in_place(t)));
        // read everything back from the device through a fresh mount
        let r = r.and_then(|_| {
            self.set("working", "apply", &m.version, "check", 0.9, "Checking the installed files.");
            let fs = open_fs(self.esp)?;
            let root = fs.root_dir();
            for (&i, t) in from.iter().zip(&targets) {
                if sha_of_esp_file(&root, &t.path)? != want[i] {
                    return Err(format!("{} did not read back correctly.", t.path));
                }
            }
            drop(root);
            fs.unmount().map_err(fe)
        });
        if let Err(e) = r {
            self.log(&format!("apply error: {e}"));
            let restored = if swap_started { self.restore(&m.version, &targets, &mut || ()) } else { self.drop_new(&targets) };
            if restored.is_ok() {
                // nothing is pending any more, so this drops the plan
                if let Err(e) = self.settle_programs() {
                    self.log(&format!("programs: {e}"));
                }
            }
            match old_applied {
                Some(b) => {
                    let _ = write_atomic(&self.paths.applied(), &b, 0o644);
                }
                None => {
                    let _ = fs::remove_file(self.paths.applied());
                }
            }
            return Err(match (swap_started, restored) {
                (true, Ok(())) => "Could not install the update, so the previous version was restored.".to_string(),
                (false, Ok(())) => "Could not write the update to the boot partition. Nothing was changed.".to_string(),
                (_, Err(re)) => {
                    self.log(&format!("restore error: {re}"));
                    "Could not install the update and could not fully restore the previous version. Use the Anathema USB stick to repair.".to_string()
                }
            });
        }

        write_install(&self.paths, &record)?;
        Ok(format!("Update {} is installed. Restart to use it.", m.version))
    }

    #[allow(clippy::too_many_arguments)]
    fn write_new(
        &self,
        fs: &Fs,
        m: &Manifest,
        want: &[String],
        wd: &Path,
        targets: &[Target],
        from: &[usize],
        loaders: &[&str],
        installed: &str,
        record: &Value,
        swap_started: &mut bool,
    ) -> Result<(), String> {
        let root = fs.root_dir();
        root.create_dir("anathema").map_err(|e| format!("create anathema: {e}"))?;
        let n = targets.len() as f64;
        // write each file next to its target as .new and read it back
        for (i, (&file, t)) in from.iter().zip(targets).enumerate() {
            let f = &m.files[file];
            self.set("working", "apply", &m.version, "write", 0.3 + 0.4 * i as f64 / n, "Writing the update to the boot partition.");
            remove_if(&root, &t.new_())?;
            let mut out = root.create_file(&t.new_()).map_err(|e| format!("create {}: {e}", t.new_()))?;
            out.truncate().map_err(fe)?;
            let mut src = fs::File::open(wd.join(&f.name)).map_err(fe)?;
            let mut buf = vec![0u8; 1 << 18];
            loop {
                let k = src.read(&mut buf).map_err(fe)?;
                if k == 0 {
                    break;
                }
                out.write_all(&buf[..k]).map_err(fe)?;
            }
            out.flush().map_err(fe)?;
            drop(out);
            if sha_of_esp_file(&root, &t.new_())? != want[file] {
                return Err(format!("{} did not read back correctly.", t.new_()));
            }
        }
        // swap. Old undo files go first, for every target, so a restore only ever sees this update's.
        self.set("working", "apply", &m.version, "swap", 0.7, "Switching to the new version.");
        drop_record(&root, targets.iter().map(|t| t.path.as_str()))?;
        for t in targets {
            remove_if(&root, &t.prev())?;
            remove_if(&root, &t.absent())?;
            remove_if(&root, &t.prev_new())?;
        }
        remove_if(&root, ROLLED_BACK)?;
        for t in targets {
            if exists(&root, &t.path)? {
                copy_checked(&root, &t.path, &t.prev_new())?;
            }
        }
        // what the loader counts boots against (anathema-xboot update.rs). Written before the first move, so a swap
        // cut short is undone too; `end` marks a complete file.
        let mut text = format!("version={}\nprevious={}\ntries=0\nsession={}\n", m.version, installed, self.session);
        // `target=` names are the manifest's, which every loader knows; `loader=` says where the loader really went
        for f in m.files.iter().filter(|f| f.target != manifest::PROGRAMS_TARGET) {
            text.push_str(&format!("target={}\n", manifest::esp_path(&f.target)?));
        }
        for p in loaders {
            text.push_str(&format!("loader={p}\n"));
        }
        text.push_str("end\n");
        let mut pending = root.create_file(PENDING).map_err(fe)?;
        pending.truncate().map_err(fe)?;
        pending.write_all(text.as_bytes()).map_err(fe)?;
        pending.flush().map_err(fe)?;
        drop(pending);
        let applied = json!({"version": m.version, "previous": installed, "targets": targets.iter().map(|t| &t.path).collect::<Vec<_>>(), "install": record});
        write_atomic(&self.paths.applied(), &serde_json::to_vec_pretty(&applied).unwrap(), 0o644).map_err(fe)?;
        *swap_started = true;
        // every undo file before the first change: the loader leaves a file without one as it is
        for t in targets {
            if exists(&root, &t.path)? {
                root.rename(&t.prev_new(), &root, &t.prev()).map_err(|e| format!("rename {}: {e}", t.prev_new()))?;
            } else {
                root.create_file(&t.absent()).map_err(fe)?.flush().map_err(fe)?;
            }
        }
        Ok(())
    }

    /// The `.new` file takes the place of its target, by one sector: see anathema-fat. The boot partition is not open.
    fn put_in_place(&self, t: &Target) -> Result<(), String> {
        let there = {
            let fs = open_fs(self.esp)?;
            let there = exists(&fs.root_dir(), &t.path)?;
            fs.unmount().map_err(fe)?;
            there
        };
        if there {
            anathema_fat::Fat::open(self.esp.open()?)?.take_over(&t.path, &t.new_(), &mut || self.esp.settle())?;
        }
        let fs = open_fs(self.esp)?;
        let root = fs.root_dir();
        if there {
            remove_if(&root, &t.new_())?;
        } else {
            root.rename(&t.new_(), &root, &t.path).map_err(|e| format!("rename {}: {e}", t.new_()))?;
        }
        drop(root);
        fs.unmount().map_err(fe)
    }

    /// The target as it was before the update, from the undo file, which stays: cut short, this can be done again.
    fn put_back(&self, t: &Target) -> Result<(), String> {
        let fs = open_fs(self.esp)?;
        let root = fs.root_dir();
        remove_if(&root, &t.new_())?;
        let mut copied = false;
        if exists(&root, &t.prev())? {
            let old = whole(&root, &t.prev()).ok_or_else(|| format!("{} cannot be read", t.prev()))?;
            if whole(&root, &t.path).as_ref() != Some(&old) {
                copy_checked(&root, &t.prev(), &t.new_())?;
                copied = true;
            }
        } else if exists(&root, &t.absent())? {
            remove_if(&root, &t.path)?;
        }
        drop(root);
        fs.unmount().map_err(fe)?;
        if copied { self.put_in_place(t) } else { Ok(()) }
    }

    /// The record that there is something to undo goes first, then the undo files.
    fn drop_undo(&self, targets: &[Target]) -> Result<(), String> {
        self.drop_files(targets, true, |t| vec![t.prev(), t.absent(), t.prev_new(), t.new_()])
    }

    /// What an update that changed no file yet has written. The undo files are still the last update's, which can go
    /// on being undone.
    fn drop_new(&self, targets: &[Target]) -> Result<(), String> {
        self.drop_files(targets, false, |t| vec![t.prev_new(), t.new_()])
    }

    fn drop_files(&self, targets: &[Target], undo: bool, which: fn(&Target) -> Vec<String>) -> Result<(), String> {
        let fs = open_fs(self.esp)?;
        let root = fs.root_dir();
        remove_if(&root, PENDING)?;
        if undo {
            drop_record(&root, targets.iter().map(|t| t.path.as_str()))?;
        }
        for t in targets {
            for f in which(t) {
                remove_if(&root, &f)?;
            }
        }
        drop(root);
        fs.unmount().map_err(fe)
    }

    /// Put the ESP back the way it was, from what is on it. The record is replaced first: cut short, this must not pass
    /// for an update that started. `say` before the pending file goes, which is all else that knows of it.
    fn restore(&self, version: &str, targets: &[Target], say: &mut dyn FnMut()) -> Result<(), String> {
        let applied = json!({"version": version, "targets": targets.iter().map(|t| &t.path).collect::<Vec<_>>(), "undoing": CUT});
        write_atomic(&self.paths.applied(), &serde_json::to_vec_pretty(&applied).unwrap(), 0o644).map_err(fe)?;
        let errs: Vec<String> = targets.iter().filter_map(|t| self.put_back(t).err()).collect();
        if !errs.is_empty() {
            // the undo files stay for the loader
            return Err(errs.join("; "));
        }
        say();
        self.drop_undo(targets)
    }

    /// Before the first write: files that a power cut left half removed would share their space with new ones.
    fn mend(&self) {
        match self.esp.open().and_then(anathema_fat::Fat::open).and_then(|mut f| f.mend()) {
            Ok(names) if names.is_empty() => {}
            Ok(names) => self.log(&format!("half removed before a power cut, gone now: {}", names.join(", "))),
            Err(e) => self.log(&format!("boot partition not looked through: {e}")),
        }
    }

    // ------------------------------------------------------------- rollback

    pub fn rollback(&self) -> Outcome {
        self.mend();
        self.log("rollback requested");
        self.set("working", "rollback", "", "verify", 0.0, "Checking what can be undone.");
        let mut version = String::new();
        match self.rollback_inner(&mut version) {
            Ok(msg) => {
                self.log(&format!("rollback done: {msg}"));
                self.set("rolled-back", "rollback", &version, "check", 1.0, &msg);
                Outcome::Done
            }
            Err(msg) => {
                self.log(&format!("rollback failed: {msg}"));
                self.set("failed", "rollback", &version, "verify", 0.0, &msg);
                Outcome::Failed
            }
        }
    }

    fn rollback_inner(&self, version: &mut String) -> Result<String, String> {
        self.settle_programs()?;
        let nothing = || "There is no update to undo.".to_string();
        let install = read_install(&self.paths)?;
        let new_install = install_after_rollback(&install).map_err(|_| nothing())?;
        *version = new_install["system"].as_str().unwrap_or("").to_string();
        let mut applied: Value = fs::read(self.paths.applied())
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .ok_or_else(nothing)?;
        let mut targets = Vec::new();
        for t in applied["targets"].as_array().ok_or_else(nothing)? {
            let p = t.as_str().ok_or_else(nothing)?;
            if p != OWN_LOADER {
                manifest::esp_path(&format!("esp:{p}"))?;
            }
            targets.push(Target::new(p));
        }
        if targets.is_empty() {
            return Err(nothing());
        }
        let fs = open_fs(self.esp)?;
        let root = fs.root_dir();
        // Set before the first change: an undo cut short has already used up the backups of what it restored.
        let resumed = !applied["undoing"].is_null();
        let mut ours = Vec::new();
        for t in targets {
            if !resumed && !exists(&root, &t.prev())? && !exists(&root, &t.absent())? {
                return Err("The earlier version is no longer on the boot partition, so there is nothing to undo.".into());
            }
            // another system may have put its loader there since: that file and the old copy beside it stay
            if t.path == LOADER && exists(&root, LOADER)? && !holds_ours(&root, LOADER)? {
                self.log(&format!("{LOADER} is not Anathema's loader, left alone"));
                continue;
            }
            ours.push(t);
        }
        self.set("working", "rollback", version, "swap", 0.5, "Going back to the earlier version.");
        if !resumed {
            applied["undoing"] = json!(true);
        }
        write_atomic(&self.paths.applied(), &serde_json::to_vec_pretty(&applied).map_err(fe)?, 0o644).map_err(fe)?;
        drop(root);
        fs.unmount().map_err(fe)?;
        // the programs first: the collection in use and the earlier one both list the old and the new ones
        self.programs_undone(applied["version"].as_str().unwrap_or(""))?;
        self.settle_programs()?;
        self.forget_undone(applied["version"].as_str().unwrap_or(""))?;
        // cut short while the undo files were removed, what is left of them is good for nothing
        if applied["undoing"] != "tidy" {
            for t in &ours {
                self.put_back(t)?;
            }
            applied["undoing"] = json!("tidy");
            write_atomic(&self.paths.applied(), &serde_json::to_vec_pretty(&applied).map_err(fe)?, 0o644).map_err(fe)?;
        }
        self.drop_undo(&ours)?;
        write_install(&self.paths, &new_install)?;
        let _ = fs::remove_file(self.paths.applied());
        self.settle_programs()?;
        Ok(format!("Went back to version {version}. Restart to use it."))
    }

    // -------------------------------------------------------------- confirm

    /// At boot: the system reached userspace, so the pending update works. Or the loader gave up on it and put the
    /// old files back, which is recorded here.
    pub fn confirm(&self) -> Outcome {
        self.mend();
        match self.finish_cut() {
            Ok(Some(o)) => {
                // files that were taken back leave a plan for programs that is not used
                if let Err(e) = self.settle_programs() {
                    self.log(&format!("programs: {e}"));
                }
                return o;
            }
            Ok(None) => {}
            Err(e) => {
                // still counted by the loader, which takes the update back if this goes on
                self.log(&format!("confirm error: {e}"));
                return Outcome::Failed;
            }
        }
        let r = (|| -> Result<Option<(String, bool, bool, bool)>, String> {
            let fs = open_fs(self.esp)?;
            let root = fs.root_dir();
            let (name, rolled_back) = if exists(&root, PENDING)? {
                (PENDING, false)
            } else if exists(&root, ROLLED_BACK)? {
                (ROLLED_BACK, true)
            } else {
                return Ok(None);
            };
            let mut text = String::new();
            root.open_file(name).map_err(fe)?.read_to_string(&mut text).map_err(fe)?;
            let field = |k: &str| text.lines().find_map(|l| l.strip_prefix(k)).unwrap_or("").to_string();
            let v = field("version=");
            let damaged = field("reason=") == "damaged";
            // the installer's spare copy (anathema-core kc.rs) replaces one file and undoes no update
            let spare = damaged && v == field("previous=");
            if rolled_back && !spare {
                // the record first: if this is cut short, the marker is still there next boot
                let install = read_install(&self.paths)?;
                if install["system"].as_str() == Some(v.as_str()) {
                    if let Ok(old) = install_after_rollback(&install) {
                        write_install(&self.paths, &old)?;
                    }
                }
                let _ = fs::remove_file(self.paths.applied());
                self.programs_undone(&v)?;
            } else if !rolled_back && !self.session.is_empty() && field("session=") == self.session {
                return Ok(None); // no restart yet
            }
            if !rolled_back {
                self.programs_started(&v)?;
                remove_if(&root, ROLLED_BACK)?;
                let spare_kept = drop_record(&root, text.lines().filter_map(|l| l.strip_prefix("target=")))?;
                // the update works, so its counter must go whatever happens to the record
                if spare_kept || root.rename(PENDING, &root, UNDO).is_err() {
                    remove_if(&root, PENDING)?;
                }
            }
            drop(root);
            fs.unmount().map_err(fe)?;
            if rolled_back {
                self.end_of_the_way_back(&anathema_fat::swaps(&text))?;
            }
            Ok(Some((v, rolled_back, damaged, spare)))
        })();
        // cut short after the pending file went: the programs are still to come, and so is the message
        let r = r.map(|o| o.or_else(|| self.programs_waiting().map(|v| (v, false, false, false))));
        if let Err(e) = self.settle_programs() {
            self.log(&format!("programs: {e}"));
            if !matches!(r, Err(_)) {
                self.set("failed", "confirm", "", "check", 1.0, "Some system programs could not be replaced yet. Anathema tries again at the next start.");
                return Outcome::Failed;
            }
        }
        match r {
            Ok(Some((v, true, damaged, spare))) => {
                self.log(&format!("update {v} {}, the loader undid it", if damaged { "has a damaged kext collection" } else { "did not start" }));
                let old = read_install(&self.paths).ok().and_then(|i| i["system"].as_str().map(String::from)).unwrap_or_default();
                let msg = match damaged {
                    true if spare => "A startup file was damaged, so Anathema put its spare copy back.".to_string(),
                    true => format!("The startup files of {v} were damaged, so Anathema went back to {old}."),
                    false => format!("Update {v} did not start, so Anathema went back to {old}."),
                };
                self.set("rolled-back", "rollback", &v, "check", 1.0, &msg);
                self.forget_the_way_back()
            }
            Ok(Some((v, false, ..))) => {
                self.log(&format!("confirmed update {v}"));
                let msg = match self.programs_kept_back(&v) {
                    true => format!("Update {v} started, but its system programs could not be put in place, so the earlier ones stay."),
                    false => format!("Update {v} started fine."),
                };
                self.set("confirmed", "confirm", &v, "check", 1.0, &msg);
                Outcome::Done
            }
            Ok(None) => Outcome::Nothing,
            Err(e) => {
                self.log(&format!("confirm error: {e}"));
                Outcome::Failed
            }
        }
    }

    /// What the loader left of its undo. With two loaders the first to come back can have started this Mac before the
    /// second was; and the undo files now hold the update that did not start.
    fn end_of_the_way_back(&self, swaps: &[anathema_fat::Swap]) -> Result<(), String> {
        for s in swaps {
            if let Err(e) = anathema_fat::Fat::open(self.esp.open()?)?.finish(s, &mut || self.esp.settle()) {
                self.log(&format!("way back: {e}"));
            }
        }
        let fs = open_fs(self.esp)?;
        if !swaps.is_empty() {
            drop_record(&fs.root_dir(), swaps.iter().map(|s| s.path.as_str()))?;
        }
        swaps.iter().try_for_each(|s| remove_if(&fs.root_dir(), &s.from))?;
        fs.unmount().map_err(fe)
    }

    /// Only after the message: the loader's marker is all that knows the update was undone.
    fn forget_the_way_back(&self) -> Outcome {
        let r = open_fs(self.esp).and_then(|fs| {
            remove_if(&fs.root_dir(), ROLLED_BACK)?;
            fs.unmount().map_err(fe)
        });
        match r {
            Ok(()) => Outcome::Done,
            Err(e) => {
                self.log(&format!("confirm error: {e}"));
                Outcome::Failed
            }
        }
    }

    /// An update or an undo that a power cut ended half way, on a system that starts all the same: its files are of two
    /// versions, which were never tried together. An update goes back, an undo goes on. None: neither is the case.
    fn finish_cut(&self) -> Result<Option<Outcome>, String> {
        let fs = open_fs(self.esp)?;
        let root = fs.root_dir();
        let applied: Value = fs::read(self.paths.applied()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        if !exists(&root, PENDING)? {
            if applied["undoing"].is_null() || exists(&root, ROLLED_BACK)? {
                return Ok(None);
            }
            if applied["undoing"] != CUT {
                return Ok(Some(self.rollback()));
            }
            drop(root);
            fs.unmount().map_err(fe)?;
            // all is back and said, but for the undo files
            let targets: Vec<Target> = applied["targets"].as_array().into_iter().flatten().filter_map(|t| t.as_str().map(Target::new)).collect();
            self.drop_undo(&targets)?;
            let _ = fs::remove_file(self.paths.applied());
            return Ok(None);
        }
        let mut text = String::new();
        root.open_file(PENDING).map_err(fe)?.read_to_string(&mut text).map_err(fe)?;
        let all = |k: &str| -> Vec<&str> { text.lines().filter_map(|l| l.strip_prefix(k)).collect() };
        if !self.session.is_empty() && all("session=") == [self.session.as_str()] {
            return Ok(None); // no restart yet
        }
        if !text.ends_with("end\n") {
            // cut short while it was written, which comes before the first change
            remove_if(&root, PENDING)?;
            drop(root);
            return fs.unmount().map_err(fe).map(|_| Some(Outcome::Nothing));
        }
        let v = all("version=").concat();
        // with `loader=` lines the `target=` line of the loader does not say where it went
        let (mut paths, loaders) = (all("target="), all("loader="));
        if !loaders.is_empty() {
            paths.retain(|p| *p != LOADER);
            paths.extend(loaders);
        }
        let targets: Vec<Target> = paths.into_iter().map(Target::new).collect();
        let mut cut = applied["undoing"] == CUT && applied["version"] == v.as_str();
        for t in &targets {
            cut |= exists(&root, &t.new_())?;
        }
        if !cut {
            // or only after the last file, before the record said so
            if applied["version"] == v.as_str() && applied["install"]["system"] == v.as_str() && read_install(&self.paths)? != applied["install"] {
                write_install(&self.paths, &applied["install"])?;
            }
            return Ok(None);
        }
        drop(root);
        fs.unmount().map_err(fe)?;
        self.restore(&v, &targets, &mut || {
            self.log(&format!("installing update {v} was cut short, its files are taken back"));
            self.set("rolled-back", "rollback", &v, "check", 1.0, &format!("Installing update {v} was interrupted, so the earlier version was restored. Restart your Mac to finish."));
        })?;
        let _ = fs::remove_file(self.paths.applied());
        Ok(Some(Outcome::Done))
    }

    // ---------------------------------------------------------------- queue

    pub fn process_queue(&self) -> Vec<Outcome> {
        let dir = self.paths.requests();
        let mut reqs: Vec<(std::time::SystemTime, PathBuf, Vec<u8>)> = Vec::new();
        if let Ok(rd) = fs::read_dir(&dir) {
            for e in rd.flatten() {
                let p = e.path();
                // the app writes .<uuid>.tmp and renames it into place: a dot file is a request still being written
                let name = e.file_name();
                let modified = fs::symlink_metadata(&p).and_then(|md| md.modified()).unwrap_or(std::time::UNIX_EPOCH);
                if name.to_string_lossy().starts_with('.') {
                    // one that was abandoned would have launchd restart the helper forever
                    if name != ".launched" && modified.elapsed().unwrap_or_else(|e| e.duration()) > Duration::from_secs(30) {
                        let _ = clear(&p);
                    }
                    continue;
                }
                match read_request(&p, self.owner_ok) {
                    Some(body) => reqs.push((modified, p, body)),
                    None => {
                        self.log(&format!("ignoring {} (not a small regular file from an admin)", p.display()));
                        let _ = clear(&p);
                    }
                }
            }
        }
        if reqs.is_empty() {
            self.recover_app();
            return vec![self.confirm()];
        }
        reqs.sort();
        let mut out = Vec::new();
        for (_, p, body) in reqs {
            let _ = fs::remove_file(&p);
            let v: Option<Value> = serde_json::from_slice(&body).ok();
            let o = match v.as_ref().and_then(|v| v["action"].as_str()) {
                Some("apply") => match v.as_ref().unwrap()["staged"].as_str() {
                    Some(s) => self.apply(s),
                    None => self.reject(),
                },
                Some("apply-app") => match v.as_ref().unwrap()["staged"].as_str() {
                    Some(s) => self.apply_app(s),
                    None => self.reject(),
                },
                Some("stage-drivers") => match v.as_ref().unwrap()["staged"].as_str() {
                    Some(s) => self.stage_drivers(s),
                    None => self.reject(),
                },
                Some("unstage-drivers") => self.unstage_drivers(),
                Some("want-build") => match v.as_ref().unwrap()["staged"].as_str() {
                    Some(s) => self.want_build(s),
                    None => self.reject(),
                },
                Some("cancel-build") => self.cancel_build(),
                Some("rollback") => self.rollback(),
                _ => self.reject(),
            };
            out.push(o);
        }
        out
    }

    fn reject(&self) -> Outcome {
        self.log("unrecognised request");
        self.set("failed", "apply", "", "verify", 0.0, "That request was not understood.");
        Outcome::Failed
    }
}

/// A request, or the marker of a started app. The folder is writable by admins, so only a small
/// regular file that one of them owns counts, and opening it can neither follow a link nor block.
pub(crate) fn read_request(p: &Path, owner_ok: &dyn Fn(u32) -> bool) -> Option<Vec<u8>> {
    let mut o = fs::OpenOptions::new();
    o.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let f = o.open(p).ok()?;
    let md = f.metadata().ok()?;
    if !md.is_file() || md.len() > SPOOL_MAX {
        return None;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if !owner_ok(md.uid()) {
            return None;
        }
    }
    #[cfg(not(unix))]
    let _ = owner_ok;
    let mut buf = Vec::new();
    f.take(SPOOL_MAX).read_to_end(&mut buf).ok()?;
    Some(buf)
}
