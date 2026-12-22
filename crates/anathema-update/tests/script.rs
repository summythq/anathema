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

const X86_64: u32 = 0x0100_0007;
const ARM64: u32 = 0x0100_000c;

/// Just the header of a thin Mach-O.
fn thin(cpu: u32) -> Vec<u8> {
    let mut b = 0xfeed_facf_u32.to_le_bytes().to_vec();
    b.extend_from_slice(&cpu.to_le_bytes());
    b.resize(32, 0);
    b
}

/// Just the header of a universal binary, with 32 or 64 bit arch records.
fn fat(wide: bool, cpus: &[u32]) -> Vec<u8> {
    let mut b = (if wide { 0xcafe_babf_u32 } else { 0xcafe_babe }).to_be_bytes().to_vec();
    b.extend_from_slice(&(cpus.len() as u32).to_be_bytes());
    for c in cpus {
        b.extend_from_slice(&c.to_be_bytes());
        b.resize(b.len() + if wide { 28 } else { 16 }, 0);
    }
    b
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
    let bin = fat(false, &[ARM64, X86_64]);
    std::fs::write(app.join("Contents/MacOS/Anathema"), &bin).unwrap();
    std::fs::write(app.join("Contents/MacOS/anathema-update-helper"), thin(X86_64)).unwrap();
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
    assert_eq!(std::fs::read(p("unpacked/Contents/MacOS/Anathema")).unwrap(), bin);
    assert!(std::fs::metadata(p("unpacked/Contents/MacOS/Anathema")).unwrap().permissions().mode() & 0o111 != 0);

    // the wrong version, a bad version and something that is not Anathema.app are refused
    assert!(!run("0.3.0", "o2", &app).status.success());
    assert!(!run("1.2", "o3", &app).status.success());
    assert!(!run("0.2.0", "o4", &p("src")).status.success());

    // PCs run x86_64: both executables need that slice
    let mut truncated = fat(false, &[ARM64, X86_64]);
    truncated.truncate(12);
    for exe in ["Anathema", "anathema-update-helper"] {
        let path = app.join("Contents/MacOS").join(exe);
        let good = std::fs::read(&path).unwrap();
        for (i, bad) in [thin(ARM64), fat(false, &[ARM64]), fat(true, &[ARM64]), b"#!/bin/sh\n".to_vec(), Vec::new(), truncated.clone()].iter().enumerate() {
            std::fs::write(&path, bad).unwrap();
            let out = run("0.2.0", "bad", &app);
            assert!(!out.status.success(), "{exe} case {i}");
            assert!(String::from_utf8_lossy(&out.stderr).contains("x86_64"), "{exe} case {i}: {}", String::from_utf8_lossy(&out.stderr));
        }
        std::fs::remove_file(&path).unwrap();
        assert!(!run("0.2.0", "bad", &app).status.success(), "{exe} missing");
        std::fs::write(&path, fat(true, &[X86_64])).unwrap();
        assert!(run("0.2.0", "wide", &app).status.success(), "{exe} fat64");
        std::fs::write(&path, good).unwrap();
    }
    assert!(!p("bad/Anathema.app.tar").exists() && !p("bad/manifest.json").exists());
}

#[test]
fn system_release_script_records_a_macos_build() {
    if openssl_major().is_none_or(|m| m < 3) {
        eprintln!("skipped: needs OpenSSL 3 or newer");
        return;
    }
    let t = tempfile::tempdir().unwrap();
    let p = |n: &str| t.path().join(n);
    let (key, _) = throwaway_key(t.path());
    std::fs::write(p("xkc.bin"), b"k").unwrap();
    let script = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/release/system-update.sh");
    let run = |extra: &[&str], out: &str| {
        Command::new("bash").arg(&script).args(extra).arg("0.2.0").arg(p(out)).arg(&key)
            .arg(format!("{}=esp:anathema/xkc.bin:kexts", p("xkc.bin").display())).output().unwrap()
    };
    let out = run(&["--macos-version", "27.3", "--macos-build", "26C62"], "out");
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let m = manifest::parse(&std::fs::read(p("out/manifest.json")).unwrap()).unwrap();
    let mac = m.macos.unwrap();
    assert_eq!((mac.version.as_str(), mac.build.as_str()), ("27.3", "26C62"));
    assert!(!run(&["--macos-version", "27.3"], "o2").status.success());
    assert!(!run(&["--macos-build", "26C62"], "o3").status.success());
    assert!(!run(&["--macos-version", "27.3", "--macos-build", "nope"], "o4").status.success());
}

