//! The x86_64 root (port of tools/m27/build_root.py, without Tahoe stand-ins) and the m27aot builds that fill the
//! gaps (port of pipeline/40-aot-portable.sh). Everything is driven by the TSVs `m27-extract` wrote.

use crate::build::Ctx;
use crate::ev;
use anathema_vtree::{Data, Entry, Kind as VKind};
use anyhow::{bail, ensure, Context, Result};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

/// Paths that have no x86_64 code in 27.3 and get an m27aot build: the converted list, and (with `--aot all`) every
/// path the old pipeline filled from Tahoe (the manifests are used for their path lists only).
const AOT_TARGETS: &str = include_str!("../../../tools/m27/r273/pipeline/aot_targets.txt");
const STANDINS_A: &str = include_str!("../../../tools/m27/r273/pipeline/manifests/tahoe_x86.sha256");
const STANDINS_B: &str = include_str!("../../../tools/m27/r273/pipeline/manifests/tahoe_x86b.sha256");
const KEEP: &str = include_str!("../../../tools/m27/aot/standin_keep.tsv");

const TEMPLATE: &str = "System/Library/Templates/Data/";
const SKIP: [&str; 10] = [
    "System/Volumes/",
    "System/Library/AssetsV2/",
    "System/Library/Templates/",
    "System/Library/Kernels/",
    "System/Library/Assistant/",
    "System/Library/Caches/com.apple.kernelcaches/",
    "System/Library/Desktop Pictures/.thumbnails/",
    "System/Library/dyld/",
    "usr/standalone/firmware/",
    "System/Library/KernelCollections/",
];
const MOUNT_POINTS: [&str; 15] = [
    "System/Volumes",
    "System/Volumes/Data",
    "System/Volumes/Preboot",
    "System/Volumes/VM",
    "System/Volumes/Update",
    "System/Volumes/xarts",
    "System/Volumes/iSCPreboot",
    "System/Volumes/Hardware",
    "Volumes",
    "dev",
    "System/Cryptexes",
    "System/Cryptexes/OS",
    "System/Cryptexes/App",
    "System/Cryptexes/Rosetta",
    "System/Library/dyld",
];

struct Row {
    kind: char,
    mode: u32,
    uid: u32,
    gid: u32,
    /// the extracted file
    src: PathBuf,
    target: String,
}

fn unesc(s: &str) -> String {
    s.replace("\\n", "\n").replace("\\t", "\t")
}

/// Reads one part's TSV into `out` under root-relative names. `prefix` selects and strips (the Data template).
fn read_part(inputs: &Path, part: &str, out: &mut BTreeMap<String, Row>, map: impl Fn(&str) -> Option<String>) -> Result<()> {
    let dir = inputs.join(part);
    let tsv = inputs.join(format!("{part}.tsv"));
    let text = fs::read_to_string(&tsv).with_context(|| format!("reading {}", tsv.display()))?;
    for line in text.lines().skip(1) {
        let c: Vec<&str> = line.split('\t').collect();
        ensure!(c.len() >= 9, "{}: short row", tsv.display());
        let path = unesc(c[0]);
        let path = path.trim_start_matches('/');
        let Some(rel) = map(path) else { continue };
        if rel.is_empty() {
            continue;
        }
        let kind = c[1].chars().next().context("empty type")?;
        let target = unesc(c[8]);
        // a hard link is its first name's content
        let (kind, src) = match kind {
            'h' => ('f', dir.join(target.trim_start_matches('/'))),
            k => (k, dir.join(path)),
        };
        let e = Row { kind, mode: u32::from_str_radix(c[2], 8)?, uid: c[3].parse()?, gid: c[4].parse()?, src, target };
        out.insert(rel, e);
    }
    Ok(())
}

/// The root as build_root.py layers it: Data template, then the system volume, then the Rosetta cryptex.
/// The extractor keeps Apple's real modes, so some directories (dslocal) and programs (visudo) are not
/// readable by their owner. The real modes live in the TSVs; here the owner gets access back.
#[cfg(unix)]
fn open_up(root: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let mut stack = vec![root.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(md) = fs::symlink_metadata(&d) else { continue };
        if md.file_type().is_symlink() {
            continue;
        }
        let want = if md.is_dir() { 0o700 } else { 0o600 };
        let mode = md.permissions().mode();
        if mode & want != want {
            let _ = fs::set_permissions(&d, fs::Permissions::from_mode(mode | want));
        }
        if md.is_dir() {
            if let Ok(rd) = fs::read_dir(&d) {
                stack.extend(rd.flatten().map(|e| e.path()));
            }
        }
    }
}
#[cfg(not(unix))]
fn open_up(_root: &Path) {}

