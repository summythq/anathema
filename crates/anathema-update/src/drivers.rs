//! What the installer picks up from the ESP later: signed drivers (`drivers-vX.Y.Z`) in `anathema/drivers/`, and the
//! macOS build the user asked for in `anathema/wanted-build.txt`, with its signed proof in `anathema/wanted/`.
//! Nothing here is loaded at boot, and the installer verifies the signatures again before it links anything.

use crate::app::clear;
use crate::esp::EspOpener;
use crate::manifest::{self, Manifest, DRIVERS_DIR};
use crate::revoked::{self, Channel};
use crate::state::{write_atomic, Paths};
use crate::updater::{copy_in, exists, fe, open_fs, remove_if, sha_of_esp_file, Fs, Outcome, Updater, PENDING};
use serde_json::json;
use std::fs;
use std::io::{Read, Write};
use std::path::Path;

pub const WANTED_BUILD: &str = "anathema/wanted-build.txt";
/// The signed manifest and list behind `WANTED_BUILD`.
pub const WANTED_DIR: &str = "anathema/wanted";
/// What goes along with the tars and a wanted build, so the installer can check them and their withdrawal again.
pub const SIGNED: [&str; 4] = ["manifest.json", "manifest.json.sig", revoked::LIST, revoked::SIGNATURE];
const FEATURES_MAX: u64 = 64 * 1024;
pub const NOT_ON: &str = "This kind of update is not turned on for this Mac.";

/// A file to put in the drivers folder, from the root only work folder.
struct Item {
    name: String,
    sha256: String,
}

fn path(name: &str) -> String {
    format!("{DRIVERS_DIR}/{name}")
}

pub fn read_if(root: &fatfs::Dir<Box<dyn crate::blockdev::Dev>>, p: &str) -> Result<Option<Vec<u8>>, String> {
    if !exists(root, p)? {
        return Ok(None);
    }
    let mut out = Vec::new();
    root.open_file(p).map_err(|e| format!("{p}: {e}"))?.read_to_end(&mut out).map_err(fe)?;
    Ok(Some(out))
}

/// The names of the files in `dir`, none when it does not exist.
pub fn files_in(root: &fatfs::Dir<Box<dyn crate::blockdev::Dev>>, dir: &str) -> Result<Vec<String>, String> {
    let d = match root.open_dir(dir) {
        Ok(d) => d,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(format!("{dir}: {e}")),
    };
    let mut out = Vec::new();
    for e in d.iter() {
        let e = e.map_err(fe)?;
        if e.is_file() {
            out.push(e.file_name());
        }
    }
    Ok(out)
}

/// Writes `bytes` to `to` under the temporary name `<to>.new`.
pub fn write_new(root: &fatfs::Dir<Box<dyn crate::blockdev::Dev>>, to: &str, bytes: &[u8]) -> Result<(), String> {
    let tmp = format!("{to}.new");
    remove_if(root, &tmp)?;
    let mut out = root.create_file(&tmp).map_err(|e| format!("create {tmp}: {e}"))?;
    out.truncate().map_err(fe)?;
    out.write_all(bytes).map_err(fe)?;
    out.flush().map_err(fe)?;
    Ok(())
}

