//! manifest.json: parsing, validation and the Ed25519 signature check. The Swift app implements
//! the same rules, so keep this file and the format description in sync.

use crate::revoked;
use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use ed25519_dalek::{Signature, VerifyingKey};
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const MAX_FILES: usize = 32;
pub const MAX_FILE_SIZE: u64 = 256 * 1024 * 1024;
pub const MANIFEST_MAX: u64 = 1024 * 1024;
/// The one file of an app update.
pub const APP_TAR: &str = "Anathema.app.tar";
pub const APP_TARGET: &str = "app:Anathema.app";
/// Where a drivers update puts its files on the ESP. The installer links them from there.
pub const DRIVERS_DIR: &str = "anathema/drivers";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FileEntry {
    pub name: String,
    pub target: String,
    pub sha256: String,
    pub size: u64,
    pub component: String,
    /// Drivers only: the hardware this driver is for (see `check_match`).
    #[serde(rename = "match", default, skip_serializing_if = "Option::is_none")]
    pub matching: Option<Value>,
    #[serde(flatten)]
    pub driver: DriverInfo,
}

/// Drivers only, all optional: what the installer shows and needs to add one (docs/anathema-drivers.md). Readers that
/// do not know these keys ignore them.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct DriverInfo {
    /// the kext's bundle id
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// a plain name
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// "pc" or "vm"; anything else counts as "vm"
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tested: Option<String>,
    /// PCI class codes ("0200", or with the programming interface "010601"): one more way to match, beside `match`
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pci_class: Vec<String>,
    /// bundle ids that are added along with this one
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub needs: Vec<String>,
    /// bundle ids that must not be in the collection with it
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub conflicts: Vec<String>,
    /// only those the installer's engine allows
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub boot_args: Vec<String>,
    /// the KDK build the release script linked it against ("26C60"), absent when it was not checked
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kdk: Option<String>,
}

fn check_info(d: &DriverInfo) -> bool {
    let text = |t: &Option<String>, max: usize| t.as_ref().is_none_or(|t| !t.is_empty() && t.len() <= max && !t.chars().any(char::is_control));
    let ids = |l: &[String]| l.len() <= 16 && l.iter().all(|i| name_ok(i, 128));
    let class = |c: &String| matches!(c.len(), 4 | 6) && c.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
    text(&d.id, 128)
        && d.id.as_ref().is_none_or(|i| name_ok(i, 128))
        && text(&d.title, 80)
        && text(&d.description, 200)
        && text(&d.tested, 16)
        && text(&d.kdk, 16)
        && d.pci_class.len() <= 16
        && d.pci_class.iter().all(class)
        && ids(&d.needs)
        && ids(&d.conflicts)
        && d.boot_args.len() <= 4
        && d.boot_args.iter().all(|a| text(&Some(a.clone()), 64))
}

/// The macOS build a system update is made for.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct MacOs {
    pub version: String,
    pub build: String,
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub macos: Option<MacOs>,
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

fn hex4(s: &str) -> bool {
    s.len() == 4 && s.bytes().all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f'))
}

/// An object with these keys and no others, `required` of them present. A null counts as absent.
fn object<'a>(v: &'a Value, allowed: &[&str], required: &[&str]) -> Option<&'a serde_json::Map<String, Value>> {
    let o = v.as_object()?;
    let known = o.keys().all(|k| allowed.contains(&k.as_str()));
    (known && required.iter().all(|k| o.get(*k).is_some_and(|v| !v.is_null()))).then_some(o)
}

fn non_empty_list(v: &Value, each: impl Fn(&Value) -> bool) -> bool {
    v.as_array().is_some_and(|a| !a.is_empty() && a.iter().all(each))
}

fn pci_rule(v: &Value) -> bool {
    let Some(o) = object(v, &["vendor", "device", "subsystem"], &["vendor", "device"]) else { return false };
    o.iter().all(|(k, v)| match (k.as_str(), v.as_str()) {
        ("subsystem", Some(s)) => s.split_once(':').is_some_and(|(a, b)| hex4(a) && hex4(b)),
        ("subsystem", None) => v.is_null(),
        (_, s) => s.is_some_and(hex4),
    })
}

fn usb_rule(v: &Value) -> bool {
    object(v, &["vendor", "product"], &["vendor", "product"]).is_some_and(|o| o.values().all(|v| v.as_str().is_some_and(hex4)))
}