fn layers(inputs: &Path) -> Result<BTreeMap<String, Row>> {
    open_up(inputs);
    let skipped = |p: &str| SKIP.iter().any(|s| p.starts_with(s) || (p.len() + 1 == s.len() && s.starts_with(p)));
    let mut out = BTreeMap::new();
    read_part(inputs, "system", &mut out, |p| p.strip_prefix(TEMPLATE).map(str::to_string))?;
    read_part(inputs, "system", &mut out, |p| {
        let top = p.split('/').next().unwrap_or(p);
        let wanted = matches!(top, "System" | "usr" | "bin" | "sbin") || matches!(p, "etc" | "tmp" | "var" | ".file");
        (wanted && !skipped(p)).then(|| p.to_string())
    })?;
    read_part(inputs, "cryptex-rosetta", &mut out, |p| (!p.starts_with("System/Library/dyld/aot_shared_cache")).then(|| p.to_string()))?;
    Ok(out)
}

#[derive(PartialEq, Eq, Debug)]
pub enum Slice {
    /// not a Mach-O
    No,
    /// thin x86_64, or something else without an arm slice: copy as is
    AsIs,
    /// (offset, length) of the x86_64 slice in a fat file
    X86(u64, u64),
    ArmOnly,
}

const CPU_X86_64: u32 = 0x0100_0007;
const CPU_ARM64: u32 = 0x0100_000C;

/// What the first bytes of a file say about its architectures.
pub fn slice_of(head: &[u8]) -> Slice {
    if head.len() < 8 {
        return Slice::No;
    }
    let be = |at: usize| head.get(at..at + 4).map(|b| u32::from_be_bytes(b.try_into().unwrap()));
    let magic = be(0).unwrap();
    // thin 64-bit, little endian on disk
    if magic == 0xCFFA_EDFE {
        let cpu = u32::from_le_bytes(head[4..8].try_into().unwrap());
        return if cpu == CPU_ARM64 { Slice::ArmOnly } else { Slice::AsIs };
    }
    if magic == 0xCAFE_BABE || magic == 0xCAFE_BABF {
        let n = be(4).unwrap();
        // 0xCAFEBABE is also a Java class file, whose next word is a version number >= 45
        if n == 0 || n > 20 {
            return Slice::No;
        }
        let wide = magic == 0xCAFE_BABF;
        let size = if wide { 32 } else { 20 };
        let mut arm = false;
        for i in 0..n as usize {
            let at = 8 + i * size;
            let Some(cpu) = be(at) else { return Slice::No };
            if cpu == CPU_X86_64 {
                let (off, len) = if wide {
                    let q = |at: usize| (be(at).unwrap_or(0) as u64) << 32 | be(at + 4).unwrap_or(0) as u64;
                    (q(at + 8), q(at + 16))
                } else {
                    (be(at + 8).unwrap_or(0) as u64, be(at + 12).unwrap_or(0) as u64)
                };
                return Slice::X86(off, len);
            }
            arm |= cpu & 0x00FF_FFFF == 12;
        }
        return if arm { Slice::ArmOnly } else { Slice::AsIs };
    }
    Slice::No
}

/// Opens a file for reading. Apple ships some programs execute-only (visudo is 0111), and the
/// extractor keeps the real modes, so the owner gets read access back for the duration of the open.
fn open_readable(p: &Path) -> Result<fs::File> {
    match fs::File::open(p) {
        Ok(f) => Ok(f),
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
            let old = fs::metadata(p).with_context(|| format!("opening {}", p.display()))?.permissions();
            #[cfg(unix)]
            set_mode(p, std::os::unix::fs::PermissionsExt::mode(&old) & 0o7777).ok();
            let f = fs::File::open(p).with_context(|| format!("opening {}", p.display()));
            fs::set_permissions(p, old).ok();
            f
        }
        Err(e) => Err(e).with_context(|| format!("opening {}", p.display())),
    }
}

fn head_of(p: &Path) -> Result<Vec<u8>> {
    let mut f = open_readable(p)?;
    let mut head = vec![0u8; 4096];
    let mut n = 0;
    while n < head.len() {
        match f.read(&mut head[n..])? {
            0 => break,
            k => n += k,
        }
    }
    head.truncate(n);
    Ok(head)
}

