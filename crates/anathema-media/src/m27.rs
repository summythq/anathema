//! macOS 27 inputs for the r273 pipeline, taken from Apple's public installer media instead of a
//! running Mac. Work in progress: `ls` explores an InstallAssistant.pkg / SharedSupport.dmg.

use crate::kdk::{hfs::Hfs, udif::Udif, xar::Xar};
use crate::readat::{FileAt, ReadAt};
use crate::tahoe::OwnedSection;
use crate::{aea, apfs, hash, http, manifest, plist, zip};
use anyhow::{anyhow, bail, Context, Result};
use sha2::Digest;
use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub type Src = Arc<dyn ReadAt + Send + Sync>;

/// A local path or an http(s) URL as a random-access source.
pub fn open_any(s: &str) -> Result<Src> {
    if s.starts_with("http://") || s.starts_with("https://") {
        Ok(Arc::new(http::Remote::open(http::client()?, s)?))
    } else {
        Ok(Arc::new(FileAt::open(Path::new(s)).with_context(|| format!("opening {s}"))?))
    }
}

/// SharedSupport.dmg from a dmg, an `InstallAssistant.pkg` (xar) or an `Install macOS*.app`, local or remote.
pub fn shared_support(s: &str) -> Result<Src> {
    let p = Path::new(s);
    if p.is_dir() {
        return open_any(&p.join("Contents/SharedSupport/SharedSupport.dmg").to_string_lossy());
    }
    let src = open_any(s)?;
    let mut magic = [0u8; 4];
    src.read_exact_at(0, &mut magic)?;
    if &magic != b"xar!" {
        return Ok(src);
    }
    let xar = Xar::open(src.clone()).context("reading the package")?;
    let name = xar.paths().find(|p| *p == "SharedSupport.dmg" || p.ends_with("/SharedSupport.dmg")).ok_or_else(|| anyhow!("no SharedSupport.dmg in the package"))?.to_string();
    let f = xar.file(&name)?;
    if f.encoding != "application/octet-stream" {
        bail!("SharedSupport.dmg is stored as {} in the package, not supported", f.encoding);
    }
    if f.offset.checked_add(f.length).is_none_or(|e| e > src.len()) {
        bail!("SharedSupport.dmg runs past the end of the package");
    }
    Ok(Arc::new(OwnedSection { inner: src, start: f.offset, size: f.length }))
}

/// The HFS+ volume inside SharedSupport.dmg.
pub fn shared_support_hfs(s: &str) -> Result<Hfs> {
    let udif = Udif::open(shared_support(s)?).context("reading SharedSupport.dmg")?;
    let i = udif.find_hfs()?;
    Hfs::open(Arc::new(udif.open_partition(i)?)).context("reading the HFS+ volume")
}

/// Prints the volume tree (two levels) and every zip's member list.
pub fn ls(s: &str, all: bool) -> Result<()> {
    let hfs = Arc::new(shared_support_hfs(s)?);
    let mut stack = vec![String::new()];
    while let Some(dir) = stack.pop() {
        for (name, size) in hfs.list_dir(&dir)? {
            let path = if dir.is_empty() { name.clone() } else { format!("{dir}/{name}") };
            match size {
                None => {
                    println!("{path}/");
                    stack.push(path);
                }
                Some(n) => {
                    println!("{path}\t{n}");
                    if name.ends_with(".zip") {
                        let f = hfs.open_file(&path)?;
                        let z = zip::Zip::open(&f)?;
                        for e in &z.entries {
                            if all || !e.name.contains("/payloadv2/payload.") || e.name.ends_with(".000") {
                                println!("  {}\t{}\t{}\tm{}", e.name, e.size, e.csize, e.method);
                            }
                        }
                    }
                }
            }
        }
    }
    Ok(())
}

/// The largest zip in `com_apple_MobileAsset_MacSoftwareUpdate/` (the full OS asset).
pub fn asset_zip(hfs: &Hfs) -> Result<(String, crate::kdk::hfs::HfsFile)> {
    const DIR: &str = "com_apple_MobileAsset_MacSoftwareUpdate";
    let (name, _) = hfs
        .list_dir(DIR)?
        .into_iter()
        .filter(|(n, s)| n.ends_with(".zip") && s.is_some())
        .max_by_key(|(_, s)| s.unwrap())
        .ok_or_else(|| anyhow!("no asset zip in {DIR}"))?;
    let path = format!("{DIR}/{name}");
    Ok((path.clone(), hfs.open_file(&path)?))
}

/// Hex of the first `len` bytes of each named member of the asset zip (stored members only).
pub fn peek(s: &str, members: &[String], len: usize) -> Result<()> {
    let hfs = shared_support_hfs(s)?;
    let (zname, zf) = asset_zip(&hfs)?;
    let z = zip::Zip::open(&zf)?;
    println!("{zname}: {} entries", z.entries.len());
    for m in members {
        let Some(e) = z.find(m) else {
            println!("{m}: not found");
            continue;
        };
        let off = z.data_offset(e)?;
        let mut r = z.reader(e)?;
        let mut b = vec![0u8; len.min(e.size as usize)];
        std::io::Read::read_exact(&mut r, &mut b)?;
        println!("{m}: size {} csize {} method {} data@{off}", e.size, e.csize, e.method);
        for (i, c) in b.chunks(32).enumerate() {
            let hex: String = c.iter().map(|x| format!("{x:02x}")).collect();
            let asc: String = c.iter().map(|&x| if (0x20..0x7f).contains(&x) { x as char } else { '.' }).collect();
            println!("  {:06x} {hex} {asc}", i * 32);
        }
    }
    Ok(())
}

/// Copies one member of the asset zip to `out` (all of it, or the first `limit` bytes).
pub fn member(s: &str, name: &str, out: &Path, limit: Option<u64>) -> Result<u64> {
    let hfs = shared_support_hfs(s)?;
    let (_, zf) = asset_zip(&hfs)?;
    let z = zip::Zip::open(&zf)?;
    let e = z.find(name).ok_or_else(|| anyhow!("{name}: not in the asset zip"))?;
    let r = z.reader(e)?;
    let mut f = std::io::BufWriter::new(std::fs::File::create(out).with_context(|| format!("creating {}", out.display()))?);
    let n = std::io::copy(&mut std::io::Read::take(r, limit.unwrap_or(u64::MAX)), &mut f)?;
    std::io::Write::flush(&mut f)?;
    Ok(n)
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct TreeReport {
    pub files: u64,
    pub dirs: u64,
    pub symlinks: u64,
    pub hardlinks: u64,
    pub bytes: u64,
    pub failed: u64,
    /// Files whose content digest in the archive (`SH1`/`SH2`/`SH3`/`SH5`) was checked and matched.
    pub verified: u64,
}

const META_HEADER: &str = "path\ttype\tmode\tuid\tgid\tflags\tsize\tsha256\ttarget\txattrs\tmtime\tblob\txattr_values\n";

/// Where extracted file contents go. `Tree` writes every entry under its own name (symlinks, modes and hard links
/// where the host has them). `Blobs` writes only file contents, one numbered file per inode under `b/`, and leaves
/// names, links, modes, owners and times to the TSV: no Apple file name, symlink or mode ever has to exist on the
/// host, which is what a Windows build needs (names with `:` or a trailing dot, 17,000 symlinks, paths past 260).
///
/// `Packs` is `Blobs` in a handful of large files: each content is appended to `p/NNN.pack` at a 4 KiB boundary and
/// the TSV's blob column says `p/NNN.pack@OFFSET` (its length is the size column). A virus scanner that looks at
/// every new file (Windows Defender) then sees a few files instead of 300,000.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum Store {
    #[default]
    Tree,
    Blobs,
    Packs,
}

/// A pack is closed and the next one begun once it passes this size.
const PACK_MAX: u64 = 4 << 30;

/// The blob column's file for blob number `n` (4096 per folder).
pub fn blob_name(n: u64) -> String {
    format!("b/{:03x}/{n:06x}", n >> 12)
}

struct Sink {
    store: Store,
    root: PathBuf,
    next: u64,
    /// the open pack and its number
    pack: Option<(std::fs::File, u64)>,
    /// where the last content in the pack began: an empty one leaves the position where it was
    last_start: Option<u64>,
}

impl Sink {
    fn new(store: Store, root: &Path) -> Self {
        Sink { store, root: root.to_path_buf(), next: 0, pack: None, last_start: None }
    }

    /// A writer for the content of a new file for `rel`, the host file it is (None in a pack: no times or modes
    /// are set on it) and the blob column. Contents are written in full before the next `open`.
    fn open(&mut self, rel: &str) -> Result<(std::io::BufWriter<std::fs::File>, Option<PathBuf>, String)> {
        use std::io::{Seek, SeekFrom};
        if self.store == Store::Packs {
            let need_new = match &mut self.pack {
                None => true,
                Some((f, _)) => f.stream_position()? >= PACK_MAX,
            };
            if need_new {
                let n = self.pack.as_ref().map(|(_, n)| n + 1).unwrap_or(0);
                let p = self.root.join(format!("p/{n:03}.pack"));
                std::fs::create_dir_all(p.parent().expect("pack folder"))?;
                let f = std::fs::OpenOptions::new().read(true).write(true).create(true).truncate(true).open(&p).with_context(|| format!("creating {}", p.display()))?;
                self.pack = Some((f, n));
                self.last_start = None;
            }
            let (f, n) = self.pack.as_mut().expect("opened above");
            let mut start = f.stream_position()?.div_ceil(4096) * 4096;
            // every content its own place, also after an empty one: a place is a content's identity (two files
            // that are not hard links must never look like one)
            if self.last_start == Some(start) {
                start += 4096;
            }
            self.last_start = Some(start);
            f.seek(SeekFrom::Start(start))?;
            // a duplicate handle shares the file position, so the next `open` finds the end where this one left it
            let w = f.try_clone()?;
            return Ok((std::io::BufWriter::with_capacity(4 << 20, w), None, format!("p/{n:03}.pack@{start}")));
        }
        let (p, blob) = self.file(rel)?;
        let f = std::fs::File::create(&p).with_context(|| format!("creating {}", p.display()))?;
        Ok((std::io::BufWriter::with_capacity(4 << 20, f), Some(p), blob))
    }

