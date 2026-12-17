//! Ed25519 checks for release manifests: the same key and format as the system updates
//! (crates/anathema-update). `<file>.sig` is base64 of the raw 64-byte signature over the file's exact bytes.

use anyhow::{anyhow, ensure, Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use ed25519_dalek::{Signature, VerifyingKey};
use serde::Deserialize;
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
};

pub const PUBLIC_KEY_B64: &str = "bo++Osqea+ROdaIokT0764V8K63te7v+SF35kVCUTZw=";
const MANIFEST_MAX: u64 = 1024 * 1024;

fn read_small(path: &Path) -> Result<Vec<u8>> {
    let size = fs::metadata(path)
        .with_context(|| format!("{} is missing", path.display()))?
        .len();
    ensure!(size <= MANIFEST_MAX, "the manifest is too large");
    Ok(fs::read(path)?)
}

pub fn verify(manifest: &[u8], sig_b64: &[u8], key_b64: &str) -> Result<()> {
    let key: [u8; 32] = STANDARD
        .decode(key_b64)?
        .try_into()
        .map_err(|_| anyhow!("bad public key"))?;
    let text = std::str::from_utf8(sig_b64)?.trim();
    ensure!(!text.is_empty(), "the manifest is not signed");
    let sig: [u8; 64] = STANDARD
        .decode(text)
        .context("the signature is not valid base64")?
        .try_into()
        .map_err(|_| anyhow!("the signature is not 64 bytes"))?;
    VerifyingKey::from_bytes(&key)?
        .verify_strict(manifest, &Signature::from_bytes(&sig))
        .map_err(|_| anyhow!("the signature does not match"))
}

/// Reads `path`, checks it against `path.sig` with the project key and returns its bytes.
pub fn read(path: &Path) -> Result<Vec<u8>> {
    let manifest = read_small(path)?;
    let mut sig = path.as_os_str().to_owned();
    sig.push(".sig");
    let sig = read_small(Path::new(&sig)).context("the manifest is not signed")?;
    verify(&manifest, &sig, PUBLIC_KEY_B64)?;
    Ok(manifest)
}

/// The Linux bundle a build runs with, and the digests wsl.sh checks it against.
pub struct Core {
    pub bundle: PathBuf,
    pub sha256: String,
    pub aot_h_sha256: String,
}

#[derive(Deserialize)]
struct Bundle {
    name: String,
    sha256: String,
    aot_h_sha256: String,
}

#[derive(Deserialize)]
struct CoreManifest {
    format: u32,
    bundles: HashMap<String, Bundle>,
}

fn parse_core(bytes: &[u8], dir: &Path) -> Result<Core> {
    let mut manifest: CoreManifest = serde_json::from_slice(bytes)?;
    ensure!(manifest.format == 1, "unsupported core manifest format");
    let b = manifest
        .bundles
        .remove("linux-x86_64")
        .context("this release has no Linux bundle")?;
    let safe = !b.name.starts_with('.')
        && b.name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c));
    ensure!(safe && !b.name.is_empty(), "bad bundle name");
    for sha in [&b.sha256, &b.aot_h_sha256] {
        ensure!(
            sha.len() == 64 && sha.bytes().all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f')),
            "bad sha256 in the core manifest"
        );
    }
    Ok(Core {
        bundle: dir.join(b.name),
        sha256: b.sha256,
        aot_h_sha256: b.aot_h_sha256,
    })
}

/// A downloaded core release. The signature is checked again here, right before the bundle is used.
pub fn core(dir: &Path) -> Result<Core> {
    parse_core(&read(&dir.join("core-manifest.json"))?, dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    // Made with `openssl pkeyutl -sign -rawin` and a throwaway key.
    const KEY: &str = "wa6Rny8B+ac/9lxL7k3oEDiCwez+IR9MQeaIpyRUHZY=";
    const SIG: &[u8] = b"mD0ttaXRzKbMbn+1fjqd6HUyJxL83Yf2+Kgm3BvKgrTlv5RyGRMwFdhh69UhVXN+y8gTWxVpHhRp2nMXr+kQDA==\n";
    const JSON: &[u8] = br#"{"installer":"9.9.9"}"#;

    #[test]
    fn accepts_a_good_signature() {
        verify(JSON, SIG, KEY).unwrap();
    }

    #[test]
    fn refuses_an_unsigned_manifest() {
        assert!(verify(JSON, b"", KEY).is_err());
        let path = std::env::temp_dir().join(format!("anathema-unsigned-{}", std::process::id()));
        fs::write(&path, JSON).unwrap();
        assert!(read(&path).is_err());
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn refuses_a_bad_signature() {
        assert!(verify(br#"{"installer":"9.9.8"}"#, SIG, KEY).is_err());
        assert!(verify(JSON, b"AAAA", KEY).is_err());
        assert!(verify(JSON, b"not base64!", KEY).is_err());
        // A good signature from any other key is refused by the project key.
        assert!(verify(JSON, SIG, PUBLIC_KEY_B64).is_err());
    }

    #[test]
    fn core_manifest_names_and_digests_are_checked() {
        let json = |name: &str, sha: &str| {
            format!(
                r#"{{"format":1,"bundles":{{"linux-x86_64":{{"name":"{name}","sha256":"{sha}","aot_h_sha256":"{sha}"}}}}}}"#
            )
        };
        let good = "a".repeat(64);
        let dir = Path::new("cores");
        assert!(parse_core(json("b.tar.gz", &good).as_bytes(), dir).is_ok());
        for bad in ["", "..", "a/b", "a\\\\b", "c:x"] {
            assert!(
                parse_core(json(bad, &good).as_bytes(), dir).is_err(),
                "{bad}"
            );
        }
        assert!(parse_core(json("b.tar.gz", "zz").as_bytes(), dir).is_err());
    }
}
