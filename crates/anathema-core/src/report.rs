//! `report`: the build log, this PC's hardware list and the loader's last report.txt from the stick, scrubbed, in
//! one zip for #hardware-reports.

use crate::disks;
use crate::{ev, Args};
use anyhow::{Context, Result};
use serde_json::json;
use std::path::{Path, PathBuf};

/// Removes MAC addresses, serial numbers and user names, as the loader does for its own report.
pub fn scrub(text: &str, users: &[String]) -> String {
    let mut out = String::new();
    for line in text.lines() {
        let lower = line.to_ascii_lowercase();
        if lower.contains("serial number") || lower.contains("ioplatformserialnumber") || lower.starts_with("password") {
            out.push_str("[removed]\n");
            continue;
        }
        let mut line = line.to_string();
        for u in users.iter().filter(|u| u.len() > 2) {
            line = line.replace(u.as_str(), "[user]");
        }
        let mut chars: Vec<char> = line.chars().collect();
        let mut i = 0;
        // aa:bb:cc:dd:ee:ff or aa-bb-...
        while i + 17 <= chars.len() {
            let w = &chars[i..i + 17];
            let mac = w.iter().enumerate().all(|(k, &c)| if k % 3 == 2 { c == w[2] && (c == ':' || c == '-') } else { c.is_ascii_hexdigit() });
            if mac {
                chars.splice(i..i + 17, "[mac]".chars());
            }
            i += 1;
        }
        out.extend(chars);
        out.push('\n');
    }
    out
}

/// A zip with stored (uncompressed) members.
fn zip(files: &[(String, Vec<u8>)]) -> Vec<u8> {
    let (mut out, mut dir) = (Vec::new(), Vec::new());
    let p16 = |v: &mut Vec<u8>, x: u16| v.extend_from_slice(&x.to_le_bytes());
    let p32 = |v: &mut Vec<u8>, x: u32| v.extend_from_slice(&x.to_le_bytes());
    for (name, data) in files {
        let mut c = flate2::Crc::new();
        c.update(data);
        let at = out.len() as u32;
        let common = |v: &mut Vec<u8>| {
            // version, flags, method, time, date (2026-01-01), crc, sizes, name length, extra length
            for x in [20, 0, 0, 0, 0x5C21] {
                p16(v, x);
            }
            p32(v, c.sum());
            p32(v, data.len() as u32);
            p32(v, data.len() as u32);
            p16(v, name.len() as u16);
            p16(v, 0);
        };
        p32(&mut out, 0x0403_4B50);
        common(&mut out);
        out.extend_from_slice(name.as_bytes());
        out.extend_from_slice(data);
        p32(&mut dir, 0x0201_4B50);
        p16(&mut dir, 20);
        common(&mut dir);
        // comment length, disk, internal and external attributes
        for _ in 0..5 {
            p16(&mut dir, 0);
        }
        p32(&mut dir, at);
        dir.extend_from_slice(name.as_bytes());
    }
    let (start, len) = (out.len() as u32, dir.len() as u32);
    out.extend(dir);
    p32(&mut out, 0x0605_4B50);
    for x in [0, 0, files.len() as u16, files.len() as u16] {
        p16(&mut out, x);
    }
    p32(&mut out, len);
    p32(&mut out, start);
    p16(&mut out, 0);
    out
}

pub fn run(a: &Args) -> Result<()> {
    let users: Vec<String> = ["USER", "USERNAME", "SUDO_USER", "LOGNAME"].iter().filter_map(|v| std::env::var(v).ok()).filter(|u| u != "root").collect();
    let mut files = Vec::new();
    let mut add = |name: &str, path: PathBuf| {
        if let Ok(b) = std::fs::read(&path) {
            files.push((name.to_string(), scrub(&String::from_utf8_lossy(&b), &users).into_bytes()));
        }
    };
    if let Some(out) = a.path("out") {
        add("build.log", out.join("build.log"));
        add("xargs.txt", out.join("esp/anathema/xargs.txt"));
    }
    // the loader's report is on the stick's EFI partition
    let mounted: Vec<PathBuf> = match a.path("esp") {
        Some(p) => vec![p],
        None => disks::list().unwrap_or_default().into_iter().filter(|d| d.removable).flat_map(|d| d.volumes).map(PathBuf::from).collect(),
    };
    match mounted.iter().map(|m| m.join("anathema").join("report.txt")).find(|p| p.exists()) {
        Some(p) => add("report.txt", p),
        None => ev::warn("no anathema/report.txt found: mount the stick's EFI partition or pass --esp"),
    }
    let check = std::process::Command::new(std::env::current_exe()?).arg("check").output().context("running check")?;
    files.push(("check.jsonl".into(), check.stdout));
    // which added drivers were on, and whether the loader backed them out
    if let Some(p) = mounted.iter().map(|m| m.join("anathema").join("drivers-state")).find(|p| p.exists()) {
        if let Ok(b) = std::fs::read(p) {
            files.push(("drivers-state.txt".into(), b));
        }
    }
    let target = a.path("zip").unwrap_or_else(|| Path::new("anathema-report.zip").to_path_buf());
    std::fs::write(&target, zip(&files)).with_context(|| format!("writing {}", target.display()))?;
    ev::emit(json!({"event": "report", "path": target.display().to_string(), "files": files.iter().map(|f| &f.0).collect::<Vec<_>>()}));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scrubs() {
        let s = scrub("en0 aa:BB:cc:00:11:22 up\nSerial Number: X123\n/home/trotter/x", &["trotter".into()]);
        assert_eq!(s, "en0 [mac] up\n[removed]\n/home/[user]/x\n");
    }

    #[test]
    fn zip_reads_back() {
        let z = zip(&[("a.txt".into(), b"hello".to_vec())]);
        assert_eq!(&z[..4], b"PK\x03\x04");
        let r = anathema_media::zip::Zip::open(&z);
        assert!(r.is_ok());
    }
}