    /// Where the content of a new file for `rel` goes, in a store of files: (host path, blob column).
    fn file(&mut self, rel: &str) -> Result<(PathBuf, String)> {
        match self.store {
            Store::Tree => {
                let p = self.root.join(rel);
                if let Some(d) = p.parent() {
                    std::fs::create_dir_all(d).with_context(|| format!("creating {}", d.display()))?;
                }
                if p.symlink_metadata().is_ok_and(|m| !m.is_dir()) {
                    let _ = std::fs::remove_file(&p);
                }
                Ok((p, String::new()))
            }
            Store::Blobs => {
                let n = self.next;
                self.next += 1;
                let b = blob_name(n);
                let p = self.root.join(&b);
                if n & 0xfff == 0 {
                    let d = p.parent().expect("blob folder");
                    std::fs::create_dir_all(d).with_context(|| format!("creating {}", d.display()))?;
                }
                Ok((p, b))
            }
            Store::Packs => unreachable!("packs are written through open"),
        }
    }

    fn tree(&self) -> bool {
        self.store == Store::Tree
    }
}

/// Where a blob column points: (host file, offset); the length is the row's size. `p/000.pack@8192` or `b/000/000001`.
pub fn blob_location(part_dir: &Path, blob: &str) -> (PathBuf, u64) {
    match blob.rsplit_once('@').and_then(|(f, o)| Some((f, o.parse::<u64>().ok()?))) {
        Some((f, off)) => (part_dir.join(f), off),
        None => (part_dir.join(blob), 0),
    }
}

/// The content of `rel` (no leading slash) in an extracted part, whichever store wrote it.
pub fn read_content(part_dir: &Path, tsv: &Path, rel: &str) -> Option<Vec<u8>> {
    let named = part_dir.join(rel);
    if named.is_file() {
        return std::fs::read(named).ok();
    }
    let want = format!("/{rel}");
    let text = std::fs::read_to_string(tsv).ok()?;
    let row: Vec<&str> = text.lines().find(|l| l.split('\t').next() == Some(want.as_str()))?.split('\t').collect();
    let blob = row.get(11).filter(|b| !b.is_empty())?;
    let size: u64 = row.get(6)?.parse().ok()?;
    let (f, off) = blob_location(part_dir, blob);
    let mut fh = std::fs::File::open(f).ok()?;
    std::io::Seek::seek(&mut fh, std::io::SeekFrom::Start(off)).ok()?;
    let mut v = vec![0u8; size as usize];
    std::io::Read::read_exact(&mut fh, &mut v).ok()?;
    Some(v)
}

fn esc(s: &str) -> String {
    s.replace('\n', "\\n").replace('\t', "\\t")
}

/// One row of the meta TSV (without the trailing newline).
#[allow(clippy::too_many_arguments)]
fn meta_row(path: &str, ty: char, mode: u16, uid: u32, gid: u32, flags: u32, size: u64, sha: &str, target: &str, xattrs: &[(String, Vec<u8>)], mtime: Option<u64>, blob: &str) -> String {
    use base64::Engine;
    let mtime = mtime.map(|t| t.to_string()).unwrap_or_default();
    let names: Vec<&str> = xattrs.iter().map(|(n, _)| n.as_str()).collect();
    // name=base64(value), so a build can carry them (core --carry-meta); the names column stays as it was
    let values: Vec<String> = xattrs.iter().map(|(n, v)| format!("{n}={}", base64::engine::general_purpose::STANDARD.encode(v))).collect();
    format!("{}\t{ty}\t{:o}\t{uid}\t{gid}\t{flags:x}\t{size}\t{sha}\t{}\t{}\t{mtime}\t{blob}\t{}", esc(path), mode & 0o7777, esc(target), esc(&names.join(",")), esc(&values.join(",")))
}

struct Tee<W: Write> {
    w: W,
    h: sha2::Sha256,
}

impl<W: Write> Write for Tee<W> {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        let n = self.w.write(b)?;
        self.h.update(&b[..n]);
        Ok(n)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.w.flush()
    }
}

fn xattr_list(v: &apfs::Volume, i: &apfs::Inode) -> Vec<(String, Vec<u8>)> {
    // names first: a compressed file's resource fork is never read just to be left out
    v.xattr_names(i.id)
        .unwrap_or_default()
        .into_iter()
        .filter(|n| !(i.compressed() && (n == "com.apple.decmpfs" || n == "com.apple.ResourceFork")) && n != "com.apple.fs.symlink")
        .map(|n| {
            let val = v.xattr(i.id, &n).ok().flatten().unwrap_or_default();
            (n, val)
        })
        .collect()
}

#[cfg(unix)]
fn set_mode(p: &Path, mode: u16) {
    use std::os::unix::fs::PermissionsExt;
    let _ = std::fs::set_permissions(p, std::fs::Permissions::from_mode((mode & 0o7777) as u32));
}

/// Writes the whole volume under `out` (as `store` says) and one meta row per entry to `meta`.
pub fn write_tree(v: &apfs::Volume, out: &Path, meta: &mut dyn Write, keep_going: bool, store: Store) -> Result<TreeReport> {
    std::fs::create_dir_all(out).with_context(|| format!("creating {}", out.display()))?;
    meta.write_all(META_HEADER.as_bytes())?;
    let mut sink = Sink::new(store, out);
    let mut rep = TreeReport::default();
    let mut dirs: Vec<(PathBuf, u16, usize)> = Vec::new();
    // inode -> (first name, its blob)
    let mut links: HashMap<u64, (String, String)> = HashMap::new();
    let mut stack = vec![(String::new(), 2u64)];
    let mut last = std::time::Instant::now();
    while let Some((dir, id)) = stack.pop() {
        for d in v.list_dir(id)? {
            let rel = format!("{dir}/{}", d.name);
            let dest = out.join(rel.trim_start_matches('/'));
            let i = v.inode(d.id).with_context(|| format!("inode of {rel}"))?;
            let mt = Some(i.mtime);
            if i.is_dir() {
                if sink.tree() {
                    std::fs::create_dir(&dest).with_context(|| format!("creating {}", dest.display()))?;
                    dirs.push((dest, i.mode, rel.matches('/').count()));
                }
                rep.dirs += 1;
                writeln!(meta, "{}", meta_row(&rel, 'd', i.mode, i.uid, i.gid, i.bsd_flags, 0, "", "", &xattr_list(v, &i), mt, ""))?;
                stack.push((rel, d.id));
            } else if i.is_symlink() {
                let target = v.readlink(&i).with_context(|| format!("reading link {rel}"))?;
                #[cfg(unix)]
                if sink.tree() {
                    std::os::unix::fs::symlink(&target, &dest).with_context(|| format!("creating link {}", dest.display()))?;
                }
                rep.symlinks += 1;
                writeln!(meta, "{}", meta_row(&rel, 'l', i.mode, i.uid, i.gid, i.bsd_flags, 0, "", &target, &xattr_list(v, &i), mt, ""))?;
            } else if i.is_file() {
                if i.nlink > 1 {
                    if let Some((first, blob)) = links.get(&d.id) {
                        if sink.tree() {
                            let src = out.join(first.trim_start_matches('/'));
                            if std::fs::hard_link(&src, &dest).is_err() {
                                std::fs::copy(&src, &dest).with_context(|| format!("copying {} to {}", src.display(), dest.display()))?;
                            }
                        }
                        rep.hardlinks += 1;
                        writeln!(meta, "{}", meta_row(&rel, 'h', i.mode, i.uid, i.gid, i.bsd_flags, i.logical_size(), "", first, &xattr_list(v, &i), mt, blob))?;
                        continue;
                    }
                }
                let (w, path, blob) = sink.open(rel.trim_start_matches('/'))?;
                if i.nlink > 1 {
                    links.insert(d.id, (rel.clone(), blob.clone()));
                }
                let mut tee = Tee { w, h: sha2::Sha256::new() };
                let res = v.write_file(&i, &mut tee, &mut |_| {}).and_then(|n| {
                    tee.flush()?;
                    Ok(n)
                });
                let sha = match res {
                    Ok(n) => {
                        rep.files += 1;
                        rep.bytes += n;
                        hash::hex(&tee.h.finalize())
                    }
                    Err(e) if keep_going => {
                        rep.failed += 1;
                        format!("FAILED:{}", esc(&format!("{e:#}")))
                    }
                    Err(e) => return Err(e.context(format!("extracting {rel}"))),
                };
                if let (Ok(f), Some(_)) = (tee.w.into_inner(), &path) {
                    let _ = f.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_nanos(i.mtime));
                    drop(f);
                }
                #[cfg(unix)]
                if let (true, Some(p)) = (sink.tree(), &path) {
                    set_mode(p, i.mode);
                }
                writeln!(meta, "{}", meta_row(&rel, 'f', i.mode, i.uid, i.gid, i.bsd_flags, i.logical_size(), &sha, "", &xattr_list(v, &i), mt, &blob))?;
                if last.elapsed() > std::time::Duration::from_secs(2) {
                    eprint!("\r  {} files {:.2} GB   ", rep.files, rep.bytes as f64 / 1e9);
                    last = std::time::Instant::now();
                }
            } else {
                writeln!(meta, "{}", meta_row(&rel, '?', i.mode, i.uid, i.gid, i.bsd_flags, 0, "", "", &[], mt, ""))?;
            }
        }
    }
    meta.flush()?;
    dirs.sort_by_key(|d| std::cmp::Reverse(d.2));
    for (p, mode, _) in &dirs {
        #[cfg(unix)]
        set_mode(p, *mode);
        let _ = (p, mode);
    }
    eprintln!("\r  {} files, {} dirs, {} symlinks, {} hard links, {:.2} GB, {} failed", rep.files, rep.dirs, rep.symlinks, rep.hardlinks, rep.bytes as f64 / 1e9, rep.failed);
    Ok(rep)
}

