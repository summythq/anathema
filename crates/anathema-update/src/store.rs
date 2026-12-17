//! The drivers that are linked into the kernel collection, each with the signed manifest it came from, in
//! `Paths::drivers_store`. `anathema-core update` writes it; the updater reads it so that a system update does not
//! replace a kernel that has them.

use crate::drivers::SIGNED;
use crate::manifest;
use crate::updater::sha_hex;
use ed25519_dalek::VerifyingKey;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

/// A manifest and its signature.
pub type Signed = (Vec<u8>, Vec<u8>);

/// A driver's tar with the signed manifest that lists it, all checked.
pub struct Driver {
    pub name: String,
    pub version: String,
    pub signed: Signed,
    pub bytes: Vec<u8>,
}

/// `<version>-<start of the manifest's hash>`, the only folders of the store that are read or removed.
pub fn folder_name(d: &Driver) -> String {
    format!("{}-{}", d.version, &sha_hex(&d.signed.0)[..8])
}

pub fn folders(store: &Path) -> Result<Vec<PathBuf>, String> {
    let fail = |e: std::io::Error| format!("The added drivers could not be read: {e}.");
    let entries = match fs::read_dir(store) {
        Ok(r) => r,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(fail(e)),
    };
    let mut out = Vec::new();
    for e in entries {
        let e = e.map_err(fail)?;
        let name = e.file_name().to_string_lossy().into_owned();
        let ours = name.split_once('-').is_some_and(|(v, h)| manifest::parse_version(v).is_some() && h.len() == 8 && h.bytes().all(|c| c.is_ascii_hexdigit()));
        if ours && e.file_type().map_err(fail)?.is_dir() {
            out.push(e.path());
        }
    }
    out.sort();
    Ok(out)
}

/// The stored drivers that still verify, the newest of each name, and the newest signed version there. What does not
/// verify is reported to `warn` and left out. Withdrawal is for the caller to check.
pub fn read(store: &Path, key: &VerifyingKey, warn: &mut dyn FnMut(String)) -> Result<(BTreeMap<String, Driver>, Option<String>), String> {
    let fail = |e: std::io::Error| format!("The added drivers could not be read: {e}.");
    let mut found = Vec::new();
    let mut newest: Option<String> = None;
    for dir in folders(store)? {
        let read = |n: &str| fs::read(dir.join(n)).map_err(|e| format!("{n}: {e}"));
        let checked = read(SIGNED[0]).and_then(|m| {
            let sig = read(SIGNED[1])?;
            manifest::verify_signature(&m, &sig, key)?;
            let parsed = manifest::parse(&m)?;
            if parsed.kind.as_deref() != Some("drivers") {
                return Err("not a drivers update".into());
            }
            Ok((parsed, (m, sig)))
        });
        let (m, signed) = match checked {
            Ok(c) => c,
            Err(e) => {
                warn(format!("stored drivers in {} were dropped: {e}", dir.display()));
                continue;
            }
        };
        if newest.as_ref().is_none_or(|n| manifest::parse_version(&m.version) > manifest::parse_version(n)) {
            newest = Some(m.version.clone());
        }
        for e in fs::read_dir(&dir).map_err(fail)? {
            let name = e.map_err(fail)?.file_name().to_string_lossy().into_owned();
            if !name.ends_with(".kext.tar") {
                continue;
            }
            let bytes = fs::read(dir.join(&name)).map_err(fail)?;
            let hash = sha_hex(&bytes);
            if !m.files.iter().any(|f| f.name == name && f.size == bytes.len() as u64 && f.sha256 == hash) {
                warn(format!("stored driver {name} was dropped: it does not match its signed manifest"));
                continue;
            }
            found.push(Driver { name, version: m.version.clone(), signed: signed.clone(), bytes });
        }
    }
    found.sort_by_key(|d| manifest::parse_version(&d.version));
    Ok((found.into_iter().map(|d| (d.name.clone(), d)).collect(), newest))
}
