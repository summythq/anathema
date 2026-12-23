//! apply / rollback / confirm, and the request queue. The helper trusts nothing in a request
//! except what it can verify: a correctly signed, newer update, or undoing the last one.

use crate::app::{clear, ProcessRunner, Runner};
use crate::blockdev::Dev;
use crate::esp::EspOpener;
use crate::manifest::{self, Manifest};
use crate::revoked::Channel;
use crate::state::*;
use anathema_xboot::update::{is_ours, knows_two_places, started_from, LOADER, OWN_LOADER};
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
/// written by the loader after it put the old files back (anathema-xboot update.rs)
const ROLLED_BACK: &str = "anathema/update-rolled-back";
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
    /// Blocks until the system has been in use long enough to call an update good. False: a request came in first.
    pub settled: &'a dyn Fn() -> bool,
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
}

/// The files a pending update moves, from what it wrote down before the first move.
fn pending_targets(pending: &str) -> Vec<Target> {
    let field = |k: &'static str| pending.lines().filter_map(move |l| l.strip_prefix(k));
    // `target=` names the loader as the manifest does, `loader=` says where it really went
    let mut loaders: Vec<&str> = field("loader=").collect();
    if loaders.is_empty() {
        loaders = field("target=").filter(|p| *p == LOADER).collect();
    }
    field("target=").filter(|p| *p != LOADER).chain(loaders).map(Target::new).collect()
}

/// Whether the power went before every file was moved. `end` closes the pending file, and the first move comes after it.
fn half_swapped(root: &Root, pending: &str, targets: &[Target]) -> Result<bool, String> {
    if !pending.lines().any(|l| l == "end") {
        return Ok(true);
    }
    for t in targets {
        if exists(root, &t.new_())? || !(exists(root, &t.prev())? || exists(root, &t.absent())?) {
            return Ok(true);
        }
    }
    Ok(false)
}

