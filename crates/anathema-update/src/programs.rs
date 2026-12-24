//! Updates that replace system programs. A program counts as part of the system only while its cdhash is on the list in
//! the kext collection, and the list is read at boot. Volume and boot partition cannot change at the same moment, so a
//! program on the disk is on the list at every step in between:
//!
//! 1. `plan` (while installing): the update's collection gets this Mac's list plus the new programs' hashes. The programs
//!    are only laid aside. If this collection does not start, the loader puts the earlier one back and nothing happened.
//! 2. After it started once: the earlier collection, which the loader can still go back to, gets the same list. Only
//!    then the programs are replaced, one rename each. Cut short, the next start goes on; if it cannot, it goes back.
//! 3. The replaced programs' hashes stay, marked [`LAST_UPDATE`], so that this update can be undone. The next update
//!    takes out whichever side is not on the disk any more. So the list never holds more than two versions.
//!
//! A program keeps its keychain items only if it is on the list and has the same signing identifier and designated
//! requirement as before. An update that would break that for any program is refused with the program's name.

use crate::macho::{self, CdHash, Signed};
use crate::state::{log_line, write_atomic};
use crate::trustlist::{self, List, KINDS, LAST_UPDATE};
use crate::updater::{copy_checked, exists, fe, open_fs, private_dir, remove_if, whole, Updater, KEXT_COLLECTION, PENDING};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{Cursor, Read, Write};
use std::path::{Path, PathBuf};

pub const INDEX: &str = "programs.json";
const PROGRAMS_MAX: usize = 4096;
/// Where listed programs live. /System/Volumes is other volumes and this one again, but for the cryptexes.
const PLACES: [&str; 7] =
    ["/bin", "/sbin", "/usr", "/System", "/Applications", "/Library/Apple", "/System/Volumes/Preboot/Cryptexes"];