fn aot_list(mode: &str) -> HashSet<String> {
    let lines = |s: &'static str| s.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#'));
    let mut out: HashSet<String> = HashSet::new();
    if mode == "none" {
        return out;
    }
    out.extend(lines(AOT_TARGETS).map(str::to_string));
    if mode == "all" {
        let keep: HashSet<&str> = lines(KEEP).filter_map(|l| l.split('\t').next()).collect();
        for l in lines(STANDINS_A).chain(lines(STANDINS_B)) {
            let Some((_, p)) = l.split_once(char::is_whitespace) else { continue };
            let p = p.trim().trim_start_matches("./");
            let p = p.strip_prefix(TEMPLATE).unwrap_or(p);
            if !keep.contains(p) {
                out.insert(p.to_string());
            }
        }
        // the keep list wins over aot_targets.txt too (agent/no-tahoe lists usr/bin/shortcuts as a target, but its
        // ActionKit +load check fails on an unsigned m27aot build)
        out.retain(|p| !keep.contains(p.as_str()));
    }
    out
}

fn flat(rel: &str) -> String {
    rel.replace(['/', ' '], "_")
}

/// Builds every listed arm64-only binary with m27aot, several at a time. OUT/list.tsv names the ones that built;
/// a build that already exists is kept, so an interrupted step resumes.
/// `from` holds results of an earlier m27aot run (the same flat `<path>.x86` names), used instead of recompiling.
pub fn aot(ctx: &Ctx, mode: &str, from: Option<&Path>, out: &Path) -> Result<()> {
    fs::create_dir_all(out)?;
    let all = layers(&ctx.out.join("inputs"))?;
    let wanted = aot_list(mode);
    let required: HashSet<String> = aot_list("minimal");
    let mut queue = Vec::new();
    for rel in &wanted {
        let Some(e) = all.get(rel).filter(|e| e.kind == 'f') else { continue };
        if slice_of(&head_of(&e.src)?) == Slice::ArmOnly {
            queue.push((rel.clone(), e.src.clone()));
        }
    }
    queue.sort();
    let tool = ctx.assets.join(format!("m27aot{}", std::env::consts::EXE_SUFFIX));
    let rt = ctx.assets.join("rt");
    // every output embeds the runtime and was made by this m27aot: outputs from another one are stale
    let key = {
        use sha2::{Digest, Sha256};
        let mut h = Sha256::new();
        h.update(fs::read(&tool).unwrap_or_default());
        for f in ["aot_rt.c.o", "aot_abi.c.o", "aot_x86.s.o", "aot_cxx.cpp.o", "rt.stamp"] {
            h.update(fs::read(rt.join(f)).unwrap_or_default());
        }
        format!("{:x}", h.finalize())
    };
    let key_file = out.join(".m27aot-key");
    if fs::read_to_string(&key_file).ok().as_deref() != Some(key.as_str()) {
        let mut purged = 0;
        for e in fs::read_dir(out)?.flatten() {
            if e.file_name().to_string_lossy().ends_with(".x86") {
                fs::remove_file(e.path())?;
                purged += 1;
            }
        }
        if purged > 0 {
            ev::log(format!("{purged} earlier outputs removed: they came from another m27aot"));
        }
        fs::write(&key_file, &key)?;
    }
    if let Some(from) = from {
        let mut taken = 0;
        for (rel, _) in &queue {
            let name = format!("{}.x86", flat(rel));
            let have = from.join(&name);
            if have.is_file() && matches!(slice_of(&head_of(&have)?), Slice::AsIs) {
                fs::copy(&have, out.join(&name)).with_context(|| format!("copying {}", have.display()))?;
                taken += 1;
            }
        }
        ev::log(format!("{taken} binaries taken from {}", from.display()));
    }
    ev::log(format!("{} binaries to recompile", queue.len()));
    if !queue.is_empty() {
        // m27aot links these into every binary it recompiles; a missing one only shows up as a late failure
        let missing: Vec<&str> = ["aot_rt.c.o", "aot_abi.c.o", "aot_x86.s.o", "aot_cxx.cpp.o", "rt.stamp"].into_iter().filter(|f| !rt.join(f).is_file()).collect();
        ensure!(missing.is_empty(), "the assets in {} lack the runtime objects {} (build them with `m27aot --build-rt {}`)", ctx.assets.display(), missing.join(", "), rt.display());
    }
    let workers = (ctx.jobs / 2).max(1).min(queue.len().max(1));
    let (next, done) = (AtomicUsize::new(0), Mutex::new((0u64, ev::Progress::new("binaries"), Vec::<String>::new())));
    std::thread::scope(|s| {
        for _ in 0..workers {
            s.spawn(|| loop {
                let Some((rel, src)) = queue.get(next.fetch_add(1, Ordering::Relaxed)) else { break };
                let r = one(&tool, &rt, rel, src, out, ctx.jobs.div_ceil(workers));
                let mut d = done.lock().unwrap();
                d.0 += 1;
                let n = d.0;
                d.1.at(n, queue.len() as u64);
                if let Err(e) = r {
                    ev::warn(format!("m27aot: {rel}: {e:#}"));
                    d.2.push(rel.clone());
                }
            });
        }
    });
    let failed: HashSet<String> = done.into_inner().unwrap().2.into_iter().collect();
    if let Some(r) = failed.iter().find(|r| required.contains(*r)) {
        bail!("m27aot could not build {r}, which the desktop needs (log in {})", out.display());
    }
    let mut list = fs::File::create(out.join("list.tsv"))?;
    for (rel, _) in &queue {
        if !failed.contains(rel) {
            writeln!(list, "{rel}\t{}.x86", flat(rel))?;
        }
    }
    ev::log(format!("{} recompiled, {} left out", queue.len() - failed.len(), failed.len()));
    // the x86 cache the root ships lacks some of what the builds import: weaken those (importcheck)
    let inputs = ctx.out.join("inputs");
    let inp = crate::importcheck::Inputs {
        cache_dirs: vec![inputs.join("cryptex-rosetta/System/x86Support/System/Library/dyld")],
        layers: vec![inputs.join("system")],
        aot_paths: queue.iter().filter(|(r, _)| !failed.contains(r)).map(|(r, _)| r.clone()).collect(),
        m27aot: tool.clone(),
    };
    crate::importcheck::run(out, &inp)?;
    Ok(())
}