#[cfg(unix)]
#[test]
fn drivers_release_script_output_verifies() {
    if openssl_major().is_none_or(|m| m < 3) {
        eprintln!("skipped: needs OpenSSL 3 or newer");
        return;
    }
    let t = tempfile::tempdir().unwrap();
    let p = |n: &str| t.path().join(n);
    let (key, pubkey) = throwaway_key(t.path());
    let kext = |name: &str, id: &str| {
        let k = p("src").join(name);
        std::fs::create_dir_all(k.join("Contents/MacOS")).unwrap();
        std::fs::write(k.join("Contents/Info.plist"), format!("<plist version=\"1.0\"><dict><key>CFBundleIdentifier</key><string>{id}</string></dict></plist>")).unwrap();
        std::fs::write(k.join("Contents/MacOS/bin"), b"bin").unwrap();
        std::fs::write(k.join("Contents/._Info.plist"), b"appledouble").unwrap();
    };
    kext("Net.kext", "net.summyt.anathema.net");
    kext("Bad.kext", "com.apple.driver.Bad");
    kext("Outer.kext", "net.summyt.anathema.outer");
    kext("Outer.kext/Contents/PlugIns/Inner.kext", "com.apple.inner");
    let script = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/release/drivers-update.sh");
    let run = |version: &str, out: &str, spec: serde_json::Value| {
        std::fs::write(p("spec.json"), serde_json::to_vec(&spec).unwrap()).unwrap();
        Command::new("bash").arg(&script).arg(version).arg(p(out)).arg(&key).arg(p("spec.json")).output().unwrap()
    };
    let ok = serde_json::json!({"pci":[{"vendor":"10ec","device":"8125"}]});
    // relative paths are relative to the spec
    let out = run("1.0.0", "out", serde_json::json!([{"kext":"src/Net.kext","match":ok}]));
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let mbytes = std::fs::read(p("out/manifest.json")).unwrap();
    manifest::verify_signature(&mbytes, &std::fs::read(p("out/manifest.json.sig")).unwrap(), &pubkey).unwrap();
    let m = manifest::parse(&mbytes).unwrap();
    assert_eq!(m.kind.as_deref(), Some("drivers"));
    assert_eq!(m.files[0].name, "Net.kext.tar");
    assert_eq!(m.files[0].target, "esp:anathema/drivers/Net.kext.tar");
    assert_eq!(m.files[0].matching.as_ref(), Some(&ok));
    let data = std::fs::read(p("out/Net.kext.tar")).unwrap();
    assert_eq!(sha_hex(&data), m.files[0].sha256);
    assert_eq!(data.len() as u64, m.files[0].size);
    let mut ar = tar::Archive::new(&data[..]);
    let names: Vec<String> = ar.entries().unwrap().map(|e| String::from_utf8(e.unwrap().path_bytes().into_owned()).unwrap()).collect();
    assert!(names.iter().all(|n| n.starts_with("Net.kext/") && !n.contains("._")), "{names:?}");

    let every = serde_json::json!({"pci":[{"vendor":"10ec","device":"8125","subsystem":"1043:87d7"}],"acpi":["PNP0C50"],
        "usb":[{"vendor":"0bda","product":"8153"}],"cpu":{"vendor":"AuthenticAMD","features":["avx2","sse4.2"]}});
    let out = run("1.0.0", "every", serde_json::json!([{"kext":"src/Net.kext","match":every}]));
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    manifest::parse(&std::fs::read(p("every/manifest.json")).unwrap()).unwrap();

    for (i, spec) in [
        serde_json::json!([{"kext":"src/Bad.kext","match":ok}]),
        serde_json::json!([{"kext":"src/Outer.kext","match":ok}]),
        serde_json::json!([{"kext":"src/Net.kext","match":{}}]),
        serde_json::json!([{"kext":"src/Net.kext"}]),
        serde_json::json!([{"kext":"src/Missing.kext","match":ok}]),
        serde_json::json!([{"kext":"src/Net.kext","match":ok},{"kext":"src/Net.kext","match":ok}]),
        serde_json::json!([]),
        serde_json::json!([{"kext":"src/Net.kext","match":ok,"extra":1}]),
    ]
    .into_iter()
    .chain(
        [
            serde_json::json!({"pci":[{"vendor":"10EC","device":"8125"}]}),
            serde_json::json!({"pci":[{"vendor":"10ec","device":"812"}]}),
            serde_json::json!({"pci":[{"vendor":"0x10ec","device":"8125"}]}),
            serde_json::json!({"pci":[{"vendor":"10ec"}]}),
            serde_json::json!({"pci":[{"vendor":"10ec","device":"8125","class":"0200"}]}),
            serde_json::json!({"pci":[{"vendor":"10ec","device":"8125","subsystem":"104387d7"}]}),
            serde_json::json!({"pci":{"vendor":"10ec","device":"8125"}}),
            serde_json::json!({"pci":[]}),
            serde_json::json!({"pci":[{"vendor":"10ec","device":"8125"}],"usb":[]}),
            serde_json::json!({"usb":[{"vendor":"0bda","product":8153}]}),
            serde_json::json!({"usb":[{"vendor":"0bda","product":"8153","x":"1"}]}),
            serde_json::json!({"acpi":"PNP0C50"}),
            serde_json::json!({"acpi":[""]}),
            serde_json::json!({"cpu":{}}),
            serde_json::json!({"cpu":{"features":[]}}),
            serde_json::json!({"cpu":{"features":["AVX2"]}}),
            serde_json::json!({"cpu":{"vendor":""}}),
            serde_json::json!({"cpu":{"family":"25"}}),
            serde_json::json!({"gpu":["x"]}),
            serde_json::json!({"pci":null}),
        ]
        .map(|m| serde_json::json!([{"kext":"src/Net.kext","match":m}])),
    )
    .into_iter()
    .enumerate()
    {
        assert!(!run("1.0.0", &format!("bad{i}"), spec.clone()).status.success(), "{spec}");
        assert!(!p(&format!("bad{i}/manifest.json.sig")).exists(), "{spec}");
        assert!(!p(&format!("bad{i}/Net.kext.tar")).exists(), "refused before anything is packed: {spec}");
    }

    // nothing but plain files and folders: a link could reach outside the bundle, when packing or unpacking
    let link = |name: &str, at: &str, to: &str| {
        kext(name, "net.summyt.anathema.link");
        let at = p("src").join(name).join(at);
        let _ = std::fs::remove_file(&at);
        std::os::unix::fs::symlink(to, at).unwrap();
    };
    std::fs::write(p("secret"), b"not for a release").unwrap();
    link("File.kext", "Contents/MacOS/leak", p("secret").to_str().unwrap());
    link("Inside.kext", "Contents/MacOS/alias", "bin");
    link("Dir.kext", "Contents/Resources", "/etc");
    kext("Real.kext", "net.summyt.anathema.real");
    std::os::unix::fs::symlink(p("src/Real.kext"), p("src/Alias.kext")).unwrap();
    kext("Fifo.kext", "net.summyt.anathema.fifo");
    assert!(Command::new("mkfifo").arg(p("src/Fifo.kext/Contents/pipe")).status().unwrap().success());
    for name in ["File.kext", "Inside.kext", "Dir.kext", "Alias.kext", "Fifo.kext"] {
        let out = run("1.0.0", "links", serde_json::json!([{"kext": format!("src/{name}"), "match": ok}]));
        assert!(!out.status.success(), "{name}");
        assert!(!p(&format!("links/{name}.tar")).exists(), "{name}");
        assert!(!p("links/manifest.json.sig").exists(), "{name}");
    }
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

/// The keys the installer reads, and two drivers whose match the script checks with its own helpers.
#[cfg(unix)]
#[test]
fn drivers_release_script_carries_the_description() {
    if openssl_major().is_none_or(|m| m < 3) {
        eprintln!("skipped: needs OpenSSL 3 or newer");
        return;
    }
    let t = tempfile::tempdir().unwrap();
    let p = |n: &str| t.path().join(n);
    let (key, _) = throwaway_key(t.path());
    for (name, id) in [("A.kext", "net.summyt.anathema.a"), ("B.kext", "net.summyt.anathema.b")] {
        std::fs::create_dir_all(p(name).join("Contents")).unwrap();
        std::fs::write(p(name).join("Contents/Info.plist"), format!("<plist version=\"1.0\"><dict><key>CFBundleIdentifier</key><string>{id}</string></dict></plist>")).unwrap();
    }
    let script = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/release/drivers-update.sh");
    let run = |out: &str, spec: serde_json::Value| {
        std::fs::write(p("spec.json"), serde_json::to_vec(&spec).unwrap()).unwrap();
        Command::new("bash").arg(&script).arg("1.0.0").arg(p(out)).arg(&key).arg(p("spec.json")).output().unwrap()
    };
    let acpi = serde_json::json!({"acpi":["PNP0C50"]});
    // the second acpi rule used to hit a variable that shadowed the script's own name check
    let out = run("out", serde_json::json!([
        {"kext":"A.kext","match":acpi,"title":"A","description":"an a","tested":"pc","pci_class":["0200","010601"],
         "needs":["net.summyt.anathema.b"],"conflicts":["com.apple.driver.X"],"boot_args":["anacpi_events=1"]},
        {"kext":"B.kext","match":acpi}]));
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let m = manifest::parse(&std::fs::read(p("out/manifest.json")).unwrap()).unwrap();
    let a = &m.files[0].driver;
    assert_eq!(a.id.as_deref(), Some("net.summyt.anathema.a"));
    assert_eq!((a.title.as_deref(), a.tested.as_deref()), (Some("A"), Some("pc")));
    assert_eq!(a.pci_class, ["0200", "010601"]);
    assert_eq!(a.needs, ["net.summyt.anathema.b"]);
    assert_eq!(a.boot_args, ["anacpi_events=1"]);
    assert_eq!(m.files[1].driver.id.as_deref(), Some("net.summyt.anathema.b"));
    assert_eq!(m.files[1].driver.title, None);
    for (i, (key, value)) in [
        ("tested", serde_json::json!("real")),
        ("boot_args", serde_json::json!(["amfi_get_out_of_my_way=1"])),
        ("id", serde_json::json!("net.summyt.anathema.b")),
        ("pci_class", serde_json::json!(["2"])),
        ("title", serde_json::json!("two\nlines")),
        ("needs", serde_json::json!(["a b"])),
    ]
    .iter()
    .enumerate()
    {
        let mut e = serde_json::json!({"kext":"A.kext","match":acpi});
        e[*key] = value.clone();
        let out = run(&format!("bad{i}"), serde_json::json!([e]));
        assert!(!out.status.success(), "{key} {value}");
        assert!(!p(&format!("bad{i}/manifest.json")).exists());
    }
}

/// The list in the repository: every kext is one of ours, needs no downloaded firmware, and what it names exists.
#[test]
fn the_release_list_names_our_kexts() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let list: serde_json::Value = serde_json::from_slice(&std::fs::read(root.join("tools/release/drivers.json")).unwrap()).unwrap();
    let id = |kext: &str| {
        let v = plist::Value::from_file(root.join("tools/m27/kext").join(kext).join("Info.plist")).unwrap();
        v.as_dictionary().unwrap()["CFBundleIdentifier"].as_string().unwrap().to_string()
    };
    let names: Vec<&str> = list.as_array().unwrap().iter().map(|e| e["kext"].as_str().unwrap()).collect();
    assert_eq!(names, ["AnathemaRGE", "AnathemaALC", "AnathemaBGE", "AnathemaIX", "AnathemaAQ", "AnathemaMSK", "AnathemaAXEN",
        "AnathemaPS2", "AnathemaI2CHID", "AnathemaPlatform", "AnathemaAMDGPIO"]);
    let ids: Vec<String> = names.iter().map(|n| id(n)).collect();
    for e in list.as_array().unwrap() {
        assert!(e["title"].is_string() && e["description"].as_str().unwrap().len() <= 200);
        // only what a real machine is recorded for (docs/anathema-drivers.md)
        assert_eq!(e["tested"], if e["kext"] == "AnathemaPS2" { "pc" } else { "vm" }, "{}", e["kext"]);
        for n in e["needs"].as_array().into_iter().flatten() {
            assert!(ids.iter().any(|i| n == i.as_str()), "{n}");
        }
    }
}

