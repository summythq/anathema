mod common;
use anathema_update::manifest;
use common::*;
use std::process::Command;

fn openssl_major() -> Option<u32> {
    let out = Command::new("openssl").arg("version").output().ok()?;
    let s = String::from_utf8_lossy(&out.stdout).to_string();
    let v = s.strip_prefix("OpenSSL ")?;
    v.split('.').next()?.parse().ok()
}

#[test]
fn release_script_output_verifies_with_the_library() {
    if openssl_major().map_or(true, |m| m < 3) {
        eprintln!("skipped: needs OpenSSL 3 or newer");
        return;
    }
    let t = tempfile::tempdir().unwrap();
    let p = |n: &str| t.path().join(n);
    let gen = Command::new("openssl").args(["genpkey", "-algorithm", "ed25519", "-out"]).arg(p("key.pem")).status().unwrap();
    assert!(gen.success());
    // raw public key = last 32 bytes of the DER SubjectPublicKeyInfo
    let der = Command::new("openssl").args(["pkey", "-pubout", "-outform", "DER", "-in"]).arg(p("key.pem")).output().unwrap().stdout;
    use base64::Engine;
    let pubkey = manifest::parse_key(&base64::engine::general_purpose::STANDARD.encode(&der[der.len() - 32..])).unwrap();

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
