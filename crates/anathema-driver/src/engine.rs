//! The requests, one by one. Everything about the running PC (who asks, the password, the boot partition, its devices)
//! comes through [`World`], so all of this runs in tests.

use crate::boot::{Boot, Fault, USUAL};
use crate::files::{Files, No};
use crate::store::{self, Driver, Start, Store};
use anathema_kc::{add, bundles::Bundle, parts};
use anathema_media::{hash::sha256, plist::Value as Plist, trustcache};
use anathema_update::esp::EspOpener;
use anathema_update::state::{now_rfc3339, write_atomic};
use anathema_xboot::added::{self, KEPT, TRIAL};
use serde_json::{json, Map, Value};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, SystemTime};

/// The loader puts the collection below its log.
const MOST_COLLECTION: usize = (0x600_0000 - 0x200_0000) as usize;
/// How long checked bytes wait for their `try`.
const CHECK_LASTS: Duration = Duration::from_secs(3600);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Peer {
    pub uid: u32,
    pub admin: bool,
}

/// How somebody shows that an administrator is there, now.
pub enum Proof {
    /// an AuthorizationExternalForm of the app
    Form(Vec<u8>),
    /// typed into the Terminal tool
    Password { user: String, password: String },
    None,
}

pub trait World: Send + Sync {
    fn esp(&self) -> &dyn EspOpener;
    /// Nobody else writes to the boot partition while the answer lives. None: somebody does.
    fn hold_boot(&self) -> Option<Box<dyn std::any::Any>>;
    fn session(&self) -> String;
    fn boot_args(&self) -> String;
    fn unpack(&self, uid: u32, name: &str, sent: Files) -> Result<(String, Files), No>;
    /// Asks for the password, with `why` for people. Ok only if it was given for this very request.
    fn password(&self, peer: &Peer, proof: &Proof, why: &str) -> Result<(), &'static str>;
    /// What `kext` finds in this PC, and which of `ours` (id, .kext) are for the same device.
    fn device(&self, kext: &Path, ours: &[(String, PathBuf)]) -> Device;
    /// ids of the drivers (anybody's) that run something in this start
    fn in_use(&self) -> Option<Vec<String>>;
    /// Runs the window after login (or not any more).
    fn login_window(&self, on: bool);
}

#[derive(Debug, Default)]
pub struct Device {
    /// "yes", "no" or "unknown"
    pub fits: &'static str,
    pub name: Option<String>,
    pub shared: Vec<String>,
}

