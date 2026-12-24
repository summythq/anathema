//! The x86_64 root (port of tools/m27/build_root.py, without Tahoe stand-ins) and the m27aot builds that fill the
//! gaps (port of pipeline/40-aot-portable.sh). Everything is driven by the TSVs `m27-extract` wrote.

use crate::build::{Ctx, COMPANION_APP, COMPANION_PROGRAMS};
use crate::ev;
use crate::inputs::{Loc, Part};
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

/// The parts of the installer the build reads: everything below comes from these.
pub const INPUT_PARTS: [&str; 3] = ["system", "cryptex-app", "cryptex-rosetta"];

/// What the Rosetta cryptex has that no step reads: the AOT caches of Apple's translator (9.45 GB in 26C62, a
/// third of the extracted inputs). m27-extract leaves them out and assemble() drops them from older inputs.
pub const ROSETTA_UNUSED: [&str; 1] = ["System/Library/dyld/aot_shared_cache"];

/// Where macOS looks for the App cryptex, which holds Safari: /Applications/Safari.app is a symlink into it.
const APP_CRYPTEX: &str = "System/Cryptexes/App/";
/// What every assembled system must have.
pub(crate) const SAFARI: &str = "System/Cryptexes/App/System/Applications/Safari.app/Contents/MacOS/Safari";

