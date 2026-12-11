//! macOS 27 inputs for the r273 pipeline, taken from Apple's public installer media instead of a
//! running Mac. Work in progress: `ls` explores an InstallAssistant.pkg / SharedSupport.dmg.

use crate::kdk::{hfs::Hfs, udif::Udif, xar::Xar};
use crate::readat::{FileAt, ReadAt};
use crate::tahoe::OwnedSection;
use crate::{aea, apfs, hash, http, manifest, zip};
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
}

const META_HEADER: &str = "path\ttype\tmode\tuid\tgid\tflags\tsize\tsha256\ttarget\txattrs\n";

fn esc(s: &str) -> String {
    s.replace('\n', "\\n").replace('\t', "\\t")
}

/// One row of the meta TSV (without the trailing newline).
#[allow(clippy::too_many_arguments)]
fn meta_row(path: &str, ty: char, mode: u16, uid: u32, gid: u32, flags: u32, size: u64, sha: &str, target: &str, xattrs: &[String]) -> String {
    format!("{}\t{ty}\t{:o}\t{uid}\t{gid}\t{flags:x}\t{size}\t{sha}\t{}\t{}", esc(path), mode & 0o7777, esc(target), esc(&xattrs.join(",")))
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

fn xattr_list(v: &apfs::Volume, i: &apfs::Inode) -> Vec<String> {
    v.xattr_names(i.id)
        .unwrap_or_default()
        .into_iter()
        .filter(|n| !(i.compressed() && (n == "com.apple.decmpfs" || n == "com.apple.ResourceFork")) && n != "com.apple.fs.symlink")
        .collect()
}

#[cfg(unix)]
fn set_mode(p: &Path, mode: u16) {
    use std::os::unix::fs::PermissionsExt;
    let _ = std::fs::set_permissions(p, std::fs::Permissions::from_mode((mode & 0o7777) as u32));
}

/// Writes the whole volume under `out` and one meta row per entry to `meta`.
pub fn write_tree(v: &apfs::Volume, out: &Path, meta: &mut dyn Write, keep_going: bool) -> Result<TreeReport> {
    std::fs::create_dir_all(out).with_context(|| format!("creating {}", out.display()))?;
    meta.write_all(META_HEADER.as_bytes())?;
    let mut rep = TreeReport::default();
    let mut dirs: Vec<(PathBuf, u16, usize)> = Vec::new();
    let mut links: HashMap<u64, String> = HashMap::new();
    let mut stack = vec![(String::new(), 2u64)];
    let mut last = std::time::Instant::now();
    while let Some((dir, id)) = stack.pop() {
        for d in v.list_dir(id)? {
            let rel = format!("{dir}/{}", d.name);
            let dest = out.join(rel.trim_start_matches('/'));
            let i = v.inode(d.id).with_context(|| format!("inode of {rel}"))?;
            if i.is_dir() {
                std::fs::create_dir(&dest).with_context(|| format!("creating {}", dest.display()))?;
                rep.dirs += 1;
                dirs.push((dest, i.mode, rel.matches('/').count()));
                writeln!(meta, "{}", meta_row(&rel, 'd', i.mode, i.uid, i.gid, i.bsd_flags, 0, "", "", &xattr_list(v, &i)))?;
                stack.push((rel, d.id));
            } else if i.is_symlink() {
                let target = v.readlink(&i).with_context(|| format!("reading link {rel}"))?;
                #[cfg(unix)]
                std::os::unix::fs::symlink(&target, &dest).with_context(|| format!("creating link {}", dest.display()))?;
                rep.symlinks += 1;
                writeln!(meta, "{}", meta_row(&rel, 'l', i.mode, i.uid, i.gid, i.bsd_flags, 0, "", &target, &xattr_list(v, &i)))?;
            } else if i.is_file() {
                if i.nlink > 1 {
                    if let Some(first) = links.get(&d.id) {
                        let src = out.join(first.trim_start_matches('/'));
                        if std::fs::hard_link(&src, &dest).is_err() {
                            std::fs::copy(&src, &dest).with_context(|| format!("copying {} to {}", src.display(), dest.display()))?;
                        }
                        rep.hardlinks += 1;
                        writeln!(meta, "{}", meta_row(&rel, 'h', i.mode, i.uid, i.gid, i.bsd_flags, i.logical_size(), "", first, &xattr_list(v, &i)))?;
                        continue;
                    }
                    links.insert(d.id, rel.clone());
                }
                let f = std::fs::File::create(&dest).with_context(|| format!("creating {}", dest.display()))?;
                let mut tee = Tee { w: std::io::BufWriter::with_capacity(4 << 20, f), h: sha2::Sha256::new() };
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
                if let Ok(f) = tee.w.into_inner() {
                    let _ = f.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_nanos(i.mtime));
                    drop(f);
                }
                #[cfg(unix)]
                set_mode(&dest, i.mode);
                writeln!(meta, "{}", meta_row(&rel, 'f', i.mode, i.uid, i.gid, i.bsd_flags, i.logical_size(), &sha, "", &xattr_list(v, &i)))?;
                if last.elapsed() > std::time::Duration::from_secs(2) {
                    eprint!("\r  {} files {:.2} GB   ", rep.files, rep.bytes as f64 / 1e9);
                    last = std::time::Instant::now();
                }
            } else {
                writeln!(meta, "{}", meta_row(&rel, '?', i.mode, i.uid, i.gid, i.bsd_flags, 0, "", "", &[]))?;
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
}

const PARTS: [(&str, &str); 3] = [("system", "OS"), ("cryptex-os", "Cryptex1,SystemOS"), ("cryptex-rosetta", "Cryptex1,RosettaOS")];

fn component(part: &str) -> Result<&'static str> {
    PARTS.iter().find(|(p, _)| *p == part).map(|(_, c)| *c).ok_or_else(|| anyhow!("unknown part {part:?}, expected system, cryptex-os or cryptex-rosetta"))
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

fn tree_part(c: &apfs::Container, part: &str, out: &Path, keep_going: bool) -> Result<(String, Option<String>, TreeReport)> {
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
    let rep = write_tree(&vol, &out.join(part), &mut meta, keep_going)?;
    meta.flush()?;
    eprintln!("{part}: done in {:.0}s", t.elapsed().as_secs_f64());
    Ok((name, snapshot, rep))
}

/// Turns an IPSW (local or http) or one APFS image into plain directory trees under `out`.
pub fn extract(src: &str, out: &Path, opts: &ExtractOpts) -> Result<()> {
    let work = opts.work.clone().unwrap_or_else(|| out.join(".work"));
    let kind_err = "macOS 27 installers (InstallAssistant.pkg, SharedSupport.dmg, Install macOS .app) carry the system as pbzm/LZRAVEN payloads and the cryptexes as RIDIFF10 image patches, which m27-extract does not decode yet; use the IPSW instead";
    if Path::new(src).is_dir() {
        bail!("{kind_err}");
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
        let p = opts.part_as.clone().ok_or_else(|| anyhow!("this is a single image: say which part it is with --as system|cryptex-os|cryptex-rosetta"))?;
        component(&p)?;
        Ok(p)
    };
    let all: Vec<String> = PARTS.iter().map(|(p, _)| p.to_string()).collect();
    let parts = if opts.parts.is_empty() { all } else { opts.parts.clone() };

    if &magic[..4] == b"xar!" || is_udif {
        bail!("{kind_err}");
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
        let (volume, snapshot, rep) = tree_part(&c, &part, out, opts.keep_going)?;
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
            let (volume, snapshot, rep) = tree_part(&c, &p.part, out, opts.keep_going)?;
            results.push(PartResult { part: p.part.clone(), comp: Some(p.comp), member: Some(p.member.clone()), volume, snapshot, rep });
        }
    }
    let parts_json: Vec<serde_json::Value> = results
        .iter()
        .map(|r| {
            serde_json::json!({
                "part": r.part, "component": r.comp, "member": r.member, "volume": r.volume, "snapshot": r.snapshot,
                "files": r.rep.files, "dirs": r.rep.dirs, "symlinks": r.rep.symlinks, "hardlinks": r.rep.hardlinks,
                "bytes": r.rep.bytes, "failed": r.rep.failed,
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
        let x = vec!["com.apple.quarantine".to_string(), "a".to_string()];
        assert_eq!(meta_row("/usr/bin/ls", 'f', 0o100755, 0, 80, 0x20, 1234, "ab", "", &x), "/usr/bin/ls\tf\t755\t0\t80\t20\t1234\tab\t\tcom.apple.quarantine,a");
        assert_eq!(meta_row("/bin/x", 'l', 0o120755, 501, 20, 0, 0, "", "../y", &[]), "/bin/x\tl\t755\t501\t20\t0\t0\t\t../y\t");
        assert_eq!(meta_row("/a\tb", 'd', 0o41777, 0, 0, 0, 0, "", "", &[]), "/a\\tb\td\t1777\t0\t0\t0\t0\t\t\t");
    }

    #[test]
    fn most_common_member() {
        let (best, c) = most_common(&["a.aea", "b.aea", "b.aea", "a.aea", "b.aea"]).unwrap();
        assert_eq!(best, "b.aea");
        assert_eq!(c, vec![("a.aea".to_string(), 2), ("b.aea".to_string(), 3)]);
        assert_eq!(most_common(&["x", "y"]).unwrap().0, "x");
        assert!(most_common(&[]).is_none());
    }
}