fn one(tool: &Path, rt: &Path, rel: &str, src: &Path, out: &Path, jobs: usize) -> Result<()> {
    let name = flat(rel);
    let bin = out.join(format!("{name}.x86"));
    if bin.exists() {
        return Ok(());
    }
    let tmp = out.join(format!("{name}.x86.tmp"));
    let work = out.join(format!("{name}.work"));
    let _ = fs::remove_dir_all(&work);
    let ents = Command::new(tool).arg("--dump-ents").arg(src).output()?.stdout;
    let mut cmd = Command::new(tool);
    cmd.arg(src).arg("-o").arg(&tmp).arg("--work").arg(&work).arg("--jobs").arg(jobs.to_string()).arg("--portable").arg("--rt-objs").arg(rt);
    if !ents.is_empty() {
        let f = out.join(format!("{name}.ents"));
        fs::write(&f, ents)?;
        cmd.arg("--entitlements").arg(f);
    }
    let r = cmd.output().with_context(|| format!("running {}", tool.display()))?;
    let log = out.join(format!("{name}.log"));
    fs::write(&log, [&r.stdout[..], &r.stderr].concat())?;
    let _ = fs::remove_dir_all(&work);
    ensure!(r.status.success(), "exit {:?}: {}", r.status.code(), String::from_utf8_lossy(&r.stderr).lines().last().unwrap_or_default());
    ensure!(matches!(slice_of(&head_of(&tmp)?), Slice::AsIs), "the output is not thin x86_64");
    fs::rename(&tmp, &bin)?;
    Ok(())
}

#[cfg(unix)]
fn symlink(target: &str, at: &Path) -> std::io::Result<()> {
    std::os::unix::fs::symlink(target, at)
}
#[cfg(not(unix))]
fn symlink(_target: &str, _at: &Path) -> std::io::Result<()> {
    Err(std::io::ErrorKind::Unsupported.into())
}

#[cfg(unix)]
fn set_mode(p: &Path, mode: u32) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    // the owner must be able to read and replace it here; the manifest holds the real mode
    fs::set_permissions(p, fs::Permissions::from_mode(mode | if p.is_dir() { 0o700 } else { 0o600 }))
}
#[cfg(not(unix))]
fn set_mode(_p: &Path, _mode: u32) -> std::io::Result<()> {
    Ok(())
}