impl<'a> Updater<'a> {
    pub fn new(root: impl Into<PathBuf>, key: VerifyingKey, esp: &'a dyn EspOpener) -> Self {
        Updater { paths: Paths::new(root), key, esp, session: boot_session(), build: os_build(), started_from: started_from(&boot_args()), runner: &ProcessRunner, launch_wait: Duration::from_secs(120), owner_ok: &crate::app::admin_or_root, features_owner_ok: &crate::app::root_only, settled: &|| true }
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
        let total: u64 = from.iter().map(|&i| m.files[i].size).sum();
        let st = fs.stats().map_err(fe)?;
        let free = st.free_clusters() as u64 * st.cluster_size() as u64;
        if free < total + (1 << 20) {
            return Err("There is not enough free space on the boot partition for this update.".into());
        }

        let old_applied = fs::read(self.paths.applied()).ok();
        let mut begun: Vec<usize> = Vec::new();
        let mut swap_started = false;
        let r = self.write_and_swap(&fs, m, wd, &targets, &from, &loaders, installed, &mut begun, &mut swap_started);
        let r = match r {
            Ok(()) => fs.unmount().map_err(fe),
            Err(e) => {
                drop(fs);
                Err(e)
            }
        };
        // read everything back from the device through a fresh mount
        let r = r.and_then(|_| {
            self.set("working", "apply", &m.version, "check", 0.9, "Checking the installed files.");
            let fs = open_fs(self.esp)?;
            let root = fs.root_dir();
            for (&i, t) in from.iter().zip(&targets) {
                if sha_of_esp_file(&root, &t.path)? != m.files[i].sha256 {
                    return Err(format!("{} did not read back correctly.", t.path));
                }
            }
            drop(root);
            fs.unmount().map_err(fe)
        });
        if let Err(e) = r {
            self.log(&format!("apply error: {e}"));
            let restored = self.restore(&targets, &begun);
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

        let comps: Vec<(String, String)> = m.files.iter().map(|f| (f.component.clone(), m.version.clone())).collect();
        write_install(&self.paths, &install_after_apply(install, &m.version, &comps))?;
        Ok(format!("Update {} is installed. Restart to use it.", m.version))
    }

    #[allow(clippy::too_many_arguments)]
    fn write_and_swap(
        &self,
        fs: &Fs,
        m: &Manifest,
        wd: &Path,
        targets: &[Target],
        from: &[usize],
        loaders: &[&str],
        installed: &str,
        begun: &mut Vec<usize>,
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
            if sha_of_esp_file(&root, &t.new_())? != f.sha256 {
                return Err(format!("{} did not read back correctly.", t.new_()));
            }
        }
        // swap. Old undo files go first, for every target, so a restore only ever sees this update's.
        self.set("working", "apply", &m.version, "swap", 0.7, "Switching to the new version.");
        for t in targets {
            remove_if(&root, &t.prev())?;
            remove_if(&root, &t.absent())?;
        }
        remove_if(&root, ROLLED_BACK)?;
        // what the loader counts boots against (anathema-xboot update.rs). Written before the first move, so a swap
        // cut short is undone too; `end` marks a complete file.
        let mut text = format!("version={}\nprevious={}\ntries=0\nsession={}\n", m.version, installed, self.session);
        // `target=` names are the manifest's, which every loader knows; `loader=` says where the loader really went
        for f in &m.files {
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
        let applied = json!({
            "version": m.version, "previous": installed, "targets": targets.iter().map(|t| &t.path).collect::<Vec<_>>(),
            // for the record, should the power go between the last move and writing it
            "components": m.files.iter().map(|f| &f.component).collect::<Vec<_>>(),
        });
        write_atomic(&self.paths.applied(), &serde_json::to_vec_pretty(&applied).unwrap(), 0o644).map_err(fe)?;
        *swap_started = true;
        for (i, t) in targets.iter().enumerate() {
            begun.push(i);
            if exists(&root, &t.path)? {
                root.rename(&t.path, &root, &t.prev()).map_err(|e| format!("rename {}: {e}", t.path))?;
            } else {
                root.create_file(&t.absent()).map_err(fe)?.flush().map_err(fe)?;
            }
            root.rename(&t.new_(), &root, &t.path).map_err(|e| format!("rename {}: {e}", t.new_()))?;
        }
        Ok(())
    }

    /// Put the ESP back the way it was, from what is on it. Targets in `begun` had their swap
    /// started; for those the .prev (or the prev-absent marker) says what to do.
    fn restore(&self, targets: &[Target], begun: &[usize]) -> Result<(), String> {
        let fs = open_fs(self.esp)?;
        let root = fs.root_dir();
        let mut errs: Vec<String> = Vec::new();
        let mut note = |r: Result<(), String>| {
            if let Err(e) = r {
                errs.push(e);
            }
        };
        for t in targets {
            note(remove_if(&root, &t.new_()));
        }
        for &i in begun {
            let t = &targets[i];
            let r = (|| -> Result<(), String> {
                if exists(&root, &t.prev())? {
                    remove_if(&root, &t.path)?;
                    root.rename(&t.prev(), &root, &t.path).map_err(|e| format!("restore {}: {e}", t.path))
                } else if exists(&root, &t.absent())? {
                    remove_if(&root, &t.path)?;
                    remove_if(&root, &t.absent())
                } else {
                    Ok(())
                }
            })();
            note(r);
        }
        note(remove_if(&root, PENDING));
        drop(root);
        if let Err(e) = fs.unmount() {
            errs.push(e.to_string());
        }
        if errs.is_empty() {
            Ok(())
        } else {
            Err(errs.join("; "))
        }
    }

    // ------------------------------------------------------------- rollback

    pub fn rollback(&self) -> Outcome {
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
        let resumed = applied["undoing"] == true;
        for t in &targets {
            if !resumed && !exists(&root, &t.prev())? && !exists(&root, &t.absent())? {
                return Err("The earlier version is no longer on the boot partition, so there is nothing to undo.".into());
            }
        }
        self.set("working", "rollback", version, "swap", 0.5, "Going back to the earlier version.");
        applied["undoing"] = json!(true);
        write_atomic(&self.paths.applied(), &serde_json::to_vec_pretty(&applied).map_err(fe)?, 0o644).map_err(fe)?;
        for t in &targets {
            // another system may have put its loader there since: that file and the old copy beside it stay
            if t.path == LOADER && exists(&root, LOADER)? && !holds_ours(&root, LOADER)? {
                self.log(&format!("{LOADER} is not Anathema's loader, left alone"));
                continue;
            }
            if exists(&root, &t.prev())? {
                remove_if(&root, &t.path)?;
                root.rename(&t.prev(), &root, &t.path).map_err(|e| format!("restore {}: {e}", t.path))?;
            } else if exists(&root, &t.absent())? {
                remove_if(&root, &t.path)?;
                remove_if(&root, &t.absent())?;
            }
        }
        remove_if(&root, PENDING)?;
        drop(root);
        fs.unmount().map_err(fe)?;
        write_install(&self.paths, &new_install)?;
        let _ = fs::remove_file(self.paths.applied());
        Ok(format!("Went back to version {version}. Restart to use it."))
    }

    // -------------------------------------------------------------- confirm

    /// Whether an update that is wholly in place waits for `confirm` after a restart.
    fn unconfirmed(&self) -> bool {
        let read = || -> Result<bool, String> {
            let fs = open_fs(self.esp)?;
            let root = fs.root_dir();
            if !exists(&root, PENDING)? {
                return Ok(false);
            }
            let mut text = String::new();
            root.open_file(PENDING).map_err(fe)?.read_to_string(&mut text).map_err(fe)?;
            let session = text.lines().find_map(|l| l.strip_prefix("session=")).unwrap_or("");
            Ok((self.session.is_empty() || session != self.session) && !half_swapped(&root, &text, &pending_targets(&text))?)
        };
        read().unwrap_or(false)
    }

    /// A swap the power cut short: the old files go back, from what is on the ESP. True when it did that, false when
    /// every file had been swapped. The new files go last: while one is left, a second cut is recognised too.
    fn undo_half_swap(&self, root: &Root, pending: &str) -> Result<bool, String> {
        let targets = pending_targets(pending);
        if !half_swapped(root, pending, &targets)? {
            return Ok(false);
        }
        for t in &targets {
            // another system may have put its loader there since
            if t.path == LOADER && exists(root, LOADER)? && !holds_ours(root, LOADER)? {
                self.log(&format!("{LOADER} is not Anathema's loader, left alone"));
                continue;
            }
            if exists(root, &t.prev())? {
                remove_if(root, &t.path)?;
                root.rename(&t.prev(), root, &t.path).map_err(|e| format!("restore {}: {e}", t.path))?;
            } else if exists(root, &t.absent())? {
                remove_if(root, &t.path)?;
                remove_if(root, &t.absent())?;
            }
        }
        for t in &targets {
            remove_if(root, &t.new_())?;
        }
        Ok(true)
    }

    /// Once the login window has been up for a while: the pending update works. Or the loader gave up on it and put the
    /// old files back, which is recorded here.
    pub fn confirm(&self) -> Outcome {
        enum End {
            Started,
            RolledBack,
            Interrupted,
        }
        let r = (|| -> Result<Option<(String, End)>, String> {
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
            let mut end = End::Started;
            if rolled_back {
                end = End::RolledBack;
                // the record first: if this is cut short, the marker is still there next boot
                let install = read_install(&self.paths)?;
                if install["system"].as_str() == Some(v.as_str()) {
                    if let Ok(old) = install_after_rollback(&install) {
                        write_install(&self.paths, &old)?;
                    }
                }
                let _ = fs::remove_file(self.paths.applied());
            } else if !self.session.is_empty() && field("session=") == self.session {
                return Ok(None); // no restart yet
            } else if self.undo_half_swap(&root, &text)? {
                end = End::Interrupted;
                let _ = fs::remove_file(self.paths.applied());
            } else {
                // cut between the last move and the record: the new files are in place and started
                let install = read_install(&self.paths)?;
                if install["system"].as_str() != Some(v.as_str()) {
                    let applied: Value = fs::read(self.paths.applied()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
                    let comps: Vec<(String, String)> = applied["components"].as_array().into_iter().flatten().filter_map(|c| Some((c.as_str()?.to_string(), v.clone()))).collect();
                    write_install(&self.paths, &install_after_apply(&install, &v, &comps))?;
                }
            }
            remove_if(&root, ROLLED_BACK)?;
            remove_if(&root, name)?;
            drop(root);
            fs.unmount().map_err(fe)?;
            Ok(Some((v, end)))
        })();
        match r {
            Ok(Some((v, End::RolledBack))) => {
                self.log(&format!("update {v} did not start, the loader undid it"));
                let old = read_install(&self.paths).ok().and_then(|i| i["system"].as_str().map(String::from)).unwrap_or_default();
                self.set("rolled-back", "rollback", &v, "check", 1.0, &format!("Update {v} did not start, so Anathema went back to {old}."));
                Outcome::Done
            }
            Ok(Some((v, End::Interrupted))) => {
                self.log(&format!("update {v} was cut short while it was installed, the old files are back"));
                self.set("rolled-back", "apply", &v, "check", 1.0, "The last update was interrupted while it was being installed, so Anathema went back to the earlier version. Restart, then install the update again.");
                Outcome::Done
            }
            Ok(Some((v, End::Started))) => {
                self.log(&format!("confirmed update {v}"));
                self.set("confirmed", "confirm", &v, "check", 1.0, &format!("Update {v} started fine."));
                Outcome::Done
            }
            Ok(None) => Outcome::Nothing,
            Err(e) => {
                self.log(&format!("confirm error: {e}"));
                Outcome::Failed
            }
        }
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
            // launchd starts this long before the login window is up, and an update that breaks only that must not count
            // as good: until it is confirmed, the loader goes back by itself
            if self.unconfirmed() && !(self.settled)() {
                return self.process_queue();
            }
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