const PREV: &str = "anathema/xkc.bin.prev";
/// the earlier collection with the new list, until it takes the place of `PREV`
const PREV_LISTED: &str = "anathema/xkc.bin.prev.new";

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Index {
    format: u32,
    programs: Vec<Named>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Named {
    path: String,
    file: String,
    cdhash: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum Stage {
    /// installed, not started yet
    Waiting,
    /// it started: the programs may be replaced
    Started,
    /// some may be new, some old
    GoingBack,
    /// finished, the update's programs are on the disk
    New,
    /// finished, the earlier programs are on the disk
    Old,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Program {
    path: String,
    file: String,
    old: Vec<String>,
    new: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Record {
    version: String,
    stage: Stage,
    programs: Vec<Program>,
}

/// What an update does to the list, before anything is written.
pub(crate) struct Plan {
    pub list: List,
    record: Record,
}

fn hex(h: &[u8]) -> String {
    h.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(s: &str) -> Option<CdHash> {
    let b: Option<Vec<u8>> = (0..s.len() / 2).map(|i| u8::from_str_radix(s.get(2 * i..2 * i + 2)?, 16).ok()).collect();
    b.filter(|_| s.len() == 40)?.try_into().ok()
}

fn hashes(v: &[String]) -> Vec<CdHash> {
    v.iter().filter_map(|h| unhex(h)).collect()
}

fn signed(p: &Path) -> Option<Signed> {
    macho::read(&mut fs::File::open(p).ok()?, false)
}

fn path_ok(p: &str) -> bool {
    PLACES.iter().any(|d| p.strip_prefix(d).is_some_and(|r| r.starts_with('/')))
        && (!p.starts_with("/System/Volumes/") || p.starts_with("/System/Volumes/Preboot/Cryptexes/"))
        && p.split('/').skip(1).all(|c| !c.is_empty() && c != "." && c != "..")
        && !p.chars().any(char::is_control)
}

fn sync_dir(p: &Path) -> Result<(), String> {
    fs::File::open(p).and_then(|d| d.sync_all()).map_err(|e| format!("{}: {e}", p.display()))
}

/// Whether `new` can take the place of `old` and still get at what `old` saved in the keychain.
fn fits(old: &Signed, new: &Signed) -> Result<(), &'static str> {
    if !new.verified || !new.adhoc || new.cms || new.slices != 1 {
        return Err("the new one is not a whole program of ours");
    }
    if old.ident != new.ident {
        return Err("the new one has another signing identifier, so its saved passwords would be lost");
    }
    if old.requirement.is_none() || old.requirement != new.requirement {
        return Err("the new one has another designated requirement, so its saved passwords would be lost");
    }
    Ok(())
}

/// For a release: the tar with every file under `new` (laid out as on the volume), checked against the tree of the
/// version before, `old`, as the helper will check it against the Mac. Returns the paths.
pub fn pack(new: &Path, old: &Path, out: &Path) -> Result<Vec<String>, String> {
    let (mut dirs, mut paths) = (vec![String::new()], Vec::new());
    while let Some(d) = dirs.pop() {
        for e in fs::read_dir(new.join(d.trim_start_matches('/'))).map_err(fe)? {
            let e = e.map_err(fe)?;
            let p = format!("{d}/{}", e.file_name().to_str().ok_or("a name is not text")?);
            match e.file_type().map_err(fe)? {
                t if t.is_dir() => dirs.push(p),
                t if t.is_file() && path_ok(&p) => paths.push(p),
                _ => return Err(format!("{p} is not a system program")),
            }
        }
    }
    paths.sort();
    if paths.is_empty() {
        return Err("no programs".into());
    }
    let (mut index, mut files, mut watched) = (Vec::new(), Vec::new(), BTreeSet::new());
    for p in &paths {
        let why = |w: &str| format!("{p}: {w}");
        let data = fs::read(new.join(&p[1..])).map_err(fe)?;
        let was = signed(&old.join(&p[1..])).ok_or_else(|| why("not in the version before, or not signed there"))?;
        let now = macho::read(&mut Cursor::new(&data), true).ok_or_else(|| why("the new one is not signed"))?;
        fits(&was, &now).map_err(why)?;
        watched.extend(was.hashes.iter().map(|(h, _)| *h).filter(|h| !now.has(h)));
        index.push(serde_json::json!({"path": p, "file": files.len().to_string(), "cdhash": hex(&now.hashes[0].0)}));
        files.push(data);
    }
    if let Some(p) = also_at(old, &watched, &paths.iter().map(String::as_str).collect()) {
        return Err(format!("{p} is the same program as one that is replaced, so it has to be in the update too"));
    }
    let mut tar = tar::Builder::new(fs::File::create(out).map_err(fe)?);
    let index = serde_json::to_vec(&serde_json::json!({"format": 1, "programs": index})).map_err(fe)?;
    for (name, data) in std::iter::once((INDEX.to_string(), &index)).chain(files.iter().enumerate().map(|(i, d)| (i.to_string(), d))) {
        let mut h = tar::Header::new_gnu();
        h.set_size(data.len() as u64);
        h.set_mode(0o644);
        h.set_cksum();
        tar.append_data(&mut h, name, &data[..]).map_err(fe)?;
    }
    tar.into_inner().and_then(|f| f.sync_all()).map_err(fe)?;
    Ok(paths)
}

/// The programs in the update's tar: their index, and each file by name.
fn unpack(tar: &Path) -> Result<Vec<(Named, Vec<u8>)>, String> {
    let mut files: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    for e in tar::Archive::new(fs::File::open(tar).map_err(fe)?).entries().map_err(fe)? {
        let mut e = e.map_err(fe)?;
        let name = String::from_utf8(e.path_bytes().into_owned()).map_err(fe)?;
        let mut data = Vec::new();
        if e.header().entry_type() != tar::EntryType::Regular || name.contains('/') || files.len() > PROGRAMS_MAX {
            return Err(format!("{name:?} is not allowed among the programs"));
        }
        e.read_to_end(&mut data).map_err(fe)?;
        if files.insert(name.clone(), data).is_some() {
            return Err(format!("{name:?} is there twice"));
        }
    }
    let index = files.remove(INDEX).ok_or("the programs have no index")?;
    let index: Index = serde_json::from_slice(&index).map_err(fe)?;
    if index.format != 1 || index.programs.is_empty() || index.programs.len() != files.len() {
        return Err("the index of the programs does not fit them".into());
    }
    let mut paths = BTreeSet::new();
    let mut out = Vec::new();
    for p in index.programs {
        if !path_ok(&p.path) || !paths.insert(p.path.clone()) {
            return Err(format!("{} is not the place of a system program, or there twice", p.path));
        }
        let data = files.remove(&p.file).ok_or_else(|| format!("{} is missing", p.file))?;
        out.push((p, data));
    }
    Ok(out)
}

impl Updater<'_> {
    fn record_path(&self, name: &str) -> PathBuf {
        self.paths.programs().join(name)
    }

    /// None: there is none. A damaged one is an error, never "none".
    fn record(&self, name: &str) -> Result<Option<Record>, String> {
        match fs::read(self.record_path(name)) {
            Ok(b) => serde_json::from_slice(&b).map(Some).map_err(|e| format!("{name}: {e}")),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(format!("{name}: {e}")),
        }
    }

    fn save(&self, name: &str, r: &Record) -> Result<(), String> {
        (self.before_write)();
        write_atomic(&self.record_path(name), &serde_json::to_vec_pretty(r).map_err(fe)?, 0o600).map_err(fe)?;
        sync_dir(&self.paths.programs())
    }

    fn drop_next(&self) -> Result<(), String> {
        // a copy of a collection that a power cut left there
        let fs = open_fs(self.esp)?;
        remove_if(&fs.root_dir(), PREV_LISTED)?;
        fs.unmount().map_err(fe)?;
        (self.before_write)();
        match fs::remove_file(self.record_path("next.json")) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(fe(e)),
            _ => sync_dir(&self.paths.programs())?,
        }
        self.tidy();
        Ok(())
    }

    /// Program files no record speaks of any more.
    fn tidy(&self) {
        let (Ok(last), Ok(next)) = (self.record("last.json"), self.record("next.json")) else { return };
        let used: Vec<String> = [last, next].into_iter().flatten().map(|r| r.version).collect();
        for e in fs::read_dir(self.paths.programs()).into_iter().flatten().flatten() {
            if e.file_type().is_ok_and(|t| t.is_dir()) && !used.iter().any(|v| e.file_name().to_str() == Some(v)) {
                (self.before_write)();
                let _ = fs::remove_dir_all(e.path());
            }
        }
    }

    /// Works out the list for an update, and refuses it with a program's name when a program would lose its place on the
    /// list or its keychain items. Changes nothing but the root-only folder. `tar`: the update's programs, if it has any.
    /// None: the list stays as it is.
    pub(crate) fn plan(&self, version: &str, tar: Option<&Path>, installed: &[u8]) -> Result<Option<Plan>, String> {
        let Some(mut list) = trustlist::read(installed) else {
            return if tar.is_some() { Err("this Mac has no whole list of system programs".into()) } else { Ok(None) };
        };
        let marked = list.entries.values().any(|(_, f)| f & LAST_UPDATE != 0);
        if tar.is_none() && !marked {
            return Ok(None);
        }

        // the last update's other side goes, whatever this update brings
        let (mut stay, mut gone) = (BTreeSet::new(), BTreeSet::new());
        if marked {
            let last = self.record("last.json")?.ok_or("the record of the last update's programs is missing")?;
            for p in &last.programs {
                let (here, other) = match last.stage {
                    Stage::New => (hashes(&p.new), hashes(&p.old)),
                    Stage::Old => (hashes(&p.old), hashes(&p.new)),
                    _ => return Err("the last update's programs are not finished".into()),
                };
                if !signed(&self.paths.system(&p.path)).is_some_and(|s| here.iter().all(|h| s.has(h))) {
                    return Err(format!("{} is not the program the last update left there", p.path));
                }
                stay.extend(here);
                gone.extend(other);
            }
            gone.retain(|h| !stay.contains(h) && list.entries.get(h).is_some_and(|(_, f)| f & LAST_UPDATE != 0));
            if list.entries.iter().any(|(h, (_, f))| f & LAST_UPDATE != 0 && !stay.contains(h) && !gone.contains(h)) {
                return Err("the record of the last update's programs does not fit the list".into());
            }
        }
        list.entries.values_mut().for_each(|e| e.1 &= !LAST_UPDATE);

        let mut record = Record { version: version.into(), stage: Stage::Waiting, programs: Vec::new() };
        let mut watched = gone.clone();
        let mut added = BTreeMap::new();
        let dir = self.paths.programs().join(version);
        let _ = fs::remove_dir_all(&dir);
        for (p, data) in tar.map(unpack).transpose()?.unwrap_or_default() {
            let at = self.paths.system(&p.path);
            let why = |w: &str| format!("{}: {w}", p.path);
            let md = fs::symlink_metadata(&at).map_err(|_| why("not on this Mac"))?;
            if !md.is_file() || fs::canonicalize(&at).ok() != fs::canonicalize(self.paths.system("/")).ok().map(|r| r.join(&p.path[1..])) {
                return Err(why("not a plain file"));
            }
            #[cfg(unix)]
            if std::os::unix::fs::MetadataExt::nlink(&md) != 1 {
                return Err(why("the same file has another name too, which would stay behind"));
            }
            let old = signed(&at).ok_or_else(|| why("not signed"))?;
            let new = macho::read(&mut Cursor::new(&data), true).ok_or_else(|| why("the new one is not signed"))?;
            if !unhex(&p.cdhash).is_some_and(|h| new.has(&h)) {
                return Err(why("the new one has another cdhash than the update says"));
            }
            let listed: Vec<CdHash> = old.hashes.iter().map(|(h, _)| *h).filter(|h| list.has(h) && !gone.contains(h)).collect();
            if listed.is_empty() {
                return Err(why("not on this Mac's list of system programs"));
            }
            fits(&old, &new).map_err(why)?;
            if new.hashes == old.hashes {
                continue;
            }
            let kind = list.entries[&listed[0]].1 & KINDS;
            for (h, t) in &new.hashes {
                added.insert(*h, (*t, kind | LAST_UPDATE));
            }
            watched.extend(&listed);
            record.programs.push(Program {
                file: record.programs.len().to_string(),
                old: listed.iter().map(|h| hex(h)).collect(),
                new: new.hashes.iter().map(|(h, _)| hex(h)).collect(),
                path: p.path,
            });
            private_dir(&dir.join("new")).map_err(fe)?;
            self.write_synced(&dir.join("new").join(&record.programs.last().unwrap().file), &data)?;
        }
        list.entries.retain(|h, _| !gone.contains(h));
        for p in &record.programs {
            for h in hashes(&p.old) {
                list.entries.get_mut(&h).unwrap().1 |= LAST_UPDATE;
            }
        }
        for (h, e) in added {
            let was = list.entries.entry(h).or_insert(e);
            was.1 |= LAST_UPDATE;
            watched.remove(&h);
        }
        let replaced: BTreeSet<&str> = record.programs.iter().map(|p| p.path.as_str()).collect();
        if let Some(p) = also_at(&self.paths.system("/"), &watched, &replaced) {
            return Err(format!("{p} is the same program as one that is replaced, and would stay behind without a place on the list"));
        }
        // the earlier collection has to take the list too
        trustlist::put(&mut installed.to_vec(), &list)?;
        Ok(Some(Plan { list, record }))
    }

    fn write_synced(&self, p: &Path, data: &[u8]) -> Result<(), String> {
        (self.before_write)();
        let w = || -> std::io::Result<()> {
            let _ = fs::remove_file(p);
            let mut f = fs::OpenOptions::new().write(true).create_new(true).open(p)?;
            f.write_all(data)?;
            f.sync_all()
        };
        w().map_err(|e| format!("{}: {e}", p.display()))?;
        sync_dir(p.parent().unwrap())
    }

    /// Before the first write to the boot partition: what to do once this update has started.
    pub(crate) fn begin(&self, plan: &Plan) -> Result<(), String> {
        private_dir(&self.paths.programs()).map_err(fe)?;
        self.save("next.json", &plan.record)
    }

    /// The update `version` started.
    pub(crate) fn programs_started(&self, version: &str) -> Result<(), String> {
        match self.record("next.json")? {
            Some(r) if r.version == version && r.stage == Stage::Waiting => self.save("next.json", &Record { stage: Stage::Started, ..r }),
            _ => Ok(()),
        }
    }

    /// The update `version` is undone, by the loader or by the user: its programs go back too.
    pub(crate) fn programs_undone(&self, version: &str) -> Result<(), String> {
        for name in ["next.json", "last.json"] {
            if let Some(r) = self.record(name)?.filter(|r| r.version == version && matches!(r.stage, Stage::Started | Stage::New)) {
                self.save(name, &Record { stage: Stage::GoingBack, ..r })?;
            }
        }
        Ok(())
    }

    /// The user undoes `version` and its programs are back: the earlier collection, about to be the one in use, loses the
    /// undone programs' hashes. Everything on the disk is on both lists, so there is no moment without.
    pub(crate) fn forget_undone(&self, version: &str) -> Result<(), String> {
        let Some(r) = self.record("last.json")?.filter(|r| r.version == version && r.stage == Stage::Old) else { return Ok(()) };
        let stay: BTreeSet<CdHash> = r.programs.iter().flat_map(|p| hashes(&p.old)).collect();
        let undone: Vec<CdHash> = r.programs.iter().flat_map(|p| hashes(&p.new)).filter(|h| !stay.contains(h)).collect();
        let mut list = {
            let fs = open_fs(self.esp)?;
            let root = fs.root_dir();
            // an undo that was cut short after this: the collection is in place already
            if whole(&root, KEXT_COLLECTION).and_then(|b| trustlist::read(&b)).is_some_and(|l| !undone.iter().any(|h| l.has(h))) {
                return Ok(());
            }
            // cut short in `earlier_gets`, PREV may be torn, with the finished copy beside it
            [PREV, PREV_LISTED].iter().find_map(|p| whole(&root, p).and_then(|b| trustlist::read(&b)))
                .ok_or("the earlier kext collection is damaged")?
        };
        for p in &r.programs {
            // one that something else changed keeps what it has
            if !signed(&self.paths.system(&p.path)).is_some_and(|s| hashes(&p.old).iter().all(|h| s.has(h))) {
                return Ok(());
            }
        }
        for h in &undone {
            list.entries.remove(h);
        }
        list.entries.values_mut().for_each(|e| e.1 &= !LAST_UPDATE);
        self.earlier_gets(&list)
    }

    /// Finishes what a power cut or a restart left to do. Safe to call at any time, and again.
    pub(crate) fn settle_programs(&self) -> Result<(), String> {
        if let Some(r) = self.record("last.json")?.filter(|r| r.stage == Stage::GoingBack) {
            self.go_back(&r)?;
            self.save("last.json", &Record { stage: Stage::Old, ..r })?;
        }
        let Some(r) = self.record("next.json")? else { return Ok(()) };
        let list = {
            let fs = open_fs(self.esp)?;
            let root = fs.root_dir();
            // not started yet, or the loader is still counting
            if exists(&root, PENDING)? {
                return Ok(());
            }
            let mut kc = Vec::new();
            root.open_file(KEXT_COLLECTION).map_err(fe)?.read_to_end(&mut kc).map_err(fe)?;
            trustlist::read(&kc).ok_or("the installed list of system programs is not whole")?
        };
        let both = r.programs.iter().all(|p| hashes(&p.old).iter().chain(&hashes(&p.new)).all(|h| list.has(h)));
        match r.stage {
            Stage::Started if both => {
                self.earlier_gets(&list)?;
                let done = match self.go_forward(&r) {
                    Ok(()) => Record { stage: Stage::New, ..r },
                    Err(e) => {
                        log_line(&self.paths, &format!("programs of {}: {e}, going back", r.version));
                        self.save("next.json", &Record { stage: Stage::GoingBack, ..r.clone() })?;
                        self.go_back(&r)?;
                        Record { stage: Stage::Old, ..r }
                    }
                };
                self.save("last.json", &done)?;
            }
            Stage::GoingBack => {
                self.go_back(&r)?;
                // else the loader went back to a collection from before this update's list
                if both {
                    self.save("last.json", &Record { stage: Stage::Old, ..r })?;
                }
            }
            // never installed whole: its programs were not touched
            _ => log_line(&self.paths, &format!("programs of {}: not used, the list does not have them", r.version)),
        }
        self.drop_next()
    }

    /// The update that has started, but whose programs are not all in place yet.
    pub(crate) fn programs_waiting(&self) -> Option<String> {
        self.record("next.json").ok().flatten().filter(|r| r.stage == Stage::Started).map(|r| r.version)
    }

    /// Whether the update `version` left its programs where they were although it was installed.
    pub(crate) fn programs_kept_back(&self, version: &str) -> bool {
        self.record("last.json").ok().flatten().is_some_and(|r| r.version == version && r.stage == Stage::Old && !r.programs.is_empty())
    }

    /// The loader may go back to the earlier collection at any start from now on, so that one needs the list too.
    fn earlier_gets(&self, list: &List) -> Result<(), String> {
        let fs = open_fs(self.esp)?;
        let root = fs.root_dir();
        let load = |p: &str| whole(&root, p);
        let has = |b: &Option<Vec<u8>>| b.as_ref().and_then(|b| trustlist::read(b));
        let prev = load(PREV);
        if has(&prev).as_ref() != Some(list) {
            if let (Some(mut kc), true) = (prev.clone(), has(&prev).is_some()) {
                trustlist::put(&mut kc, list)?;
                remove_if(&root, PREV_LISTED)?;
                let mut f = root.create_file(PREV_LISTED).map_err(fe)?;
                f.write_all(&kc).map_err(fe)?;
                f.flush().map_err(fe)?;
                drop(f);
                if load(PREV_LISTED).as_ref() != Some(&kc) {
                    return Err(format!("{PREV_LISTED} did not read back correctly"));
                }
            }
            // PREV is only taken away once the copy is whole, so a copy beside a broken or missing one is good
            if has(&load(PREV_LISTED)).as_ref() == Some(list) {
                copy_checked(&root, PREV_LISTED, PREV)?;
            }
        }
        remove_if(&root, PREV_LISTED)?;
        drop(root);
        fs.unmount().map_err(fe)?;
        // and really on the disk before a program changes
        self.esp.settle()
    }

    fn go_forward(&self, r: &Record) -> Result<(), String> {
        let dir = self.paths.programs().join(&r.version);
        let mut todo = Vec::new();
        for p in &r.programs {
            let at = self.paths.system(&p.path);
            let s = signed(&at).ok_or_else(|| format!("{} cannot be read", p.path))?;
            if hashes(&p.new).iter().all(|h| s.has(h)) {
                continue;
            }
            if !hashes(&p.old).iter().all(|h| s.has(h)) {
                return Err(format!("{} was changed by something else", p.path));
            }
            // all copies first, so that a full disk is noticed before the first change
            private_dir(&dir.join("old")).map_err(fe)?;
            self.write_synced(&dir.join("old").join(&p.file), &fs::read(&at).map_err(fe)?)?;
            todo.push((self.lay_beside(&at, &dir.join("new").join(&p.file), &p.new)?, at));
        }
        self.swap_in(todo)
    }

    fn go_back(&self, r: &Record) -> Result<(), String> {
        let dir = self.paths.programs().join(&r.version);
        let mut todo = Vec::new();
        for p in &r.programs {
            let at = self.paths.system(&p.path);
            if signed(&at).is_some_and(|s| hashes(&p.new).iter().all(|h| s.has(h))) {
                todo.push((self.lay_beside(&at, &dir.join("old").join(&p.file), &p.old)?, at));
            } else {
                // the old one, or something this update did not put there
                let _ = fs::remove_file(beside(&at));
            }
        }
        self.swap_in(todo)
    }

    /// A copy of `from` next to `at`, ready to take its place: checked, on the disk, with the owner and mode `at` has.
    fn lay_beside(&self, at: &Path, from: &Path, want: &[String]) -> Result<PathBuf, String> {
        let data = fs::read(from).map_err(|e| format!("{}: {e}", from.display()))?;
        if !macho::read(&mut Cursor::new(&data), true).is_some_and(|s| s.verified && hashes(want).iter().all(|h| s.has(h))) {
            return Err(format!("{} is damaged", from.display()));
        }
        let tmp = beside(at);
        self.write_synced(&tmp, &data)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::{chown, MetadataExt};
            let md = fs::metadata(at).map_err(fe)?;
            let now = fs::metadata(&tmp).map_err(fe)?;
            if (now.uid(), now.gid()) != (md.uid(), md.gid()) {
                chown(&tmp, Some(md.uid()), Some(md.gid())).map_err(fe)?;
            }
            fs::set_permissions(&tmp, md.permissions()).map_err(fe)?;
            fs::File::open(&tmp).and_then(|f| f.sync_all()).map_err(fe)?;
        }
        Ok(tmp)
    }

    fn swap_in(&self, todo: Vec<(PathBuf, PathBuf)>) -> Result<(), String> {
        for (tmp, at) in todo {
            (self.before_write)();
            // never written in place: the running copy keeps its file
            fs::rename(&tmp, &at).map_err(|e| format!("{}: {e}", at.display()))?;
            sync_dir(at.parent().unwrap())?;
        }
        Ok(())
    }
}

/// A program outside `replaced` with one of these hashes. Only signatures are read, and only of executable files.
fn also_at(root: &Path, watched: &BTreeSet<CdHash>, replaced: &BTreeSet<&str>) -> Option<String> {
    if watched.is_empty() {
        return None;
    }
    let mut dirs: Vec<String> = PLACES.iter().map(|p| p.to_string()).collect();
    while let Some(d) = dirs.pop() {
        for e in fs::read_dir(root.join(&d[1..])).into_iter().flatten().flatten() {
            let (Ok(t), Some(name)) = (e.file_type(), e.file_name().to_str().map(String::from)) else { continue };
            let p = format!("{d}/{name}");
            if t.is_dir() {
                if p != "/System/Volumes" {
                    dirs.push(p);
                }
            } else if t.is_file() && !replaced.contains(p.as_str()) && e.metadata().is_ok_and(|m| executable(&m)) {
                if signed(&e.path()).is_some_and(|s| watched.iter().any(|h| s.has(h))) {
                    return Some(p);
                }
            }
        }
    }
    None
}

fn beside(at: &Path) -> PathBuf {
    at.with_file_name(format!(".{}.anathema-new", at.file_name().unwrap().to_string_lossy()))
}

#[cfg(unix)]
fn executable(m: &fs::Metadata) -> bool {
    std::os::unix::fs::MetadataExt::mode(m) & 0o111 != 0
}
#[cfg(not(unix))]
fn executable(_: &fs::Metadata) -> bool {
    true
}