/// Hard links of an installer payload (`links.txt`): the path that carries the data, and the other
/// paths that are the same file. Paths have no leading slash.
pub type HardLinks = HashMap<String, Vec<String>>;

/// `links.txt` is a list of groups: `=path` (the path whose data is in the payload) followed by
/// one `+path` per further name of the same file.
pub fn parse_links(text: &str) -> Result<HardLinks> {
    let mut out = HardLinks::new();
    let mut head: Option<String> = None;
    for (i, l) in text.lines().enumerate().filter(|(_, l)| !l.is_empty()) {
        match (l.as_bytes()[0], &l[1..]) {
            (b'=', p) => {
                head = Some(p.to_string());
                out.entry(p.to_string()).or_default();
            }
            (b'+', p) => out.get_mut(head.as_deref().ok_or_else(|| anyhow!("links.txt line {}: `+` before any `=`", i + 1))?).unwrap().push(p.to_string()),
            _ => bail!("links.txt line {}: not `=path` or `+path`", i + 1),
        }
    }
    out.retain(|_, v| !v.is_empty());
    Ok(out)
}

/// Path prefixes to keep (relative to the volume root, no slashes at either end). Empty keeps everything.
#[derive(Debug, Default, Clone)]
pub struct Filter(Vec<String>);

impl Filter {
    pub fn new(prefixes: &[String]) -> Self {
        let v: Vec<String> = prefixes.iter().flat_map(|p| p.split(',')).map(|p| p.trim().trim_start_matches("./").trim_matches('/').to_string()).collect();
        // an empty prefix is the root: everything
        if v.iter().any(String::is_empty) {
            return Filter(Vec::new());
        }
        Filter(v)
    }
    fn under(&self, path: &str) -> bool {
        self.0.is_empty() || self.0.iter().any(|f| path == f || (path.len() > f.len() && path.starts_with(f.as_str()) && path.as_bytes()[f.len()] == b'/'))
    }
    /// A folder that holds a kept prefix (kept itself so the tree has its modes).
    fn ancestor(&self, path: &str) -> bool {
        self.0.iter().any(|f| f.len() > path.len() && f.starts_with(path) && f.as_bytes()[path.len()] == b'/')
    }
}

/// The archive's time in nanoseconds since 1970 (0 before it), straight from its fields: a SystemTime on Windows
/// keeps only 100 ns steps, and APFS stores the full value.
fn aa_ns(t: Option<crate::aa::Timestamp>) -> Option<u64> {
    t.map(|t| if t.secs < 0 { 0 } else { t.secs as u64 * 1_000_000_000 + u64::from(t.nanos) })
}

fn aa_time(t: Option<crate::aa::Timestamp>) -> Option<std::time::SystemTime> {
    let t = t?;
    let d = std::time::Duration::new(t.secs.unsigned_abs(), t.nanos);
    if t.secs >= 0 {
        std::time::UNIX_EPOCH.checked_add(d)
    } else {
        std::time::UNIX_EPOCH.checked_sub(d)
    }
}

/// The content digest the archive carries for an entry, if any: (field, expected bytes).
fn aa_digest(e: &crate::aa::Entry) -> Option<(&str, &[u8])> {
    e.fields.iter().find_map(|f| match &f.value {
        crate::aa::Value::Hash(h) if matches!(f.name.as_str(), "SH1" | "SH2" | "SH3" | "SH5") => Some((f.name.as_str(), h.as_slice())),
        _ => None,
    })
}

enum ArchiveHash {
    Sha1(sha1::Sha1),
    Sha256(sha2::Sha256),
    Sha384(sha2::Sha384),
    Sha512(sha2::Sha512),
}

impl ArchiveHash {
    fn new(field: &str) -> Option<Self> {
        Some(match field {
            "SH1" => ArchiveHash::Sha1(sha1::Sha1::new()),
            "SH2" => ArchiveHash::Sha256(sha2::Sha256::new()),
            "SH3" => ArchiveHash::Sha384(sha2::Sha384::new()),
            "SH5" => ArchiveHash::Sha512(sha2::Sha512::new()),
            _ => return None,
        })
    }
    fn update(&mut self, b: &[u8]) {
        match self {
            ArchiveHash::Sha1(h) => h.update(b),
            ArchiveHash::Sha256(h) => h.update(b),
            ArchiveHash::Sha384(h) => h.update(b),
            ArchiveHash::Sha512(h) => h.update(b),
        }
    }
    fn finish(self) -> Vec<u8> {
        match self {
            ArchiveHash::Sha1(h) => h.finalize().to_vec(),
            ArchiveHash::Sha256(h) => h.finalize().to_vec(),
            ArchiveHash::Sha384(h) => h.finalize().to_vec(),
            ArchiveHash::Sha512(h) => h.finalize().to_vec(),
        }
    }
}

