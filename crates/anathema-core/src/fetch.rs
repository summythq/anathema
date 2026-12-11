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
    if let Some(want) = &p.sha1 {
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

/// Free bytes on the file system holding `dir`, where the platform says without extra dependencies.
pub fn free_space(dir: &Path) -> Option<u64> {
    if cfg!(windows) {
        return None;
    }
    let o = std::process::Command::new("df").arg("-Pk").arg(dir).output().ok()?;
    let text = String::from_utf8_lossy(&o.stdout);
    text.lines().last()?.split_whitespace().nth(3)?.parse::<u64>().ok().map(|k| k * 1024)
}
