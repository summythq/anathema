//! tools/release/sign-sums.sh with a throwaway key and a stand-in `gh`: what it uploads is what the updater's own
//! check takes (base64 of the raw Ed25519 signature over the file's exact bytes).
#![cfg(unix)]

use anathema_update::manifest;
use base64::Engine;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;

/// The release is the folder $FAKE_RELEASE, always a draft.
const FAKE_GH: &str = r#"#!/usr/bin/env bash
cmd=$2; shift 3
dir=; file=; patterns=()
while [ $# -gt 0 ]; do
    case $1 in
        --dir) dir=$2; shift 2 ;;
        --pattern) patterns+=("$2"); shift 2 ;;
        --repo|--json|--jq) shift 2 ;;
        --clobber) shift ;;
        *) file=$1; shift ;;
    esac
done
case $cmd in
    view) echo true ;;
    download)
        mkdir -p "$dir"
        if [ ${#patterns[@]} = 0 ]; then cp "$FAKE_RELEASE"/* "$dir/"; else for p in "${patterns[@]}"; do cp "$FAKE_RELEASE/$p" "$dir/"; done; fi ;;
    upload) cp "$file" "$FAKE_RELEASE/" ;;
esac
"#;

#[test]
fn sign_sums_output_verifies_with_the_library() {
    let version = Command::new("openssl").arg("version").output().map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
    if version.strip_prefix("OpenSSL ").and_then(|v| v.split('.').next()?.parse::<u32>().ok()).map_or(true, |m| m < 3) {
        eprintln!("skipped: needs OpenSSL 3 or newer");
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    for d in ["tools/release", "crates/anathema-update/src", "bin", "release"] {
        std::fs::create_dir_all(root.join(d)).unwrap();
    }
    let script = root.join("tools/release/sign-sums.sh");
    std::fs::copy(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/release/sign-sums.sh"), &script).unwrap();
    let openssl = |args: &[&str]| {
        let out = Command::new("openssl").args(args).current_dir(root).output().unwrap();
        assert!(out.status.success(), "openssl {args:?}");
        out.stdout
    };
    openssl(&["genpkey", "-algorithm", "ed25519", "-out", "key.pem"]);
    let der = openssl(&["pkey", "-in", "key.pem", "-pubout", "-outform", "DER"]);
    let public = base64::engine::general_purpose::STANDARD.encode(&der[der.len() - 32..]);
    // the script takes the trusted key from the sources around it: here, the test key
    std::fs::write(root.join("crates/anathema-update/src/lib.rs"), format!("pub const PUBLIC_KEY_B64: &str = \"{public}\";\n")).unwrap();
    let gh = root.join("bin/gh");
    std::fs::write(&gh, FAKE_GH).unwrap();
    std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755)).unwrap();

    let release = root.join("release");
    std::fs::write(release.join("a.tar.gz"), b"program").unwrap();
    // printf 'program' | sha256sum
    let sum = String::from_utf8(openssl(&["dgst", "-sha256", "-r", "release/a.tar.gz"])).unwrap();
    let sums = format!("{}  a.tar.gz\n", &sum[..64]);
    std::fs::write(release.join("SHA256SUMS"), &sums).unwrap();

    let path = format!("{}:{}", root.join("bin").display(), std::env::var("PATH").unwrap());
    let run = || {
        Command::new("bash")
            .arg(&script)
            .arg("installer-v1.0.0")
            .env("PATH", &path)
            .env("FAKE_RELEASE", &release)
            .env("ANATHEMA_UPDATE_KEY", root.join("key.pem"))
            // should the real gh ever be run instead of the stand-in, it has no login and no such repository
            .env("GH_CONFIG_DIR", root.join("no-gh-login"))
            .env("GH_TOKEN", "invalid")
            .env("ANATHEMA_REPO", "invalid.invalid/none")
            .output()
            .unwrap()
    };
    let out = run();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let sig = std::fs::read(release.join("SHA256SUMS.sig")).unwrap();
    let key = manifest::parse_key(&public).unwrap();
    // the version of the tag is now line 1, and it is inside what was signed
    let signed = format!("version: 1.0.0\n{sums}");
    assert_eq!(std::fs::read_to_string(release.join("SHA256SUMS")).unwrap(), signed);
    manifest::verify_signature(signed.as_bytes(), &sig, &key).unwrap();
    assert!(manifest::verify_signature(signed.as_bytes(), &sig, &anathema_update::embedded_key()).is_err());
    // signing again adds nothing
    assert!(run().status.success());
    assert_eq!(std::fs::read_to_string(release.join("SHA256SUMS")).unwrap(), signed);

    // another version, a second line, a line further down or a CRLF ending is refused
    for bad in [
        format!("version: 0.9.0\n{sums}"),
        format!("version: 1.0.0\nversion: 1.0.0\n{sums}"),
        format!("{sums}version: 1.0.0\n"),
        format!("version: 1.0.0\r\n{sums}"),
    ] {
        std::fs::remove_file(release.join("SHA256SUMS.sig")).ok();
        std::fs::write(release.join("SHA256SUMS"), &bad).unwrap();
        assert!(!run().status.success(), "{bad:?}");
        assert!(!release.join("SHA256SUMS.sig").exists());
    }
    std::fs::write(release.join("SHA256SUMS"), &signed).unwrap();

    // a file that is not the one listed is not signed for
    assert!(!release.join("SHA256SUMS.sig").exists());
    std::fs::write(release.join("a.tar.gz"), b"something else").unwrap();
    assert!(!run().status.success());
    assert!(!release.join("SHA256SUMS.sig").exists());
}