/// Writes an Apple Archive stream (the system payload of an installer) under `out` with the layout
/// and meta rows of [`write_tree`]. `filter` keeps only paths under its prefixes (the whole stream is
/// still read). `links` makes the extra names of hard-linked files. When an entry carries a content
/// digest it is checked; a mismatch is an error, or counted in `failed` with `keep_going`.
pub fn write_aa_tree<R: std::io::Read>(r: R, out: &Path, meta: &mut dyn Write, filter: &Filter, links: &HardLinks, keep_going: bool, store: Store) -> Result<TreeReport> {
    use crate::aa::Kind;
    std::fs::create_dir_all(out).with_context(|| format!("creating {}", out.display()))?;
    meta.write_all(META_HEADER.as_bytes())?;
    let mut sink = Sink::new(store, out);
    let mut rep = TreeReport::default();
    // (path, mode, mtime, depth)
    let mut dirs: Vec<(PathBuf, u16, Option<std::time::SystemTime>, usize)> = Vec::new();
    let mut last = std::time::Instant::now();
    let mut rd = crate::aa::Reader::new(r);
    let mut buf = vec![0u8; 1 << 20];
    while let Some(e) = rd.next_entry()? {
        let path = e.path.trim_start_matches("./").trim_start_matches('/').trim_end_matches('/').to_string();
        if path.is_empty() {
            continue;
        }
        let rel = format!("/{path}");
        let mode = e.mode.unwrap_or(0) as u16;
        let (uid, gid, flags) = (e.uid.unwrap_or(0), e.gid.unwrap_or(0), e.flags.unwrap_or(0) as u32);
        let mt = aa_ns(e.mtime);
        let dest = out.join(&path);
        let mkparent = |d: &Path| -> Result<()> {
            match d.parent() {
                Some(p) => std::fs::create_dir_all(p).with_context(|| format!("creating {}", p.display())),
                None => Ok(()),
            }
        };
        let clear = |d: &Path| {
            if d.symlink_metadata().is_ok_and(|m| !m.is_dir()) {
                let _ = std::fs::remove_file(d);
            }
        };
        match e.kind {
            Kind::Dir => {
                if !(filter.under(&path) || filter.ancestor(&path)) {
                    continue;
                }
                if sink.tree() {
                    std::fs::create_dir_all(&dest).with_context(|| format!("creating {}", dest.display()))?;
                    dirs.push((dest, mode, aa_time(e.mtime), path.matches('/').count()));
                }
                let x: Vec<(String, Vec<u8>)> = rd.xattrs()?.iter().map(|x| (x.name.clone(), x.value.clone())).collect();
                rep.dirs += 1;
                writeln!(meta, "{}", meta_row(&rel, 'd', mode, uid, gid, flags, 0, "", "", &x, mt, ""))?;
            }
            Kind::Symlink => {
                if !filter.under(&path) {
                    continue;
                }
                let target = e.link.clone().ok_or_else(|| anyhow!("{path}: symlink without a target"))?;
                if sink.tree() {
                    mkparent(&dest)?;
                    clear(&dest);
                    #[cfg(unix)]
                    std::os::unix::fs::symlink(&target, &dest).with_context(|| format!("creating link {}", dest.display()))?;
                }
                let x: Vec<(String, Vec<u8>)> = rd.xattrs()?.iter().map(|x| (x.name.clone(), x.value.clone())).collect();
                rep.symlinks += 1;
                writeln!(meta, "{}", meta_row(&rel, 'l', mode, uid, gid, flags, 0, "", &target, &x, mt, ""))?;
            }
            Kind::File => {
                // every wanted name of this file: its own path, then the hard links
                let mut names: Vec<&str> = Vec::new();
                if filter.under(&path) {
                    names.push(&path);
                }
                for l in links.get(&path).into_iter().flatten() {
                    if filter.under(l) {
                        names.push(l);
                    }
                }
                if names.is_empty() {
                    continue;
                }
                let (mut w, first, blob) = sink.open(names[0])?;
                let mut h = sha2::Sha256::new();
                let digest = aa_digest(&e);
                let mut ah = digest.and_then(|(n, _)| ArchiveHash::new(n));
                let res = (|| -> Result<u64> {
                    let mut n = 0u64;
                    loop {
                        let k = std::io::Read::read(&mut rd, &mut buf)?;
                        if k == 0 {
                            break;
                        }
                        w.write_all(&buf[..k])?;
                        h.update(&buf[..k]);
                        if let Some(a) = ah.as_mut() {
                            a.update(&buf[..k]);
                        }
                        n += k as u64;
                    }
                    w.flush()?;
                    if n != e.data_len {
                        bail!("wrote {n} of {} bytes", e.data_len);
                    }
                    if let (Some(a), Some((name, want))) = (ah.take(), digest) {
                        if a.finish() != want {
                            bail!("{name} digest in the archive does not match the data");
                        }
                    }
                    Ok(n)
                })();
                let x: Vec<(String, Vec<u8>)> = rd.xattrs()?.iter().map(|x| (x.name.clone(), x.value.clone())).collect();
                let sha = match res {
                    Ok(n) => {
                        rep.files += 1;
                        rep.bytes += n;
                        if digest.is_some() {
                            rep.verified += 1;
                        }
                        hash::hex(&h.finalize())
                    }
                    Err(err) if keep_going => {
                        rep.failed += 1;
                        format!("FAILED:{}", esc(&format!("{err:#}")))
                    }
                    Err(err) => return Err(err.context(format!("extracting {path}"))),
                };
                if let (Ok(f), Some(_)) = (w.into_inner(), &first) {
                    if let Some(t) = aa_time(e.mtime) {
                        let _ = f.set_modified(t);
                    }
                }
                #[cfg(unix)]
                if let (true, Some(p)) = (sink.tree(), &first) {
                    set_mode(p, mode);
                }
                writeln!(meta, "{}", meta_row(&format!("/{}", names[0]), 'f', mode, uid, gid, flags, e.data_len, &sha, "", &x, mt, &blob))?;
                for l in &names[1..] {
                    if let (true, Some(first)) = (sink.tree(), &first) {
                        let d = out.join(l);
                        mkparent(&d)?;
                        clear(&d);
                        if std::fs::hard_link(first, &d).is_err() {
                            std::fs::copy(first, &d).with_context(|| format!("copying {} to {}", first.display(), d.display()))?;
                        }
                    }
                    rep.hardlinks += 1;
                    writeln!(meta, "{}", meta_row(&format!("/{l}"), 'h', mode, uid, gid, flags, e.data_len, "", &format!("/{}", names[0]), &x, mt, &blob))?;
                }
                if last.elapsed() > std::time::Duration::from_secs(2) {
                    eprint!("\r  {} files {:.2} GB   ", rep.files, rep.bytes as f64 / 1e9);
                    last = std::time::Instant::now();
                }
            }
            Kind::Metadata => {}
            k => {
                if filter.under(&path) {
                    writeln!(meta, "{}", meta_row(&rel, '?', mode, uid, gid, flags, 0, "", &format!("{k:?}"), &[], mt, ""))?;
                }
            }
        }
    }
    meta.flush()?;
    dirs.sort_by_key(|d| std::cmp::Reverse(d.3));
    for (p, mode, mtime, _) in &dirs {
        if let (Some(t), Ok(f)) = (mtime, std::fs::File::open(p)) {
            let _ = f.set_modified(*t);
        }
        #[cfg(unix)]
        set_mode(p, *mode);
        let _ = (p, mode);
    }
    eprintln!("\r  {} files, {} dirs, {} symlinks, {} hard links, {:.2} GB, {} digests checked, {} failed", rep.files, rep.dirs, rep.symlinks, rep.hardlinks, rep.bytes as f64 / 1e9, rep.verified, rep.failed);
    Ok(rep)
}

#[derive(Debug, Default, Clone)]
pub struct ExtractOpts {
    /// Subset of "system", "cryptex-os", "cryptex-rosetta"; empty means all three.
    pub parts: Vec<String>,
    /// For a single APFS image: which part it is.
    pub part_as: Option<String>,
    pub work: Option<PathBuf>,
    pub keep_going: bool,
    /// Overrides the member path of the SystemOS cryptex.
    pub systemos: Option<String>,
    /// Print the component to member mapping and stop.
    pub plan: bool,
    /// Installer sources: only paths under these prefixes (relative to the volume root) are written.
    pub filter: Vec<String>,
    /// Named tree or content blobs (see [`Store`]).
    pub store: Store,
    /// Installer sources: rebuild each cryptex as a complete APFS image (`<work>/<part>.img`,
    /// every fork LZBITMAP-encoded) and walk that. Only for someone who needs the image itself;
    /// by default the files come straight from the patch (see `ridiff::apply_skeleton`).
    pub full_images: bool,
}

const PARTS: [(&str, &str); 4] = [
    ("system", "OS"),
    ("cryptex-os", "Cryptex1,SystemOS"),
    ("cryptex-app", "Cryptex1,AppOS"),
    ("cryptex-rosetta", "Cryptex1,RosettaOS"),
];

fn component(part: &str) -> Result<&'static str> {
    PARTS.iter().find(|(p, _)| *p == part).map(|(_, c)| *c).ok_or_else(|| anyhow!("unknown part {part:?}, expected system, cryptex-os, cryptex-app or cryptex-rosetta"))
}

/// The path the most identities agree on (first seen wins a tie), with every candidate and its count.
fn most_common(paths: &[&str]) -> Option<(String, Vec<(String, usize)>)> {
    let mut counts: Vec<(String, usize)> = Vec::new();
    for p in paths {
        match counts.iter_mut().find(|(q, _)| q == p) {
            Some(c) => c.1 += 1,
            None => counts.push((p.to_string(), 1)),
        }
    }
    let mut best: Option<&(String, usize)> = None;
    for c in &counts {
        if best.is_none_or(|b| c.1 > b.1) {
            best = Some(c);
        }
    }
    best.map(|b| (b.0.clone(), counts.clone()))
}

/// Makes `file` with `produce` unless a finished copy (marked by `<file>.done`) is already there.
fn materialize(file: &Path, produce: impl FnOnce(&mut std::io::BufWriter<std::fs::File>) -> Result<()>) -> Result<()> {
    let mut marker = file.as_os_str().to_owned();
    marker.push(".done");
    let marker = PathBuf::from(marker);
    if marker.exists() && file.exists() {
        eprintln!("reusing {}", file.display());
        return Ok(());
    }
    let _ = std::fs::remove_file(&marker);
    if let Some(p) = file.parent() {
        std::fs::create_dir_all(p)?;
    }
    let mut w = std::io::BufWriter::with_capacity(4 << 20, std::fs::File::create(file).with_context(|| format!("creating {}", file.display()))?);
    produce(&mut w)?;
    w.flush()?;
    std::fs::write(&marker, b"")?;
    Ok(())
}

fn decrypt_to<'a>(open: &dyn Fn() -> Result<Box<dyn std::io::Read + 'a>>, file: &Path) -> Result<()> {
    materialize(file, |w| {
        let h = aea::read_header(&mut open()?)?;
        let key = aea::archive_key(&h, &aea::fetch_key_pem(&h)?)?;
        let mut last = std::time::Instant::now();
        aea::decrypt(&key, &mut open()?, w, &mut |n, t| {
            if last.elapsed() > std::time::Duration::from_secs(2) {
                eprint!("\r  decrypting {:5.1}%", n as f64 * 100.0 / t as f64);
                last = std::time::Instant::now();
            }
        })?;
        eprintln!();
        Ok(())
    })
}

fn file_source(p: &Path) -> Result<Src> {
    Ok(Arc::new(FileAt::open(p).with_context(|| format!("opening {}", p.display()))?))
}

struct Planned {
    part: String,
    comp: &'static str,
    member: String,
}

fn how(z: &zip::Zip, member: &str) -> Result<&'static str> {
    let e = z.find(member).ok_or_else(|| anyhow!("{member}: not in the archive"))?;
    Ok(if member.ends_with(".aea") {
        "aea (decrypt into work)"
    } else if e.method == 0 {
        "stored (read in place)"
    } else {
        "deflate (inflate into work)"
    })
}

fn plan_parts(z: &zip::Zip, m: &manifest::Manifest, parts: &[String], systemos: Option<&str>) -> Result<Vec<Planned>> {
    let mut out = Vec::new();
    for part in parts {
        let comp = component(part)?;
        let paths: Vec<&str> = m.identities.iter().filter_map(|i| i.path(comp)).collect();
        let (mut member, cands) = most_common(&paths).ok_or_else(|| anyhow!("no {comp} in any build identity"))?;
        if cands.len() > 1 {
            eprintln!("{comp}: {} candidate images", cands.len());
            for (p, n) in &cands {
                eprintln!("  {n:3} identities  {p}");
            }
        }
        if comp == "Cryptex1,SystemOS" {
            if let Some(o) = systemos {
                member = o.to_string();
            }
        }
        eprintln!("{part}: {comp} -> {member} [{}]", how(z, &member)?);
        out.push(Planned { part: part.clone(), comp, member });
    }
    Ok(out)
}

fn open_container(src: Src) -> Result<apfs::Container> {
    let size = src.len();
    apfs::Container::open(Box::new(OwnedSection { inner: src, start: 0, size })).context("reading the APFS container")
}

