//! `fetch`: Apple's 27.3 InstallAssistant.pkg from Apple's software update catalog, after the user accepted the
//! license that is inside it (port of tools/m27/r273/pipeline/fetch_apple.py).

use crate::{default_cache, ev, fail, Args};
use anathema_media::kdk::{cpio, pbzx, xar::Xar};
use anathema_media::{download, hash, http, readat::ReadAt};
use anyhow::{anyhow, bail, Context, Result};
use plist::Value;
use serde_json::json;
use std::io::{Cursor, Read};
use std::path::Path;
use std::sync::Arc;

pub const BUILD: &str = "26C5056a";
pub const PKG_NAME: &str = "InstallAssistant.pkg";
const CATALOG: &str = "https://swscan.apple.com/content/catalogs/others/index-27beta-27-26-15-14-13-12-10.16-10.15-10.14-10.13-10.12-10.11-10.10-10.9-mountainlion-lion-snowleopard-leopard.merged-1.sucatalog.gz";

struct Product {
    id: String,
    url: String,
    size: u64,
    sha1: Option<String>,
    /// Apple's per-chunk SHA-256 list for the package.
    integrity: Option<String>,
}

fn text_after<'a>(s: &'a str, open: &str, close: &str) -> Option<&'a str> {
    let rest = &s[s.find(open)? + open.len()..];
    Some(&rest[..rest.find(close)?])
}

fn find_product() -> Result<Product> {
    let client = http::client()?;
    let raw = http::get_bytes(&client, CATALOG)?;
    let xml = if raw.starts_with(&[0x1f, 0x8b]) {
        let mut v = Vec::new();
        flate2::read::GzDecoder::new(&raw[..]).read_to_end(&mut v)?;
        v
    } else {
        raw
    };
    let cat = Value::from_reader(Cursor::new(xml)).context("reading Apple's catalog")?;
    let products = cat.as_dictionary().and_then(|d| d.get("Products")).and_then(Value::as_dictionary).context("no products")?;
    // newest first: the wanted build is a recent one
    let mut ids: Vec<&String> = products.keys().collect();
    ids.reverse();
    for id in ids {
        let Some(p) = products.get(id).and_then(Value::as_dictionary) else { continue };
        let pkg = p
            .get("Packages")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_dictionary)
            .find(|x| x.get("URL").and_then(Value::as_string).is_some_and(|u| u.ends_with("/InstallAssistant.pkg")));
        let dist = p.get("Distributions").and_then(Value::as_dictionary).and_then(|d| d.get("English")).and_then(Value::as_string);
        let (Some(pkg), Some(dist)) = (pkg, dist) else { continue };
        let d = String::from_utf8_lossy(&http::get_bytes(&client, dist)?).into_owned();
        let build = text_after(&d, "<key>BUILD</key>", "</string>").and_then(|s| s.split("<string>").nth(1));
        if build == Some(BUILD) {
            return Ok(Product {
                id: id.clone(),
                url: pkg.get("URL").and_then(Value::as_string).context("no URL")?.to_string(),
                size: pkg.get("Size").and_then(Value::as_unsigned_integer).context("no size")?,
                sha1: pkg.get("Digest").and_then(Value::as_string).map(str::to_string),
                integrity: pkg.get("IntegrityDataURL").and_then(Value::as_string).map(str::to_string),
            });
        }
    }
    bail!("build {BUILD} is not in Apple's catalog any more")
}