/// Every path back to the bytes it had, or gone when it was not there.
pub fn restore(esp: &dyn EspOpener, before: &[(String, Option<Vec<u8>>)]) -> Result<(), String> {
    let fs = open_fs(esp)?;
    let root = fs.root_dir();
    let mut errs: Vec<String> = Vec::new();
    // the half written files first, they take space
    for (p, _) in before {
        if let Err(e) = remove_if(&root, &format!("{p}.new")) {
            errs.push(e);
        }
    }
    for (p, bytes) in before {
        let r = (|| -> Result<(), String> {
            match bytes {
                None => remove_if(&root, p),
                Some(b) if read_if(&root, p)?.as_ref() == Some(b) => Ok(()),
                Some(b) => {
                    write_new(&root, p, b)?;
                    remove_if(&root, p)?;
                    root.rename(&format!("{p}.new"), &root, p).map_err(|e| format!("restore {p}: {e}"))
                }
            }
        })();
        if let Err(e) = r {
            errs.push(e);
        }
    }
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

/// Removes the staged files, the signed ones first: a removal cut short then leaves nothing the installer would accept.
pub fn remove_staged(root: &fatfs::Dir<Box<dyn crate::blockdev::Dev>>) -> Result<(), String> {
    let mut names = files_in(root, DRIVERS_DIR)?;
    names.sort_by_key(|n| !SIGNED.iter().any(|s| n.eq_ignore_ascii_case(s)));
    for n in &names {
        remove_if(root, &path(n))?;
    }
    Ok(())
}

/// True only for a `true` under `key` in a small plain file that root owns and nobody else can write.
pub fn feature_on(paths: &Paths, owner_ok: &dyn Fn(u32) -> bool, key: &str) -> bool {
    let mut o = fs::OpenOptions::new();
    o.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let Ok(f) = o.open(paths.features()) else { return false };
    let Ok(md) = f.metadata() else { return false };
    if !md.is_file() || md.len() >= FEATURES_MAX {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if !owner_ok(md.uid()) || md.mode() & 0o022 != 0 {
            return false;
        }
    }
    #[cfg(not(unix))]
    let _ = owner_ok;
    let mut buf = Vec::new();
    if f.take(FEATURES_MAX).read_to_end(&mut buf).is_err() {
        return false;
    }
    serde_json::from_slice::<serde_json::Value>(&buf).is_ok_and(|v| v[key] == true)
}

/// The high-water mark, `None` before the first drivers.
pub fn drivers_mark(paths: &Paths) -> Result<Option<String>, String> {
    match fs::read_to_string(paths.drivers_highwater()) {
        Ok(v) => Ok(Some(v.trim().to_string())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("The record of the newest drivers could not be read: {e}.")),
    }
}

/// On disk before it returns, folder entry included.
pub fn set_drivers_mark(paths: &Paths, version: Option<&str>) -> Result<(), String> {
    let p = paths.drivers_highwater();
    match version {
        Some(v) => write_atomic(&p, format!("{v}\n").as_bytes(), 0o600),
        None => clear(&p),
    }
    .map_err(|e| format!("The newest drivers version could not be recorded: {e}."))?;
    if let Some(dir) = p.parent().and_then(|d| fs::File::open(d).ok()) {
        let _ = dir.sync_all();
    }
    Ok(())
}

impl Updater<'_> {
    /// Status and log around one job, like `apply`.
    fn job(&self, action: &'static str, job: impl FnOnce(&mut String) -> Result<String, String>) -> Outcome {
        let mut version = String::new();
        self.log(&format!("{action} requested"));
        self.set("working", action, "", "verify", 0.0, "Checking.");
        match job(&mut version) {
            Ok(msg) => {
                self.log(&format!("{action} done: {msg}"));
                self.set("done", action, &version, "check", 1.0, &msg);
                Outcome::Done
            }
            Err(msg) => {
                self.log(&format!("{action} failed: {msg}"));
                self.set("failed", action, &version, "verify", 0.0, &msg);
                Outcome::Failed
            }
        }
    }

    pub fn stage_drivers(&self, staged: &str) -> Outcome {
        self.job("stage-drivers", |version| self.stage_drivers_inner(Path::new(staged), version))
    }

    pub fn unstage_drivers(&self) -> Outcome {
        self.job("unstage-drivers", |version| self.unstage_drivers_inner(version))
    }

    pub fn want_build(&self, staged: &str) -> Outcome {
        self.job("want-build", |version| self.want_build_inner(Path::new(staged), version))
    }

    pub fn cancel_build(&self) -> Outcome {
        self.job("cancel-build", |_| self.cancel_build_inner())
    }

    fn staged_drivers_version(&self) -> Result<Option<String>, String> {
        match fs::read_to_string(self.paths.drivers_version()) {
            Ok(v) => Ok(Some(v.trim().to_string())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(format!("The record of the added drivers could not be read: {e}.")),
        }
    }

    fn record_drivers_version(&self, version: Option<&str>) -> Result<(), String> {
        let p = self.paths.drivers_version();
        match version {
            Some(v) => write_atomic(&p, format!("{v}\n").as_bytes(), 0o600),
            None => clear(&p),
        }
        .map_err(|e| format!("The drivers version could not be recorded: {e}."))
    }

    fn stage_drivers_inner(&self, staged: &Path, version: &mut String) -> Result<String, String> {
        if !feature_on(&self.paths, self.features_owner_ok, "EnableDriverUpdates") {
            return Err(NOT_ON.into());
        }
        let (m, incoming) = self.signed_manifest(staged)?;
        *version = m.version.clone();
        if m.kind.as_deref() != Some("drivers") {
            return Err("This update is not a drivers update.".into());
        }
        let installed = self.staged_drivers_version()?;
        if let Some(v) = &installed {
            manifest::check_applies(&m, v)?;
        }
        if let Some(v) = drivers_mark(&self.paths)? {
            if !manifest::is_newer(&m.version, &v)? {
                return Err(format!("Version {} is not newer than {v}, which was added before. Only a newer set can be added.", m.version));
            }
        }
        self.check_revoked(staged, &incoming, Channel::Drivers, &m.version)?;
        let result = self.copy_drivers(&m, staged, &incoming).and_then(|items| self.put_drivers(&m, &incoming, &items, installed.as_deref()));
        let _ = fs::remove_dir_all(&incoming);
        result
    }

    /// The tars that are there, verified into the work folder, followed by the signed manifest and list.
    fn copy_drivers(&self, m: &Manifest, staged: &Path, wd: &Path) -> Result<Vec<Item>, String> {
        let mut present = Vec::new();
        for e in fs::read_dir(staged).map_err(fe)? {
            let name = e.map_err(fe)?.file_name().to_string_lossy().into_owned();
            if !name.to_ascii_lowercase().ends_with(".tar") {
                continue;
            }
            let f = m.files.iter().find(|f| f.name == name).ok_or_else(|| format!("{name} is not part of this drivers update."))?;
            present.push(f);
        }
        if present.is_empty() {
            return Err("There are no drivers in this update.".into());
        }
        present.sort_by(|a, b| a.name.cmp(&b.name));
        self.set("working", "stage-drivers", &m.version, "copy", 0.2, "Copying the drivers.");
        let mut items = Vec::new();
        for f in present {
            let (sha, size) = copy_in(staged, &f.name, &wd.join(&f.name), f.size)?;
            if size != f.size || sha != f.sha256 {
                return Err(format!("{} does not match the signed manifest.", f.name));
            }
            items.push(Item { name: f.name.clone(), sha256: sha });
        }
        for name in SIGNED {
            let bytes = fs::read(wd.join(name)).map_err(fe)?;
            items.push(Item { name: name.into(), sha256: crate::updater::sha_hex(&bytes) });
        }
        Ok(items)
    }

    fn put_drivers(&self, m: &Manifest, wd: &Path, items: &[Item], installed: Option<&str>) -> Result<String, String> {
        let fs = open_fs(self.esp)?;
        if exists(&fs.root_dir(), PENDING)? {
            return Err("Restart your Mac before adding drivers.".into());
        }
        let mut total = 0u64;
        for i in items {
            total += fs::metadata(wd.join(&i.name)).map_err(fe)?.len();
        }
        let st = fs.stats().map_err(fe)?;
        if (st.free_clusters() as u64 * st.cluster_size() as u64) < total + (1 << 20) {
            return Err("There is not enough free space on the boot partition for these drivers.".into());
        }

        // What is there now, kept in memory: a rename that half happened on FAT can lose a file, so putting things back
        // never relies on the copies on the partition.
        let old_record = fs::read(self.paths.drivers_applied()).ok();
        // tars of an earlier set, with their undo copies, that the new one does not have (FAT ignores case)
        let stale: Vec<String> = files_in(&fs.root_dir(), DRIVERS_DIR)?
            .into_iter()
            .filter(|n| {
                let lower = n.to_ascii_lowercase();
                let tar = lower.strip_suffix(".prev").unwrap_or(&lower);
                tar.ends_with(".tar") && !items.iter().any(|i| i.name.eq_ignore_ascii_case(tar))
            })
            .collect();
        let touched = items.iter().flat_map(|i| [path(&i.name), format!("{}.prev", path(&i.name))]).chain(stale.iter().map(|n| path(n)));
        let mut before: Vec<(String, Option<Vec<u8>>)> = Vec::new();
        for p in touched {
            let bytes = read_if(&fs.root_dir(), &p)?;
            before.push((p, bytes));
        }
        // raised before the first write, so drivers can never be on the partition without it
        let old_mark = drivers_mark(&self.paths)?;
        set_drivers_mark(&self.paths, Some(&m.version))?;
        let r = self.write_drivers(&fs, m, wd, items, &stale, installed);
        let r = match r {
            Ok(()) => fs.unmount().map_err(fe),
            Err(e) => {
                drop(fs);
                Err(e)
            }
        };
        // read everything back through a fresh mount, then record it
        let r = r.and_then(|_| {
            self.set("working", "stage-drivers", &m.version, "check", 0.9, "Checking the drivers.");
            let fs = open_fs(self.esp)?;
            let root = fs.root_dir();
            for i in items {
                if sha_of_esp_file(&root, &path(&i.name))? != i.sha256 {
                    return Err(format!("{} did not read back correctly.", i.name));
                }
            }
            drop(root);
            fs.unmount().map_err(fe)?;
            self.record_drivers_version(Some(&m.version))
        });
        if let Err(e) = r {
            self.log(&format!("stage error: {e}"));
            let restored = restore(self.esp, &before);
            let _ = match old_record {
                Some(b) => write_atomic(&self.paths.drivers_applied(), &b, 0o600),
                None => clear(&self.paths.drivers_applied()),
            };
            // nothing of the new set is left, so the same version can be tried again
            if restored.is_ok() {
                if let Err(e) = set_drivers_mark(&self.paths, old_mark.as_deref()) {
                    self.log(&e);
                }
            }
            return Err(match restored {
                Ok(()) => "Could not write the drivers to the boot partition. Nothing was changed.".to_string(),
                Err(re) => {
                    self.log(&format!("restore error: {re}"));
                    "Could not write the drivers, and the earlier ones could not all be put back.".to_string()
                }
            });
        }
        Ok(format!("Drivers {} are ready for Anathema Installer.", m.version))
    }

    fn write_drivers(&self, fs: &Fs, m: &Manifest, wd: &Path, items: &[Item], stale: &[String], installed: Option<&str>) -> Result<(), String> {
        let root = fs.root_dir();
        root.create_dir("anathema").map_err(|e| format!("create anathema: {e}"))?;
        root.create_dir(DRIVERS_DIR).map_err(|e| format!("create {DRIVERS_DIR}: {e}"))?;
        self.set("working", "stage-drivers", &m.version, "write", 0.4, "Writing the drivers to the boot partition.");
        for i in items {
            let to = path(&i.name);
            write_new(&root, &to, &fs::read(wd.join(&i.name)).map_err(fe)?)?;
            if sha_of_esp_file(&root, &format!("{to}.new"))? != i.sha256 {
                return Err(format!("{} did not read back correctly.", i.name));
            }
        }
        self.set("working", "stage-drivers", &m.version, "swap", 0.7, "Switching to the new drivers.");
        let mut files = Vec::new();
        for i in items {
            files.push(json!({"name": i.name, "replaced": exists(&root, &path(&i.name))?}));
        }
        // before the first move, so there is a record of a stage cut short
        let record = json!({"previous": installed, "files": files, "removed": stale});
        write_atomic(&self.paths.drivers_applied(), &serde_json::to_vec_pretty(&record).map_err(fe)?, 0o600).map_err(fe)?;
        for i in items {
            let to = path(&i.name);
            if exists(&root, &to)? {
                let prev = format!("{to}.prev");
                remove_if(&root, &prev)?;
                root.rename(&to, &root, &prev).map_err(|e| format!("rename {to}: {e}"))?;
            }
            root.rename(&format!("{to}.new"), &root, &to).map_err(|e| format!("rename {to}.new: {e}"))?;
        }
        for n in stale {
            remove_if(&root, &path(n))?;
        }
        Ok(())
    }

    /// Removes everything that was staged and the records of it. Safe to run again.
    fn unstage_drivers_inner(&self, version: &mut String) -> Result<String, String> {
        *version = self.staged_drivers_version()?.unwrap_or_default();
        let fs = open_fs(self.esp)?;
        let root = fs.root_dir();
        let names = files_in(&root, DRIVERS_DIR)?;
        if names.is_empty() && version.is_empty() && !self.paths.drivers_applied().exists() {
            return Err("There are no added drivers to remove.".into());
        }
        self.set("working", "unstage-drivers", version, "swap", 0.5, "Removing the added drivers.");
        remove_staged(&root)?;
        drop(root);
        fs.unmount().map_err(fe)?;
        self.record_drivers_version(None)?;
        clear(&self.paths.drivers_applied()).map_err(fe)?;
        Ok("The added drivers were removed.".into())
    }

    fn want_build_inner(&self, staged: &Path, version: &mut String) -> Result<String, String> {
        if !feature_on(&self.paths, self.features_owner_ok, "EnableMacOSBuildUpdates") {
            return Err(NOT_ON.into());
        }
        let (m, incoming) = self.signed_manifest(staged)?;
        *version = m.version.clone();
        let Some(mac) = m.macos.as_ref().filter(|_| m.kind.is_none()) else {
            return Err("This update does not name a macOS build.".into());
        };
        let install = crate::state::read_install(&self.paths)?;
        manifest::check_applies(&m, install["system"].as_str().unwrap_or(""))?;
        if mac.build == self.build {
            return Err("This Mac already runs that macOS build.".into());
        }
        let list = self.check_revoked(staged, &incoming, Channel::System, &m.version)?;
        if self.held_drivers(Some(&list))?.is_some() {
            return Err("This Mac has added drivers, which another macOS build cannot use. It cannot change its build while it has them.".into());
        }
        // the exact bytes that were just checked
        let mut proof = Vec::new();
        for name in SIGNED {
            proof.push((format!("{WANTED_DIR}/{name}"), fs::read(incoming.join(name)).map_err(fe)?));
        }
        let _ = fs::remove_dir_all(incoming);
        let fs = open_fs(self.esp)?;
        let root = fs.root_dir();
        root.create_dir("anathema").map_err(|e| format!("create anathema: {e}"))?;
        root.create_dir(WANTED_DIR).map_err(|e| format!("create {WANTED_DIR}: {e}"))?;
        proof.push((WANTED_BUILD.to_string(), format!("{}\n", mac.build).into_bytes()));
        for (to, bytes) in &proof {
            write_new(&root, to, bytes)?;
            if sha_of_esp_file(&root, &format!("{to}.new"))? != crate::updater::sha_hex(bytes) {
                return Err(format!("{to} did not read back correctly."));
            }
        }
        // the build request goes first and comes back last, so it never stands beside proof that is not its own
        remove_if(&root, WANTED_BUILD)?;
        for (to, _) in &proof {
            remove_if(&root, to)?;
            root.rename(&format!("{to}.new"), &root, to).map_err(|e| format!("rename {to}.new: {e}"))?;
        }
        drop(root);
        fs.unmount().map_err(fe)?;
        Ok(format!("macOS {} ({}) is ready for Anathema Installer.", mac.version, mac.build))
    }

    fn cancel_build_inner(&self) -> Result<String, String> {
        let fs = open_fs(self.esp)?;
        let root = fs.root_dir();
        remove_if(&root, WANTED_BUILD)?;
        remove_if(&root, &format!("{WANTED_BUILD}.new"))?;
        for n in files_in(&root, WANTED_DIR)? {
            remove_if(&root, &format!("{WANTED_DIR}/{n}"))?;
        }
        if root.open_dir(WANTED_DIR).is_ok() {
            root.remove(WANTED_DIR).map_err(|e| format!("remove {WANTED_DIR}: {e}"))?;
        }
        drop(root);
        fs.unmount().map_err(fe)?;
        Ok("The new macOS build is no longer asked for.".into())
    }
}
