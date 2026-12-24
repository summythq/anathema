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
dir=; files=(); patterns=()
while [ $# -gt 0 ]; do
    case $1 in
        --dir) dir=$2; shift 2 ;;
        --pattern) patterns+=("$2"); shift 2 ;;
        --repo|--json|--jq) shift 2 ;;
        --clobber|--yes) shift ;;
        *) files+=("$1"); shift ;;
    esac
done
case $cmd in
    view) echo true ;;
    download)
        mkdir -p "$dir"
        if [ ${#patterns[@]} = 0 ]; then cp "$FAKE_RELEASE"/* "$dir/"; else for p in "${patterns[@]}"; do cp "$FAKE_RELEASE/$p" "$dir/"; done; fi ;;
    upload) cp "${files[@]}" "$FAKE_RELEASE/" ;;
    delete-asset) rm "$FAKE_RELEASE/${files[0]}" ;;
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

    // a file nobody listed would go out with no signed sum
    std::fs::write(release.join("extra.zip"), b"added by hand").unwrap();
    let out = run();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("extra.zip"), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(!release.join("SHA256SUMS.sig").exists());
    std::fs::remove_file(release.join("extra.zip")).unwrap();

    // a file that is not the one listed is not signed for
    assert!(!release.join("SHA256SUMS.sig").exists());
    std::fs::write(release.join("a.tar.gz"), b"something else").unwrap();
    assert!(!run().status.success());
    assert!(!release.join("SHA256SUMS.sig").exists());
}

#[test]
fn add_image_lists_every_file_of_the_release() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    for d in ["bin", "release", "files"] {
        std::fs::create_dir_all(root.join(d)).unwrap();
    }
    let gh = root.join("bin/gh");
    std::fs::write(&gh, FAKE_GH).unwrap();
    std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755)).unwrap();
    let (release, files) = (root.join("release"), root.join("files"));

    let stem = "anathema-online-installer-1.0.0";
    let text = format!("{stem}-text-x86_64.img.zst");
    let gui = format!("{stem}-x86_64.img.zst");
    let pack = format!("{stem}-licenses.tar");
    let zip = format!("{stem}-x86_64.img.zip");
    // an empty zstd frame, an empty tar (two zero blocks) and an empty zip
    let zst = [0x28, 0xB5, 0x2F, 0xFD, 0x20, 0x00, 0x01, 0x00, 0x00];
    std::fs::write(files.join(&text), zst).unwrap();
    std::fs::write(files.join(&gui), zst).unwrap();
    // a licence archive with the list of the crates' licences in it, and one without
    let mut tar = tar::Builder::new(std::fs::File::create(files.join(&pack)).unwrap());
    tar.append_path_with_name(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../THIRD_PARTY_CRATES.txt"), "rust/THIRD_PARTY_CRATES.txt").unwrap();
    tar.finish().unwrap();
    let bare_pack = format!("{stem}-text-licenses.tar");
    std::fs::write(files.join(&bare_pack), [0u8; 1024]).unwrap();
    let mut empty_zip = b"PK\x05\x06".to_vec();
    empty_zip.resize(22, 0);
    std::fs::write(files.join(&zip), empty_zip).unwrap();
    std::fs::write(files.join("other.img.zst"), zst).unwrap();

    let app = format!("{}  Anathema-app.zip", "a".repeat(64));
    // the old sum of the image is replaced, the version stays on line 1
    let before = format!("version: 1.0.0\n{app}\n{}  {gui}\n", "b".repeat(64));
    std::fs::write(release.join("SHA256SUMS"), &before).unwrap();
    std::fs::write(release.join("SHA256SUMS.sig"), b"stale").unwrap();

    let path = format!("{}:{}", root.join("bin").display(), std::env::var("PATH").unwrap());
    let run = |tag: &str, names: &[&str]| {
        Command::new("bash")
            .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/release/add-image.sh"))
            .arg(tag)
            .args(names.iter().map(|n| files.join(n)))
            .env("PATH", &path)
            .env("FAKE_RELEASE", &release)
            .env("GH_CONFIG_DIR", root.join("no-gh-login"))
            .env("GH_TOKEN", "invalid")
            .env("ANATHEMA_REPO", "invalid.invalid/none")
            .output()
            .unwrap()
    };

    // one wrong name or version, or a broken file, and the release stays as it was
    assert!(!run("installer-v1.0.0", &[&gui, "other.img.zst"]).status.success());
    assert!(!run("installer-v1.0.1", &[&gui]).status.success());
    let text_zip = format!("{stem}-text-x86_64.img.zip");
    std::fs::write(files.join(&text_zip), b"not a zip").unwrap();
    assert!(!run("installer-v1.0.0", &[&gui, &text_zip]).status.success());
    let bare = run("installer-v1.0.0", &[&gui, &bare_pack]);
    assert!(!bare.status.success() && String::from_utf8_lossy(&bare.stderr).contains("THIRD_PARTY_CRATES.txt"));
    assert_eq!(std::fs::read_to_string(release.join("SHA256SUMS")).unwrap(), before);
    assert!(release.join("SHA256SUMS.sig").exists() && !release.join(&gui).exists());

    let out = run("installer-v1.0.0", &[&text, &gui, &pack, &zip]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(!release.join("SHA256SUMS.sig").exists());
    let sums = std::fs::read_to_string(release.join("SHA256SUMS")).unwrap();
    let lines: Vec<&str> = sums.lines().collect();
    assert_eq!(lines[..2], ["version: 1.0.0", app.as_str()]);
    let names: Vec<&str> = lines[2..].iter().map(|l| l.split_once("  ").unwrap().1).collect();
    assert_eq!(names, [&text, &gui, &pack, &zip]);
    assert!(!sums.contains(&"b".repeat(64)));
    for n in names {
        assert!(release.join(n).exists(), "{n}");
    }
}