/// The root as a list of entries: path, kind, mode, owner, symlink target and where the content comes from. Nothing is
/// written. Installer-backed files are `Data::File`, the x86_64 slice of a fat Mach-O is a `Data::Slice`, hard links
/// share an `ident`. Parents come before what is in them. Also the stats line `assemble` prints.
pub fn entries(inputs: &Path, aot_dir: &Path) -> Result<Vec<Entry>> {
    let mut all = layers(inputs)?;
    let rebuilt: HashSet<String> = fs::read_to_string(aot_dir.join("list.tsv"))?.lines().filter_map(|l| l.split('\t').next()).map(str::to_string).collect();
    for d in MOUNT_POINTS {
        if !all.get(d).is_some_and(|e| e.kind == 'd') {
            all.insert(d.into(), Row { kind: 'd', mode: 0o755, uid: 0, gid: 0, src: PathBuf::new(), target: String::new() });
        }
    }
    // the stock x86 caches stay out: the payload brings the patched ones
    all.retain(|p, _| !p.starts_with("System/Library/dyld/dyld_shared_cache_x86_64"));
    let mut out = Vec::with_capacity(all.len());
    let mut stats: HashMap<&str, u64> = HashMap::new();
    let mut idents: HashMap<PathBuf, u64> = HashMap::new();
    let total = all.len() as u64;
    let mut prog = ev::Progress::new("files");
    // BTreeMap order: a folder comes before what is in it
    for (i, (rel, e)) in all.iter().enumerate() {
        prog.at(i as u64 + 1, total);
        let mut ent = Entry { path: rel.clone(), kind: VKind::Dir, mode: e.mode & 0o7777, uid: e.uid, gid: e.gid, flags: 0, target: None, data: Data::Empty, ident: None };
        match e.kind {
            'd' => {}
            'l' => {
                ent.kind = VKind::Symlink;
                ent.target = Some(e.target.clone());
            }
            'f' => {
                let head = head_of(&e.src)?;
                ent.kind = VKind::File;
                match slice_of(&head) {
                    Slice::ArmOnly => {
                        *stats.entry(if rebuilt.contains(rel) { "recompiled" } else { "dropped" }).or_default() += 1;
                        // root-apply installs the recompiled ones
                        continue;
                    }
                    Slice::X86(off, len) => {
                        let size = open_readable(&e.src)?.metadata()?.len();
                        ensure!(off.checked_add(len).is_some_and(|end| end <= size), "{rel}: bad fat header");
                        ent.data = Data::Slice(e.src.clone(), off, len);
                        *stats.entry("thinned").or_default() += 1;
                    }
                    Slice::No | Slice::AsIs => {
                        // the same extracted file under several names is one inode
                        let next = idents.len() as u64 + 1;
                        ent.ident = Some((0, *idents.entry(e.src.clone()).or_insert(next)));
                        ent.data = Data::File(e.src.clone());
                        *stats.entry("copied").or_default() += 1;
                    }
                }
            }
            _ => continue,
        }
        out.push(ent);
    }
    ev::log(format!("root: {stats:?}"));
    Ok(out)
}

/// The ownership manifest of `entries`: what the pipeline calls base.jsonl.
pub fn base_manifest(entries: &[Entry]) -> Result<String> {
    let mut s = Vec::new();
    for e in entries {
        serde_json::to_writer(&mut s, &serde_json::json!({"path": format!("/{}", e.path), "uid": e.uid, "gid": e.gid, "mode": e.mode & 0o7777, "flags": e.flags}))?;
        s.push(b'\n');
    }
    Ok(String::from_utf8(s)?)
}