#[test]
fn a_release_nobody_link_checked_says_so() {
    if openssl_major().is_none_or(|m| m < 3) {
        eprintln!("skipped: needs OpenSSL 3 or newer");
        return;
    }
    let t = tempfile::tempdir().unwrap();
    let p = |n: &str| t.path().join(n);
    let (key, _) = throwaway_key(t.path());
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let list: serde_json::Value = serde_json::from_slice(&std::fs::read(root.join("tools/release/drivers.json")).unwrap()).unwrap();
    // stand-ins with an id to match on: nothing is built
    for e in list.as_array().unwrap() {
        let name = e["kext"].as_str().unwrap();
        let dir = p("kexts").join(format!("{name}.kext")).join("Contents");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("Info.plist"), format!("<plist version=\"1.0\"><dict><key>CFBundleIdentifier</key><string>net.summyt.anathema.{name}</string><key>IOKitPersonalities</key><dict><key>a</key><dict><key>IOPCIMatch</key><string>0x812510ec</string></dict></dict></dict></plist>")).unwrap();
    }
    let run = |kdk: Option<&str>, out: &str| {
        let mut c = Command::new("bash");
        c.arg(root.join("tools/release/drivers-release.sh"));
        if let Some(k) = kdk {
            c.arg("--kdk").arg(p(k));
        }
        c.arg("--kexts").arg(p("kexts")).arg("1.0.0").arg(p(out)).arg(&key).output().unwrap()
    };
    let out = run(None, "out");
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{said}");
    assert!(said.contains("NOT LINK CHECKED"), "{said}");
    let m = manifest::parse(&std::fs::read(p("out/manifest.json")).unwrap()).unwrap();
    assert!(m.files.iter().all(|f| f.driver.kdk.is_none()));
    // a KDK that is not there stops it, and nothing is downloaded or written
    let out = run(Some("empty"), "refused");
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("no KDK"));
    assert!(!p("refused").exists());
}