/// An answer that is an error: its code and what goes with it.
#[derive(Debug, PartialEq)]
pub struct Bad(pub &'static str, pub Value);

pub type Answer = Result<Value, Bad>;

fn bad<T>(code: &'static str) -> Result<T, Bad> {
    Err(Bad(code, json!({})))
}

fn internal(e: impl std::fmt::Display) -> Bad {
    Bad("internal", json!({"detail": e.to_string()}))
}

fn boot_fault(e: Fault) -> Bad {
    match e {
        Fault::NoRoom { needed, free } => Bad("no-room", json!({"needed_mb": needed.div_ceil(1 << 20), "free_mb": free >> 20})),
        Fault::Other(e) => Bad("internal", json!({"detail": e})),
    }
}

fn no_esp(e: String) -> Bad {
    Bad("no-boot-partition", json!({"detail": e}))
}

/// The last line of every answer.
pub fn line(a: Answer) -> Value {
    let (ok, mut m) = match a {
        Ok(Value::Object(m)) => (true, m),
        Ok(v) => (true, Map::from_iter([("value".to_string(), v)])),
        Err(Bad(code, more)) => {
            let mut m = more.as_object().cloned().unwrap_or_default();
            m.insert("code".into(), code.into());
            (false, m)
        }
    };
    m.insert("v".into(), 1.into());
    m.insert("ok".into(), ok.into());
    Value::Object(m)
}

pub struct Engine<W> {
    /// /Library/Anathema/Drivers
    pub dir: PathBuf,
    /// a system update that waits for its restart leaves this
    pub update_pending: PathBuf,
    pub world: W,
    pub work: Mutex<()>,
}

/// The parts unpacked, with the installed collection they belong to.
struct Parts {
    dir: PathBuf,
    installed: Vec<u8>,
}

impl Drop for Parts {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

impl<W: World> Engine<W> {
    fn boot(&self) -> Boot<'_> {
        Boot(self.world.esp())
    }

    fn work_dir(&self, name: &str) -> PathBuf {
        self.dir.join("work").join(name)
    }

    pub fn load(&self) -> Store {
        fs::read(self.dir.join("store.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }

    fn save(&self, s: &Store) -> Result<(), Bad> {
        write_atomic(&self.dir.join("store.json"), &serde_json::to_vec_pretty(s).map_err(internal)?, 0o600).map_err(internal)?;
        let state = self.state_of(s);
        write_atomic(&self.dir.join("state.json"), &serde_json::to_vec_pretty(&state).map_err(internal)?, 0o644).map_err(internal)?;
        let news = s.notice.is_some() && s.notice_session == s.session;
        self.world.login_window(news || s.drivers.iter().any(|d| [store::WAITING, store::ON_TRIAL].contains(&d.state.as_str())));
        Ok(())
    }

    // ------------------------------------------------------------- what is there

    fn installed(&self) -> Result<Vec<u8>, Bad> {
        self.boot().read(USUAL).map_err(no_esp)?.ok_or_else(|| no_esp("it has no kernel collection".into()))
    }

    fn why_not(&self) -> Option<&'static str> {
        let record = match parts::record(&self.dir.join("parts")) {
            Ok(Some(r)) => r,
            Ok(None) => return Some("no-parts"),
            Err(_) => return Some("parts-other"),
        };
        match self.installed() {
            Err(_) => Some("no-boot-partition"),
            Ok(x) => (parts::bare(&x).ok().as_deref() != Some(record.collection.as_str())).then_some("parts-other"),
        }
    }

    fn builtin_names(&self) -> Vec<Value> {
        fs::read(self.dir.join("builtin.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }

    fn builtin(&self, s: &Store) -> Vec<Value> {
        let used = self.world.in_use();
        let mut all = self.builtin_names();
        for b in all.iter_mut() {
            let id = b["id"].as_str().unwrap_or("").to_string();
            let by = s.drivers.iter().find(|d| d.running && (d.id == id || d.replaces.contains(&id)));
            b["replaced_by"] = by.map(|d| d.id.clone().into()).unwrap_or(Value::Null);
            b["in_use"] = if by.is_some() { false.into() } else { used.as_ref().map(|u| u.contains(&id).into()).unwrap_or(Value::Null) };
        }
        all
    }

    pub fn state_of(&self, s: &Store) -> Value {
        let why = self.why_not();
        let used = self.world.in_use();
        // in the collection is not at work: with two drivers for a device macOS takes one of them
        let in_use = |d: &Driver| used.as_ref().map(|u| d.running && u.contains(&d.id));
        // who has the device: the added driver, or one of ours it was to stand in for
        let names = self.builtin_names();
        let name = |id: &String| match s.drivers.iter().find(|d| d.id == *id) {
            Some(d) => d.name.clone(),
            None => names.iter().find(|b| b["id"] == id.as_str()).and_then(|b| b["name"].as_str()).unwrap_or(id).to_string(),
        };
        let ours = |d: &Driver| d.instead_of.iter().find(|o| d.running && used.as_ref().is_some_and(|u| u.contains(o))).map(|o| json!({"id": o, "name": name(o)}));
        let has = |d: &Driver| if in_use(d) == Some(true) { Some(json!({"id": d.id, "name": d.name})) } else { ours(d) };
        let drivers: Vec<Value> = s.drivers.iter().map(|d| json!({
            "id": d.id, "name": d.name, "version": d.version, "file": d.file, "sha256": d.sha256,
            "maker": {"anathema": d.anathema, "signer": d.signer, "copyright": d.copyright, "verified": false},
            "replaces_builtin": !d.replaces.is_empty(), "state": d.state, "reason": d.reason, "running": d.running, "in_use": in_use(d), "since": d.since,
            "instead_of": d.instead_of, "device_has": has(d),
        })).collect();
        let trial = s.drivers.iter().any(|d| d.state == store::ON_TRIAL);
        // what is on trial is gone or kept with the next start: neither is a change that needs one
        let restart = s.drivers.iter().any(|d| match d.state.as_str() {
            store::WAITING | store::REMOVING => true,
            store::KEPT => !d.running,
            store::OFF_BAD => d.running,
            _ => false,
        });
        json!({
            "v": 1, "written": now_rfc3339(), "ready": why.is_none(), "why_not": why, "restart_needed": restart,
            "this_start": if trial { "trial" } else { "normal" }, "drivers": drivers,
            "notice": s.notice, "notice_new": s.notice.is_some() && s.notice_session == s.session, "session": s.session,
            "builtin": if why.is_none() { self.builtin(s) } else { Vec::new() },
        })
    }

    fn answer(&self, s: &Store) -> Answer {
        Ok(json!({"state": self.state_of(s)}))
    }

    pub fn state(&self) -> Answer {
        self.answer(&self.load())
    }

    fn unpacked(&self) -> Result<Parts, Bad> {
        let from = self.dir.join("parts");
        let record = match parts::record(&from) {
            Ok(None) => return bad("no-parts"),
            Err(_) => return bad("parts-other"),
            Ok(Some(r)) => r,
        };
        let installed = self.installed()?;
        if parts::bare(&installed).ok().as_deref() != Some(record.collection.as_str()) {
            return bad("parts-other");
        }
        let dir = self.work_dir("parts");
        let _ = fs::remove_dir_all(&dir);
        private(&dir).map_err(internal)?;
        let p = Parts { dir, installed };
        parts::unpack(&from, &p.dir).map_err(|e| match e.downcast_ref::<std::io::Error>().map(std::io::Error::kind) {
            Some(std::io::ErrorKind::StorageFull) => Bad("disk-full", json!({})),
            _ => Bad("parts-other", json!({"detail": format!("{e:#}")})),
        })?;
        self.list_builtin(&p.dir);
        Ok(p)
    }

    /// The drivers that come with Anathema.
    fn ours(unpacked: &Path) -> Vec<(add::Kext, PathBuf)> {
        let Ok(cfg) = parts::config(unpacked) else { return Vec::new() };
        let mut all: Vec<(add::Kext, PathBuf)> = Vec::new();
        let folders = cfg.overrides.iter().map(|(_, p)| p.clone()).chain(cfg.ext.iter().cloned());
        for (id, b) in folders.flat_map(|p| add::kexts_of(&p)) {
            if id.starts_with("net.summyt.anathema.") && !all.iter().any(|(k, _)| k.id == id) {
                all.push((add::describe(&id, &b), b.path));
            }
        }
        all
    }

    /// The same for the app's list: written once per collection.
    fn list_builtin(&self, unpacked: &Path) {
        let mut all: Vec<Value> = Self::ours(unpacked).iter().map(|(k, _)| json!({"id": k.id, "name": k.name, "version": k.version})).collect();
        if all.is_empty() {
            return;
        }
        all.sort_by_key(|a| a["name"].as_str().unwrap_or("").to_lowercase());
        let _ = write_atomic(&self.dir.join("builtin.json"), &serde_json::to_vec(&all).unwrap_or_default(), 0o644);
    }

    /// The folder with the .kext of a kept or tried driver.
    fn kext_in(dir: &Path) -> Result<PathBuf, Bad> {
        let mut all = fs::read_dir(dir).map_err(internal)?.flatten().map(|e| e.path());
        all.find(|p| p.is_dir()).ok_or_else(|| internal("a driver's files are gone"))
    }

    fn kept_kexts(&self, s: &Store, without: Option<&str>) -> Result<Vec<PathBuf>, Bad> {
        s.drivers.iter().filter(|d| d.state == store::KEPT && Some(d.id.as_str()) != without).map(|d| Self::kext_in(&self.dir.join("added").join(&d.sha256))).collect()
    }

    fn collection(linked: anathema_kc::link::Output, installed: &[u8]) -> Result<Vec<u8>, Bad> {
        let list = trustcache::embedded(installed).map_err(internal)?.ok_or_else(|| Bad("parts-other", json!({"detail": "the installed collection has no list of system programs"})))?;
        let xkc = parts::complete(linked, &list).map_err(internal)?;
        if xkc.len() > MOST_COLLECTION {
            return Err(refused("too-big", 0, &[]));
        }
        Ok(xkc)
    }

    // ------------------------------------------------------------- requests

    pub fn check(&self, peer: &Peer, name: &str, sent: Files) -> Answer {
        let file = match sent.iter().next() {
            Some((p, _)) if sent.len() == 1 => p.clone(),
            _ => name.to_string(),
        };
        let (name, files) = match self.world.unpack(peer.uid, name, sent) {
            Ok(f) => f,
            Err(n) => return Ok(json!({"sha256": null, "drivers": [], "refused": {"code": n.code, "count": n.names.len(), "names": n.names}})),
        };
        let _work = self.work.lock().unwrap_or_else(|e| e.into_inner());
        let p = self.unpacked()?;
        let sha = files.digest();
        let dir = self.staged(peer.uid, &sha);
        let _ = fs::remove_dir_all(&dir);
        self.few_staged(peer.uid);
        private(&dir).map_err(internal)?;
        let kext = dir.join(&name);
        files.write(&kext).map_err(|e| if e.kind() == std::io::ErrorKind::StorageFull { Bad("disk-full", json!({})) } else { internal(e) })?;
        fs::write(dir.join("file"), file.rsplit('/').next().unwrap_or(&file)).map_err(internal)?;
        let s = self.load();
        let kexts = add::kexts_of(&kext);
        let main = kexts.first().map(|(_, b)| b.info.clone());
        let signer = main.as_ref().and_then(|_| signer_of(&files));
        let copyright = main.as_ref().and_then(|i| i.get("NSHumanReadableCopyright")).and_then(Plist::as_str).map(short);
        let role = |i: usize| if i == 0 { "main" } else { "plugin" };
        let drivers: Vec<Value> = kexts.iter().enumerate().map(|(i, (id, b))| { let k = add::describe(id, b); json!({"id": k.id, "name": k.name, "version": k.version, "role": role(i)}) }).collect();
        let mut out = json!({
            "sha256": sha, "size": files.size(), "drivers": drivers, "refused": null, "replaces": [], "instead_of": [], "warnings": ["not-from-anathema"],
            "maker": {"anathema": false, "signer": signer, "copyright": copyright, "verified": false},
        });
        match add::check(&p.dir, &self.kept_kexts(&s, None)?, &kext).map_err(|e| internal(format!("{e:#}")))? {
            Err(r) => out["refused"] = json!({"code": r.code, "count": r.count, "names": r.names}),
            Ok(f) => {
                let mut warn = vec!["not-from-anathema"];
                let has = [(f.replaces.iter().any(|r| r.older), "older-than-builtin"), (!f.replaces.is_empty(), "replaces-builtin"), (!f.private.is_empty(), "private-functions"), (!f.versions.is_empty(), "other-version")];
                warn.extend(has.iter().filter(|(h, _)| *h).map(|(_, w)| w));
                out["warnings"] = json!(warn);
                out["replaces"] = f.replaces.iter().map(|r| json!({"id": r.kext.id, "name": r.kext.name, "version": r.kext.version, "builtin": true})).collect();
                out["trial_uses_mb"] = (f.linked.xkc.len().div_ceil(1 << 20)).into();
                let (on, shared) = self.device(&p.dir, &s, &kext, &kexts);
                out["fits_this_pc"] = on.fits.into();
                out["device"] = on.name.into();
                out["instead_of"] = shared.iter().map(|k| json!({"id": k.id, "name": k.name, "version": k.version})).collect();
            }
        }
        Ok(out)
    }

    /// What the driver finds in this PC, and the drivers, ours and the kept ones, that stay, but come second for that device.
    fn device(&self, unpacked: &Path, s: &Store, kext: &Path, kexts: &[(String, Bundle)]) -> (Device, Vec<add::Kext>) {
        let mut ours = Self::ours(unpacked);
        for d in s.drivers.iter().filter(|d| d.state == store::KEPT) {
            if let Ok(p) = Self::kext_in(&self.dir.join("added").join(&d.sha256)) {
                ours.retain(|(k, _)| k.id != d.id);
                ours.push((add::Kext { id: d.id.clone(), name: d.name.clone(), version: d.version.clone() }, p));
            }
        }
        ours.retain(|(k, _)| !kexts.iter().any(|(id, _)| *id == k.id));
        let on = self.world.device(kext, &ours.iter().map(|(k, p)| (k.id.clone(), p.clone())).collect::<Vec<_>>());
        let shared = ours.into_iter().map(|(k, _)| k).filter(|k| on.shared.contains(&k.id)).collect();
        (on, shared)
    }

    fn staged(&self, uid: u32, sha: &str) -> PathBuf {
        self.work_dir("staged").join(format!("{uid}-{sha}"))
    }

    /// Anybody may ask for a check: only the last few wait for their `try`, so nobody can fill the drive with them.
    fn few_staged(&self, uid: u32) {
        let age = |p: &Path| fs::metadata(p.join("file")).and_then(|m| m.modified()).unwrap_or(SystemTime::UNIX_EPOCH);
        let all = fs::read_dir(self.work_dir("staged")).into_iter().flatten().flatten().map(|e| e.path());
        let (mut mine, others): (Vec<PathBuf>, Vec<PathBuf>) = all.partition(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with(&format!("{uid}-"))));
        mine.sort_by_key(|p| std::cmp::Reverse(age(p)));
        let old = others.into_iter().filter(|p| age(p).elapsed().is_ok_and(|a| a > CHECK_LASTS));
        for p in mine.into_iter().skip(3).chain(old) {
            let _ = fs::remove_dir_all(p);
        }
    }

    fn admin(&self, peer: &Peer) -> Result<(), Bad> {
        if peer.uid == 0 || peer.admin { Ok(()) } else { bad("not-admin") }
    }

    fn quiet(&self) -> Result<Box<dyn std::any::Any>, Bad> {
        let held = self.world.hold_boot().ok_or(Bad("busy", json!({})))?;
        if self.update_pending.exists() || self.boot().read("anathema/update-pending").map_err(no_esp)?.is_some() {
            return bad("update-waiting");
        }
        Ok(held)
    }

    pub fn try_it(&self, peer: &Peer, sha: &str, proof: &Proof, tell: &mut dyn FnMut(&str)) -> Answer {
        self.admin(peer)?;
        // the first request can be faster than the look at this start
        self.new_start()?;
        let _work = self.work.lock().unwrap_or_else(|e| e.into_inner());
        let mut s = self.load();
        if s.drivers.iter().any(|d| d.state == store::ON_TRIAL) {
            return bad("trial-running");
        }
        let dir = self.staged(peer.uid, sha);
        let fresh = fs::metadata(dir.join("file")).and_then(|m| m.modified()).ok().and_then(|t| SystemTime::now().duration_since(t).ok());
        if sha.len() != 64 || !sha.bytes().all(|c| c.is_ascii_hexdigit()) || fresh.is_none_or(|a| a > CHECK_LASTS) {
            return bad("check-first");
        }
        drop(self.quiet()?);
        // everything that can fail comes before the password: nobody types it for nothing
        tell("building");
        let p = self.unpacked()?;
        let kext = Self::kext_in(&dir)?;
        let kexts = add::kexts_of(&kext);
        let main = kexts.first().map(|(id, b)| add::describe(id, b)).ok_or_else(|| internal("the driver is gone"))?;
        let fits = match add::check(&p.dir, &self.kept_kexts(&s, None)?, &kext).map_err(|e| internal(format!("{e:#}")))? {
            Ok(f) => f,
            Err(r) => return Err(refused(r.code, r.count, &r.names)),
        };
        let base = sha256(&p.installed);
        let replaces: Vec<String> = fits.replaces.iter().map(|r| r.kext.id.clone()).collect();
        let instead_of = self.device(&p.dir, &s, &kext, &kexts).1.into_iter().map(|k| k.id).collect();
        let xkc = Self::collection(fits.linked, &p.installed)?;
        drop(p);
        self.boot().room_for(xkc.len() as u64).map_err(boot_fault)?;
        tell("password");
        self.world.password(peer, proof, &format!("Anathema wants to add the driver \"{}\" (checksum {}...) for one start on trial.", main.name, &sha[..12])).map_err(|c| Bad(c, json!({})))?;
        tell("writing");
        let _held = self.quiet()?;
        if sha256(&self.installed()?) != base {
            return bad("update-waiting");
        }
        let mut files = Files::default();
        for (path, data) in crate::files::from_folder(&kext).map_err(|n| internal(n.code))?.iter() {
            files.add(path, data.clone()).map_err(|n| internal(n.code))?;
        }
        // the bytes that were linked are the bytes that were asked for
        if files.digest() != sha {
            return bad("check-first");
        }
        let mut names: Vec<&str> = s.drivers.iter().filter(|d| d.state == store::KEPT && d.id != main.id).map(|d| d.name.as_str()).collect();
        names.insert(0, &main.name);
        let names = names.join(", ");
        let to = self.dir.join("added").join(sha);
        if !to.is_dir() {
            private(&self.dir.join("added")).map_err(internal)?;
            fs::rename(&dir, &to).map_err(internal)?;
        }
        s.drivers.retain(|d| d.state != store::WAITING && !(d.id == main.id && ![store::KEPT, store::REMOVING].contains(&d.state.as_str())));
        let info = kexts[0].1.info.get("NSHumanReadableCopyright").and_then(Plist::as_str).map(short);
        s.drivers.push(Driver {
            id: main.id, name: main.name, version: main.version, file: fs::read_to_string(to.join("file")).unwrap_or_default(), sha256: sha.into(), anathema: false,
            signer: signer_of(&files), copyright: info, replaces, instead_of, state: store::WAITING.into(), reason: None, since: now_rfc3339(), running: false,
        });
        s.trial = Some(sha256(&xkc));
        // first the memory, then the record: with the record alone a start would have a driver nobody can name
        self.save(&s)?;
        if let Err(e) = self.boot().put(TRIAL, &xkc, &base, &names) {
            // the record may be there in spite of the error: the driver is forgotten only when it surely isn't, else the
            // next start tells (Store::new_start)
            if self.boot().off(TRIAL).is_ok() {
                s.drivers.retain(|d| d.state != store::WAITING);
                s.trial = None;
                self.save(&s)?;
            }
            return Err(boot_fault(e));
        }
        self.sweep(&s);
        self.answer(&s)
    }

    pub fn keep(&self, peer: &Peer, name: &str, proof: &Proof, tell: &mut dyn FnMut(&str)) -> Answer {
        self.admin(peer)?;
        // the first request can be faster than the look at this start
        self.new_start()?;
        let _work = self.work.lock().unwrap_or_else(|e| e.into_inner());
        let mut s = self.load();
        let Some(i) = s.find(name, &[store::ON_TRIAL]) else {
            return bad(if s.find(name, &[store::WAITING, store::KEPT, store::TRIAL_OVER, store::TRIAL_FAILED]).is_some() { "not-in-trial" } else { "unknown-driver" });
        };
        tell("password");
        self.world.password(peer, proof, &format!("Anathema wants to keep the driver \"{}\" for every start.", s.drivers[i].name)).map_err(|c| Bad(c, json!({})))?;
        tell("writing");
        let _held = self.quiet()?;
        let r = self.boot().record(TRIAL).map_err(no_esp)?;
        if r.map(|r| r.sha256) != s.trial || s.trial.is_none() {
            return bad("not-in-trial");
        }
        self.boot().keep_trial().map_err(internal)?;
        s.keep(&now_rfc3339());
        self.save(&s)?;
        self.sweep(&s);
        self.answer(&s)
    }

    pub fn cancel(&self, peer: &Peer) -> Answer {
        self.admin(peer)?;
        // the first request can be faster than the look at this start
        self.new_start()?;
        let _work = self.work.lock().unwrap_or_else(|e| e.into_inner());
        let mut s = self.load();
        if !s.drivers.iter().any(|d| d.state == store::WAITING) {
            return bad("unknown-driver");
        }
        let _held = self.world.hold_boot().ok_or(Bad("busy", json!({})))?;
        self.boot().off(TRIAL).map_err(no_esp)?;
        self.boot().tidy().map_err(no_esp)?;
        s.drivers.retain(|d| d.state != store::WAITING);
        s.trial = None;
        self.save(&s)?;
        self.sweep(&s);
        self.answer(&s)
    }

    pub fn remove(&self, peer: &Peer, name: &str, proof: &Proof, tell: &mut dyn FnMut(&str)) -> Answer {
        self.admin(peer)?;
        self.new_start()?;
        if self.load().find(name, &[store::WAITING]).is_some() {
            return self.cancel(peer);
        }
        let _work = self.work.lock().unwrap_or_else(|e| e.into_inner());
        let mut s = self.load();
        let Some(i) = s.find(name, &[store::ON_TRIAL, store::KEPT, store::TRIAL_OVER, store::TRIAL_FAILED, store::OFF_UPDATE, store::OFF_BAD]) else {
            return bad("unknown-driver");
        };
        let (id, was) = (s.drivers[i].id.clone(), s.drivers[i].state.clone());
        if was != store::ON_TRIAL && was != store::KEPT {
            s.drivers.remove(i);
            self.save(&s)?;
            self.sweep(&s);
            return self.answer(&s);
        }
        // the collection without it, before anybody types a password. With none left there is nothing to join.
        let rest = if was == store::KEPT { self.kept_kexts(&s, Some(&id))? } else { Vec::new() };
        let mut new = None;
        if !rest.is_empty() {
            tell("building");
            let p = self.unpacked()?;
            match add::join(&p.dir, &rest).map_err(|e| internal(format!("{e:#}")))? {
                Ok(l) => {
                    let xkc = Self::collection(l, &p.installed)?;
                    self.boot().room_for(xkc.len() as u64).map_err(boot_fault)?;
                    new = Some((xkc, sha256(&p.installed)));
                }
                Err((_, r)) => return Err(refused(r.code, r.count, &r.names)),
            }
        }
        tell("password");
        self.world.password(peer, proof, &format!("Anathema wants to remove the driver \"{}\".", s.drivers[i].name)).map_err(|c| Bad(c, json!({})))?;
        tell("writing");
        let _held = self.quiet()?;
        if let Some((_, base)) = &new {
            if sha256(&self.installed()?) != *base {
                return bad("update-waiting");
            }
        }
        let runs = s.drivers[i].running;
        let since = std::mem::replace(&mut s.drivers[i].since, now_rfc3339());
        s.drivers[i].state = store::REMOVING.into();
        self.save(&s)?;
        if was == store::KEPT {
            let done = match &new {
                Some((xkc, base)) => {
                    let names: Vec<&str> = s.drivers.iter().filter(|d| d.state == store::KEPT).map(|d| d.name.as_str()).collect();
                    self.boot().put(KEPT, xkc, base, &names.join(", ")).map_err(boot_fault)
                }
                None => self.boot().off(KEPT).map_err(no_esp),
            };
            if let Err(e) = done {
                // The next start still has it: it is kept, and "remove" can be asked for again. If the record can't be
                // read, or is the new one in spite of the error, the next start decides (Store::new_start).
                if s.kept.is_some() && self.boot().record(KEPT).ok().flatten().map(|r| r.sha256) == s.kept {
                    s.drivers[i].state = was;
                    s.drivers[i].since = since;
                    self.save(&s)?;
                }
                return Err(e);
            }
            s.kept = new.as_ref().map(|(xkc, _)| sha256(xkc));
        }
        self.boot().tidy().map_err(no_esp)?;
        if !runs {
            s.drivers.remove(i);
        }
        self.save(&s)?;
        self.sweep(&s);
        self.answer(&s)
    }

    /// Plain text for a bug report: nothing that says who or where somebody is.
    pub fn report(&self, peer: &Peer) -> Answer {
        self.admin(peer)?;
        let state = self.state_of(&self.load());
        let mut t = String::from("Anathema driver report\n");
        for k in ["ready", "why_not", "this_start", "restart_needed"] {
            t += &format!("{k}: {}\n", state[k]);
        }
        for d in state["drivers"].as_array().into_iter().flatten() {
            t += &format!("driver: {} {} {} state {} reason {} running {} in use {} instead of {} device has {} sha256 {}\n", d["name"], d["id"], d["version"], d["state"], d["reason"], d["running"], d["in_use"], d["instead_of"], d["device_has"], d["sha256"]);
        }
        for d in state["builtin"].as_array().into_iter().flatten() {
            t += &format!("built in: {} {} in use {} replaced by {}\n", d["name"], d["version"], d["in_use"], d["replaced_by"]);
        }
        let boot = self.boot();
        for p in [TRIAL, KEPT] {
            match boot.record(p) {
                Ok(Some(r)) => t += &format!("{p}: {} {} made for {} failed starts {}\n", r.file, &r.sha256[..16], &r.base[..16], r.tries),
                Ok(None) => t += &format!("{p}: off\n"),
                Err(e) => t += &format!("{p}: {e}\n"),
            }
        }
        Ok(json!({"text": t}))
    }

    // ------------------------------------------------------------- the start

    /// Once per start, before any request. True: somebody has to call [`Engine::good_start`] when macOS is up.
    pub fn new_start(&self) -> Result<bool, Bad> {
        let _work = self.work.lock().unwrap_or_else(|e| e.into_inner());
        let mut s = self.load();
        let session = self.world.session();
        let args = self.world.boot_args();
        let with = added::started_with(&args);
        if s.session == session && !session.is_empty() {
            return Ok(with.is_some());
        }
        let _ = fs::remove_dir_all(self.work_dir("staged"));
        let boot = self.boot();
        let installed = self.installed()?;
        let base = sha256(&installed);
        let now = now_rfc3339();
        let todo = s.new_start(&Start {
            session: &session, now: &now, with, base: &base, ended_well: self.ended_well(&s.session.clone()),
            trial: boot.record(TRIAL).map_err(no_esp)?, kept: boot.record(KEPT).map_err(no_esp)?,
        });
        if todo != Default::default() {
            // not "quiet": a system update that waits for its restart has nothing to do with these files
            let _held = self.world.hold_boot().ok_or(Bad("busy", json!({})))?;
            if todo.trial_off {
                boot.off(TRIAL).map_err(no_esp)?;
            }
            if todo.kept_off {
                boot.off(KEPT).map_err(no_esp)?;
            }
            if todo.join_again {
                self.join_again(&mut s, &now)?;
            }
            boot.tidy().map_err(no_esp)?;
        }
        if !self.dir.join("builtin.json").exists() || todo.join_again {
            let _ = self.unpacked();
        }
        self.save(&s)?;
        self.sweep(&s);
        Ok(with.is_some())
    }

    /// An update brought another xkc.bin: with its parts the kept drivers go into the new one, or they are out.
    fn join_again(&self, s: &mut Store, now: &str) -> Result<(), Bad> {
        let first = s.drivers.iter().find(|d| d.state == store::KEPT).cloned();
        let joined = self.unpacked().and_then(|p| match add::join(&p.dir, &self.kept_kexts(s, None)?).map_err(|e| internal(format!("{e:#}")))? {
            Ok(l) => Ok((Self::collection(l, &p.installed)?, sha256(&p.installed))),
            Err((_, r)) => Err(refused(r.code, r.count, &r.names)),
        });
        let names: Vec<&str> = s.drivers.iter().filter(|d| d.state == store::KEPT).map(|d| d.name.as_str()).collect();
        let why = match joined {
            Ok((xkc, base)) => match self.boot().put(KEPT, &xkc, &base, &names.join(", ")) {
                Ok(()) => {
                    s.kept = Some(sha256(&xkc));
                    if let Some(d) = first {
                        s.say("rejoined", &d, now);
                    }
                    return Ok(());
                }
                Err(Fault::NoRoom { .. }) => "no-room".to_string(),
                Err(e) => return Err(boot_fault(e)),
            },
            Err(Bad("refused", v)) => v["refused"]["code"].as_str().unwrap_or("parts-other").to_string(),
            Err(Bad(code, _)) => code.to_string(),
        };
        self.boot().off(KEPT).map_err(no_esp)?;
        s.kept = None;
        for (code, d) in s.kept_become(store::OFF_UPDATE, Some(&why), now) {
            s.say(code, &d, now);
        }
        Ok(())
    }

    /// The start `session` was ended in order (launchd told the service), or lasted long enough.
    fn ended_well(&self, session: &str) -> bool {
        fs::read_to_string(self.dir.join("ended")).is_ok_and(|e| e == session)
    }

    /// `well`: this start ends in order now, or has lasted long. Else it goes on, and nobody knows yet.
    pub fn end(&self, well: bool) {
        let at = self.dir.join("ended");
        let r = if well { write_atomic(&at, self.world.session().as_bytes(), 0o600) } else { Ok(drop(fs::remove_file(&at))) };
        if let Err(e) = r {
            eprintln!("the end of this start was not noted: {e}");
        }
    }

    /// macOS is up and stays up.
    pub fn good_start(&self) -> Result<(), Bad> {
        let _work = self.work.lock().unwrap_or_else(|e| e.into_inner());
        let mut s = self.load();
        let _held = self.world.hold_boot().ok_or(Bad("busy", json!({})))?;
        self.boot().good_start().map_err(no_esp)?;
        s.good = true;
        self.save(&s)
    }

    /// Files of drivers nobody lists any more.
    fn sweep(&self, s: &Store) {
        let used = s.folders();
        for e in fs::read_dir(self.dir.join("added")).into_iter().flatten().flatten() {
            if !used.iter().any(|u| e.file_name().to_str() == Some(u)) {
                let _ = fs::remove_dir_all(e.path());
            }
        }
    }
}

fn refused(code: &str, count: usize, names: &[String]) -> Bad {
    Bad("refused", json!({"refused": {"code": code, "count": count, "names": names}}))
}

fn short(s: &str) -> String {
    s.chars().filter(|c| !c.is_control()).take(200).collect()
}

/// The name in a Developer ID signature, as the file has it: a text, not a proof.
fn signer_of(files: &Files) -> Option<String> {
    let mark = b"Developer ID Application: ";
    let (_, d) = files.iter().find(|(p, d)| p.starts_with("Contents/MacOS/") && d.windows(mark.len()).any(|w| w == mark))?;
    let at = d.windows(mark.len()).position(|w| w == mark)?;
    let name: Vec<u8> = d[at..].iter().copied().take(160).take_while(|c| !c.is_ascii_control() && *c != 0).collect();
    let name = String::from_utf8_lossy(&name).into_owned();
    // the certificate's next field starts right behind the team
    Some(short(name.find(')').map_or(name.as_str(), |i| &name[..=i])))
}

pub fn private(dir: &Path) -> std::io::Result<()> {
    let mut b = fs::DirBuilder::new();
    b.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
    b.create(dir)
}