fn cpu_rule(v: &Value) -> bool {
    let Some(o) = object(v, &["vendor", "features"], &[]) else { return false };
    let feature = |f: &Value| {
        f.as_str().is_some_and(|s| name_ok(s, 32) && !s.bytes().any(|c| c.is_ascii_uppercase()))
    };
    o.values().any(|v| !v.is_null())
        && o.iter().all(|(k, v)| {
            v.is_null() || if k == "vendor" { v.as_str().is_some_and(|s| name_ok(s, 32)) } else { non_empty_list(v, feature) }
        })
}

/// {"pci":[..], "acpi":[..], "usb":[..], "cpu":{..}}: any rule within a kind matches, every kind present must match.
pub fn check_match(m: &Value) -> bool {
    let kinds = ["pci", "acpi", "usb", "cpu"];
    let Some(o) = object(m, &kinds, &[]) else { return false };
    o.values().any(|v| !v.is_null())
        && o.iter().all(|(k, v)| {
            v.is_null()
                || match k.as_str() {
                    "pci" => non_empty_list(v, pci_rule),
                    "usb" => non_empty_list(v, usb_rule),
                    "acpi" => non_empty_list(v, |a| a.as_str().is_some_and(|s| name_ok(s, 32))),
                    _ => cpu_rule(v),
                }
        })
}

/// "27.3" and "26C62" (beta builds end in a letter).
fn check_macos(m: &MacOs) -> bool {
    let digits = |s: &str, max: usize| !s.is_empty() && s.len() <= max && s.bytes().all(|c| c.is_ascii_digit());
    let parts: Vec<&str> = m.version.split('.').collect();
    let version = parts.len() <= 3 && parts.iter().all(|p| digits(p, 4));
    let b = m.build.strip_suffix(|c: char| c.is_ascii_lowercase()).unwrap_or(&m.build);
    let build = b.find(|c: char| c.is_ascii_uppercase()).is_some_and(|i| digits(&b[..i], 3) && digits(&b[i + 1..], 5));
    version && build
}

/// Returns the path on the ESP (without the `esp:` prefix) for an allowed target.
pub fn esp_path(target: &str) -> Result<&str, String> {
    let bad = || format!("target {target:?} is not allowed");
    let path = target.strip_prefix("esp:").ok_or_else(bad)?;
    if path == "EFI/BOOT/BOOTX64.EFI" {
        return Ok(path);
    }
    let name = path.strip_prefix("anathema/").ok_or_else(bad)?;
    // FAT ignores case
    let lower = name.to_ascii_lowercase();
    if !name_ok(name, 40)
        // the last three keep an install's way back from added drivers (anathema-xboot drivers.rs)
        || ["update-pending", "update-rolled-back", "drivers", "wanted", "wanted-build.txt", "xkc-plain.bin", "drivers-state", "no-extra-drivers"].contains(&lower.as_str())
        || [".prev", ".new", ".prev-absent"].iter().any(|end| lower.ends_with(end))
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
    let (app, drivers) = match m.kind.as_deref() {
        None => (false, false),
        Some("app") => (true, false),
        Some("drivers") => (false, true),
        Some(k) => return Err(format!("unknown update kind {k:?}")),
    };
    if let Some(mac) = &m.macos {
        if m.kind.is_some() {
            return Err("only a system update names a macOS build".into());
        }
        if !check_macos(mac) {
            return Err(format!("bad macOS version or build {:?} {:?}", mac.version, mac.build));
        }
    }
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
        if !drivers && (f.matching.is_some() || f.driver != DriverInfo::default()) {
            return Err(format!("{}: only drivers say which hardware they are for", f.name));
        }
        if !check_info(&f.driver) {
            return Err(format!("bad driver description for {}", f.name));
        }
        let driver_path;
        let path = if drivers {
            if !f.name.strip_suffix(".kext.tar").is_some_and(|s| !s.is_empty() && !s.starts_with('.')) {
                return Err(format!("bad driver name {:?}", f.name));
            }
            driver_path = format!("{DRIVERS_DIR}/{}", f.name);
            if f.target.strip_prefix("esp:") != Some(driver_path.as_str()) || f.component != "kexts" {
                return Err(format!("a driver is a kext for esp:{driver_path}"));
            }
            if !f.matching.as_ref().is_some_and(check_match) {
                return Err(format!("bad or missing match for {}", f.name));
            }
            &driver_path
        } else if !app {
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
