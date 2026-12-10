//! macOS 27 inputs for the r273 pipeline, taken from Apple's public installer media instead of a
//! running Mac. Work in progress: `ls` explores an InstallAssistant.pkg / SharedSupport.dmg.

use crate::kdk::{hfs::Hfs, udif::Udif, xar::Xar};
use crate::readat::{FileAt, ReadAt};
use crate::tahoe::OwnedSection;
use crate::{http, zip};
use anyhow::{anyhow, bail, Context, Result};
use std::path::Path;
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
