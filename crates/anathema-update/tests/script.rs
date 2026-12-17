mod common;
use anathema_update::manifest;
use anathema_update::revoked::Channel;
use common::*;
use std::process::Command;

fn openssl_major() -> Option<u32> {
    let out = Command::new("openssl").arg("version").output().ok()?;
    let s = String::from_utf8_lossy(&out.stdout).to_string();
    let v = s.strip_prefix("OpenSSL ")?;
    v.split('.').next()?.parse().ok()
}

/// A throwaway Ed25519 key and its public half.
fn throwaway_key(dir: &std::path::Path) -> (std::path::PathBuf, ed25519_dalek::VerifyingKey) {
    let key = dir.join("key.pem");
    let gen = Command::new("openssl").args(["genpkey", "-algorithm", "ed25519", "-out"]).arg(&key).status().unwrap();
    assert!(gen.success());
    // raw public key = last 32 bytes of the DER SubjectPublicKeyInfo
    let der = Command::new("openssl").args(["pkey", "-pubout", "-outform", "DER", "-in"]).arg(&key).output().unwrap().stdout;
    use base64::Engine;
    (key, manifest::parse_key(&base64::engine::general_purpose::STANDARD.encode(&der[der.len() - 32..])).unwrap())
}

#[test]
fn release_script_output_verifies_with_the_library() {
    if openssl_major().map_or(true, |m| m < 3) {
        eprintln!("skipped: needs OpenSSL 3 or newer");
        return;
    }
    let t = tempfile::tempdir().unwrap();
    let p = |n: &str| t.path().join(n);
    let (_, pubkey) = throwaway_key(t.path());

    std::fs::write(p("BOOTX64.EFI"), vec![7u8; 1234]).unwrap();
    std::fs::write(p("xkc.bin"), vec![8u8; 4321]).unwrap();
    std::fs::write(p("notes.txt"), "Faster boots.\n").unwrap();
    let script = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/release/system-update.sh");
    let out = Command::new("bash")
        .arg(&script)
        .args(["--notes"]).arg(p("notes.txt"))
        .args(["--min-from", "0.1.0", "0.2.0"])
        .arg(p("out")).arg(p("key.pem"))
        .arg(format!("{}=esp:EFI/BOOT/BOOTX64.EFI:loader", p("BOOTX64.EFI").display()))
        .arg(format!("{}=esp:anathema/xkc.bin:kexts", p("xkc.bin").display()))
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("manifest.json.sig") && stdout.contains("xkc.bin"), "{stdout}");

    let mbytes = std::fs::read(p("out/manifest.json")).unwrap();
    let sig = std::fs::read(p("out/manifest.json.sig")).unwrap();
    manifest::verify_signature(&mbytes, &sig, &pubkey).unwrap();
    let m = manifest::parse(&mbytes).unwrap();
    assert_eq!(m.version, "0.2.0");
    assert_eq!(m.min_from.as_deref(), Some("0.1.0"));
    assert_eq!(m.notes, "Faster boots.");
    assert_eq!(m.files.len(), 2);
    assert_eq!(m.files[0].component, "loader");
    for f in &m.files {
        let data = std::fs::read(p("out").join(&f.name)).unwrap();
        assert_eq!(sha_hex(&data), f.sha256);
        assert_eq!(data.len() as u64, f.size);
    }
    // the embedded project key must not verify a test signature
    assert!(manifest::verify_signature(&mbytes, &sig, &anathema_update::embedded_key()).is_err());

    // bad input is refused
    let bad = Command::new("bash").arg(&script).arg("1.2").arg(p("o2")).arg(p("key.pem")).arg(format!("{}=esp:anathema/x", p("xkc.bin").display())).output().unwrap();
    assert!(!bad.status.success());
}