fn require_empty(dir: &Path) -> Result<()> {
    if dir.is_dir() && std::fs::read_dir(dir)?.next().is_some() {
        bail!("{} is not empty", dir.display());
    }
    Ok(())
}

struct PartResult {
    part: String,
    comp: Option<&'static str>,
    member: Option<String>,
    volume: String,
    snapshot: Option<String>,
    rep: TreeReport,
}

fn tree_part(c: &apfs::Container, part: &str, out: &Path, keep_going: bool, store: Store) -> Result<(String, Option<String>, TreeReport)> {
    let vols = c.volumes()?;
    let index = vols.iter().find(|v| v.role == 1).or(vols.first()).context("container has no volumes")?.index;
    let live = c.open_volume(index)?;
    let snapshot = live.info.snapshots.last().map(|s| s.name.clone());
    let vol = match live.latest_snapshot()? {
        Some(s) => s,
        None => live,
    };
    let name = vol.info.name.clone();
    eprintln!("{part}: volume {name:?} snapshot {snapshot:?}");
    let t = std::time::Instant::now();
    let mut meta = std::io::BufWriter::new(std::fs::File::create(out.join(format!("{part}.tsv")))?);
    let rep = write_tree(&vol, &out.join(part), &mut meta, keep_going, store)?;
    meta.flush()?;
    eprintln!("{part}: done in {:.0}s", t.elapsed().as_secs_f64());
    Ok((name, snapshot, rep))
}

/// The system volume of an installer (InstallAssistant.pkg, SharedSupport.dmg or Install macOS .app,
/// local or http): `AssetData/payloadv2/payload.NNN` of the asset zip, in order, are pbzx/pbzm streams
/// that join into one Apple Archive.
fn installer_system(src: &str, out: &Path, opts: &ExtractOpts) -> Result<(PartResult, Option<String>, Option<String>)> {
    require_empty(&out.join("system"))?;
    let hfs = shared_support_hfs(src)?;
    let (zname, zf) = asset_zip(&hfs)?;
    let zip_file: Src = Arc::new(zf);
    let z = zip::Zip::open(&*zip_file).with_context(|| format!("reading {zname}"))?;
    const PREFIX: &str = "AssetData/payloadv2/payload.";
    let mut payloads: Vec<(u32, &zip::Entry)> = z.entries.iter().filter_map(|e| Some((e.name.strip_prefix(PREFIX)?.parse::<u32>().ok()?, e))).collect();
    payloads.sort_by_key(|p| p.0);
    if payloads.is_empty() {
        bail!("no {PREFIX}NNN in {zname}");
    }
    if let Some(i) = payloads.iter().enumerate().position(|(i, p)| p.0 as usize != i) {
        bail!("{PREFIX}NNN members are not numbered 0..{}: {} comes at position {i}", payloads.len() - 1, payloads[i].0);
    }
    // payload_chunks.txt: `index: decoded bytes` per payload member
    let chunks: Vec<u64> = match z.find("AssetData/payloadv2/payload_chunks.txt") {
        Some(_) => {
            let t = String::from_utf8(z.read("AssetData/payloadv2/payload_chunks.txt")?).context("payload_chunks.txt is not utf-8")?;
            let mut v = Vec::new();
            for l in t.lines().filter(|l| !l.trim().is_empty()) {
                let (i, n) = l.split_once(':').ok_or_else(|| anyhow!("payload_chunks.txt: bad line {l:?}"))?;
                if i.trim().parse::<usize>().ok() != Some(v.len()) {
                    bail!("payload_chunks.txt: expected chunk {}, found {l:?}", v.len());
                }
                v.push(n.trim().parse::<u64>().with_context(|| format!("payload_chunks.txt: {l:?}"))?);
            }
            v
        }
        None => Vec::new(),
    };
    if !chunks.is_empty() && chunks.len() != payloads.len() {
        bail!("payload_chunks.txt lists {} chunks, the asset zip has {} payload members", chunks.len(), payloads.len());
    }
    let links = match z.find("AssetData/payloadv2/links.txt") {
        Some(_) => parse_links(&String::from_utf8(z.read("AssetData/payloadv2/links.txt")?).context("links.txt is not utf-8")?)?,
        None => HardLinks::new(),
    };
    let total: u64 = payloads.iter().map(|p| p.1.csize).sum();
    eprintln!("system: {} payload members, {:.2} GB, {} hard link groups", payloads.len(), total as f64 / 1e9, links.len());
    let mut pending = std::collections::VecDeque::new();
    for (_, e) in &payloads {
        let start = z.data_offset(e)?;
        let raw = std::io::BufReader::with_capacity(4 << 20, crate::tahoe::ArcCursor { r: zip_file.clone(), pos: start, end: start + e.csize });
        let r: Box<dyn std::io::Read + Send> = match e.method {
            0 => Box::new(raw),
            8 => Box::new(flate2::read::DeflateDecoder::new(raw)),
            m => bail!("unsupported zip method {m} for {}", e.name),
        };
        pending.push_back((e.name.clone(), r));
    }
    let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4).min(8);
    let chain = crate::tahoe::Chain::new(pending, threads);
    let sizes = chain.sizes();
    std::fs::create_dir_all(out)?;
    let filter = Filter::new(&opts.filter);
    let t = std::time::Instant::now();
    let mut meta = std::io::BufWriter::new(std::fs::File::create(out.join("system.tsv"))?);
    let rep = write_aa_tree(std::io::BufReader::with_capacity(1 << 20, chain), &out.join("system"), &mut meta, &filter, &links, opts.keep_going, opts.store)?;
    meta.flush()?;
    let secs = t.elapsed().as_secs_f64();
    eprintln!("system: done in {secs:.0}s, {:.1} MB/s of installer payload", total as f64 / 1e6 / secs.max(0.001));
    // every payload member must have been read to its end and decode to the size payload_chunks.txt says
    let got = sizes.lock().unwrap().clone();
    if got.len() != payloads.len() {
        bail!("only {} of {} payload members were read to the end", got.len(), payloads.len());
    }
    // payload_chunks.txt (500 MiB pieces, 14.39 GB in all for 26C5056a) does not match the decoded stream (21.87 GB),
    // so it only cross-checks the member count above
    let decoded: u64 = got.iter().map(|g| g.1).sum();
    eprintln!("system: all {} payload members read to the end, {decoded} bytes decoded", got.len());
    // the build: the volume's own SystemVersion.plist when it was written, else the installer's boot manifest
    let (mut build, mut version) = (None, None);
    let version_plist = read_content(&out.join("system"), &out.join("system.tsv"), "System/Library/CoreServices/SystemVersion.plist");
    if let Some(text) = version_plist.and_then(|b| String::from_utf8(b).ok()) {
        if let Ok(p) = plist::parse(&text) {
            build = p.get("ProductBuildVersion").and_then(plist::Value::as_str).map(str::to_string);
            version = p.get("ProductVersion").and_then(plist::Value::as_str).map(str::to_string);
        }
    }
    if build.is_none() {
        if let Ok(b) = z.read("AssetData/Restore/BootabilityBundle/Restore/BuildManifest.plist") {
            if let Ok(m) = manifest::parse(&b) {
                build = Some(m.build);
                version = Some(m.version);
            }
        }
    }
    Ok((PartResult { part: "system".into(), comp: None, member: Some(format!("{zname}:{PREFIX}NNN")), volume: String::new(), snapshot: None, rep }, build, version))
}

/// Turns an IPSW (local or http), an installer or one APFS image into plain directory trees under `out`.
/// Installer member holding each cryptex, as a full RIDIFF10 image patch.
fn done_marker(file: &Path) -> PathBuf {
    let mut m = file.as_os_str().to_owned();
    m.push(".done");
    PathBuf::from(m)
}

fn ridiff_progress(part: &str) -> impl FnMut(u64, u64) + '_ {
    let mut last = std::time::Instant::now();
    move |a, b| {
        if last.elapsed() > std::time::Duration::from_secs(2) {
            eprint!("\r{part}: {:5.1}%   ", a as f64 * 100.0 / b.max(1) as f64);
            last = std::time::Instant::now();
        }
    }
}

/// `<work>/<part>.img`: the complete cryptex image, every fork LZBITMAP-encoded (reused when
/// `<part>.img.done` is there).
fn full_image(patch: &OwnedSection, img: &Path, part: &str, member: &str, csize: u64) -> Result<()> {
    let marker = done_marker(img);
    if marker.exists() && img.exists() {
        eprintln!("{part}: reusing {}", img.display());
        return Ok(());
    }
    let _ = std::fs::remove_file(&marker);
    eprintln!("{part}: applying {member} ({:.2} GB) into a full image", csize as f64 / 1e9);
    let mut f = std::fs::OpenOptions::new().read(true).write(true).create(true).truncate(true).open(img).with_context(|| format!("creating {}", img.display()))?;
    let rep = crate::ridiff::apply(patch, None, &mut f, &mut ridiff_progress(part)).with_context(|| format!("applying {member}"))?;
    eprintln!();
    if rep.digest_ok == Some(false) {
        eprintln!("{part}: note: the image is not bit identical to Apple's (the LZBITMAP encoder differs); the file contents are checked by the APFS seal");
    }
    std::fs::write(&marker, b"")?;
    Ok(())
}

