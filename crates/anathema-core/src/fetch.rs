//! `fetch`: Apple's 27.3 InstallAssistant.pkg from Apple's software update catalog, after the user accepted the
//! license that is inside it (port of tools/m27/r273/pipeline/fetch_apple.py).

use crate::{default_cache, ev, fail, Args};
use anathema_media::kdk::{cpio, pbzx, xar::Xar};
use anathema_media::{blockstore, download, hash, http, m27, readat::ReadAt};
use anyhow::{anyhow, bail, Context, Result};
use plist::Value;
use serde_json::json;
use std::io::{Cursor, Read};
use std::path::Path;
use std::sync::Arc;

pub const BUILD: &str = anathema_media::kdk::pin::M27_BUILD;
pub const PKG_NAME: &str = "InstallAssistant.pkg";
/// The public catalog, as in fetch_apple.py.
const CATALOG: &str = "https://swscan.apple.com/content/catalogs/others/index-27-26-15-14-13-12-10.16-10.15-10.14-10.13-10.12-10.11-10.10-10.9-mountainlion-lion-snowleopard-leopard.merged-1.sucatalog.gz";

pub(crate) struct Product {
    pub id: String,
    pub url: String,
    pub size: u64,
    pub sha1: Option<String>,
    /// Apple's per-chunk SHA-256 list for the package.
    pub integrity: Option<String>,
}

fn text_after<'a>(s: &'a str, open: &str, close: &str) -> Option<&'a str> {
    let rest = &s[s.find(open)? + open.len()..];
    Some(&rest[..rest.find(close)?])
}