fn html_to_text(h: &str) -> String {
    let mut s = h.to_string();
    for tag in ["head", "style", "script"] {
        while let Some(a) = s.find(&format!("<{tag}")) {
            let Some(b) = s[a..].find(&format!("</{tag}>")) else { break };
            s.replace_range(a..a + b + tag.len() + 3, "");
        }
    }
    for br in ["<br>", "<br/>", "<br />", "</p>", "</div>", "</li>", "</tr>", "</h1>", "</h2>", "</h3>"] {
        s = s.replace(br, &format!("{br}\n"));
    }
    let mut out = String::new();
    let mut tag = false;
    for c in s.chars() {
        match c {
            '<' => tag = true,
            '>' => tag = false,
            _ if !tag => out.push(c),
            _ => {}
        }
    }
    for (a, b) in [("&nbsp;", " "), ("&quot;", "\""), ("&lt;", "<"), ("&gt;", ">"), ("&#39;", "'"), ("&amp;", "&")] {
        out = out.replace(a, b);
    }
    let mut lines: Vec<&str> = Vec::new();
    for l in out.lines().map(str::trim) {
        if !(l.is_empty() && lines.last().is_none_or(|p| p.is_empty())) {
            lines.push(l);
        }
    }
    lines.join("\n") + "\n"
}