/// `<work>/<part>.skeleton`: the cryptex image without its compressed forks, only usable together
/// with the patch's [`crate::ridiff::ForkData`]. Its marker holds the patch digest, so a skeleton
/// of another patch is never reused.
fn skeleton_image(patch: &OwnedSection, fd: &crate::ridiff::ForkData, work: &Path, part: &str, member: &str, csize: u64) -> Result<PathBuf> {
    let skel = work.join(format!("{part}.skeleton"));
    let marker = done_marker(&skel);
    let id = hash::hex(&fd.digest);
    if skel.exists() && std::fs::read_to_string(&marker).is_ok_and(|m| m.trim() == id) {
        eprintln!("{part}: reusing {}", skel.display());
        return Ok(skel);
    }
    let _ = std::fs::remove_file(&marker);
    eprintln!("{part}: applying {member} ({:.2} GB) without its compressed forks (their files come straight from the patch)", csize as f64 / 1e9);
    let mut f = std::fs::OpenOptions::new().read(true).write(true).create(true).truncate(true).open(&skel).with_context(|| format!("creating {}", skel.display()))?;
    crate::ridiff::apply_skeleton(patch, &mut f, &mut ridiff_progress(part), 0).with_context(|| format!("applying {member}"))?;
    eprintln!();
    std::fs::write(&marker, &id)?;
    Ok(skel)
}

const INSTALLER_CRYPTEX: &[(&str, &str)] = &[
    ("cryptex-os", "AssetData/payloadv2/image_patches/cryptex-system-arm64e"),
    ("cryptex-app", "AssetData/payloadv2/image_patches/cryptex-app"),
    ("cryptex-rosetta", "AssetData/payloadv2/image_patches/cryptex-system-rosetta"),
];

/// Every wanted part of an installer: the system volume from the Apple Archive payload, the
/// cryptexes from their RIDIFF10 patches (read straight from the source, which may be remote):
/// the image without its compressed forks into `<work>/<part>.skeleton`, walked with every
/// compressed file's contents taken from the patch. With `full_images` the complete image is
/// rebuilt into `<work>/<part>.img` and walked instead (same files, much slower: every fork is
/// LZBITMAP-encoded only to be decoded again).
fn installer(src: &str, out: &Path, work: &Path, opts: &ExtractOpts, parts: &[String]) -> Result<(Vec<PartResult>, Option<String>, Option<String>)> {
    for p in parts {
        require_empty(&out.join(p))?;
    }
    let mut results = Vec::new();
    let (mut build, mut version) = (None, None);
    if parts.iter().any(|p| p == "system") {
        let (r, b, v) = installer_system(src, out, opts)?;
        results.push(r);
        build = b;
        version = v;
    }
    let wanted: Vec<&(&str, &str)> = INSTALLER_CRYPTEX.iter().filter(|(p, _)| parts.iter().any(|x| x == p)).collect();
    if wanted.is_empty() {
        return Ok((results, build, version));
    }
    let hfs = shared_support_hfs(src)?;
    let (zname, zf) = asset_zip(&hfs)?;
    let zip_file: Src = Arc::new(zf);
    let z = zip::Zip::open(&*zip_file).with_context(|| format!("reading {zname}"))?;
    std::fs::create_dir_all(work)?;
    std::fs::create_dir_all(out)?;
    for (part, member) in wanted {
        let e = z.find(member).ok_or_else(|| anyhow!("{member}: not in {zname}"))?.clone();
        // RIDIFF10 is read at random offsets: a stored member is read in place, a deflated one (cryptex-app) is
        // inflated into the work directory first
        let patch = if e.method == 0 {
            OwnedSection { inner: zip_file.clone(), start: z.data_offset(&e)?, size: e.csize }
        } else {
            let file = work.join(format!("{part}.patch"));
            materialize(&file, |w| z.copy_to(&e, w, &mut |_| {}).map(|_| ()))?;
            let inner = file_source(&file)?;
            OwnedSection { size: inner.len(), inner, start: 0 }
        };
        let img = work.join(format!("{part}.img"));
        let t = std::time::Instant::now();
        let mut forks: Option<std::rc::Rc<crate::ridiff::ForkData>> = None;
        // A complete image from an earlier run is as good as the skeleton and the patch.
        let c = if opts.full_images || done_marker(&img).exists() && img.exists() {
            full_image(&patch, &img, part, member, patch.size)?;
            open_container(file_source(&img)?)?
        } else {
            let fd = std::rc::Rc::new(crate::ridiff::ForkData::open(Box::new(OwnedSection { inner: patch.inner.clone(), start: patch.start, size: patch.size }), 0).with_context(|| format!("reading {member}"))?);
            let skel = skeleton_image(&patch, &fd, work, part, member, patch.size)?;
            let mut c = open_container(file_source(&skel)?)?;
            c.set_external_forks(Box::new(fd.clone()));
            forks = Some(fd);
            c
        };
        eprintln!("{part}: image ready in {:.0}s", t.elapsed().as_secs_f64());
        let (volume, snapshot, rep) = tree_part(&c, part, out, opts.keep_going, opts.store)?;
        if let Some(fd) = &forks {
            eprintln!(
                "{part}: {:.2} GB of file contents from the patch ({} literal chunks, {:.2} GB decoded)",
                fd.served_bytes.get() as f64 / 1e9,
                fd.decoded_chunks.get(),
                fd.decoded_bytes.get() as f64 / 1e9
            );
        }
        results.push(PartResult { part: part.to_string(), comp: component(part).ok(), member: Some(member.to_string()), volume, snapshot, rep });
    }
    Ok((results, build, version))
}

pub fn extract(src: &str, out: &Path, opts: &ExtractOpts) -> Result<()> {
    let work = opts.work.clone().unwrap_or_else(|| out.join(".work"));
    let installer_parts = || -> Result<Vec<String>> {
        for p in &opts.parts {
            component(p)?;
        }
        Ok(if opts.parts.is_empty() { PARTS.iter().map(|(p, _)| p.to_string()).collect() } else { opts.parts.clone() })
    };
    if Path::new(src).is_dir() {
        let (results, build, version) = installer(src, out, &work, opts, &installer_parts()?)?;
        return finish(src, out, results, build, version);
    }
    let s = open_any(src)?;
    let mut magic = [0u8; 36];
    let have = s.len().min(36) as usize;
    s.read_exact_at(0, &mut magic[..have])?;
    let is_udif = s.len() >= 512 && s.read_vec(s.len() - 512, 4)? == b"koly";
    let mut results: Vec<PartResult> = Vec::new();
    let mut build = None;
    let mut version = None;
    let image_part = || -> Result<String> {
        let p = opts.part_as.clone().ok_or_else(|| anyhow!("this is a single image: say which part it is with --as system|cryptex-os|cryptex-app|cryptex-rosetta"))?;
        component(&p)?;
        Ok(p)
    };
    let all: Vec<String> = PARTS.iter().map(|(p, _)| p.to_string()).collect();
    let parts = if opts.parts.is_empty() { all } else { opts.parts.clone() };

    if &magic[..4] == b"xar!" || is_udif {
        let (r, b, v) = installer(src, out, &work, opts, &installer_parts()?)?;
        results = r;
        build = b;
        version = v;
    } else if &magic[..4] == b"AEA1" || &magic[32..36] == b"NXSB" {
        let part = image_part()?;
        require_empty(&out.join(&part))?;
        let img = if &magic[..4] == b"AEA1" {
            let name = Path::new(src).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "image".into());
            let name = match name.strip_suffix(".aea") {
                Some(n) => n.to_string(),
                None => format!("{name}.img"),
            };
            let file = work.join(name);
            eprintln!("decrypting {src}");
            let cur = s.clone();
            decrypt_to(&|| Ok(Box::new(crate::readat::Cursor::new(&*cur, 0, cur.len()))), &file)?;
            file_source(&file)?
        } else {
            s.clone()
        };
        std::fs::create_dir_all(out)?;
        let c = open_container(img)?;
        let (volume, snapshot, rep) = tree_part(&c, &part, out, opts.keep_going, opts.store)?;
        results.push(PartResult { part, comp: None, member: None, volume, snapshot, rep });
    } else {
        let z = zip::Zip::open(&*s).context("not an IPSW, an AEA archive or an APFS image")?;
        let Some(mb) = z.find("BuildManifest.plist") else { bail!("a zip without BuildManifest.plist: not an IPSW") };
        let _ = mb;
        let m = manifest::parse(&z.read("BuildManifest.plist")?)?;
        eprintln!("IPSW {} ({})", m.version, m.build);
        build = Some(m.build.clone());
        version = Some(m.version.clone());
        let plan = plan_parts(&z, &m, &parts, opts.systemos.as_deref())?;
        if opts.plan {
            return Ok(());
        }
        for p in &plan {
            require_empty(&out.join(&p.part))?;
        }
        std::fs::create_dir_all(out)?;
        for p in &plan {
            let e = z.find(&p.member).ok_or_else(|| anyhow!("{}: not in the archive", p.member))?.clone();
            let img: Src = if !p.member.ends_with(".aea") && e.method == 0 {
                Arc::new(OwnedSection { inner: s.clone(), start: z.data_offset(&e)?, size: e.csize })
            } else if let Some(plain) = p.member.strip_suffix(".aea") {
                let file = work.join(plain);
                eprintln!("{}: decrypting {}", p.part, p.member);
                decrypt_to(&|| z.reader(&e), &file)?;
                file_source(&file)?
            } else {
                let file = work.join(&p.member);
                eprintln!("{}: inflating {}", p.part, p.member);
                materialize(&file, |w| {
                    z.copy_to(&e, w, &mut |_| {})?;
                    Ok(())
                })?;
                file_source(&file)?
            };
            let c = open_container(img)?;
            let (volume, snapshot, rep) = tree_part(&c, &p.part, out, opts.keep_going, opts.store)?;
            results.push(PartResult { part: p.part.clone(), comp: Some(p.comp), member: Some(p.member.clone()), volume, snapshot, rep });
        }
    }
    finish(src, out, results, build, version)
}

