//! manifest.json: parsing, validation and the Ed25519 signature check. The Swift app implements
//! the same rules, so keep this file and the format description in sync.

use crate::revoked;
use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use ed25519_dalek::{Signature, VerifyingKey};
use serde::{Deserialize, Serialize};

pub const MAX_FILES: usize = 32;
pub const MAX_FILE_SIZE: u64 = 256 * 1024 * 1024;
pub const MANIFEST_MAX: u64 = 1024 * 1024;
/// The one file of an app update.
pub const APP_TAR: &str = "Anathema.app.tar";
pub const APP_TARGET: &str = "app:Anathema.app";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FileEntry {
    pub name: String,
    pub target: String,
    pub sha256: String,
    pub size: u64,
    pub component: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Manifest {
    pub format: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    pub version: String,
    #[serde(default)]
    pub released: String,
    #[serde(default)]
    pub notes: String,
    #[serde(default)]
    pub min_from: Option<String>,
    pub files: Vec<FileEntry>,
}

pub fn parse_key(b64: &str) -> Result<VerifyingKey, String> {
    let raw = STANDARD.decode(b64.trim()).map_err(|_| "public key is not base64".to_string())?;
    let arr: [u8; 32] = raw.try_into().map_err(|_| "public key is not 32 bytes".to_string())?;
    VerifyingKey::from_bytes(&arr).map_err(|_| "public key is not a valid Ed25519 key".to_string())
}

/// `sig_b64` is base64 of the raw 64-byte signature over the exact bytes of manifest.json.
pub fn verify_signature(manifest: &[u8], sig_b64: &[u8], key: &VerifyingKey) -> Result<(), String> {
    let text = std::str::from_utf8(sig_b64).map_err(|_| "the signature file is not text".to_string())?;
    let raw = STANDARD.decode(text.trim()).map_err(|_| "the signature file is not valid base64".to_string())?;
    let arr: [u8; 64] = raw.try_into().map_err(|_| "the signature is not 64 bytes".to_string())?;
    let sig = Signature::from_bytes(&arr);
    key.verify_strict(manifest, &sig).map_err(|_| "the update signature does not match".to_string())
}

/// X.Y.Z, numeric. Leading zeros are rejected so one version has one spelling.
pub fn parse_version(v: &str) -> Option<(u64, u64, u64)> {
    let parts: Vec<&str> = v.split('.').collect();
    if parts.len() != 3 {
        return None;
    }
    let mut out = [0u64; 3];
    for (slot, p) in out.iter_mut().zip(&parts) {
        if p.is_empty() || p.len() > 9 || !p.bytes().all(|c| c.is_ascii_digit()) || (p.len() > 1 && p.starts_with('0')) {
            return None;
        }
        *slot = p.parse().ok()?;
    }
    Some((out[0], out[1], out[2]))
}

fn name_ok(s: &str, max: usize) -> bool {
    !s.is_empty()
        && s.len() <= max
        && s.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'.' || c == b'_' || c == b'-')
        && !s.bytes().all(|c| c == b'.')
}

/// Returns the path on the ESP (without the `esp:` prefix) for an allowed target.
pub fn esp_path(target: &str) -> Result<&str, String> {
    let bad = || format!("target {target:?} is not allowed");
    let path = target.strip_prefix("esp:").ok_or_else(bad)?;
    if path == "EFI/BOOT/BOOTX64.EFI" {
        return Ok(path);
    }
    let name = path.strip_prefix("anathema/").ok_or_else(bad)?;
    if !name_ok(name, 40)
        || name == "update-pending"
        || name == "update-rolled-back"
        || name.ends_with(".prev")
        || name.ends_with(".new")
        || name.ends_with(".prev-absent")
    {
        return Err(bad());
    }
    Ok(path)
}

pub fn parse(bytes: &[u8]) -> Result<Manifest, String> {
    if bytes.len() as u64 > MANIFEST_MAX {
        return Err("the manifest is too large".into());
    }
    let m: Manifest = serde_json::from_slice(bytes).map_err(|e| format!("the manifest is not valid: {e}"))?;
    validate(&m)?;
    Ok(m)
}

pub fn validate(m: &Manifest) -> Result<(), String> {
    if m.format != 1 {
        return Err(format!("unsupported manifest format {}", m.format));
    }
    if parse_version(&m.version).is_none() {
        return Err(format!("bad version {:?}", m.version));
    }
    if let Some(mf) = &m.min_from {
        if parse_version(mf).is_none() {
            return Err(format!("bad min_from {mf:?}"));
        }
    }
    if m.files.is_empty() {
        return Err("the update has no files".into());
    }
    if m.files.len() > MAX_FILES {
        return Err(format!("the update has more than {MAX_FILES} files"));
    }
    let app = match m.kind.as_deref() {
        None => false,
        Some("app") => true,
        Some(k) => return Err(format!("unknown update kind {k:?}")),
    };
    if app && m.files.len() != 1 {
        return Err("an app update has exactly one file".into());
    }
    let mut names = Vec::new();
    let mut targets = Vec::new();
    for f in &m.files {
        let reserved = ["manifest.json", "manifest.json.sig", revoked::LIST, revoked::SIGNATURE];
        if !name_ok(&f.name, 64) || reserved.iter().any(|r| f.name.eq_ignore_ascii_case(r)) {
            return Err(format!("bad file name {:?}", f.name));
        }
        let path = if !app {
            esp_path(&f.target)?
        } else if f.name == APP_TAR && f.target == APP_TARGET && f.component == "app" {
            APP_TARGET
        } else {
            return Err(format!("an app update is {APP_TAR} for {APP_TARGET}"));
        };
        if f.size > MAX_FILE_SIZE {
            return Err(format!("{} is larger than 256 MiB", f.name));
        }
        if f.sha256.len() != 64 || !f.sha256.bytes().all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f')) {
            return Err(format!("bad sha256 for {}", f.name));
        }
        if !app && !matches!(f.component.as_str(), "loader" | "kernel" | "kexts" | "boot-args" | "other") {
            return Err(format!("bad component {:?}", f.component));
        }
        // FAT is case-insensitive, so compare lowercase
        let (n, t) = (f.name.to_ascii_lowercase(), path.to_ascii_lowercase());
        if names.contains(&n) {
            return Err(format!("{} is listed twice", f.name));
        }
        if targets.contains(&t) {
            return Err(format!("{} is the target of two files", f.target));
        }
        names.push(n);
        targets.push(t);
    }
    Ok(())
}

pub fn is_newer(new: &str, old: &str) -> Result<bool, String> {
    let n = parse_version(new).ok_or_else(|| format!("bad version {new:?}"))?;
    let o = parse_version(old).ok_or_else(|| format!("the installed version {old:?} is not readable"))?;
    Ok(n > o)
}

pub fn at_least(have: &str, need: &str) -> Result<bool, String> {
    let h = parse_version(have).ok_or_else(|| format!("the installed version {have:?} is not readable"))?;
    let n = parse_version(need).ok_or_else(|| format!("bad version {need:?}"))?;
    Ok(h >= n)
}

/// Newer than what is installed, and what is installed is new enough for it.
pub fn check_applies(m: &Manifest, installed: &str) -> Result<(), String> {
    if !is_newer(&m.version, installed)? {
        return Err(format!("Version {} is not newer than the installed {installed}.", m.version));
    }
    if let Some(min) = &m.min_from {
        if !at_least(installed, min)? {
            return Err(format!("Version {} needs {min} or newer installed first.", m.version));
        }
    }
    Ok(())
}