#[cfg(unix)]
#[test]
fn app_release_script_output_verifies_and_unpacks() {
    use std::os::unix::fs::PermissionsExt;
    if openssl_major().is_none_or(|m| m < 3) {
        eprintln!("skipped: needs OpenSSL 3 or newer");
        return;
    }
    let t = tempfile::tempdir().unwrap();
    let p = |n: &str| t.path().join(n);
    let (key, pubkey) = throwaway_key(t.path());
    let app = p("src/Anathema.app");
    std::fs::create_dir_all(app.join("Contents/MacOS")).unwrap();
    std::fs::write(
        app.join("Contents/Info.plist"),
        "<plist version=\"1.0\"><dict><key>CFBundleShortVersionString</key><string>0.2.0</string></dict></plist>",
    )
    .unwrap();
    std::fs::write(app.join("Contents/MacOS/Anathema"), b"bin").unwrap();
    std::fs::set_permissions(app.join("Contents/MacOS/Anathema"), std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::write(app.join("Contents/._Info.plist"), b"appledouble").unwrap();
    if cfg!(target_os = "macos") {
        let x = Command::new("xattr").args(["-w", "com.example.mark", "1"]).arg(app.join("Contents/MacOS/Anathema")).status().unwrap();
        assert!(x.success());
    }
    let script = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/release/app-update.sh");
    let run = |version: &str, out: &str, bundle: &std::path::Path| {
        Command::new("bash").arg(&script).arg(version).arg(p(out)).arg(&key).arg(bundle).output().unwrap()
    };
    let out = run("0.2.0", "out", &app);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let mbytes = std::fs::read(p("out/manifest.json")).unwrap();
    manifest::verify_signature(&mbytes, &std::fs::read(p("out/manifest.json.sig")).unwrap(), &pubkey).unwrap();
    let m = manifest::parse(&mbytes).unwrap();
    assert_eq!(m.kind.as_deref(), Some("app"));
    assert_eq!(m.version, "0.2.0");
    let data = std::fs::read(p("out/Anathema.app.tar")).unwrap();
    assert_eq!(sha_hex(&data), m.files[0].sha256);
    assert_eq!(data.len() as u64, m.files[0].size);

    let mut names = Vec::new();
    let mut ar = tar::Archive::new(&data[..]);
    for e in ar.entries().unwrap() {
        let mut e = e.unwrap();
        assert!(e.pax_extensions().unwrap().is_none(), "no xattr records");
        names.push(String::from_utf8(e.path_bytes().into_owned()).unwrap());
    }
    assert!(names.iter().all(|n| n.starts_with("Anathema.app/") && !n.contains("._")), "{names:?}");
    anathema_update::app::unpack(&p("out/Anathema.app.tar"), &p("unpacked")).unwrap();
    assert_eq!(std::fs::read(p("unpacked/Contents/MacOS/Anathema")).unwrap(), b"bin");
    assert!(std::fs::metadata(p("unpacked/Contents/MacOS/Anathema")).unwrap().permissions().mode() & 0o111 != 0);

    // the wrong version, a bad version and something that is not Anathema.app are refused
    assert!(!run("0.3.0", "o2", &app).status.success());
    assert!(!run("1.2", "o3", &app).status.success());
    assert!(!run("0.2.0", "o4", &p("src")).status.success());
}

#[test]
fn revoke_script_output_is_a_signed_list() {
    if openssl_major().is_none_or(|m| m < 3) {
        eprintln!("skipped: needs OpenSSL 3 or newer");
        return;
    }
    let t = tempfile::tempdir().unwrap();
    let p = |n: &str| t.path().join(n);
    let (key, pubkey) = throwaway_key(t.path());
    let script = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/release/revoke.sh");
    let run = |out: &str, args: &[&str]| Command::new("bash").arg(&script).arg(p(out)).arg(&key).args(args).output().unwrap();
    let read = |out: &str| -> serde_json::Value {
        let bytes = std::fs::read(p(out).join("revoked.json")).unwrap();
        manifest::verify_signature(&bytes, &std::fs::read(p(out).join("revoked.json.sig")).unwrap(), &pubkey).unwrap();
        assert!(manifest::parse(&bytes).is_err(), "a list is not an update manifest");
        serde_json::from_slice(&bytes).unwrap()
    };

    let out = run("first", &["--serial", "1"]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(read("first"), serde_json::json!({"format":1,"kind":"revoked","serial":1,"revoked":{"system":[],"app":[],"drivers":[]}}));

    let out = run("second", &["--serial", "12", "--system", "0.2.0,0.3.1", "--app", "1.0.0", "--drivers", "2.0.0"]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(read("second")["revoked"], serde_json::json!({"system":["0.2.0","0.3.1"],"app":["1.0.0"],"drivers":["2.0.0"]}));
    assert_eq!(read("second")["serial"], 12);

    for bad in [
        &[][..],
        &["--serial", "0"],
        &["--serial", "1.5"],
        &["--serial", "01"],
        &["--serial", "1", "--system", "0.2"],
        &["--serial", "1", "--app", "0.02.0"],
        &["--serial", "1", "--app", "0.2.0,"],
        &["--serial", "1", "--kernel", "0.2.0"],
    ] {
        assert!(!run("bad", bad).status.success(), "{bad:?}");
    }
    assert!(!p("bad/revoked.json").exists());
}

/// sign-revoked.sh with a throwaway key and a stand-in `gh`: the serial goes up, entries are kept, and what lands on
/// the release is a list the updater accepts.
#[cfg(unix)]
#[test]
fn sign_revoked_counts_up_and_keeps_what_was_withdrawn() {
    use std::os::unix::fs::PermissionsExt;
    if openssl_major().map_or(true, |m| m < 3) {
        eprintln!("skipped: needs OpenSSL 3 or newer");
        return;
    }
    let t = tempfile::tempdir().unwrap();
    let root = t.path();
    for d in ["tools/release", "crates/anathema-update/src", "bin"] {
        std::fs::create_dir_all(root.join(d)).unwrap();
    }
    let here = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/release");
    for f in ["sign-revoked.sh", "revoke.sh"] {
        std::fs::copy(here.join(f), root.join("tools/release").join(f)).unwrap();
    }
    let openssl = |args: &[&str]| {
        let out = Command::new("openssl").args(args).current_dir(root).output().unwrap();
        assert!(out.status.success(), "openssl {args:?}");
        out.stdout
    };
    openssl(&["genpkey", "-algorithm", "ed25519", "-out", "key.pem"]);
    let der = openssl(&["pkey", "-in", "key.pem", "-pubout", "-outform", "DER"]);
    use base64::Engine;
    let public = base64::engine::general_purpose::STANDARD.encode(&der[der.len() - 32..]);
    let key = manifest::parse_key(&public).unwrap();
    std::fs::write(root.join("crates/anathema-update/src/lib.rs"), format!("pub const PUBLIC_KEY_B64: &str = \"{public}\";\n")).unwrap();
    let gh = root.join("bin/gh");
    std::fs::write(&gh, FAKE_GH).unwrap();
    std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755)).unwrap();

    let release = root.join("release");
    let path = format!("{}:{}", root.join("bin").display(), std::env::var("PATH").unwrap());
    let run = |args: &[&str]| {
        Command::new("bash")
            .arg(root.join("tools/release/sign-revoked.sh"))
            .args(args)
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
    let list = |out: std::process::Output| {
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        let bytes = std::fs::read(release.join("revoked.json")).unwrap();
        manifest::verify_signature(&bytes, &std::fs::read(release.join("revoked.json.sig")).unwrap(), &key).unwrap();
        let parsed = anathema_update::revoked::parse(&bytes).unwrap();
        (parsed, String::from_utf8(bytes).unwrap())
    };

    let (first, text) = list(run(&[]));
    assert_eq!(first.serial, 1);
    assert_eq!(text, r#"{"format":1,"kind":"revoked","serial":1,"revoked":{"system":[],"app":[],"drivers":[]}}"#);
    let (second, _) = list(run(&["--system", "0.2.0"]));
    assert_eq!(second.serial, 2);
    let (third, _) = list(run(&["--app", "1.0.0"]));
    assert_eq!(third.serial, 3);
    assert!(third.withdraws(Channel::System, "0.2.0") && third.withdraws(Channel::App, "1.0.0"));

    // the release is gone: the record beside the key still keeps 3 from being used again
    std::fs::remove_dir_all(&release).unwrap();
    assert_eq!(list(run(&[])).0.serial, 4);

    // a published release is live, so it wants --live
    std::fs::write(release.join(".published"), "").unwrap();
    assert!(!run(&[]).status.success());
    assert_eq!(list(run(&["--live"])).0.serial, 5);
}

/// The release is the folder $FAKE_RELEASE; a .published file in it means it is no draft.
#[cfg(unix)]
const FAKE_GH: &str = r#"#!/usr/bin/env bash
cmd=$2; shift 3
dir=; files=(); patterns=()
while [ $# -gt 0 ]; do
    case $1 in
        --dir) dir=$2; shift 2 ;;
        --pattern) patterns+=("$2"); shift 2 ;;
        --repo|--json|--jq|--title|--notes) shift 2 ;;
        --*) shift ;;
        *) files+=("$1"); shift ;;
    esac
done
case $cmd in
    view)
        [ -d "$FAKE_RELEASE" ] || { echo "release not found" >&2; exit 1; }
        if [ -e "$FAKE_RELEASE/.published" ]; then echo false; else echo true; fi ;;
    download) mkdir -p "$dir"; for p in "${patterns[@]}"; do cp "$FAKE_RELEASE/$p" "$dir/"; done ;;
    create|upload) mkdir -p "$FAKE_RELEASE"; cp "${files[@]}" "$FAKE_RELEASE/" ;;
esac
"#;