/// The English license of the installer app, read out of the pkg's small `Payload` member.
fn license_text(url: &str) -> Result<String> {
    let pkg: Arc<dyn ReadAt + Send + Sync> = Arc::new(http::Remote::open(http::client()?, url)?);
    let x = Xar::open(pkg.clone())?;
    let f = x.file("Payload")?;
    let mut data = vec![0u8; f.length as usize];
    pkg.read_exact_at(f.offset, &mut data)?;
    let mut found = None;
    let reader = pbzx::Pbzx::new(Cursor::new(data), 4)?;
    cpio::for_each(reader, |e, r| {
        if found.is_none() && e.name.ends_with("/Contents/Resources/en.lproj/License.html") && e.name.matches(".app/").count() == 1 {
            let mut v = Vec::new();
            r.read_to_end(&mut v)?;
            found = Some(html_to_text(&String::from_utf8_lossy(&v)));
        }
        Ok(())
    })?;
    found.ok_or_else(|| anyhow!("the installer has no English license"))
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

pub fn run(a: &Args) -> Result<i32> {
    let cache = a.path("cache").unwrap_or_else(default_cache);
    std::fs::create_dir_all(&cache).with_context(|| format!("creating {}", cache.display()))?;
    ev::step("catalog", "Finding macOS 27.3 in Apple's catalog");
    let p = find_product()?;
    ev::log(format!("Apple product {}: {} bytes", p.id, p.size));
    ev::step("license", "Apple's software license");
    let text = license_text(&p.url)?;
    let digest = hex(&<sha2::Sha256 as sha2::Digest>::digest(text.as_bytes()));
    ev::emit(json!({"event": "license", "sha256": digest, "text": text}));
    if !a.flag("accept-license") {
        ev::error("license", "Apple's license has not been accepted", "show it to the user, then run again with --accept-license");
        return Ok(3);
    }
    std::fs::write(cache.join("license.txt"), &text)?;
    std::fs::write(cache.join("license-accepted.txt"), format!("build {BUILD}\nproduct {}\nsha256 {digest}\n", p.id))?;

    ev::step("download", "Downloading macOS 27.3 from Apple");
    let target = cache.join(PKG_NAME);
    if !complete(&cache, &p) {
        let free = free_space(&cache);
        let have = ["InstallAssistant.pkg", "InstallAssistant.pkg.part"].iter().filter_map(|n| cache.join(n).metadata().ok()).map(|m| m.len()).max().unwrap_or(0);
        if free.is_some_and(|f| f < p.size.saturating_sub(have)) {
            return fail("space", format!("{} has too little free space", cache.display()), format!("free {} GB", p.size / 1_000_000_000 + 1)).map(|()| 1);
        }
        download_with_progress(&p, &cache, &target)?;
    }
    ev::emit(json!({"event": "fetched", "path": target.display().to_string(), "build": BUILD}));
    Ok(0)
}

fn complete(cache: &Path, p: &Product) -> bool {
    cache.join(PKG_NAME).metadata().is_ok_and(|m| m.len() == p.size) && cache.join("InstallAssistant.sha256").exists()
}

fn download_with_progress(p: &Product, cache: &Path, target: &Path) -> Result<()> {
    if !target.exists() {
        // download() resumes `<name>.part` while the server's ETag matches; it prints to stderr, so the events
        // come from watching the file grow
        let part = cache.join(format!("{PKG_NAME}.part"));
        let (tx, rx) = std::sync::mpsc::channel::<()>();
        let (size, watched) = (p.size, part.clone());
        let watcher = std::thread::spawn(move || {
            let mut prog = ev::Progress::new("bytes");
            while rx.recv_timeout(std::time::Duration::from_secs(1)).is_err_and(|e| e == std::sync::mpsc::RecvTimeoutError::Timeout) {
                prog.at(watched.metadata().map(|m| m.len()).unwrap_or(0).min(size.saturating_sub(1)), size);
            }
        });
        let r = download::download(&p.url, cache, None);
        drop(tx);
        let _ = watcher.join();
        r?;
        ev::Progress::new("bytes").at(p.size, p.size);
    }
    anyhow::ensure!(target.metadata()?.len() == p.size, "{} has the wrong size, delete it and fetch again", target.display());
    ev::step("checksum", "Checking the download");
    if let Some(url) = &p.integrity {
        // the catalog's Digest does not match a good copy of this package, so only the chunk list is used
        let client = http::client()?;
        let list = chunklist(&http::get_bytes(&client, url)?, p.size).with_context(|| format!("reading {url}"))?;
        verify_chunks(target, &list, |start, end| http::fetch_range(&client, &p.url, start, end, None))?;
    } else if let Some(want) = &p.sha1 {
        if !download::verify_sha1(target, want)? {
            std::fs::remove_file(target)?;
            bail!("the download does not match Apple's checksum and was deleted, fetch again");
        }
    }
    let sha = hash::sha256_reader(std::fs::File::open(target)?, &mut |_| {})?;
    std::fs::write(cache.join("InstallAssistant.sha256"), &sha)?;
    ev::log(format!("sha256 {sha}"));
    Ok(())
}

/// `integrityDataV1`: a "CNKL" header, then one (length, SHA-256) pair per consecutive chunk of the file.
fn chunklist(d: &[u8], size: u64) -> Result<Vec<(u32, [u8; 32])>> {
    anyhow::ensure!(d.len() >= 36 && &d[..4] == b"CNKL", "not a chunk list");
    let word = |at: usize| u64::from_le_bytes(d[at..at + 8].try_into().unwrap()) as usize;
    let (count, offset) = (word(12), word(20));
    let entries = count.checked_mul(36).and_then(|n| d.get(offset..offset.checked_add(n)?)).context("the chunk list is cut short")?;
    let list: Vec<(u32, [u8; 32])> = entries.chunks_exact(36).map(|e| (u32::from_le_bytes(e[..4].try_into().unwrap()), e[4..].try_into().unwrap())).collect();
    let total: u64 = list.iter().map(|c| c.0 as u64).sum();
    anyhow::ensure!(total == size, "the chunk list covers {total} bytes, the package has {size}");
    Ok(list)
}

/// Checks `path` chunk by chunk and downloads damaged chunks again with `refetch(first, last)`.
fn verify_chunks(path: &Path, list: &[(u32, [u8; 32])], mut refetch: impl FnMut(u64, u64) -> Result<Vec<u8>>) -> Result<()> {
    use std::io::{Read, Seek, SeekFrom, Write};
    let good = |data: &[u8], want: &[u8; 32]| <sha2::Sha256 as sha2::Digest>::digest(data)[..] == want[..];
    let mut f = std::fs::OpenOptions::new().read(true).write(true).open(path)?;
    let total: u64 = list.iter().map(|c| c.0 as u64).sum();
    let (mut at, mut buf, mut bad) = (0u64, Vec::new(), Vec::new());
    let mut prog = ev::Progress::new("bytes");
    for (len, want) in list {
        buf.resize(*len as usize, 0);
        f.read_exact(&mut buf)?;
        if !good(&buf, want) {
            bad.push((at, *len, want));
        }
        at += *len as u64;
        prog.at(at, total);
    }
    if bad.is_empty() {
        return Ok(());
    }
    // a few bad chunks are line noise or a bad sector, many mean the file is something else
    if bad.len() > list.len() / 20 + 4 {
        drop(f);
        std::fs::remove_file(path)?;
        bail!("{} of {} chunks of the download are wrong, it was deleted: fetch again", bad.len(), list.len());
    }
    ev::warn(format!("{} of {} chunks are damaged, downloading them again", bad.len(), list.len()));
    for (at, len, want) in bad {
        let data = refetch(at, at + len as u64 - 1)?;
        anyhow::ensure!(good(&data, want), "the bytes at {at} are still wrong after downloading them again");
        f.seek(SeekFrom::Start(at))?;
        f.write_all(&data)?;
    }
    Ok(())
}

/// Free bytes (for an ordinary user) on the file system holding `dir`.
#[cfg(unix)]
pub fn free_space(dir: &Path) -> Option<u64> {
    use std::os::unix::ffi::OsStrExt;
    let c = std::ffi::CString::new(dir.as_os_str().as_bytes()).ok()?;
    let mut st = std::mem::MaybeUninit::<libc::statvfs>::zeroed();
    // SAFETY: `c` is a NUL-terminated path and `st` is a statvfs the call fills in
    if unsafe { libc::statvfs(c.as_ptr(), st.as_mut_ptr()) } != 0 {
        return None;
    }
    let st = unsafe { st.assume_init() };
    Some(st.f_bavail as u64 * st.f_frsize as u64)
}

#[cfg(windows)]
pub fn free_space(dir: &Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;
    extern "system" {
        fn GetDiskFreeSpaceExW(dir: *const u16, free_to_caller: *mut u64, total: *mut u64, total_free: *mut u64) -> i32;
    }
    let wide: Vec<u16> = dir.as_os_str().encode_wide().chain(Some(0)).collect();
    let (mut free, mut total, mut total_free) = (0u64, 0u64, 0u64);
    // SAFETY: `wide` is NUL-terminated and the three out values are valid u64s
    let ok = unsafe { GetDiskFreeSpaceExW(wide.as_ptr(), &mut free, &mut total, &mut total_free) };
    (ok != 0).then_some(free)
}

#[cfg(not(any(unix, windows)))]
pub fn free_space(_dir: &Path) -> Option<u64> {
    None
}

#[cfg(test)]
mod chunk_tests {
    use super::*;

    #[test]
    fn free_space_of_the_temp_folder() {
        assert!(free_space(&std::env::temp_dir()).is_some_and(|n| n > 0));
        assert!(free_space(Path::new("/definitely/not/here/anathema")).is_none() || cfg!(windows));
    }

    use sha2::{Digest, Sha256};

    #[test]
    fn damaged_chunks_are_fetched_again() {
        let good: Vec<u8> = (0..2500u32).map(|i| (i % 251) as u8).collect();
        let mut d = b"CNKL".to_vec();
        d.extend([36, 0, 0, 0, 1, 1, 2, 0]);
        let chunks: Vec<&[u8]> = good.chunks(1000).collect();
        for n in [chunks.len() as u64, 36, 36 + 36 * chunks.len() as u64] {
            d.extend(n.to_le_bytes());
        }
        for c in &chunks {
            d.extend((c.len() as u32).to_le_bytes());
            d.extend(Sha256::digest(c));
        }
        let list = chunklist(&d, 2500).unwrap();
        assert!(chunklist(&d, 2501).is_err());
        assert!(chunklist(&d[..50], 2500).is_err());
        let path = std::env::temp_dir().join(format!("anathema-chunks-{}", std::process::id()));
        let mut broken = good.clone();
        broken[1500] ^= 1;
        std::fs::write(&path, &broken).unwrap();
        let mut asked = Vec::new();
        verify_chunks(&path, &list, |a, b| {
            asked.push((a, b));
            Ok(good[a as usize..=b as usize].to_vec())
        })
        .unwrap();
        assert_eq!(asked, [(1000, 1999)]);
        assert_eq!(std::fs::read(&path).unwrap(), good);
        let _ = std::fs::remove_file(&path);
    }
}
