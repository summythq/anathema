//! What the installer picks up from the ESP later: signed drivers (`drivers-vX.Y.Z`) in `anathema/drivers/`, and the
//! macOS build the user asked for in `anathema/wanted-build.txt`. Nothing here is loaded at boot, and the installer
//! verifies the signature again before it links anything.

use crate::app::clear;
use crate::manifest::{self, Manifest, DRIVERS_DIR};
use crate::revoked::{self, Channel};
use crate::state::write_atomic;
use crate::updater::{copy_in, exists, fe, open_fs, remove_if, sha_of_esp_file, Fs, Outcome, Updater, PENDING};
use serde_json::{json, Value};
use std::fs;
use std::io::{Read, Write};
use std::path::Path;

const WANTED_BUILD: &str = "anathema/wanted-build.txt";
/// What goes along with the tars, so the installer can check them and their withdrawal again.
const SIGNED: [&str; 4] = ["manifest.json", "manifest.json.sig", revoked::LIST, revoked::SIGNATURE];

/// A file to put in the drivers folder, from the root only work folder.
struct Item {
    name: String,
    sha256: String,
}

fn path(name: &str) -> String {
    format!("{DRIVERS_DIR}/{name}")
}

fn read_if(root: &fatfs::Dir<Box<dyn crate::blockdev::Dev>>, p: &str) -> Result<Option<Vec<u8>>, String> {
    if !exists(root, p)? {
        return Ok(None);
    }
    let mut out = Vec::new();
    root.open_file(p).map_err(|e| format!("{p}: {e}"))?.read_to_end(&mut out).map_err(fe)?;
    Ok(Some(out))
}

/// Writes `bytes` to `to` under the temporary name `<to>.new`.
fn write_new(root: &fatfs::Dir<Box<dyn crate::blockdev::Dev>>, to: &str, bytes: &[u8]) -> Result<(), String> {
    let tmp = format!("{to}.new");
    remove_if(root, &tmp)?;
    let mut out = root.create_file(&tmp).map_err(|e| format!("create {tmp}: {e}"))?;
    out.truncate().map_err(fe)?;
    out.write_all(bytes).map_err(fe)?;
    out.flush().map_err(fe)?;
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
        let (m, incoming) = self.signed_manifest(staged)?;
        *version = m.version.clone();
        if m.kind.as_deref() != Some("drivers") {
            return Err("This update is not a drivers update.".into());
        }
        let installed = self.staged_drivers_version()?;
        if let Some(v) = &installed {
            manifest::check_applies(&m, v)?;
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
        let mut before: Vec<(String, Option<Vec<u8>>)> = Vec::new();
        for i in items {
            for p in [path(&i.name), format!("{}.prev", path(&i.name))] {
                let bytes = read_if(&fs.root_dir(), &p)?;
                before.push((p, bytes));
            }
        }
        let r = self.write_drivers(&fs, m, wd, items, installed);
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
            let restored = self.restore_drivers(&before);
            let _ = match old_record {
                Some(b) => write_atomic(&self.paths.drivers_applied(), &b, 0o600),
                None => clear(&self.paths.drivers_applied()),
            };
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

    fn write_drivers(&self, fs: &Fs, m: &Manifest, wd: &Path, items: &[Item], installed: Option<&str>) -> Result<(), String> {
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
        // before the first move, so a stage cut short can be undone
        let record = json!({"previous": installed, "files": files});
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
        Ok(())
    }

    /// Every path back to the bytes it had, or gone when it was not there.
    fn restore_drivers(&self, before: &[(String, Option<Vec<u8>>)]) -> Result<(), String> {
        let fs = open_fs(self.esp)?;
        let root = fs.root_dir();
        let mut errs: Vec<String> = Vec::new();
        for (p, bytes) in before {
            let r = (|| -> Result<(), String> {
                remove_if(&root, &format!("{p}.new"))?;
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

    /// Undoes the last stage: replaced files come back from `.prev`, new ones are deleted. Safe to run again.
    fn unstage_drivers_inner(&self, version: &mut String) -> Result<String, String> {
        let nothing = || "There are no added drivers to remove.".to_string();
        let record: Value = fs::read(self.paths.drivers_applied()).ok().and_then(|b| serde_json::from_slice(&b).ok()).ok_or_else(nothing)?;
        let previous = record["previous"].as_str();
        *version = previous.unwrap_or("").to_string();
        let fs = open_fs(self.esp)?;
        let root = fs.root_dir();
        self.set("working", "unstage-drivers", version, "swap", 0.5, "Removing the added drivers.");
        for f in record["files"].as_array().ok_or_else(nothing)? {
            let name = f["name"].as_str().filter(|n| !n.contains('/')).ok_or_else(nothing)?;
            let to = path(name);
            let prev = format!("{to}.prev");
            // the newest list stays: putting an older one back would hide what was withdrawn since
            if previous.is_some() && (name == revoked::LIST || name == revoked::SIGNATURE) {
                remove_if(&root, &prev)?;
                continue;
            }
            if f["replaced"] != true {
                remove_if(&root, &to)?;
            } else if exists(&root, &prev)? {
                remove_if(&root, &to)?;
                root.rename(&prev, &root, &to).map_err(|e| format!("restore {to}: {e}"))?;
            }
        }
        drop(root);
        fs.unmount().map_err(fe)?;
        self.record_drivers_version(previous)?;
        clear(&self.paths.drivers_applied()).map_err(fe)?;
        Ok("The added drivers were removed.".into())
    }

    fn want_build_inner(&self, staged: &Path, version: &mut String) -> Result<String, String> {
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
        self.check_revoked(staged, &incoming, Channel::System, &m.version)?;
        let _ = fs::remove_dir_all(incoming);
        let fs = open_fs(self.esp)?;
        let root = fs.root_dir();
        root.create_dir("anathema").map_err(|e| format!("create anathema: {e}"))?;
        write_new(&root, WANTED_BUILD, format!("{}\n", mac.build).as_bytes())?;
        remove_if(&root, WANTED_BUILD)?;
        root.rename(&format!("{WANTED_BUILD}.new"), &root, WANTED_BUILD).map_err(|e| format!("rename {WANTED_BUILD}: {e}"))?;
        drop(root);
        fs.unmount().map_err(fe)?;
        Ok(format!("macOS {} ({}) is ready for Anathema Installer.", mac.version, mac.build))
    }
}