/// Writes the tree under `tree` and its ownership manifest `base`.
pub fn assemble(inputs: &Path, aot_dir: &Path, tree: &Path, base: &Path) -> Result<()> {
    let list = entries(inputs, aot_dir)?;
    fs::create_dir_all(tree)?;
    fs::write(base, base_manifest(&list)?)?;
    let mut dir_modes = Vec::new();
    for e in &list {
        let dst = tree.join(&e.path);
        if let Some(parent) = dst.parent() {
            if !parent.is_dir() {
                fs::create_dir_all(parent).with_context(|| format!("creating {}", parent.display()))?;
            }
        }
        match e.kind {
            VKind::Dir => {
                if !dst.is_dir() {
                    fs::create_dir(&dst).with_context(|| format!("creating {}", dst.display()))?;
                }
                dir_modes.push((dst.clone(), e.mode));
                continue;
            }
            VKind::Symlink => symlink(e.target.as_deref().unwrap_or_default(), &dst).with_context(|| format!("linking {}", dst.display()))?,
            _ => {
                match &e.data {
                    Data::File(src) => {
                        // a hard link costs no space; fall back where the file system refuses
                        if fs::hard_link(src, &dst).is_err() {
                            fs::copy(src, &dst).with_context(|| format!("copying to {}", dst.display()))?;
                        }
                    }
                    d => {
                        let mut f = fs::File::create(&dst).with_context(|| format!("writing {}", dst.display()))?;
                        std::io::copy(&mut d.open()?, &mut f).with_context(|| format!("writing {}", dst.display()))?;
                    }
                }
                set_mode(&dst, e.mode)?;
            }
        }
    }
    // last, so that a read-only folder does not stop its own content
    for (d, mode) in dir_modes.iter().rev() {
        set_mode(d, *mode)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slices() {
        let fat = |cpus: &[u32]| {
            let mut v = 0xCAFE_BABEu32.to_be_bytes().to_vec();
            v.extend((cpus.len() as u32).to_be_bytes());
            for (i, c) in cpus.iter().enumerate() {
                for w in [*c, 0, 0x4000 * (i as u32 + 1), 100, 14] {
                    v.extend(w.to_be_bytes());
                }
            }
            v
        };
        assert_eq!(slice_of(&fat(&[CPU_X86_64, CPU_ARM64])), Slice::X86(0x4000, 100));
        assert_eq!(slice_of(&fat(&[CPU_ARM64, CPU_ARM64])), Slice::ArmOnly);
        assert_eq!(slice_of(&[0xCA, 0xFE, 0xBA, 0xBE, 0, 0, 0, 61]), Slice::No);
        assert_eq!(slice_of(&[0xCF, 0xFA, 0xED, 0xFE, 0x0C, 0, 0, 1]), Slice::ArmOnly);
        assert_eq!(slice_of(&[0xCF, 0xFA, 0xED, 0xFE, 7, 0, 0, 1]), Slice::AsIs);
        assert_eq!(slice_of(b"#!/bin/sh\n"), Slice::No);
    }

    #[test]
    fn aot_lists() {
        assert!(aot_list("minimal").contains("System/Library/CoreServices/Dock.app/Contents/MacOS/Dock"));
        assert!(aot_list("all").len() > 900);
        assert!(!aot_list("all").contains("usr/bin/shortcuts"));
        assert!(aot_list("none").is_empty());
    }

    /// A small installer-shaped input: the layers' TSVs and extracted files, with a fat Mach-O to thin, an arm-only
    /// program to drop, a hard link and a symlink. No Apple data.
    #[cfg(unix)]
    fn fixture(dir: &Path) -> (PathBuf, PathBuf) {
        let inputs = dir.join("inputs");
        let sys = inputs.join("system");
        let put = |rel: &str, data: &[u8]| {
            let p = sys.join(rel);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, data).unwrap();
        };
        let mut fat = 0xCAFE_BABEu32.to_be_bytes().to_vec();
        fat.extend(2u32.to_be_bytes());
        for (cpu, off) in [(CPU_ARM64, 4096u32), (CPU_X86_64, 64)] {
            for w in [cpu, 0, off, 100, 14] {
                fat.extend(w.to_be_bytes());
            }
        }
        fat.resize(4096 + 100, 0x5A);
        for (i, b) in fat[64..164].iter_mut().enumerate() {
            *b = i as u8;
        }
        put("usr/lib/fat", &fat);
        put("usr/lib/armonly", &[0xCF, 0xFA, 0xED, 0xFE, 0x0C, 0, 0, 1, 1, 2, 3]);
        put("usr/bin/hl1", b"hard linked");
        put("usr/bin/plain", b"#!/bin/sh\n");
        put("System/Library/CoreServices/empty", b"");
        let mut tsv = String::from("path\ttype\tmode\tuid\tgid\ta\tb\tc\ttarget\n");
        for (p, t, mode, uid, gid, target) in [
            ("usr", 'd', "755", 0, 0, ""),
            ("usr/lib", 'd', "755", 0, 0, ""),
            ("usr/lib/fat", 'f', "755", 0, 0, ""),
            ("usr/lib/armonly", 'f', "755", 0, 0, ""),
            ("usr/bin", 'd', "755", 0, 0, ""),
            ("usr/bin/hl1", 'f', "4755", 0, 80, ""),
            ("usr/bin/hl2", 'h', "4755", 0, 80, "usr/bin/hl1"),
            ("usr/bin/plain", 'f', "111", 0, 0, ""),
            ("usr/bin/link", 'l', "755", 0, 0, "plain"),
            ("System", 'd', "755", 0, 0, ""),
            ("System/Library", 'd', "755", 0, 0, ""),
            ("System/Library/CoreServices", 'd', "700", 501, 20, ""),
            ("System/Library/CoreServices/empty", 'f', "644", 501, 20, ""),
        ] {
            tsv.push_str(&format!("{p}\t{t}\t{mode}\t{uid}\t{gid}\t0\t0\t0\t{target}\n"));
        }
        fs::write(inputs.join("system.tsv"), tsv).unwrap();
        fs::write(inputs.join("cryptex-rosetta.tsv"), "path\ttype\tmode\tuid\tgid\ta\tb\tc\ttarget\n").unwrap();
        fs::create_dir_all(inputs.join("cryptex-rosetta")).unwrap();
        let aot = dir.join("aot");
        fs::create_dir_all(&aot).unwrap();
        fs::write(aot.join("list.tsv"), "").unwrap();
        (inputs, aot)
    }

    /// Everything about an APFS inode except its bytes: what it is, mode, owner, flags, the path that holds the inode
    /// first (hard links share one), size, xattrs.
    #[cfg(unix)]
    type Light = (String, u16, u32, u32, u32, String, u64, Vec<(String, Vec<u8>)>);

    #[cfg(unix)]
    fn flatten_with(t: &anathema_media::apfs_tree_write::Tree) -> BTreeMap<String, (Light, anathema_media::apfs_tree_write::Data)> {
        use anathema_media::apfs_tree_write::Kind as K;
        let mut paths: HashMap<usize, String> = HashMap::new();
        paths.insert(0, String::new());
        let mut first: HashMap<usize, String> = HashMap::new();
        let mut out = BTreeMap::new();
        // parents come before children in `ents`
        for e in &t.ents {
            let base = &paths[&e.parent];
            let path = if base.is_empty() { e.name.clone() } else { format!("{base}/{}", e.name) };
            paths.entry(e.ino).or_insert_with(|| path.clone());
            let ino = &t.inodes[e.ino];
            let group = first.entry(e.ino).or_insert_with(|| path.clone()).clone();
            let what = match &ino.kind {
                K::Dir => "dir".to_string(),
                K::Symlink(l) => format!("link {l}"),
                _ => "file".to_string(),
            };
            out.insert(path, ((what, ino.perm, ino.uid, ino.gid, ino.flags, group, ino.size, ino.xattrs.clone()), ino.data.clone()));
        }
        out
    }

    /// path -> (what it is, mode, owner, content, which path holds the inode), from an APFS tree.
    #[cfg(unix)]
    fn flatten(t: &anathema_media::apfs_tree_write::Tree) -> BTreeMap<String, (String, u16, u32, u32, Vec<u8>, String)> {
        use anathema_media::apfs_tree_write::Data as D;
        flatten_with(t)
            .into_iter()
            .map(|(p, ((what, perm, uid, gid, _, group, _, _), d))| {
                let bytes = match &d {
                    D::Path(p) => fs::read(p).unwrap(),
                    D::Slice(p, off, len) => Data::Slice(p.clone(), *off, *len).read_all().unwrap(),
                    D::Bytes(b) => b.clone(),
                    D::None => vec![],
                };
                (p, (what, perm, uid, gid, bytes, group))
            })
            .collect()
    }

    /// The root written to a directory and the same root kept as entries load into the same APFS tree.
    #[test]
    #[cfg(unix)]
    fn entries_match_the_directory() {
        use anathema_media::apfs_tree;
        let dir = std::env::temp_dir().join(format!("anathema-root-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let (inputs, aot) = fixture(&dir);
        let list = entries(&inputs, &aot).unwrap();
        let base = base_manifest(&list).unwrap();
        assert!(list.iter().all(|e| e.path != "usr/lib/armonly"), "arm-only programs are left to rootapply");
        let thin = list.iter().find(|e| e.path == "usr/lib/fat").unwrap();
        assert!(matches!(&thin.data, Data::Slice(_, 64, 100)));
        let (h1, h2) = (list.iter().find(|e| e.path == "usr/bin/hl1").unwrap(), list.iter().find(|e| e.path == "usr/bin/hl2").unwrap());
        assert!(h1.ident.is_some() && h1.ident == h2.ident);

        let tree = dir.join("tree");
        assemble(&inputs, &aot, &tree, &dir.join("base.jsonl")).unwrap();
        assert_eq!(fs::read_to_string(dir.join("base.jsonl")).unwrap(), base);
        let m = apfs_tree::parse_manifest(&base).unwrap();
        let (disk, _) = apfs_tree::load(&tree, &m).unwrap();
        let mem = anathema_vtree::VTree::from_entries(list).unwrap();
        let (vt, _) = apfs_tree::load_fs(&mem, &m).unwrap();
        let (a, b) = (flatten(&disk), flatten(&vt));
        assert_eq!(a, b);
        assert_eq!(a["usr/lib/fat"].4, (0..100u8).collect::<Vec<_>>());
        assert_eq!(a["usr/bin/hl1"].5, a["usr/bin/hl2"].5, "hard links share an inode");
        assert_eq!(a["usr/bin/plain"].1, 0o111);
        assert!(a.contains_key("System/Volumes/Data"), "mount points exist");
        let _ = fs::remove_dir_all(&dir);
    }

    /// Reads two data sources and says whether they hold the same bytes.
    #[cfg(unix)]
    fn same_bytes(a: &anathema_media::apfs_tree_write::Data, b: &anathema_media::apfs_tree_write::Data) -> bool {
        use anathema_media::apfs_tree_write::Data as D;
        use std::os::unix::fs::MetadataExt;
        let open = |d: &D| -> Box<dyn Read> {
            match d {
                D::Path(p) => Box::new(fs::File::open(p).unwrap()),
                D::Slice(p, off, len) => Data::Slice(p.clone(), *off, *len).open().unwrap(),
                D::Bytes(b) => Box::new(std::io::Cursor::new(b.clone())),
                D::None => Box::new(std::io::empty()),
            }
        };
        if let (D::Path(x), D::Path(y)) = (a, b) {
            let (mx, my) = (fs::metadata(x).unwrap(), fs::metadata(y).unwrap());
            if (mx.dev(), mx.ino()) == (my.dev(), my.ino()) {
                return true;
            }
        }
        let (mut x, mut y) = (open(a), open(b));
        let (mut bx, mut by) = (vec![0u8; 1 << 20], vec![0u8; 1 << 20]);
        loop {
            let nx = read_full(&mut x, &mut bx);
            let ny = read_full(&mut y, &mut by);
            if nx != ny || bx[..nx] != by[..ny] {
                return false;
            }
            if nx == 0 {
                return true;
            }
        }
    }

    #[cfg(unix)]
    fn read_full(r: &mut dyn Read, buf: &mut [u8]) -> usize {
        let mut n = 0;
        while n < buf.len() {
            match r.read(&mut buf[n..]).unwrap() {
                0 => break,
                k => n += k,
            }
        }
        n
    }

    /// The whole thing on real data: the root built as files and applied by `rootapply::run`, against the same root
    /// built in memory, compared as APFS trees and as manifests. Needs an extracted installer, so it only runs when
    /// asked: `M27_EQ_INPUTS=.../inputs M27_EQ_AOT=.../aot M27_EQ_ACCOUNT=.../creds M27_EQ_WORK=NEWDIR cargo test --release
    /// -p anathema-core --lib vtree_equals_disk -- --ignored --nocapture` (about 30 GB of scratch space).
    #[test]
    #[ignore]
    #[cfg(unix)]
    fn vtree_equals_disk() {
        use anathema_media::apfs_tree;
        let var = |k: &str| PathBuf::from(std::env::var(k).unwrap_or_else(|_| panic!("set {k}")));
        let (inputs, aot, account, work) = (var("M27_EQ_INPUTS"), var("M27_EQ_AOT"), var("M27_EQ_ACCOUNT"), var("M27_EQ_WORK"));
        assert!(!work.exists(), "{} must not exist yet", work.display());
        fs::create_dir_all(&work).unwrap();

        // as a directory
        let (tree, pay, base, applied) = (work.join("tree"), work.join("payload-disk"), work.join("base.jsonl"), work.join("apply.jsonl"));
        assemble(&inputs, &aot, &tree, &base).unwrap();
        crate::payload::make(&inputs, &aot, &pay, &account).unwrap();
        let args: Vec<String> = [tree.to_str().unwrap(), pay.to_str().unwrap(), "--manifest", applied.to_str().unwrap(), "--base-manifest", base.to_str().unwrap(), "--move-cache"].iter().map(|s| s.to_string()).collect();
        anathema_rootapply::run(&args).unwrap();
        let disk_manifest = fs::read_to_string(&base).unwrap() + &fs::read_to_string(&applied).unwrap();

        // in memory
        let (root, mem_manifest) = crate::build::vroot(&inputs, &aot, &work.join("v"), &account).unwrap();

        let norm = |m: &str| {
            let mut v: Vec<String> = m.lines().map(str::to_string).collect();
            v.sort();
            v
        };
        let (dm, vm) = (norm(&disk_manifest), norm(&mem_manifest));
        let only = |a: &[String], b: &[String]| a.iter().filter(|x| b.binary_search(x).is_err()).take(10).cloned().collect::<Vec<_>>();
        assert_eq!((only(&dm, &vm), only(&vm, &dm)), (vec![], vec![]), "manifests differ");

        let m = apfs_tree::parse_manifest(&mem_manifest).unwrap();
        let (a, sa) = apfs_tree::load(&tree, &m).unwrap();
        let (b, sb) = apfs_tree::load_fs(&root, &m).unwrap();
        eprintln!("disk: {} inodes {sa:?}\nmem:  {} inodes {sb:?}", a.inodes.len(), b.inodes.len());
        assert_eq!(a.inodes.len(), b.inodes.len());
        let (fa, fb) = (flatten_with(&a), flatten_with(&b));
        assert_eq!(fa.len(), fb.len());
        let mut bad = Vec::new();
        for (path, (ka, da)) in &fa {
            let (kb, db) = &fb[path];
            // the new account's record holds a random uuid and the creation time: the same size, not the same bytes
            let fresh = path.starts_with("private/var/db/dslocal/nodes/Default/users/") && path.ends_with("/anathema.plist") || path == "private/var/db/dslocal/nodes/Default/users/anathema.plist";
            if ka != kb || (!fresh && !same_bytes(da, db)) {
                bad.push(path.clone());
            }
        }
        assert!(bad.is_empty(), "{} paths differ, first: {:?}", bad.len(), &bad[..bad.len().min(10)]);
        eprintln!("{} paths identical", fa.len());
    }
}