/// Writes `m27-extract.json`, keeping the entries of parts from earlier runs into the same directory.
fn finish(src: &str, out: &Path, results: Vec<PartResult>, build: Option<String>, version: Option<String>) -> Result<()> {
    let parts_json: Vec<serde_json::Value> = results
        .iter()
        .map(|r| {
            serde_json::json!({
                "part": r.part, "component": r.comp, "member": r.member, "volume": r.volume, "snapshot": r.snapshot,
                "files": r.rep.files, "dirs": r.rep.dirs, "symlinks": r.rep.symlinks, "hardlinks": r.rep.hardlinks,
                "bytes": r.rep.bytes, "failed": r.rep.failed, "verified": r.rep.verified,
            })
        })
        .collect();
    // keep the entries of parts extracted by earlier runs into the same directory
    let jpath = out.join("m27-extract.json");
    let mut parts_json = parts_json;
    if let Some(old) = std::fs::read(&jpath).ok().and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok()) {
        for p in old["parts"].as_array().into_iter().flatten() {
            if !results.iter().any(|r| p["part"] == r.part.as_str()) {
                parts_json.push(p.clone());
            }
        }
    }
    let doc = serde_json::json!({ "build": build, "version": version, "source": src, "parts": parts_json });
    std::fs::write(&jpath, serde_json::to_string_pretty(&doc)?)?;
    Ok(())
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn meta_row_format() {
        let x = vec![("com.apple.quarantine".to_string(), b"q".to_vec()), ("a".to_string(), vec![])];
        assert_eq!(meta_row("/usr/bin/ls", 'f', 0o100755, 0, 80, 0x20, 1234, "ab", "", &x, Some(7), "b/000/000003"), "/usr/bin/ls\tf\t755\t0\t80\t20\t1234\tab\t\tcom.apple.quarantine,a\t7\tb/000/000003\tcom.apple.quarantine=cQ==,a=");
        assert_eq!(meta_row("/bin/x", 'l', 0o120755, 501, 20, 0, 0, "", "../y", &[], None, ""), "/bin/x\tl\t755\t501\t20\t0\t0\t\t../y\t\t\t\t");
        assert_eq!(meta_row("/a\tb", 'd', 0o41777, 0, 0, 0, 0, "", "", &[], Some(0), ""), "/a\\tb\td\t1777\t0\t0\t0\t0\t\t\t\t0\t\t");
        assert_eq!(blob_name(0x1234), "b/001/001234");
    }

    #[test]
    fn most_common_member() {
        let (best, c) = most_common(&["a.aea", "b.aea", "b.aea", "a.aea", "b.aea"]).unwrap();
        assert_eq!(best, "b.aea");
        assert_eq!(c, vec![("a.aea".to_string(), 2), ("b.aea".to_string(), 3)]);
        assert_eq!(most_common(&["x", "y"]).unwrap().0, "x");
        assert!(most_common(&[]).is_none());
    }

    /// One Apple Archive entry: `fields` are (name, type char, value bytes), `blobs` follow the header in field order.
    fn aa_entry(fields: &[(&str, u8, Vec<u8>)], blobs: &[&[u8]]) -> Vec<u8> {
        let mut h = Vec::new();
        for (n, t, v) in fields {
            h.extend_from_slice(n.as_bytes());
            h.push(*t);
            h.extend_from_slice(v);
        }
        let mut o = b"AA01".to_vec();
        o.extend_from_slice(&((h.len() + 6) as u16).to_le_bytes());
        o.extend(h);
        for b in blobs {
            o.extend_from_slice(b);
        }
        o
    }

    fn s(v: &str) -> Vec<u8> {
        let mut o = (v.len() as u16).to_le_bytes().to_vec();
        o.extend_from_slice(v.as_bytes());
        o
    }

    fn common(ty: u8, path: &str, mode: u16, gid: u8) -> Vec<(&'static str, u8, Vec<u8>)> {
        vec![
            ("TYP", b'1', vec![ty]),
            ("PAT", b'P', s(path)),
            ("UID", b'1', vec![0]),
            ("GID", b'1', vec![gid]),
            ("MOD", b'2', mode.to_le_bytes().to_vec()),
            ("FLG", b'4', 0x20u32.to_le_bytes().to_vec()),
            ("MTM", b'T', [1_700_000_000i64.to_le_bytes().to_vec(), 5u32.to_le_bytes().to_vec()].concat()),
        ]
    }

    fn file_entry(path: &str, data: &[u8], sha: Option<[u8; 32]>, xattr: Option<&str>) -> Vec<u8> {
        let mut f = common(b'F', path, 0o755, 80);
        f.push(("DAT", b'B', (data.len() as u32).to_le_bytes().to_vec()));
        let mut blobs: Vec<Vec<u8>> = vec![data.to_vec()];
        if let Some(n) = xattr {
            let mut rec = ((4 + n.len() + 1 + 3) as u32).to_le_bytes().to_vec();
            rec.extend_from_slice(n.as_bytes());
            rec.push(0);
            rec.extend_from_slice(b"val");
            f.push(("XAT", b'B', (rec.len() as u32).to_le_bytes().to_vec()));
            blobs.push(rec);
        }
        if let Some(h) = sha {
            f.push(("SH2", b'H', h.to_vec()));
        }
        aa_entry(&f, &blobs.iter().map(|b| b.as_slice()).collect::<Vec<_>>())
    }

    fn sample_archive(bad_digest: bool) -> Vec<u8> {
        let sha = |d: &[u8]| -> [u8; 32] { sha2::Sha256::digest(d).into() };
        let mut a = Vec::new();
        a.extend(aa_entry(&common(b'D', "", 0o755, 0), &[]));
        a.extend(aa_entry(&common(b'D', "usr", 0o755, 0), &[]));
        a.extend(aa_entry(&common(b'D', "usr/bin", 0o555, 0), &[]));
        a.extend(file_entry("usr/bin/tool", b"hello", Some(if bad_digest { sha(b"other") } else { sha(b"hello") }), Some("com.apple.test")));
        a.extend(file_entry("usr/bin/empty", b"", None, None));
        let mut l = common(b'L', "usr/bin/link", 0o755, 0);
        l.insert(2, ("LNK", b'P', s("tool")));
        a.extend(aa_entry(&l, &[]));
        a.extend(aa_entry(&common(b'D', "var", 0o755, 0), &[]));
        a.extend(file_entry("var/other", b"x", None, None));
        a
    }

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("m27-aa-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    fn rows(tsv: &[u8]) -> Vec<Vec<String>> {
        String::from_utf8(tsv.to_vec()).unwrap().lines().skip(1).map(|l| l.split('\t').map(str::to_string).collect()).collect()
    }

    #[test]
    fn aa_tree_layout_meta_links_and_digest() {
        let out = tmp("tree");
        let mut links = HardLinks::new();
        links.insert("usr/bin/tool".into(), vec!["usr/bin/tool2".into(), "var/tool3".into()]);
        let mut meta = Vec::new();
        let rep = write_aa_tree(&sample_archive(false)[..], &out, &mut meta, &Filter::default(), &links, false, Store::Tree).unwrap();
        assert_eq!((rep.files, rep.dirs, rep.symlinks, rep.hardlinks, rep.bytes, rep.verified, rep.failed), (3, 3, 1, 2, 6, 1, 0));
        assert_eq!(std::fs::read(out.join("usr/bin/tool")).unwrap(), b"hello");
        assert_eq!(std::fs::read(out.join("usr/bin/tool2")).unwrap(), b"hello");
        assert_eq!(std::fs::read(out.join("var/tool3")).unwrap(), b"hello");
        assert_eq!(std::fs::read(out.join("usr/bin/empty")).unwrap(), b"");
        let r = rows(&meta);
        let by = |p: &str| r.iter().find(|x| x[0] == p).unwrap_or_else(|| panic!("no row for {p}")).clone();
        let sha_hello = hash::hex(&sha2::Sha256::digest(b"hello"));
        assert_eq!(by("/usr/bin/tool"), ["/usr/bin/tool", "f", "755", "0", "80", "20", "5", &sha_hello, "", "com.apple.test", "1700000000000000005", "", "com.apple.test=dmFs"]);
        assert_eq!(by("/usr/bin/tool2"), ["/usr/bin/tool2", "h", "755", "0", "80", "20", "5", "", "/usr/bin/tool", "com.apple.test", "1700000000000000005", "", "com.apple.test=dmFs"]);
        assert_eq!(by("/var/tool3")[1], "h");
        assert_eq!(by("/usr/bin")[1..4], ["d", "555", "0"]);
        assert_eq!(by("/usr/bin/link")[1], "l");
        assert_eq!(by("/usr/bin/link")[8], "tool");
        assert_eq!(r.len(), 3 + 3 + 1 + 2, "dirs, files, link, hard links; the root has no row");
        assert_eq!(std::fs::metadata(out.join("usr/bin/tool")).unwrap().modified().unwrap(), std::time::UNIX_EPOCH + std::time::Duration::new(1_700_000_000, 5));
        #[cfg(unix)]
        {
            use std::os::unix::fs::{MetadataExt, PermissionsExt};
            assert_eq!(std::fs::read_link(out.join("usr/bin/link")).unwrap().to_str(), Some("tool"));
            assert_eq!(std::fs::metadata(out.join("usr/bin/tool")).unwrap().ino(), std::fs::metadata(out.join("usr/bin/tool2")).unwrap().ino());
            // folders get their modes last, so the files in a 0555 folder could be written
            assert_eq!(std::fs::metadata(out.join("usr/bin")).unwrap().permissions().mode() & 0o7777, 0o555);
            let _ = std::fs::set_permissions(out.join("usr/bin"), std::fs::Permissions::from_mode(0o755));
        }
        let _ = std::fs::remove_dir_all(&out);
    }

    #[test]
    fn aa_tree_digest_mismatch() {
        let out = tmp("digest");
        let err = write_aa_tree(&sample_archive(true)[..], &out, &mut Vec::new(), &Filter::default(), &HardLinks::new(), false, Store::Tree).unwrap_err();
        assert!(format!("{err:#}").contains("SH2 digest"), "{err:#}");
        let _ = std::fs::remove_dir_all(&out);
        let mut meta = Vec::new();
        let rep = write_aa_tree(&sample_archive(true)[..], &out, &mut meta, &Filter::default(), &HardLinks::new(), true, Store::Tree).unwrap();
        assert_eq!((rep.failed, rep.files, rep.verified), (1, 2, 0));
        assert!(rows(&meta).iter().any(|x| x[0] == "/usr/bin/tool" && x[7].starts_with("FAILED:")));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(out.join("usr/bin"), std::fs::Permissions::from_mode(0o755));
        }
        let _ = std::fs::remove_dir_all(&out);
    }

    #[test]
    fn aa_tree_filter() {
        let out = tmp("filter");
        let mut links = HardLinks::new();
        links.insert("usr/bin/tool".into(), vec!["var/tool3".into()]);
        let mut meta = Vec::new();
        // var/tool3 is wanted but its data sits at an unwanted path: it becomes the file
        write_aa_tree(&sample_archive(false)[..], &out, &mut meta, &Filter::new(&["var/tool3,usr/bin/empty".into(), "/usr/bin/link/".into()]), &links, false, Store::Tree).unwrap();
        let r = rows(&meta);
        let names: Vec<&str> = r.iter().map(|x| x[0].as_str()).collect();
        assert_eq!(names, ["/usr", "/usr/bin", "/var/tool3", "/usr/bin/empty", "/usr/bin/link", "/var"]);
        assert_eq!(r[2][1], "f");
        assert_eq!(std::fs::read(out.join("var/tool3")).unwrap(), b"hello");
        assert!(!out.join("usr/bin/tool").exists() && !out.join("var/other").exists());
        // prefixes match whole path components
        assert!(Filter::new(&["usr/bin".into()]).under("usr/bin/x") && !Filter::new(&["usr/bin".into()]).under("usr/binx"));
        assert!(Filter::new(&["/".into()]).under("anything"));
        let _ = std::fs::remove_dir_all(&out);
    }

    /// The blob store writes the same rows (blob column aside) and the same contents, and no name of the archive
    /// reaches the host: only `b/NNN/NNNNNN` files.
    #[test]
    fn aa_blobs_match_the_tree() {
        let mut links = HardLinks::new();
        links.insert("usr/bin/tool".into(), vec!["usr/bin/tool2".into(), "var/tool3".into()]);
        let (tree, blobs) = (tmp("cmp-tree"), tmp("cmp-blobs"));
        let (mut mt, mut mb) = (Vec::new(), Vec::new());
        let rt = write_aa_tree(&sample_archive(false)[..], &tree, &mut mt, &Filter::default(), &links, false, Store::Tree).unwrap();
        let rb = write_aa_tree(&sample_archive(false)[..], &blobs, &mut mb, &Filter::default(), &links, false, Store::Blobs).unwrap();
        assert_eq!(rt, rb);
        let (rt, rb) = (rows(&mt), rows(&mb));
        assert_eq!(rt.len(), rb.len());
        for (a, b) in rt.iter().zip(&rb) {
            assert_eq!(a.len(), 13);
            assert_eq!(a[..11], b[..11], "row {}", a[0]);
            assert_eq!(a[12], b[12], "row {}", a[0]);
            assert_eq!(a[11], "");
            match b[1].as_str() {
                "f" | "h" => {
                    let named = std::fs::read(tree.join(a[0].trim_start_matches('/'))).unwrap();
                    assert_eq!(std::fs::read(blobs.join(&b[11])).unwrap(), named, "{}", a[0]);
                }
                _ => assert_eq!(b[11], ""),
            }
        }
        let blob_of = |p: &str| rb.iter().find(|r| r[0] == p).unwrap()[11].clone();
        assert_eq!(blob_of("/usr/bin/tool"), blob_of("/usr/bin/tool2"));
        assert_eq!(blob_of("/usr/bin/tool"), blob_of("/var/tool3"));
        assert_ne!(blob_of("/usr/bin/tool"), blob_of("/usr/bin/empty"));
        let mut on_host = Vec::new();
        let mut stack = vec![blobs.clone()];
        while let Some(d) = stack.pop() {
            for e in std::fs::read_dir(&d).unwrap() {
                let e = e.unwrap();
                let ft = e.file_type().unwrap();
                assert!(!ft.is_symlink());
                if ft.is_dir() {
                    stack.push(e.path());
                } else {
                    on_host.push(e.path().strip_prefix(&blobs).unwrap().to_string_lossy().replace('\\', "/"));
                }
            }
        }
        on_host.sort();
        // one blob per inode (three files, the hard links share theirs), nothing else
        assert_eq!(on_host, ["b/000/000000", "b/000/000001", "b/000/000002"]);
        assert_eq!(read_content(&blobs, &blobs.with_extension("none"), "usr/bin/tool"), None);
        std::fs::write(blobs.with_extension("tsv"), &mb).unwrap();
        assert_eq!(read_content(&blobs, &blobs.with_extension("tsv"), "usr/bin/tool2").unwrap(), b"hello");
        assert_eq!(read_content(&tree, &blobs.with_extension("none"), "usr/bin/tool2").unwrap(), b"hello");
        let _ = std::fs::remove_file(blobs.with_extension("tsv"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(tree.join("usr/bin"), std::fs::Permissions::from_mode(0o755));
        }
        let _ = std::fs::remove_dir_all(&tree);
        let _ = std::fs::remove_dir_all(&blobs);
    }

    /// The pack store: the same rows as the tree (blob column aside), contents at 4 KiB boundaries in one pack, hard
    /// links pointing at their first name's place, and nothing else on the host.
    #[test]
    fn aa_packs_match_the_tree() {
        let mut links = HardLinks::new();
        links.insert("usr/bin/tool".into(), vec!["usr/bin/tool2".into(), "var/tool3".into()]);
        let (tree, packs) = (tmp("pk-tree"), tmp("pk-packs"));
        let (mut mt, mut mp) = (Vec::new(), Vec::new());
        write_aa_tree(&sample_archive(false)[..], &tree, &mut mt, &Filter::default(), &links, false, Store::Tree).unwrap();
        write_aa_tree(&sample_archive(false)[..], &packs, &mut mp, &Filter::default(), &links, false, Store::Packs).unwrap();
        let (rt, rp) = (rows(&mt), rows(&mp));
        assert_eq!(rt.len(), rp.len());
        let tsv = packs.with_extension("tsv");
        std::fs::write(&tsv, &mp).unwrap();
        for (a, b) in rt.iter().zip(&rp) {
            assert_eq!(a[..11], b[..11], "row {}", a[0]);
            if matches!(b[1].as_str(), "f" | "h") {
                let (f, off) = blob_location(&packs, &b[11]);
                assert_eq!(off % 4096, 0, "{}", b[11]);
                assert!(f.ends_with("p/000.pack"));
                let named = std::fs::read(tree.join(a[0].trim_start_matches('/'))).unwrap();
                assert_eq!(read_content(&packs, &tsv, a[0].trim_start_matches('/')).unwrap(), named, "{}", a[0]);
            }
        }
        let blob_of = |p: &str| rp.iter().find(|r| r[0] == p).unwrap()[11].clone();
        assert_eq!(blob_of("/usr/bin/tool"), blob_of("/var/tool3"));
        assert_ne!(blob_of("/usr/bin/tool"), blob_of("/usr/bin/empty"));
        // every f row its own place, the empty file too
        let places: std::collections::HashSet<&String> = rp.iter().filter(|r| r[1] == "f").map(|r| &r[11]).collect();
        assert_eq!(places.len(), rp.iter().filter(|r| r[1] == "f").count());
        let mut on_host: Vec<String> = Vec::new();
        for e in std::fs::read_dir(packs.join("p")).unwrap() {
            on_host.push(e.unwrap().file_name().to_string_lossy().into_owned());
        }
        assert_eq!(on_host, ["000.pack"]);
        assert_eq!(std::fs::read_dir(&packs).unwrap().count(), 1, "only p/ in the part folder");
        let _ = std::fs::remove_file(&tsv);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(tree.join("usr/bin"), std::fs::Permissions::from_mode(0o755));
        }
        let _ = std::fs::remove_dir_all(&tree);
        let _ = std::fs::remove_dir_all(&packs);
    }

    #[test]
    fn links_txt() {
        let l = parse_links("=a/x\n+b/x\n+c/x\n=a/y\n+b/y\n").unwrap();
        assert_eq!(l["a/x"], ["b/x", "c/x"]);
        assert_eq!(l["a/y"], ["b/y"]);
        assert!(parse_links("+b\n").is_err());
        assert!(parse_links("zz\n").is_err());
    }
}