pub(crate) fn find_product() -> Result<Product> {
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
pub(crate) fn license_text(pkg: Arc<dyn ReadAt + Send + Sync>) -> Result<String> {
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

/// The license step: reads the text, shows it, and (with --accept-license) records that it was agreed to in `cache`.
/// Some(exit code) when `fetch` ends here.
pub(crate) fn license_step(a: &Args, cache: &Path, product: &str, pkg: Arc<dyn ReadAt + Send + Sync>) -> Result<Option<i32>> {
    ev::step("license", "Apple's software license");
    let text = license_text(pkg)?;
    let digest = hex(&<sha2::Sha256 as sha2::Digest>::digest(text.as_bytes()));
    ev::emit(json!({"event": "license", "sha256": digest, "text": text}));
    if !a.flag("accept-license") {
        ev::error("license", "Apple's license has not been accepted", "show it to the user, then run again with --accept-license");
        return Ok(Some(3));
    }
    // a front end that showed the user one text passes its digest: a changed license must be read again
    if let Some(want) = a.opt("license-sha256") {
        if want != digest {
            return fail("license", "Apple's license has changed since it was shown", "review the current terms before downloading").map(|()| Some(1));
        }
    }
    std::fs::write(cache.join("license.txt"), &text)?;
    std::fs::write(cache.join("license-accepted.txt"), format!("build {BUILD}\nproduct {product}\nsha256 {digest}\n"))?;
    Ok(None)
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

pub fn run(a: &Args) -> Result<i32> {
    let cache = a.path("cache").unwrap_or_else(default_cache);
    std::fs::create_dir_all(&cache).with_context(|| format!("creating {}", cache.display()))?;
    // the copy on the installer's USB drive, when there is a right one; else everything comes from Apple
    if let Some(path) = a.opt("media") {
        if a.flag("full") {
            ev::log("--full downloads the whole package: the copy on the drive holds only the parts the installer reads");
        } else {
            match crate::media::Media::embedded(Path::new(path)) {
                Ok(m) => return crate::media::run(a, &cache, Arc::new(m)),
                Err(e) => ev::log(format!("not using the copy of macOS at {path}: {e}")),
            }
        }
    }
    ev::step("catalog", "Finding macOS 27.3 in Apple's catalog");
    let p = find_product()?;
    ev::log(format!("Apple product {}: {} bytes", p.id, p.size));
    let pkg: Arc<dyn ReadAt + Send + Sync> = Arc::new(http::Remote::open(http::client()?, &p.url)?);
    if let Some(code) = license_step(a, &cache, &p.id, pkg)? {
        return Ok(code);
    }

    ev::step("download", "Downloading macOS 27.3 from Apple");
    // the parts of the package the build reads, block by block, unless the whole package is asked for (or there
    // is no chunk list to check blocks against)
    if !a.flag("full") && p.integrity.is_some() && !complete(&cache, p.size) {
        return fetch_store(a, &cache, &p);
    }
    let target = cache.join(PKG_NAME);
    if !complete(&cache, p.size) {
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

/// The folder [`fetch_store`] keeps the package's blocks in (see `anathema_media::blockstore`).
pub const STORE_NAME: &str = "InstallAssistant.pkg.store";

/// Fetches only what the build reads (the system payload and the cryptex patches it uses, about 10 of the 18 GB)
/// into a block store checked against Apple's chunk list. A stop keeps every finished block; a re-run fetches only
/// what is missing, and nothing when the store is complete. `--lazy` stops after the plan: the build then fetches
/// while it extracts.
fn fetch_store(a: &Args, cache: &Path, p: &Product) -> Result<i32> {
    let client = http::client()?;
    let url = p.integrity.as_deref().context("no chunk list")?;
    let list = blockstore::chunklist(&http::get_bytes(&client, url)?, p.size).with_context(|| format!("reading {url}"))?;
    let dir = cache.join(STORE_NAME);
    let store = Arc::new(blockstore::Store::open(&dir, &p.url, Some(list))?);
    anyhow::ensure!(store.len() == p.size, "the server's package is {} bytes, the catalog says {}", store.len(), p.size);
    #[cfg(target_os = "linux")]
    if let Some(at) = a.opt("kept") {
        take_kept(&store, Path::new(at), a.opt("kept-bytes").and_then(|n| n.parse().ok()).unwrap_or(0))?;
    }
    ev::log("Working out which parts of the package the build needs");
    let parts: Vec<String> = crate::root::INPUT_PARTS.map(str::to_string).to_vec();
    let plan = m27::installer_plan(store.clone(), &parts)?;
    let blocks = store.blocks_for(&plan);
    let (need, missing) = (store.block_bytes(&blocks), store.missing_bytes(&blocks));
    ev::log(format!("needed: {:.2} GB of the {:.2} GB package in {} ranges, {:.2} GB still to download", need as f64 / 1e9, p.size as f64 / 1e9, plan.len(), missing as f64 / 1e9));
    if let Some(free) = free_space(cache) {
        if free < missing {
            return fail("space", format!("{} has too little free space", cache.display()), format!("free {} GB", missing / 1_000_000_000 + 1)).map(|()| 1);
        }
    }
    if !a.flag("lazy") {
        let mut prog = ev::Progress::new("bytes");
        store.ensure(&plan, FETCH_CONNECTIONS, &mut |a, b| prog.at(a, b))?;
        let st = store.stats();
        ev::log(format!("downloaded {:.2} GB in {} requests", st.bytes as f64 / 1e9, st.requests));
    }
    ev::emit(json!({"event": "fetched", "path": dir.display().to_string(), "build": BUILD}));
    Ok(0)
}

/// `--kept PATH`: every block also goes to this bare stretch of a drive, and what an interrupted download left there
/// (`--kept-bytes`, about) is taken over first, each block only when it is the one in the chunk list Apple just sent.
#[cfg(target_os = "linux")]
fn take_kept(store: &blockstore::Store, at: &Path, expected: u64) -> Result<()> {
    if expected > 0 {
        ev::step("kept", "Checking what is already here");
    }
    let prog = std::sync::Mutex::new(ev::Progress::new("bytes"));
    match store.keep_copies(at, expected, &|a, b| prog.lock().unwrap().at(a, b)) {
        Ok(f) if expected > 0 => ev::log(format!("from the download before: {:.2} GB are right and are not downloaded again, {} pieces are not and are", f.bytes as f64 / 1e9, f.wrong)),
        Ok(_) => ev::log("the download is also kept outside the build area, for after a restart"),
        Err(e) => ev::warn(format!("the download is not kept for after a restart: {e:#}")),
    }
    if expected > 0 {
        ev::step("download", "Downloading macOS 27.3 from Apple");
    }
    Ok(())
}

/// Connections a store download uses (one already fills most lines; four filled 113 of 113 MB/s in tests).
pub const FETCH_CONNECTIONS: usize = 4;

pub(crate) fn complete(cache: &Path, size: u64) -> bool {
    cache.join(PKG_NAME).metadata().is_ok_and(|m| m.len() == size) && cache.join("InstallAssistant.sha256").exists()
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
        let mut fetch = |start, end| http::fetch_range(&client, &p.url, start, end, None);
        if !repair_chunks(target, &list, &mut fetch)? {
            // patching did not work: one clean download, then the file has to be right
            ev::warn("the download is damaged beyond patching, downloading it again from the start");
            std::fs::remove_file(target)?;
            download::download(&p.url, cache, None)?;
            anyhow::ensure!(target.metadata()?.len() == p.size, "{} has the wrong size after downloading it again", target.display());
            if !repair_chunks(target, &list, &mut fetch)? {
                std::fs::remove_file(target)?;
                bail!("the download is still damaged after downloading it again and was deleted; check the disk and the connection, then fetch again");
            }
        }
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

/// Biggest range asked for in one request when neighbouring bad chunks are merged.
const MAX_REPAIR_RANGE: u64 = 64 << 20;

/// Repair rounds tried before the whole file is downloaded again.
const REPAIR_ROUNDS: u32 = 2;

/// True when so many chunks are bad that patching them is not worth it.
fn mostly_bad(bad: usize, total: usize) -> bool {
    bad * 2 > total
}

/// Turns bad chunks, as (offset, length) in file order, into the byte ranges (first, last inclusive) to download:
/// neighbouring chunks share one request, up to `MAX_REPAIR_RANGE` bytes each.
fn plan_repair(bad: &[(u64, u32)]) -> Vec<(u64, u64)> {
    let mut out: Vec<(u64, u64)> = Vec::new();
    for &(at, len) in bad {
        let last = at + len as u64 - 1;
        match out.last_mut() {
            Some((first, end)) if *end + 1 == at && last - *first < MAX_REPAIR_RANGE => *end = last,
            _ => out.push((at, last)),
        }
    }
    out
}

/// Checks `path` chunk by chunk and downloads damaged chunks again with `refetch(first, last)`, writing them at
/// their own offsets. Returns false when the file cannot be patched (over half the chunks are wrong, or two repair
/// rounds did not fix everything) and the caller should download it again from scratch.
fn repair_chunks(path: &Path, list: &[(u32, [u8; 32])], mut refetch: impl FnMut(u64, u64) -> Result<Vec<u8>>) -> Result<bool> {
    use std::io::{Read, Seek, SeekFrom, Write};
    let mut f = std::fs::OpenOptions::new().read(true).write(true).open(path)?;
    let offsets: Vec<u64> = list
        .iter()
        .scan(0u64, |at, c| {
            let o = *at;
            *at += c.0 as u64;
            Some(o)
        })
        .collect();
    let total: u64 = list.iter().map(|c| c.0 as u64).sum();
    let mut buf = Vec::new();
    let mut good = |f: &mut std::fs::File, i: usize| -> Result<bool> {
        buf.resize(list[i].0 as usize, 0);
        f.seek(SeekFrom::Start(offsets[i]))?;
        f.read_exact(&mut buf)?;
        Ok(<sha2::Sha256 as sha2::Digest>::digest(&buf)[..] == list[i].1[..])
    };
    let mut bad = Vec::new();
    let mut prog = ev::Progress::new("bytes");
    for i in 0..list.len() {
        if !good(&mut f, i)? {
            bad.push(i);
        }
        prog.at(offsets[i] + list[i].0 as u64, total);
    }
    if bad.is_empty() {
        return Ok(true);
    }
    if mostly_bad(bad.len(), list.len()) {
        ev::warn(format!("{} of {} chunks of the download are wrong", bad.len(), list.len()));
        return Ok(false);
    }
    for round in 1..=REPAIR_ROUNDS {
        ev::warn(format!("{} of {} chunks are damaged, downloading them again (try {round} of {REPAIR_ROUNDS})", bad.len(), list.len()));
        let wanted: Vec<(u64, u32)> = bad.iter().map(|&i| (offsets[i], list[i].0)).collect();
        for (first, last) in plan_repair(&wanted) {
            match refetch(first, last) {
                Ok(data) if data.len() as u64 == last - first + 1 => {
                    f.seek(SeekFrom::Start(first))?;
                    f.write_all(&data)?;
                }
                Ok(data) => ev::warn(format!("bytes {first}-{last} came back as {} bytes", data.len())),
                Err(e) => ev::warn(format!("bytes {first}-{last} could not be downloaded again: {e:#}")),
            }
        }
        f.sync_data()?;
        let mut still = Vec::new();
        for &i in &bad {
            if !good(&mut f, i)? {
                still.push(i);
            }
        }
        bad = still;
        if bad.is_empty() {
            return Ok(true);
        }
    }
    ev::warn(format!("{} chunks are still wrong after {REPAIR_ROUNDS} tries", bad.len()));
    Ok(false)
}

/// Free bytes on the file system holding `dir` (or its nearest existing ancestor: the output folder may not exist yet),
/// asked of the operating system directly, so no `df` is needed.
pub fn free_space(dir: &Path) -> Option<u64> {
    let dir = std::path::absolute(dir).ok()?;
    let at = dir.ancestors().find(|p| p.exists())?;
    os_free(at)
}

#[cfg(unix)]
fn os_free(p: &Path) -> Option<u64> {
    use std::os::unix::ffi::OsStrExt;
    let c = std::ffi::CString::new(p.as_os_str().as_bytes()).ok()?;
    let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(c.as_ptr(), &mut st) } != 0 {
        return None;
    }
    // f_bavail: what an unprivileged writer may use, like df's "Available"
    Some(st.f_bavail as u64 * st.f_frsize as u64)
}

#[cfg(not(unix))]
fn os_free(_p: &Path) -> Option<u64> {
    None
}

#[cfg(test)]
mod free_space_tests {
    #[test]
    fn free_space_is_reported() {
        let d = std::env::temp_dir();
        let n = super::free_space(&d).expect("free space of the temp dir");
        assert!(n > 0);
        // a folder that does not exist yet is measured at its nearest existing ancestor
        let missing = d.join(format!("anathema-free-{}", std::process::id())).join("out");
        assert!(super::free_space(&missing).is_some());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn matches_df() {
        let o = std::process::Command::new("df").arg("-Pk").arg("/").output().unwrap();
        let text = String::from_utf8_lossy(&o.stdout);
        let df = text.lines().last().unwrap().split_whitespace().nth(3).unwrap().parse::<u64>().unwrap() * 1024;
        let ours = super::free_space(std::path::Path::new("/")).unwrap();
        // the file system keeps changing underneath; within 1 GiB is the same answer
        assert!(ours.abs_diff(df) < 1 << 30, "ours {ours} df {df}");
    }
}

#[cfg(test)]
mod chunk_tests {
    use super::*;
    use sha2::{Digest, Sha256};

    fn chunk_list(data: &[u8], chunk: usize) -> Vec<u8> {
        let mut d = b"CNKL".to_vec();
        d.extend([36, 0, 0, 0, 1, 1, 2, 0]);
        let chunks: Vec<&[u8]> = data.chunks(chunk).collect();
        for n in [chunks.len() as u64, 36, 36 + 36 * chunks.len() as u64] {
            d.extend(n.to_le_bytes());
        }
        for c in &chunks {
            d.extend((c.len() as u32).to_le_bytes());
            d.extend(Sha256::digest(c));
        }
        d
    }

    fn sample(len: u32) -> Vec<u8> {
        (0..len).map(|i| (i % 251) as u8).collect()
    }

    fn temp(name: &str, data: &[u8]) -> std::path::PathBuf {
        let path = std::env::temp_dir().join(format!("anathema-chunks-{name}-{}", std::process::id()));
        std::fs::write(&path, data).unwrap();
        path
    }

    #[test]
    fn damaged_chunks_are_fetched_again() {
        let good = sample(2500);
        let d = chunk_list(&good, 1000);
        let list = chunklist(&d, 2500).unwrap();
        assert!(chunklist(&d, 2501).is_err());
        assert!(chunklist(&d[..50], 2500).is_err());
        let path = temp("one", &good);
        let mut broken = good.clone();
        broken[1500] ^= 1;
        std::fs::write(&path, &broken).unwrap();
        let mut asked = Vec::new();
        let ok = repair_chunks(&path, &list, |a, b| {
            asked.push((a, b));
            Ok(good[a as usize..=b as usize].to_vec())
        })
        .unwrap();
        assert!(ok);
        assert_eq!(asked, [(1000, 1999)]);
        assert_eq!(std::fs::read(&path).unwrap(), good);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn neighbouring_bad_chunks_share_a_request() {
        // 10 chunks of 100 bytes, chunks 2, 3, 4 and 7 damaged: two requests, written at their own offsets.
        let good = sample(1000);
        let list = chunklist(&chunk_list(&good, 100), 1000).unwrap();
        let mut broken = good.clone();
        for i in [250, 350, 450, 750] {
            broken[i] ^= 0xff;
        }
        let path = temp("merge", &broken);
        let mut asked = Vec::new();
        assert!(repair_chunks(&path, &list, |a, b| {
            asked.push((a, b));
            Ok(good[a as usize..=b as usize].to_vec())
        })
        .unwrap());
        assert_eq!(asked, [(200, 499), (700, 799)]);
        assert_eq!(std::fs::read(&path).unwrap(), good);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn repair_gives_up_after_two_rounds() {
        let good = sample(1000);
        let list = chunklist(&chunk_list(&good, 100), 1000).unwrap();
        let mut broken = good.clone();
        broken[150] ^= 1;
        let path = temp("fail", &broken);
        let mut calls = 0;
        // the server keeps sending the damaged bytes
        let ok = repair_chunks(&path, &list, |a, b| {
            calls += 1;
            Ok(broken[a as usize..=b as usize].to_vec())
        })
        .unwrap();
        assert!(!ok);
        assert_eq!(calls, 2);
        assert!(path.exists());
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn failed_requests_count_as_failed_rounds() {
        let good = sample(1000);
        let list = chunklist(&chunk_list(&good, 100), 1000).unwrap();
        let mut broken = good.clone();
        broken[150] ^= 1;
        let path = temp("err", &broken);
        let ok = repair_chunks(&path, &list, |_, _| anyhow::bail!("offline")).unwrap();
        assert!(!ok);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn mostly_wrong_file_is_not_patched() {
        let good = sample(1000);
        let list = chunklist(&chunk_list(&good, 100), 1000).unwrap();
        let path = temp("most", &vec![0u8; 1000]);
        let ok = repair_chunks(&path, &list, |_, _| panic!("must not refetch")).unwrap();
        assert!(!ok);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn repair_thresholds_and_plan() {
        assert!(!mostly_bad(5, 10));
        assert!(mostly_bad(6, 10));
        assert_eq!(plan_repair(&[]), []);
        assert_eq!(plan_repair(&[(0, 10), (10, 10), (30, 5)]), [(0, 19), (30, 34)]);
        // a long run of neighbours is cut into requests of at most MAX_REPAIR_RANGE
        let step = 16u32 << 20;
        let run: Vec<(u64, u32)> = (0..6).map(|i| (i as u64 * step as u64, step)).collect();
        let plan = plan_repair(&run);
        assert_eq!(plan.len(), 2);
        assert!(plan.iter().all(|(a, b)| b - a < MAX_REPAIR_RANGE + step as u64));
        assert_eq!(plan[0].1 + 1, plan[1].0);
    }
}