pub(crate) fn require_safari(present: bool) -> Result<()> {
    ensure!(present, "the assembled system has no Safari: /{SAFARI} is missing (the App cryptex, part cryptex-app, is incomplete)");
    Ok(())
}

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
pub(crate) const MOUNT_POINTS: [&str; 15] = [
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

pub(crate) struct Entry {
    pub kind: char,
    pub mode: u32,
    pub uid: u32,
    pub gid: u32,
    /// the host file with the content (its own extracted name, its first name's for a hard link, or a blob)
    pub src: Loc,
    pub target: String,
    /// the installer's time of the content, when known
    pub mtime: Option<u64>,
    /// for another name of a file ('h'): the root-relative path of its first name
    pub first: Option<String>,
    /// BSD flags and extended attributes as the installer has them (used only with --carry-meta)
    pub flags: u32,
    pub xattrs: Vec<(String, Vec<u8>)>,
}

/// Reads one part's rows into `out` under root-relative names. `map` selects and renames (the Data template).
fn read_part(part: &Part, out: &mut BTreeMap<String, Entry>, map: impl Fn(&str) -> Option<String>) -> Result<()> {
    for path in &part.order {
        let Some(rel) = map(path) else { continue };
        if rel.is_empty() {
            continue;
        }
        let row = &part.rows[path];
        // a hard link is its first name's content
        let kind = if row.kind == 'h' { 'f' } else { row.kind };
        let mtime = if kind == 'f' { part.mtime(path, row) } else { row.mtime };
        let first = (row.kind == 'h').then(|| map(row.target.trim_start_matches('/'))).flatten();
        let e = Entry { first, kind, mode: row.mode, uid: row.uid, gid: row.gid, src: part.content(path, row), target: row.target.clone(), mtime, flags: row.flags, xattrs: row.xattrs.clone() };
        out.insert(rel, e);
    }
    Ok(())
}

/// The root as build_root.py layers it: Data template, then the system volume, then the Rosetta cryptex; and the
/// App cryptex under System/Cryptexes/App.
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

pub(crate) fn layers(inputs: &Path) -> Result<BTreeMap<String, Entry>> {
    open_up(inputs);
    let skipped = |p: &str| SKIP.iter().any(|s| p.starts_with(s) || (p.len() + 1 == s.len() && s.starts_with(p)));
    let mut out = BTreeMap::new();
    let system = Part::load(inputs, "system")?;
    let app = Part::load(inputs, "cryptex-app")?;
    let rosetta = Part::load(inputs, "cryptex-rosetta")?;
    read_part(&system, &mut out, |p| p.strip_prefix(TEMPLATE).map(str::to_string))?;
    read_part(&system, &mut out, |p| {
        let top = p.split('/').next().unwrap_or(p);
        let wanted = matches!(top, "System" | "usr" | "bin" | "sbin") || matches!(p, "etc" | "tmp" | "var" | ".file");
        (wanted && !skipped(p)).then(|| p.to_string())
    })?;
    // SKIP is the system volume's: everything in the App cryptex ships
    read_part(&app, &mut out, |p| (!p.is_empty()).then(|| format!("{APP_CRYPTEX}{p}")))?;
    // x86Support holds the cryptex's stock x86 caches a second time (3.3 GB): the volume runs the patched ones in
    // System/Library/dyld, and importcheck reads these from the inputs, not from the volume
    read_part(&rosetta, &mut out, |p| (!ROSETTA_UNUSED.iter().any(|u| p.starts_with(u)) && p != "System/x86Support" && !p.starts_with("System/x86Support/")).then(|| p.to_string()))?;
    Ok(out)
}

/// Apple's own files at the places the system has them, for the trust cache to compare changed programs with.
pub(crate) struct AppleFiles(BTreeMap<String, Entry>);

impl AppleFiles {
    pub(crate) fn load(inputs: &Path) -> Result<Self> {
        Ok(AppleFiles(layers(inputs)?))
    }
}

impl anathema_media::trustcache::Originals for AppleFiles {
    fn ident(&self, rel: &str) -> Result<Option<String>> {
        match self.0.get(rel) {
            Some(e) if e.kind == 'f' => Ok(anathema_media::trustcache::apple_ident(&e.src.read()?)),
            _ => Ok(None),
        }
    }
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

/// Whether the volume holds a file's content as Apple ships it (or a slice of it), as far as its path and first bytes
/// tell: not an arm64-only program, which is translated or left out, and not one the volume writer compresses. A wrong
/// guess costs space or a copy, nothing else.
pub(crate) fn stays_as_is(path: &str, size: u64, head: &[u8]) -> bool {
    use anathema_media::compress::{compressible, excluded, MAX_SIZE};
    let compressed = (4097..=MAX_SIZE).contains(&size) && !excluded(path) && compressible(path, head);
    !compressed && slice_of(head) != Slice::ArmOnly
}

/// Opens a file for reading. Apple ships some programs execute-only (visudo is 0111), and the
/// extractor keeps the real modes, so the owner gets read access back for the duration of the open.
pub(crate) fn open_readable(p: &Path) -> Result<fs::File> {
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

pub(crate) fn head_of(p: &Path) -> Result<Vec<u8>> {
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
    // test-only: `list:FILE` builds just the paths FILE names (one per line), for quick equivalence checks
    if let Some(f) = mode.strip_prefix("list:") {
        let text = fs::read_to_string(f).unwrap_or_default();
        out.extend(text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')).map(str::to_string));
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

/// Whether `rel` is inside an application bundle.
fn in_app(rel: &str) -> bool {
    rel.rsplit_once('/').is_some_and(|(dirs, _)| dirs.split('/').any(|d| d.ends_with(".app")))
}

/// Which of Apple's arm64-only programs get translated.
pub(crate) struct Targets {
    listed: HashSet<String>,
    /// `--aot all`: also every program inside an app, listed or not. The lists were made from the paths macOS 26 had,
    /// so an app's frameworks that are new in 27 were on none of them, and the app did not start.
    apps: bool,
}

impl Targets {
    pub(crate) fn new(mode: &str) -> Self {
        Targets { listed: aot_list(mode), apps: mode == "all" }
    }

    pub(crate) fn wants(&self, rel: &str) -> bool {
        self.listed.contains(rel) || (self.apps && in_app(rel) && kept_out(rel).is_none())
    }
}

/// Apple's malware scanners: launchd runs them in the background with root's rights and they remove what they match.
/// No system made so far has had them, and taking whole apps must not switch them on by itself.
const SCANNERS: &str = "Library/Apple/System/Library/CoreServices/XProtect.app/";

/// Why `rel` stays untranslated on purpose (standin_keep.tsv, and the scanners).
fn kept_out(rel: &str) -> Option<&'static str> {
    if rel.starts_with(SCANNERS) {
        return Some("malware scanners");
    }
    KEEP.lines().filter_map(|l| l.split_once('\t')).find(|(p, _)| *p == rel).map(|(_, why)| why)
}

/// The arm64-only programs that are not on the finished system, and why. The root step fills it in as it goes.
#[derive(Default)]
pub(crate) struct LeftOut(Vec<(String, &'static str)>);

const KEPT: &str = "left out on purpose";
const FAILED: &str = "not possible to translate";
const NOT_LISTED: &str = "not on the translation list";

impl LeftOut {
    /// `failed`: what [`aot`] tried and could not build.
    pub(crate) fn add(&mut self, rel: &str, failed: &HashSet<String>) {
        let why = if failed.contains(rel) {
            FAILED
        } else if kept_out(rel).is_some() {
            KEPT
        } else {
            NOT_LISTED
        };
        self.0.push((rel.to_string(), why));
    }

    /// The apps that are now missing files, which may keep them from opening, and how many each misses.
    fn apps_missing_files(&self) -> BTreeMap<&str, usize> {
        let mut apps = BTreeMap::new();
        for (rel, why) in &self.0 {
            let name = rel.split('/').find_map(|d| d.strip_suffix(".app"));
            if let Some(name) = name.filter(|_| in_app(rel) && *why != KEPT) {
                *apps.entry(name).or_insert(0) += 1;
            }
        }
        apps
    }

    /// Writes AOT/left.tsv (path, reason) and says how many were left out for each reason.
    pub(crate) fn report(mut self, aot_dir: &Path) -> Result<()> {
        self.0.sort();
        let text: String = self.0.iter().map(|(rel, why)| format!("{rel}\t{why}\n")).collect();
        fs::write(aot_dir.join("left.tsv"), text).context("writing left.tsv")?;
        for why in [NOT_LISTED, FAILED, KEPT] {
            let n = self.0.iter().filter(|(_, w)| *w == why).count();
            if n > 0 {
                ev::log(format!("Files of macOS left out because they are {why}. Count: {n}. Their names are in aot/left.tsv."));
            }
        }
        for (app, n) in self.apps_missing_files() {
            ev::warn(format!("{app} may not open. Some of its files were left out. Count: {n}."));
        }
        Ok(())
    }
}

/// What [`aot`] tried and could not build, as it left it for the root step.
pub(crate) fn failed_programs(aot_dir: &Path) -> HashSet<String> {
    fs::read_to_string(aot_dir.join("failed.tsv")).unwrap_or_default().lines().map(str::to_string).collect()
}

/// The name of a program's output in the aot folder. A path too long for a file name (with `.x86.tmp` after it) keeps
/// its end, behind a digest of the whole.
pub(crate) fn flat(rel: &str) -> String {
    use sha2::{Digest, Sha256};
    let name = rel.replace(['/', ' '], "_");
    if name.len() <= NAME_MAX {
        return name;
    }
    let mut at = name.len() - (NAME_MAX - 17);
    while !name.is_char_boundary(at) {
        at += 1;
    }
    let digest = format!("{:x}", Sha256::digest(rel.as_bytes()));
    format!("{}_{}", &digest[..16], &name[at..])
}

const NAME_MAX: usize = 200;

/// The companion app's programs (assets/Anathema.app, arm64), translated whatever list `mode` names, so that every
/// system gets them; `none` translates nothing.
fn companion_programs(assets: &Path, mode: &str) -> Result<Vec<(String, Loc)>> {
    let mut out = Vec::new();
    if mode != "none" {
        for name in COMPANION_PROGRAMS {
            let src = assets.join(COMPANION_APP).join("Contents/MacOS").join(name);
            ensure!(matches!(slice_of(&head_of(&src)?), Slice::ArmOnly), "{} is not a thin arm64 program", src.display());
            out.push((format!("Applications/{COMPANION_APP}/Contents/MacOS/{name}"), Loc::whole(src)));
        }
    }
    Ok(out)
}

/// Whether m27aot may use FMA3 (its M27AOT_X86_FMA switch). Only an explicit "1" from whoever runs the core turns it on:
/// an image can be built on one machine and booted on another. The core sets the variable for every m27aot run, so
/// nothing else decides it, and writes what the image needs to the boot partition (kc::esp).
pub(crate) fn x86_fma() -> bool {
    std::env::var_os("M27AOT_X86_FMA").is_some_and(|v| v == "1")
}

/// The names a file in `wanted` has beside the ones `wanted` gives, each with a listed name of the same file. Apple ships
/// some programs under several names (hard links), and the root drops an arm64-only name that has no build: Phone and
/// the incoming call window came without their FaceTime helper. Sorted by the added name.
fn other_names(all: &BTreeMap<String, Entry>, wanted: &HashSet<String>) -> Vec<(String, String)> {
    // one file: the names that point at one first name and have its content (a later layer may replace a name)
    let file = |rel: &str, e: &Entry| (e.first.clone().unwrap_or_else(|| rel.to_string()), e.src.path.clone(), e.src.off);
    let mut listed: HashMap<_, &str> = HashMap::new();
    for (rel, e) in all.iter().filter(|(rel, e)| e.kind == 'f' && wanted.contains(*rel)) {
        listed.entry(file(rel, e)).or_insert(rel);
    }
    all.iter()
        .filter(|(rel, e)| e.kind == 'f' && !wanted.contains(*rel))
        .filter_map(|(rel, e)| listed.get(&file(rel, e)).map(|as_| (rel.clone(), as_.to_string())))
        .collect()
}

/// Builds every listed arm64-only binary with m27aot, several at a time. OUT/list.tsv names the ones that built;
/// a build that already exists is kept, so an interrupted step resumes.
/// `from` holds results of an earlier m27aot run (the same flat `<path>.x86` names), used instead of recompiling.
pub fn aot(ctx: &Ctx, mode: &str, from: Option<&Path>, out: &Path) -> Result<()> {
    fs::create_dir_all(out)?;
    let all = layers(&ctx.out.join("inputs"))?;
    let mut wanted = Targets::new(mode);
    // test-only `list:FILE` stays exactly what the file names
    let mut linked = if mode.starts_with("list:") {
        Vec::new()
    } else {
        other_names(&all, &all.keys().filter(|rel| wanted.wants(rel)).cloned().collect())
    };
    // what is kept out on purpose does not come back under another name of it
    if mode == "all" {
        linked.retain(|(name, _)| kept_out(name).is_none());
    }
    let mut required: HashSet<String> = if mode.starts_with("list:") { HashSet::new() } else { aot_list("minimal") };
    for (name, listed) in linked {
        if all[&name].src.head(4096).is_ok_and(|h| slice_of(&h) == Slice::ArmOnly) {
            ev::log(format!("{name} is another name of {listed}: translated too"));
            wanted.listed.insert(name);
        }
    }
    let mut queue = Vec::new();
    for (rel, e) in all.iter().filter(|(rel, e)| e.kind == 'f' && wanted.wants(rel)) {
        if slice_of(&e.src.head(4096)?) == Slice::ArmOnly {
            queue.push((rel.clone(), e.src.clone()));
        }
    }
    let companion = companion_programs(&ctx.assets, mode)?;
    let mut h = sha2::Sha256::default();
    for (rel, src) in &companion {
        sha2::Digest::update(&mut h, src.read()?);
        required.insert(rel.clone());
    }
    // its programs are not Apple's: the key below does not cover them, so their builds go when they change
    let companion_key = format!("{:x}", sha2::Digest::finalize(h));
    let companion_key_file = out.join(".companion-key");
    if fs::read_to_string(&companion_key_file).ok().as_deref() != Some(companion_key.as_str()) {
        for (rel, _) in &companion {
            let _ = fs::remove_file(out.join(format!("{}.x86", flat(rel))));
        }
        fs::write(&companion_key_file, &companion_key)?;
    }
    queue.extend(companion);
    queue.sort();
    let tool = ctx.assets.join(format!("m27aot{}", std::env::consts::EXE_SUFFIX));
    let rt = ctx.assets.join("rt");
    // every output embeds the runtime and was made by this m27aot from this build's programs: outputs from another m27aot
    // or build are stale
    let key = aot_key(&tool, &rt, &ctx.aot_backend, &ctx.aot_glue);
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
            ev::log(format!("{purged} earlier outputs removed: they came from another m27aot or build"));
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
        let missing: Vec<&str> = crate::rt::FILES.into_iter().filter(|f| !rt.join(f).is_file()).collect();
        ensure!(missing.is_empty(), "the assets in {} lack the runtime objects {} (build them with `m27aot --build-rt {}`)", ctx.assets.display(), missing.join(", "), rt.display());
    }
    // one single-threaded m27aot per job: its Cranelift pass keeps ~1.5 of 2 threads busy and its CFG pass one, so
    // 8 x 1 finished the 1,072 programs of 26C62 about 10 % sooner than 4 x 2 (ANATHEMA_AOT_THREADS overrides). The
    // biggest programs need ~1.2 GiB each, so no more run at once than the free memory holds.
    let per = std::env::var("ANATHEMA_AOT_THREADS").ok().and_then(|v| v.parse::<usize>().ok()).filter(|&n| n > 0).unwrap_or(1);
    let workers = aot_workers(ctx.jobs, per, queue.len(), mem_available());
    ev::log(format!("{workers} programs at a time"));
    // biggest programs first: the run ends with many small ones in parallel instead of one huge one alone
    // (ANATHEMA_AOT_ORDER=name: the old order). The outputs do not depend on the order.
    let mut order: Vec<usize> = (0..queue.len()).collect();
    if std::env::var("ANATHEMA_AOT_ORDER").as_deref() != Ok("name") {
        let size = |i: &usize| queue[*i].1.len().unwrap_or(0);
        order.sort_by_key(|i| std::cmp::Reverse(size(i)));
    }
    let (next, done) = (AtomicUsize::new(0), Mutex::new((0u64, ev::Progress::new("binaries"), Vec::<String>::new())));
    // biggest first: the count of programs runs far from linear in time, the bytes of code done much closer
    let code_total: u64 = queue.iter().map(|(_, src)| src.len().unwrap_or(0)).sum();
    let code = Mutex::new((0u64, ev::Progress::for_step("aot/code", "bytes")));
    let times = Mutex::new(String::from("program\tinput_bytes\tseconds\n"));
    let t_all = std::time::Instant::now();
    std::thread::scope(|s| {
        for _ in 0..workers {
            s.spawn(|| loop {
                let Some(&i) = order.get(next.fetch_add(1, Ordering::Relaxed)) else { break };
                let (rel, src) = &queue[i];
                let t = std::time::Instant::now();
                let how = How { backend: &ctx.aot_backend, glue: &ctx.aot_glue, clang: ctx.clang.as_deref() };
                let r = one(&tool, &rt, how, rel, src, out, ctx.jobs.div_ceil(workers));
                times.lock().unwrap().push_str(&format!("{rel}\t{}\t{:.2}\n", src.len().unwrap_or(0), t.elapsed().as_secs_f64()));
                {
                    let mut c = code.lock().unwrap();
                    c.0 += src.len().unwrap_or(0);
                    let n = c.0;
                    c.1.at(n, code_total);
                }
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
    // per-program wall times, for finding what the stage waits on
    let _ = fs::write(out.join("times.tsv"), times.into_inner().unwrap());
    ev::log(format!("recompiling took {:.0} s on {workers} workers of {per} threads", t_all.elapsed().as_secs_f64()));
    // one that failed beside others may only have been short of memory (the kernel ends the biggest then): once more, alone
    let failed = try_alone(done.into_inner().unwrap().2, |rel| {
        let (_, src) = queue.iter().find(|(r, _)| r == rel).context("not in the queue")?;
        let how = How { backend: &ctx.aot_backend, glue: &ctx.aot_glue, clang: ctx.clang.as_deref() };
        one(&tool, &rt, how, rel, src, out, 1)
    });
    if let Some(r) = failed.iter().find(|r| required.contains(*r)) {
        bail!("m27aot could not build {r}, which the desktop needs (log in {})", out.display());
    }
    let mut left: Vec<&str> = failed.iter().map(String::as_str).collect();
    left.sort();
    fs::write(out.join("failed.tsv"), left.iter().map(|r| format!("{r}\n")).collect::<String>())?;
    let mut list = fs::File::create(out.join("list.tsv"))?;
    for (rel, _) in &queue {
        if !failed.contains(rel) {
            writeln!(list, "{rel}\t{}.x86", flat(rel))?;
        }
    }
    ev::log(format!("{} recompiled, {} could not be translated", queue.len() - failed.len(), failed.len()));
    // the x86 cache the root ships lacks some of what the builds import: weaken those (importcheck)
    let inputs = ctx.out.join("inputs");
    let (caches, layers) = check_inputs(&inputs, ctx.store)?;
    let inp = crate::importcheck::Inputs {
        caches,
        layers,
        aot_paths: queue.iter().filter(|(r, _)| !failed.contains(r)).map(|(r, _)| r.clone()).collect(),
        m27aot: tool.clone(),
    };
    crate::importcheck::run(out, &inp)?;
    Ok(())
}

/// What importcheck looks at: the Rosetta cryptex's dyld cache and the system volume. A tree store is asked on the
/// host as before; a blob store through its entry list.
pub(crate) fn check_inputs(inputs: &Path, store: anathema_media::m27::Store) -> Result<(Vec<Vec<(String, Loc)>>, Vec<crate::importcheck::Layer>)> {
    use crate::importcheck::{cache_files, Layer};
    // 26C5056a's cryptex has the stock caches in System/x86Support; 26C62 ships no x86Support and has them in
    // System/Library/dyld: the first that has dyld_shared_cache_x86_64
    const CACHE_DIRS: [&str; 2] = ["System/x86Support/System/Library/dyld", "System/Library/dyld"];
    let has_main = |v: &Vec<(String, Loc)>| v.iter().any(|(n, _)| n == "dyld_shared_cache_x86_64");
    Ok(match store {
        anathema_media::m27::Store::Tree => {
            let sets: Vec<_> = CACHE_DIRS.iter().map(|d| cache_files(&inputs.join("cryptex-rosetta").join(d))).collect();
            let set = sets.into_iter().find(|v| has_main(v)).unwrap_or_default();
            (vec![set], vec![Layer::Dir(inputs.join("system"))])
        }
        anathema_media::m27::Store::Blobs | anathema_media::m27::Store::Packs => {
            let rosetta = Part::load(inputs, "cryptex-rosetta")?;
            let system = Part::load(inputs, "system")?;
            let set = CACHE_DIRS.iter().map(|d| rosetta.files_in(d)).find(|v| has_main(v)).unwrap_or_default();
            (vec![set], vec![Layer::Part(std::sync::Arc::new(system))])
        }
    })
}

/// m27aot's backends, the default first. Cranelift lifts every unit itself; `c` is the earlier backend (every unit
/// as C through clang, about thirty seconds a program), kept to go back to.
pub const BACKENDS: [&str; 2] = ["cranelift", "c"];
/// Who makes the glue of a Cranelift build: clang, or m27aot itself (no compiler needed at all).
pub const GLUES: [&str; 2] = ["clang", "cranelift"];

/// The m27aot in the assets has `backend` (`m27aot --backends`); a build without the cranelift feature would only
/// fail at its first program.
pub fn check_backend(tool: &Path, backend: &str) -> Result<()> {
    let have = Command::new(tool).arg("--backends").output().map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
    if !have.lines().any(|l| l.trim() == backend) {
        return crate::fail(
            "assets",
            format!("{} has no {backend} backend (it has: {})", tool.display(), have.split_whitespace().collect::<Vec<_>>().join(", ")),
            "ship an m27aot built with `cargo build --release --features cranelift`, or pass --aot-backend c",
        );
    }
    Ok(())
}

/// Our builds keep Apple's designated requirement (`anchor apple and identifier ...`): the trust cache made from the
/// finished system is what lets them satisfy it (tools/m27/kext/README.md).
pub(crate) fn keep_requirements(m27aot: &mut Command) {
    m27aot.env("M27AOT_KEEP_REQS", "1");
}

/// How one program is translated.
#[derive(Clone, Copy)]
struct How<'a> {
    backend: &'a str,
    glue: &'a str,
    clang: Option<&'a Path>,
}

/// What every output was made with (this build, m27aot, its backend and glue, its runtime objects): outputs under
/// another key are stale.
fn aot_key(tool: &Path, rt: &Path, backend: &str, glue: &str) -> String {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    h.update(crate::fetch::BUILD);
    // only when on: the key of a build without it does not change
    if x86_fma() {
        h.update(b"x86-fma");
    }
    h.update(b"keep-reqs");
    h.update(format!("{backend} {glue}\n"));
    h.update(fs::read(tool).unwrap_or_default());
    for f in crate::rt::FILES {
        h.update(fs::read(rt.join(f)).unwrap_or_default());
    }
    format!("{:x}", h.finalize())
}

/// Translation while the system part is still being extracted. The cryptex parts are extracted first, so by the time
/// a system file is complete it is known whether a cryptex replaces it. Each listed arm64-only program goes to an
/// m27aot as soon as it is on disk; [`aot`] afterwards builds the rest (it keeps what is already built) and runs
/// importcheck, so the outputs are the ones [`aot`] alone makes.
pub(crate) struct Early {
    tx: Option<std::sync::mpsc::Sender<String>>,
    /// set when the extraction failed: what is still queued is not translated
    abort: std::sync::Arc<std::sync::atomic::AtomicBool>,
    workers: Vec<std::thread::JoinHandle<()>>,
    pub(crate) built: std::sync::Arc<AtomicUsize>,
}

impl Early {
    /// Starts `workers` translators for the extraction into `inputs`; the hook goes into the extraction's options.
    pub(crate) fn start(ctx: &Ctx, mode: &str, out: &Path, inputs: &Path, workers: usize) -> Result<(Early, anathema_media::m27::FileHook)> {
        fs::create_dir_all(out)?;
        let tool = ctx.assets.join(format!("m27aot{}", std::env::consts::EXE_SUFFIX));
        let rt = ctx.assets.join("rt");
        // the same purge rule as aot(): outputs of another m27aot go first, then this key is the folder's
        let key = aot_key(&tool, &rt, &ctx.aot_backend, &ctx.aot_glue);
        let key_file = out.join(".m27aot-key");
        if fs::read_to_string(&key_file).ok().as_deref() != Some(key.as_str()) {
            for e in fs::read_dir(out)?.flatten() {
                if e.file_name().to_string_lossy().ends_with(".x86") {
                    fs::remove_file(e.path())?;
                }
            }
            fs::write(&key_file, &key)?;
        }
        let wanted = std::sync::Arc::new(Targets::new(mode));
        let (tx, rx) = std::sync::mpsc::channel::<String>();
        let rx = std::sync::Arc::new(Mutex::new(rx));
        let built = std::sync::Arc::new(AtomicUsize::new(0));
        let abort = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        // what the cryptexes put in the root, read once they are done (before the first system file arrives)
        let taken: std::sync::Arc<std::sync::OnceLock<HashSet<String>>> = Default::default();
        let jobs = ctx.jobs.div_ceil(workers.max(1));
        // progress beside the extraction: the total is the list's length, an upper bound (some are not arm64-only)
        let prog = std::sync::Arc::new(Mutex::new(ev::Progress::for_step("aot/early", "binaries").upper_bound()));
        let listed = wanted.listed.len() as u64;
        let mut handles = Vec::new();
        for _ in 0..workers.max(1) {
            let (rx, wanted, taken, built, prog, abort) = (rx.clone(), wanted.clone(), taken.clone(), built.clone(), prog.clone(), abort.clone());
            let (tool, rt, clang, out, inputs) = (tool.clone(), rt.clone(), ctx.clang.clone(), out.to_path_buf(), inputs.to_path_buf());
            let (backend, glue) = (ctx.aot_backend.clone(), ctx.aot_glue.clone());
            handles.push(std::thread::spawn(move || loop {
                let Ok(rel) = rx.lock().unwrap().recv() else { return };
                if abort.load(Ordering::Relaxed) {
                    return;
                }
                let taken = taken.get_or_init(|| {
                    let mut t = HashSet::new();
                    if let Ok(p) = Part::load(&inputs, "cryptex-rosetta") {
                        t.extend(p.order.iter().cloned());
                    }
                    if let Ok(p) = Part::load(&inputs, "cryptex-app") {
                        t.extend(p.order.iter().map(|k| format!("{APP_CRYPTEX}{k}")));
                    }
                    t
                });
                // the system file is the root's only when layers() would take it from the system part
                let top = rel.split('/').next().unwrap_or(&rel);
                let skipped = SKIP.iter().any(|s| rel.starts_with(s));
                if !wanted.wants(&rel) || taken.contains(&rel) || skipped || !matches!(top, "System" | "usr" | "bin" | "sbin") {
                    continue;
                }
                let src = Loc::whole(inputs.join("system").join(&rel));
                if !matches!(src.head(4096).map(|h| slice_of(&h)), Ok(Slice::ArmOnly)) {
                    continue;
                }
                // a failure is left to aot(), which tries again and reports it
                let how = How { backend: &backend, glue: &glue, clang: clang.as_deref() };
                if one(&tool, &rt, how, &rel, &src, &out, jobs).is_ok() {
                    let n = built.fetch_add(1, Ordering::Relaxed) + 1;
                    prog.lock().unwrap().at(n as u64, listed.max(n as u64));
                }
            }));
        }
        let hook_tx = Mutex::new(tx.clone());
        let hook = anathema_media::m27::FileHook(std::sync::Arc::new(move |rel: &str| {
            let _ = hook_tx.lock().unwrap().send(rel.to_string());
        }));
        Ok((Early { tx: Some(tx), abort, workers: handles, built }, hook))
    }

    /// Waits for the translations already running (call once the extraction is over); with `stop`, those not started
    /// are left to [`aot`] (all the jobs), without it they are done here first.
    pub(crate) fn finish(mut self, stop: bool) -> usize {
        self.abort.store(stop, Ordering::Relaxed);
        self.tx = None;
        for h in self.workers.drain(..) {
            let _ = h.join();
        }
        self.built.load(Ordering::Relaxed)
    }
}

/// Memory one m27aot may need: the biggest 26C62 programs (Freeform, Music) peak at 1.2 GiB.
const AOT_MEM_EACH: u64 = 1536 << 20;

/// Free memory as the kernel counts it (MemAvailable), when it says.
pub(crate) fn mem_available() -> Option<u64> {
    let m = fs::read_to_string("/proc/meminfo").ok()?;
    let kb: u64 = m.lines().find_map(|l| l.strip_prefix("MemAvailable:"))?.trim().trim_end_matches("kB").trim().parse().ok()?;
    Some(kb * 1024)
}

/// How many m27aot run side by side: `per` jobs each, and no more than the free memory holds.
pub(crate) fn aot_workers(jobs: usize, per: usize, programs: usize, available: Option<u64>) -> usize {
    let by_memory = available.map_or(usize::MAX, |b| (b / AOT_MEM_EACH).max(1) as usize);
    (jobs / per).max(1).min(by_memory).min(programs.max(1))
}

/// Tries each of `failed` once more, one after the other. What fails again.
fn try_alone(failed: Vec<String>, mut again: impl FnMut(&str) -> Result<()>) -> HashSet<String> {
    failed
        .into_iter()
        .filter(|rel| match again(rel) {
            Ok(()) => {
                ev::log(format!("m27aot: {rel}: worked on its own"));
                false
            }
            Err(e) => {
                ev::warn(format!("m27aot: {rel}, on its own: {e:#}"));
                true
            }
        })
        .collect()
}

fn one(tool: &Path, rt: &Path, how: How, rel: &str, src: &Loc, out: &Path, jobs: usize) -> Result<()> {
    let name = flat(rel);
    let bin = out.join(format!("{name}.x86"));
    if bin.exists() {
        return Ok(());
    }
    // m27aot reads a file: a program in a pack is copied out for it, and removed again after
    let copied = src.is_part().then(|| out.join(format!("{name}.in")));
    if let Some(c) = &copied {
        src.copy_to(c)?;
    }
    let r = one_from(tool, rt, how, rel, copied.as_deref().unwrap_or(&src.path), out, jobs, &name, &bin);
    if let Some(c) = &copied {
        let _ = fs::remove_file(c);
    }
    r
}

#[allow(clippy::too_many_arguments)]
fn one_from(tool: &Path, rt: &Path, how: How, rel: &str, src: &Path, out: &Path, jobs: usize, name: &str, bin: &Path) -> Result<()> {
    let tmp = out.join(format!("{name}.x86.tmp"));
    // ANATHEMA_AOT_WORK: where the per-program work folders go (a tmpfs, when there is RAM for it)
    let work = match std::env::var_os("ANATHEMA_AOT_WORK") {
        Some(d) => Path::new(&d).join(format!("{name}.work")),
        None => out.join(format!("{name}.work")),
    };
    let _ = fs::remove_dir_all(&work);
    let ents = Command::new(tool).arg("--dump-ents").arg(src).output()?.stdout;
    let mut cmd = Command::new(tool);
    cmd.env("M27AOT_X86_FMA", if x86_fma() { "1" } else { "0" });
    keep_requirements(&mut cmd);
    cmd.arg(src).arg("-o").arg(&tmp).arg("--work").arg(&work).arg("--jobs").arg(jobs.to_string()).arg("--portable").arg("--rt-objs").arg(rt);
    // the program's name goes into the build (its logs, its watch file): never a blob's number
    cmd.arg("--name").arg(rel.rsplit('/').next().unwrap_or(rel));
    // always said outright: m27aot's own default is still the C backend, and an environment variable that went
    // missing must not turn ten minutes of translation into hours
    cmd.arg("--backend").arg(how.backend);
    cmd.env_remove("M27AOT_BACKEND");
    if how.backend == "cranelift" && how.glue == "clang" {
        cmd.env("M27AOT_CL_CGLUE", "1");
    } else {
        cmd.env_remove("M27AOT_CL_CGLUE");
    }
    if let Some(c) = how.clang {
        // the bundled compiler, by path (m27aot takes it from M27AOT_CC before looking on PATH)
        cmd.env("M27AOT_CC", c);
    }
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
    fs::rename(&tmp, bin)?;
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

/// Files being linked, thinned or copied into the root at once.
const PLACERS: usize = 8;

enum Placed {
    /// in the manifest, counted under this name
    /// (the second field: the source mtime of a file placed unchanged)
    Kept(Option<&'static str>, Option<u64>),
    /// left out of the root, counted under this name
    Left(&'static str),
    /// neither
    Nothing,
}

/// Puts one entry into the tree. Folders are already there.
fn place(tree: &Path, rel: &str, e: &Entry, rebuilt: &HashSet<String>) -> Result<Placed> {
    let dst = tree.join(rel);
    let mut kept_mtime = None;
    let stat = match e.kind {
        'd' => None,
        'l' => {
            symlink(&e.target, &dst).with_context(|| format!("linking {}", dst.display()))?;
            None
        }
        'f' => {
            let head = e.src.head(4096)?;
            let stat = match slice_of(&head) {
                // root-apply installs the recompiled ones
                Slice::ArmOnly => return Ok(Placed::Left(if rebuilt.contains(rel) { "recompiled" } else { "dropped" })),
                Slice::X86(off, len) => {
                    let data = e.src.read()?;
                    let (off, len) = (off as usize, len as usize);
                    let part = data.get(off..off + len).with_context(|| format!("{rel}: bad fat header"))?;
                    fs::write(&dst, part).with_context(|| format!("writing {}", dst.display()))?;
                    "thinned"
                }
                Slice::No | Slice::AsIs => {
                    // a hard link costs no space; fall back where the file system refuses
                    if e.src.is_part() || fs::hard_link(&e.src.path, &dst).is_err() {
                        e.src.copy_to(&dst).with_context(|| format!("copying to {}", dst.display()))?;
                        // a copy does not carry the source's mtime
                        if let Some(ns) = e.mtime {
                            let at = std::time::UNIX_EPOCH + std::time::Duration::from_nanos(ns);
                            fs::File::open(&dst).and_then(|f| f.set_modified(at)).with_context(|| format!("stamping {}", dst.display()))?;
                        }
                    }
                    kept_mtime = e.mtime;
                    "copied"
                }
            };
            set_mode(&dst, e.mode)?;
            Some(stat)
        }
        _ => return Ok(Placed::Nothing),
    };
    Ok(Placed::Kept(stat, kept_mtime))
}

/// Writes the tree under `tree` and its ownership manifest `base`.
pub fn assemble(inputs: &Path, aot_dir: &Path, tree: &Path, base: &Path) -> Result<()> {
    let mut all = layers(inputs)?;
    let rebuilt: HashSet<String> = fs::read_to_string(aot_dir.join("list.tsv"))?.lines().filter_map(|l| l.split('\t').next()).map(str::to_string).collect();
    for d in MOUNT_POINTS {
        if !all.get(d).is_some_and(|e| e.kind == 'd') {
            all.insert(d.into(), Entry { kind: 'd', mode: 0o755, uid: 0, gid: 0, src: Loc::whole(PathBuf::new()), target: String::new(), mtime: None, flags: 0, xattrs: Vec::new(), first: None });
        }
    }
    // the stock x86 caches stay out: the payload brings the patched ones
    all.retain(|p, _| !p.starts_with("System/Library/dyld/dyld_shared_cache_x86_64"));
    fs::create_dir_all(tree)?;
    let mut manifest = std::io::BufWriter::new(fs::File::create(base)?);
    let mut stats: HashMap<&str, u64> = HashMap::new();
    let failed = failed_programs(aot_dir);
    let mut left = LeftOut::default();
    let mut dir_modes = Vec::new();
    // folders first, one by one and in order (BTreeMap order: a folder comes before what is in it)
    let entries: Vec<(&String, &Entry)> = all.iter().collect();
    for (rel, e) in &entries {
        let dst = tree.join(rel);
        if let Some(parent) = dst.parent() {
            if !parent.is_dir() {
                fs::create_dir_all(parent).with_context(|| format!("creating {}", parent.display()))?;
            }
        }
        if e.kind == 'd' {
            if !dst.is_dir() {
                fs::create_dir(&dst).with_context(|| format!("creating {}", dst.display()))?;
            }
            dir_modes.push((dst, e.mode));
        }
    }

    // Then everything in them, several at a time: most of this step is one hard link per file, and the file system
    // takes a few at once. What happened to each entry is collected and applied in order afterwards.
    let workers = std::thread::available_parallelism().map_or(1, |n| n.get()).clamp(1, PLACERS);
    let next = AtomicUsize::new(0);
    let done = Mutex::new((0u64, ev::Progress::new("files")));
    let total = entries.len() as u64;
    let parts: Vec<Result<Vec<(usize, Placed)>>> = std::thread::scope(|s| {
        let handles: Vec<_> = (0..workers)
            .map(|_| {
                s.spawn(|| {
                    let mut out = Vec::new();
                    loop {
                        let i = next.fetch_add(1, Ordering::Relaxed);
                        let Some(&(rel, e)) = entries.get(i) else { break };
                        out.push((i, place(tree, rel, e, &rebuilt)?));
                        let mut d = done.lock().unwrap();
                        d.0 += 1;
                        let n = d.0;
                        d.1.at(n, total);
                    }
                    Ok(out)
                })
            })
            .collect();
        handles.into_iter().map(|h| h.join().unwrap_or_else(|_| Err(anyhow::anyhow!("a thread assembling the root failed")))).collect()
    });
    let mut placed = Vec::with_capacity(entries.len());
    for part in parts {
        placed.extend(part?);
    }
    placed.sort_unstable_by_key(|(i, _)| *i);
    for (i, what) in placed {
        let (rel, e) = entries[i];
        if let Placed::Kept(stat, mtime) = what {
            if let Some(stat) = stat {
                *stats.entry(stat).or_default() += 1;
            }
            let mut line = serde_json::json!({"path": format!("/{rel}"), "uid": e.uid, "gid": e.gid, "mode": e.mode & 0o7777, "flags": 0});
            if let Some(ns) = mtime {
                line["omt"] = ns.into();
            }
            serde_json::to_writer(&mut manifest, &line)?;
            manifest.write_all(b"\n")?;
        } else if let Placed::Left(stat) = what {
            *stats.entry(stat).or_default() += 1;
            if stat == "dropped" {
                left.add(rel, &failed);
            }
        }
    }
    require_safari(tree.join(SAFARI).is_file())?;
    // last, so that a read-only folder does not stop its own content
    for (d, mode) in dir_modes.iter().rev() {
        set_mode(d, *mode)?;
    }
    manifest.flush()?;
    ev::log(format!("root: {stats:?}"));
    left.report(aot_dir)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_aot_list_file_names_exactly_what_is_translated() {
        let f = std::env::temp_dir().join(format!("anathema-aot-list-{}", std::process::id()));
        fs::write(&f, "# comment\n\n  usr/bin/one \nusr/bin/two\n").unwrap();
        let got = aot_list(&format!("list:{}", f.display()));
        fs::remove_file(&f).unwrap();
        assert_eq!(got, HashSet::from(["usr/bin/one".to_string(), "usr/bin/two".to_string()]));
    }

    /// Apple ships each of these as one file under several names. The build writes a new file over a name it
    /// translates, so a name left off the list stays arm64 only (Phone could not load its helper and crashed).
    #[test]
    fn every_name_of_a_translated_file_is_listed() {
        let helper = "Contents/PlugIns/FaceTimeMacHelper.bundle/Contents/MacOS/FaceTimeMacHelper";
        let picker = "Contents/PlugIns/RemotePeoplePicker.appex/Contents/MacOS/RemotePeoplePicker";
        let [phone, facetime] = ["System/Applications/Phone.app", "System/Applications/FaceTime.app"];
        let groups = [
            vec![format!("{facetime}/{helper}"), format!("{phone}/{helper}"), format!("System/Library/CoreServices/MacInCallService.app/{helper}")],
            vec![format!("{facetime}/{picker}"), format!("{phone}/{picker}")],
            vec!["usr/sbin/quotaoff".to_string(), "usr/sbin/quotaon".to_string()],
        ];
        let listed = aot_list("converted");
        for name in groups.iter().flatten() {
            assert!(listed.contains(name), "{name} is not in aot_targets.txt");
        }
    }

    /// The login window that asks for name and password calls this program's service and waits without a time limit
    /// for the answer. launchd registers a service whose program is missing all the same and keeps the call, so without
    /// it the window never comes and nobody can log in.
    #[test]
    fn the_login_window_with_name_and_password_gets_its_answer() {
        let name = "System/Library/PrivateFrameworks/PlatformSSO.framework/Support/PlatformSSOUIAgent.app/Contents/MacOS/PlatformSSOUIAgent";
        assert!(aot_list("converted").contains(name), "{name} is not in aot_targets.txt");
    }

    #[test]
    fn every_name_of_a_listed_file_is_translated() {
        let d = std::env::temp_dir().join(format!("anathema-links-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        let tsv = |name: &str, rows: &[(&str, char, &str)]| {
            let mut s = String::from("path\ttype\tmode\tuid\tgid\tflags\tsize\tino\ttarget\txattrs\n");
            for (p, k, t) in rows {
                s.push_str(&format!("/{p}\t{k}\t755\t0\t0\t0\t1\t1\t{t}\t\n"));
            }
            fs::write(d.join(format!("{name}.tsv")), s).unwrap();
        };
        tsv("system", &[("usr/bin/one", 'f', ""), ("usr/bin/two", 'h', "/usr/bin/one"), ("usr/bin/three", 'h', "/usr/bin/one"), ("usr/bin/other", 'f', "")]);
        tsv("cryptex-app", &[("Applications/a", 'f', ""), ("Applications/b", 'h', "/Applications/a")]);
        tsv("cryptex-rosetta", &[]);
        let all = layers(&d).unwrap();
        fs::remove_dir_all(&d).unwrap();
        let got = |listed: &[&str]| other_names(&all, &listed.iter().map(|s| s.to_string()).collect());
        let pair = |a: &str, b: &str| (a.to_string(), b.to_string());
        // from the first name and from a later one; a file of its own brings nothing
        assert_eq!(got(&["usr/bin/one", "usr/bin/other"]), [pair("usr/bin/three", "usr/bin/one"), pair("usr/bin/two", "usr/bin/one")]);
        assert_eq!(got(&["usr/bin/two"]), [pair("usr/bin/one", "usr/bin/two"), pair("usr/bin/three", "usr/bin/two")]);
        let app = format!("{APP_CRYPTEX}Applications/");
        assert_eq!(got(&[&format!("{app}a")]), [pair(&format!("{app}b"), &format!("{app}a"))]);
    }

    #[test]
    fn an_apps_own_frameworks_are_translated() {
        let all = Targets::new("all");
        for rel in [
            // the two that kept Freeform and Podcasts from opening, and one no list will ever name
            "System/Applications/Freeform.app/Contents/Frameworks/TSFeatureFlags.framework/Versions/A/TSFeatureFlags",
            "System/Applications/Podcasts.app/Contents/Frameworks/PodcastsSiriDonation.framework/Versions/A/PodcastsSiriDonation",
            "System/Applications/New.app/Contents/Frameworks/New.framework/Versions/A/New",
            "System/Library/CoreServices/New.app/Contents/PlugIns/New.appex/Contents/MacOS/New",
        ] {
            assert!(all.wants(rel), "an app's own program is left out: {rel}");
        }
        // only `all` takes whole apps, and only what is inside one
        assert!(!Targets::new("minimal").wants("System/Applications/New.app/Contents/MacOS/New"));
        assert!(!Targets::new("none").wants("System/Applications/New.app/Contents/MacOS/New"));
        assert!(!all.wants("usr/libexec/newd"));
        assert!(!all.wants("System/Library/Old.app"));
        assert!(!all.wants("usr/bin/shortcuts"));
        assert!(!all.wants("Library/Apple/System/Library/CoreServices/XProtect.app/Contents/MacOS/XProtectRemediatorX"));
    }

    #[test]
    fn what_is_left_out_is_named_with_its_reason() {
        let d = std::env::temp_dir().join(format!("anathema-left-{}", std::process::id()));
        fs::create_dir_all(&d).unwrap();
        fs::write(d.join("failed.tsv"), "System/Applications/A.app/Contents/Frameworks/F\n").unwrap();
        let failed = failed_programs(&d);
        let mut left = LeftOut::default();
        for rel in ["usr/libexec/newd", "usr/bin/shortcuts", "System/Applications/A.app/Contents/Frameworks/F"] {
            left.add(rel, &failed);
        }
        assert_eq!(left.apps_missing_files(), BTreeMap::from([("A", 1)]));
        left.report(&d).unwrap();
        let got = fs::read_to_string(d.join("left.tsv")).unwrap();
        fs::remove_dir_all(&d).unwrap();
        assert_eq!(got, format!("System/Applications/A.app/Contents/Frameworks/F\t{FAILED}\nusr/bin/shortcuts\t{KEPT}\nusr/libexec/newd\t{NOT_LISTED}\n"));
    }

    #[test]
    fn output_names_fit_a_file_name() {
        assert_eq!(flat("usr/bin/a b"), "usr_bin_a_b");
        let deep = format!("System/Applications/{}.app/Contents/MacOS/x", "n".repeat(300));
        assert!(flat(&deep).len() <= NAME_MAX && flat(&deep).ends_with("_Contents_MacOS_x"));
        assert_ne!(flat(&deep), flat(&deep.replace("System/", "Library/")));
    }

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
    fn x86support_stays_out_of_the_root() {
        let d = std::env::temp_dir().join(format!("anathema-layers-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(d.join("system")).unwrap();
        fs::create_dir_all(d.join("cryptex-rosetta")).unwrap();
        fs::write(d.join("system.tsv"), "header\n").unwrap();
        fs::write(d.join("cryptex-app.tsv"), "header\n").unwrap();
        let rows: String = [
            "System/Library/Rosetta",
            "System/Library/dyld/dyld_shared_cache_x86_64",
            "System/x86Support",
            "System/x86Support/System/Library/dyld/dyld_shared_cache_x86_64",
        ]
        .iter()
        .map(|p| format!("/{p}\tf\t644\t0\t0\t1\t0\t0\t\n"))
        .collect();
        fs::write(d.join("cryptex-rosetta.tsv"), format!("header\n{rows}")).unwrap();
        let got: Vec<String> = layers(&d).unwrap().into_keys().collect();
        fs::remove_dir_all(&d).unwrap();
        assert_eq!(got, ["System/Library/Rosetta", "System/Library/dyld/dyld_shared_cache_x86_64"]);
    }

    #[test]
    fn the_companion_programs_are_translated_in_every_mode_but_none() {
        let assets = std::env::temp_dir().join(format!("anathema-companion-{}", std::process::id()));
        let macos = assets.join("Anathema.app/Contents/MacOS");
        fs::create_dir_all(&macos).unwrap();
        for name in COMPANION_PROGRAMS {
            // thin, 64 bit, arm64
            fs::write(macos.join(name), [0xCF, 0xFA, 0xED, 0xFE, 0x0C, 0, 0, 1]).unwrap();
        }
        for mode in ["all", "minimal", "list:x"] {
            let got: Vec<String> = companion_programs(&assets, mode).unwrap().into_iter().map(|x| x.0).collect();
            assert_eq!(got, ["Applications/Anathema.app/Contents/MacOS/Anathema", "Applications/Anathema.app/Contents/MacOS/anathema-update-helper"]);
        }
        assert!(companion_programs(&assets, "none").unwrap().is_empty());
        fs::remove_file(macos.join(COMPANION_PROGRAMS[1])).unwrap();
        assert!(companion_programs(&assets, "all").is_err());
        fs::remove_dir_all(&assets).unwrap();
    }

    #[test]
    fn aot_lists() {
        assert!(aot_list("minimal").contains("System/Library/CoreServices/Dock.app/Contents/MacOS/Dock"));
        assert!(aot_list("all").len() > 900);
        assert!(!aot_list("all").contains("usr/bin/shortcuts"));
        assert!(aot_list("none").is_empty());
    }

    #[test]
    fn no_more_translators_run_than_the_memory_holds() {
        let gib = |n: u64| Some(n << 30);
        // 4 GB with 8 threads, 8 GB with 16: half the threads would not fit
        assert_eq!(aot_workers(8, 2, 1072, gib(3)), 2);
        assert_eq!(aot_workers(16, 2, 1072, gib(6)), 4);
        // enough memory, or none known: as before
        assert_eq!(aot_workers(16, 2, 1072, gib(28)), 8);
        assert_eq!(aot_workers(16, 2, 1072, None), 8);
        // never none
        assert_eq!(aot_workers(8, 2, 1072, Some(200 << 20)), 1);
        assert_eq!(aot_workers(1, 2, 1072, gib(3)), 1);
        assert_eq!(aot_workers(8, 2, 0, gib(28)), 1);
        assert_eq!(aot_workers(8, 2, 3, gib(28)), 3);
        // one thread each, what a build uses unless ANATHEMA_AOT_THREADS says otherwise
        assert_eq!(aot_workers(8, 1, 1072, gib(28)), 8);
        assert_eq!(aot_workers(8, 1, 1072, gib(6)), 4);
    }

    #[test]
    fn a_program_that_failed_is_tried_once_more_alone() {
        let mut asked = vec![];
        let still = try_alone(vec!["a".into(), "b".into(), "c".into()], |rel| {
            asked.push(rel.to_string());
            ensure!(rel == "b", "exit None");
            Ok(())
        });
        assert_eq!(asked, ["a", "b", "c"], "each once, one after the other");
        assert_eq!(still, HashSet::from(["a".to_string(), "c".to_string()]));
        assert!(try_alone(vec![], |_| panic!("nothing failed")).is_empty());
    }

    #[test]
    fn another_backend_makes_the_outputs_stale() {
        let none = Path::new("/nonexistent");
        let key = |backend, glue| super::aot_key(none, none, backend, glue);
        assert_eq!(key("cranelift", "clang"), key("cranelift", "clang"));
        assert_ne!(key("cranelift", "clang"), key("c", "clang"));
        assert_ne!(key("cranelift", "clang"), key("cranelift", "cranelift"));
    }

    #[cfg(unix)]
    #[test]
    fn backend_check_reads_m27aot_backends() {
        use std::os::unix::fs::PermissionsExt;
        let d = std::env::temp_dir().join(format!("anathema-backends-{}", std::process::id()));
        fs::create_dir_all(&d).unwrap();
        let tool = d.join("m27aot");
        for (out, cl) in [("c", false), ("c\ncranelift", true)] {
            fs::write(&tool, format!("#!/bin/sh\n[ \"$1\" = --backends ] && printf '{out}\\n'\n")).unwrap();
            fs::set_permissions(&tool, fs::Permissions::from_mode(0o755)).unwrap();
            assert!(check_backend(&tool, "c").is_ok());
            assert_eq!(check_backend(&tool, "cranelift").is_ok(), cl);
        }
        // an m27aot from before --backends answers nothing: not a cranelift build
        fs::write(&tool, "#!/bin/sh\nexit 1\n").unwrap();
        let e = check_backend(&tool, "cranelift").unwrap_err();
        assert_eq!(e.downcast_ref::<crate::Fail>().unwrap().code, "assets");
        let _ = fs::remove_dir_all(&d);
    }
}
