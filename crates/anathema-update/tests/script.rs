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
        .args(["--private", "--notes"]).arg(p("notes.txt"))
        .args(["--min-from", "0.3.1", "0.4.0"])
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
    assert_eq!(m.version, "0.4.0");
    assert_eq!(m.min_from.as_deref(), Some("0.3.1"));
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

    // a loader for systems whose update helper may not know where the loader is (before 0.1.1) is refused: 0.1.3, the
    // floor for every boot file, covers it
    for extra in [&[][..], &["--min-from", "0.1.0"][..], &["--min-from", "0.1.1"][..]] {
        let out = Command::new("bash").arg(&script).arg("--private").args(extra).arg("0.4.0").arg(p("o3")).arg(p("key.pem")).arg(format!("{}=esp:EFI/BOOT/BOOTX64.EFI:loader", p("BOOTX64.EFI").display()))
            .arg(format!("{}=esp:anathema/xkc.bin:kexts", p("xkc.bin").display())).output().unwrap();
        if extra.is_empty() {
            // left out: the script fills 0.1.3 in
            assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
            let m = manifest::parse(&std::fs::read(p("o3/manifest.json")).unwrap()).unwrap();
            assert_eq!(m.min_from.as_deref(), Some("0.1.3"));
        } else {
            assert!(!out.status.success() && String::from_utf8_lossy(&out.stderr).contains("needs 0.1.3 or newer"), "{extra:?}");
        }
    }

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
        "<plist version=\"1.0\"><dict><key>CFBundleShortVersionString</key><string>0.1.3</string></dict></plist>",
    )
    .unwrap();
    let bin = fat(false, &[ARM64, X86_64]);
    std::fs::write(app.join("Contents/MacOS/Anathema"), &bin).unwrap();
    std::fs::write(app.join("Contents/MacOS/anathema-update-helper"), thin(X86_64)).unwrap();
    std::fs::write(app.join("Contents/MacOS/anathema-flash"), thin(X86_64)).unwrap();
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
    let out = run("0.1.3", "out", &app);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let mbytes = std::fs::read(p("out/manifest.json")).unwrap();
    manifest::verify_signature(&mbytes, &std::fs::read(p("out/manifest.json.sig")).unwrap(), &pubkey).unwrap();
    let m = manifest::parse(&mbytes).unwrap();
    assert_eq!(m.kind.as_deref(), Some("app"));
    assert_eq!(m.version, "0.1.3");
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
    assert!(!run("0.1.3", "o4", &p("src")).status.success());

    // PCs run x86_64: every executable needs that slice
    let mut truncated = fat(false, &[ARM64, X86_64]);
    truncated.truncate(12);
    for exe in ["Anathema", "anathema-update-helper", "anathema-flash"] {
        let path = app.join("Contents/MacOS").join(exe);
        let good = std::fs::read(&path).unwrap();
        for (i, bad) in [thin(ARM64), fat(false, &[ARM64]), fat(true, &[ARM64]), b"#!/bin/sh\n".to_vec(), Vec::new(), truncated.clone()].iter().enumerate() {
            std::fs::write(&path, bad).unwrap();
            let out = run("0.1.3", "bad", &app);
            assert!(!out.status.success(), "{exe} case {i}");
            assert!(String::from_utf8_lossy(&out.stderr).contains("x86_64"), "{exe} case {i}: {}", String::from_utf8_lossy(&out.stderr));
        }
        std::fs::remove_file(&path).unwrap();
        assert!(!run("0.1.3", "bad", &app).status.success(), "{exe} missing");
        std::fs::write(&path, fat(true, &[X86_64])).unwrap();
        assert!(run("0.1.3", "wide", &app).status.success(), "{exe} fat64");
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
        Command::new("bash").arg(&script).arg("--private").args(extra).arg("0.4.0").arg(p(out)).arg(&key)
            .arg(format!("{}=esp:anathema/xkc.bin:kexts", p("xkc.bin").display()))
            .arg(format!("{}=esp:EFI/BOOT/BOOTX64.EFI:loader", key.display())).output().unwrap()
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

/// Installs before 0.1.3 have no list of system programs, and the loader does not start a new collection without it.
#[cfg(unix)]
#[test]
fn boot_files_are_only_for_installs_that_can_start_them() {
    if openssl_major().is_none_or(|m| m < 3) {
        eprintln!("skipped: needs OpenSSL 3 or newer");
        return;
    }
    let t = tempfile::tempdir().unwrap();
    let p = |n: &str| t.path().join(n);
    let (key, _) = throwaway_key(t.path());
    std::fs::write(p("f"), listed_kc(b"x")).unwrap();
    std::fs::write(p("g"), b"y").unwrap();
    let script = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/release/system-update.sh");
    let min_from = |extra: &[&str], version: &str, target: &str| -> Result<Option<String>, String> {
        let mut c = Command::new("bash");
        let _ = std::fs::remove_dir_all(p("out"));
        c.arg(&script).arg("--private").args(extra).arg(version).arg(p("out")).arg(&key).arg(format!("{}={target}", p("f").display()));
        // the loader and the kext collection only go together
        for (one, other) in [("BOOTX64", "esp:anathema/xkc.bin:kexts"), ("xkc", "esp:EFI/BOOT/BOOTX64.EFI:loader")] {
            if target.contains(one) && !target.ends_with("alone") {
                c.arg(format!("{}={other}", p("g").display()));
            }
        }
        let o = c.output().unwrap();
        if !o.status.success() {
            return Err(String::from_utf8_lossy(&o.stderr).into_owned());
        }
        Ok(manifest::parse(&std::fs::read(p("out/manifest.json")).unwrap()).unwrap().min_from)
    };
    for target in ["esp:EFI/BOOT/BOOTX64.EFI:loader", "esp:anathema/xkc.bin:kexts", "esp:anathema/xkernel:kernel", "esp:anathema/xcp3.bin"] {
        // the file itself decides, also in an update that calls itself older than the floor
        assert!(min_from(&[], "0.1.2", target).unwrap_err().contains("no install could take"), "{target}");
        assert_eq!(min_from(&[], "0.1.4", target), Ok(Some("0.1.3".into())), "{target}");
        assert_eq!(min_from(&["--min-from", "0.10.0"], "0.11.0", target), Ok(Some("0.10.0".into())));
        assert!(min_from(&["--min-from", "0.1.2"], "0.3.0", target).unwrap_err().contains("needs 0.1.3 or newer"));
        assert!(min_from(&[], "0.1.3", target).unwrap_err().contains("no install could take"));
    }
    // written another way the name can't slip past the floor: the script takes it for a boot file, the updater refuses it
    assert!(min_from(&[], "0.1.2", "esp:anathema/XCP3.BIN").unwrap_err().contains("no install could take"));
    // what the released installers write into an installation: 0.1.0 and 0.1.1 both "0.1.0"
    // (a version far ahead, so that this holds with every SYSTEM_VERSION to come)
    min_from(&[], "0.99.0", "esp:anathema/xkc.bin:kexts").unwrap();
    let m = manifest::parse(&std::fs::read(p("out/manifest.json")).unwrap()).unwrap();
    for old in ["0.1.0", "0.1.2"] {
        assert!(manifest::check_applies(&m, old).unwrap_err().contains("needs 0.1.3 or newer"), "{old}");
    }
    assert_eq!(manifest::check_applies(&m, "0.1.3"), Ok(()));
    let system = anathema_rootapply::SYSTEM_VERSION;
    let (front, last) = system.rsplit_once('.').unwrap();
    min_from(&[], &format!("{front}.{}", last.parse::<u32>().unwrap() + 1), "esp:anathema/xkc.bin:kexts").unwrap();
    let next = manifest::parse(&std::fs::read(p("out/manifest.json")).unwrap()).unwrap();
    assert_eq!(manifest::check_applies(&next, system), Ok(()), "a new installation gets the next update");
    // without a collection: 0.1.2 would call itself 0.1.4 after it, and the next collection would not start there
    let args = "esp:anathema/xargs.txt:boot-args";
    assert_eq!(min_from(&[], "0.1.4", args), Ok(Some("0.1.3".into())));
    assert!(min_from(&["--min-from", "0.1.0"], "0.1.4", args).unwrap_err().contains("needs 0.1.3 or newer"));
    assert_eq!(min_from(&[], "0.1.2", args), Ok(None));
    for target in ["esp:EFI/BOOT/BOOTX64.EFI:alone", "esp:anathema/xkc.bin:alone"] {
        assert!(min_from(&[], "0.2.1", target).unwrap_err().contains("only change together"), "{target}");
    }

    // with the whole system the list of system programs comes along, for installs that have none
    let list = p("list.json");
    std::fs::write(&list, r#"{"format":1,"version":"0.2.1","files":[{"path":"/bin/x","old":[],"new":"00"}]}"#).unwrap();
    started_with(t.path(), &list, &p("f"), b"y");
    let system = ["--system", list.to_str().unwrap(), "--started", p("started.json").to_str().unwrap().to_string().leak(), "--macos-version", "27.3", "--macos-build", "26C62"];
    let kc = "esp:anathema/xkc.bin:kexts";
    assert_eq!(min_from(&system, "0.2.1", kc), Ok(Some("0.1.2".into())));
    assert_eq!(std::fs::read(p("out/parts.json")).unwrap(), std::fs::read(&list).unwrap());
    fn with<'a>(a: &[&'a str], more: &[&'a str]) -> Vec<&'a str> {
        [a, more].concat()
    }
    assert!(min_from(&with(&system, &["--min-from", "0.1.1"]), "0.2.1", kc).unwrap_err().contains("needs 0.1.2 or newer"));
    // read from an installation of 0.1.0 as well
    let read = std::fs::read_to_string(p("started.json")).unwrap();
    std::fs::write(p("started.json"), read.replace(r#""from":"0.1.2""#, r#""from":"0.1.0""#)).unwrap();
    assert_eq!(min_from(&system, "0.2.1", kc), Ok(Some("0.1.0".into())));
    std::fs::write(p("started.json"), read).unwrap();
    assert!(min_from(&with(&system, &["--programs", "a", "b"]), "0.2.1", kc).is_err());
    assert!(min_from(&system, "0.2.2", kc).unwrap_err().contains("not a list for version 0.2.2"));
    assert!(min_from(&system[..4], "0.2.1", kc).unwrap_err().contains("--macos-build"));
    assert!(min_from(&system, "0.2.1", "esp:anathema/xkernel:kernel").unwrap_err().contains("needs a kext collection"));

    // 0.1.2 to 0.1.3: this way and no other
    std::fs::write(&list, r#"{"format":1,"version":"0.1.3","files":[{"path":"/bin/x","old":[],"new":"00"}]}"#).unwrap();
    started_with(t.path(), &list, &p("f"), b"y");
    let low = ["--min-from", "0.1.2"];
    assert_eq!(min_from(&with(&system, &low), "0.1.3", kc), Ok(Some("0.1.2".into())));
    let m = manifest::parse(&std::fs::read(p("out/manifest.json")).unwrap()).unwrap();
    assert_eq!(manifest::check_applies(&m, "0.1.2"), Ok(()));
    assert!(manifest::check_applies(&m, "0.1.0").is_err());
    let macos = ["--macos-version", "27.3", "--macos-build", "26C62"];
    let unstarted = with(&with(&system[..2], &macos), &low);
    assert!(min_from(&unstarted, "0.1.3", kc).unwrap_err().contains("--system needs --started"));
    // a program was packed: the script itself has to say no
    std::fs::write(p("pack"), "#!/bin/sh\necho x > \"$3\"\n").unwrap();
    std::fs::set_permissions(p("pack"), std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    std::env::set_var("PACK_PROGRAMS", p("pack"));
    for (extra, target) in [(&[][..], kc), (&[], "esp:anathema/xkernel:kernel"), (&[], "esp:anathema/xargs.txt:boot-args"), (&["--programs", "a", "b"], kc)] {
        let e = min_from(&with(extra, &low), "0.1.3", target).unwrap_err();
        assert!(e.contains("needs 0.1.3 or newer"), "{extra:?} {target}: {e}");
    }
}

/// The kit of a whole system: checked against the list, and the kext collection is named but never handed out.
#[cfg(unix)]
#[test]
fn a_kit_goes_out_without_the_kext_collection() {
    if openssl_major().is_none_or(|m| m < 3) {
        eprintln!("skipped: needs OpenSSL 3 or newer");
        return;
    }
    let t = tempfile::tempdir().unwrap();
    let p = |n: &str| t.path().join(n);
    let (key, _) = throwaway_key(t.path());
    std::fs::write(p("xkc.bin"), listed_kc(b"apple's kexts")).unwrap();
    std::fs::write(p("BOOTX64.EFI"), b"MZ our loader").unwrap();
    let script = std::fs::read(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../crates/anathema-rootapply/data/init_featureflags.sh")).unwrap();
    let made = sha_hex(b"Apple's program, translated");
    let list = &r#"{"format":1,"version":"0.1.3","files":[{"path":"/bin/x.real","old":[],"new":"MADE"},{"path":"/c/cache","old":[],"new":"00"},{"path":"/l/b.plist","old":[],"new":"00"},{"path":"/usr/libexec/init_featureflags","old":[],"new":"00"},{"path":"/l/ws.plist","old":[],"new":"00"},{"path":"/l/gone","old":["11"]}]}"#.replace("MADE", &made);
    std::fs::write(p("parts.json"), &list).unwrap();
    let recipe = serde_json::json!({"format":1,"source":"https://swcdn.apple.com/a/InstallAssistant.pkg","spare":1000,"download":50,
        "translate":{"bin/x":70},"place":{"bin/x":"bin/x.real"},"minutes":45,"patch":{"/c/cache":[{"at":1,"new":"ff"}]},"insert":{"/l/ws.plist":[{"at":1,"new":"61"}]},"copy":{"/l/b.plist":"/l/a.plist"}});
    let index = format!("anathema file index 1\nbuild 26C62\nchunks 2\n0\t12\t9\t16\t0\t{0}\n1\t40\t9\t16\t16\t{0}\t77\t9\nfiles 2\n0\t30\t{0}\tbin/x\n30\t5\t{1}\tbin/other\n", "0".repeat(64), sha_hex(b"Apple's own"));
    let sums = |kit: &std::collections::BTreeMap<&str, Vec<u8>>| {
        let loader = std::iter::once(("BOOTX64.EFI", sha_hex(b"MZ our loader")));
        let l: String = kit.iter().map(|(n, d)| (*n, sha_hex(d))).chain(loader).map(|(n, h)| format!("{h}  {n}\n")).collect();
        std::fs::write(p("sums"), l).unwrap();
    };
    let kit = |change: &dyn Fn(&mut std::collections::BTreeMap<&str, Vec<u8>>)| {
        let mut files = std::collections::BTreeMap::from([("bin/anathema-core", b"core".to_vec()), ("bin/m27aot", b"aot".to_vec()), ("trustcache.bin", program_list()),
            ("files/usr/libexec/init_featureflags", script.clone()), ("files.txt", index.clone().into_bytes()), ("recipe.json", recipe.to_string().into_bytes())]);
        change(&mut files);
        sums(&files);
        let mut b = tar::Builder::new(std::fs::File::create(p("made.tar")).unwrap());
        for (n, data) in files {
            let mut h = tar::Header::new_gnu();
            h.set_size(data.len() as u64);
            h.set_mode(0o755);
            b.append_data(&mut h, n, &data[..]).unwrap();
        }
        b.finish().unwrap();
    };
    let script = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/release/system-update.sh");
    let run = |with_list: bool| -> Result<serde_json::Value, String> {
        let mut c = Command::new("bash");
        c.arg(&script).args(["--macos-version", "27.3", "--macos-build", "26C62", "--sums"]).arg(p("sums")).arg("--kit").arg(p("made.tar"));
        if with_list {
            started_with(t.path(), &p("parts.json"), &p("xkc.bin"), b"MZ our loader");
            c.arg("--system").arg(p("parts.json")).arg("--started").arg(p("started.json"));
        }
        let o = c.arg("0.1.3").arg(p("out")).arg(&key).arg(format!("{}=esp:anathema/xkc.bin:kexts", p("xkc.bin").display()))
            .arg(format!("{}=esp:EFI/BOOT/BOOTX64.EFI:loader", p("BOOTX64.EFI").display())).output().unwrap();
        if !o.status.success() {
            return Err(String::from_utf8_lossy(&o.stderr).into_owned());
        }
        let b = std::fs::read(p("out/manifest.json")).unwrap();
        manifest::parse(&b).unwrap();
        Ok(serde_json::from_slice(&b).unwrap())
    };
    // the Metal layer belongs to the collection
    let mark = "0123456789abcdef";
    let lib = format!("/System/Library/Extensions/AnathemaMetal-{mark}.bundle/Contents/Resources/Vulkan/lib/libvulkan_lvp.dylib");
    std::fs::write(p("xkc.bin"), listed_kc(format!("kexts /System/Library/Extensions/AnathemaMetal-{mark}.bundle/Contents/MacOS/AnathemaMetalGate").as_bytes())).unwrap();
    kit(&|_| ());
    let e = run(true).unwrap_err();
    assert!(e.contains("wants the Metal layer 0123456789abcdef, the update brings none"), "{e}");
    let with: serde_json::Value = serde_json::from_str(&list).unwrap();
    let with = |sha: String| {
        let mut l = with.clone();
        l["layer"] = serde_json::json!({"mark": mark, "files": [{"path": lib, "sha256": sha, "mode": 0o755}]});
        std::fs::write(p("parts.json"), l.to_string()).unwrap();
    };
    with(sha_hex(b"driver"));
    assert!(run(true).unwrap_err().contains("are not those of the list"));
    // any licence may come along, but nothing that is no text
    kit(&|f| drop(f.insert("layer/System/Library/Extensions/AnathemaMetal-0123456789abcdef.bundle/Contents/Resources/Vulkan/LICENSES/x", b"\0".to_vec())));
    assert!(run(true).unwrap_err().contains("is not a text"));
    kit(&|f| drop(f.insert("layer/System/Library/Extensions/AnathemaMetal-0123456789abcdef.bundle/Contents/Resources/Vulkan/lib/libvulkan_lvp.dylib", b"driver".to_vec())));
    run(true).unwrap();
    std::fs::write(p("xkc.bin"), listed_kc(b"apple's kexts")).unwrap();
    assert!(run(true).unwrap_err().contains("wants the Metal layer none"));
    std::fs::write(p("parts.json"), &list).unwrap();
    // left there by a run without a kit
    std::fs::create_dir_all(p("out")).unwrap();
    std::fs::write(p("out/xkc.bin"), b"apple's kexts").unwrap();
    kit(&|_| ());
    let m = run(true).unwrap();
    assert!(!p("out/xkc.bin").exists(), "Apple's kexts would be uploaded");
    let kc = m["files"].as_array().unwrap().iter().find(|f| f["target"] == "esp:anathema/xkc.bin").unwrap();
    assert_eq!((kc["size"].as_u64(), kc["sha256"].as_str().map(str::len)), (Some(listed_kc(b"apple's kexts").len() as u64), Some(64)));
    assert!(m["files"].as_array().unwrap().iter().any(|f| f["target"] == manifest::KIT_TARGET));
    assert_eq!(std::fs::read(p("out/kit.tar")).unwrap(), std::fs::read(p("made.tar")).unwrap());
    assert_eq!(m["prepare"], serde_json::json!({"download":50,"room":1100,"minutes":45}));

    assert!(run(false).unwrap_err().contains("--kit goes with --system"));
    let refused = |why: &str, change: &dyn Fn(&mut std::collections::BTreeMap<&str, Vec<u8>>)| {
        kit(change);
        let e = run(true).unwrap_err();
        assert!(e.contains(why), "{why}: {e}");
    };
    refused("holds Apple's kexts", &|f| drop(f.insert("keep/xkc.bin", b"x".to_vec())));
    refused("nothing in the kit makes /usr/libexec/init_featureflags", &|f| drop(f.remove("files/usr/libexec/init_featureflags")));
    let packed = |data: &[u8]| {
        std::fs::write(p("fw"), data).unwrap();
        Command::new("zstd").args(["-qc"]).arg(p("fw")).output().expect("zstd").stdout
    };
    let (fw, txt) = ("files/Library/Anathema/Firmware/macos.firmware.zst", "files/Library/Anathema/Firmware/macos.firmware.txt.zst");
    refused("comes without macos.firmware.txt", &|f| drop(f.insert(fw, packed(b"x"))));
    refused("macos.firmware in the kit is damaged", &|f| f.extend([(fw, b"x".to_vec()), (txt, packed(b"x"))]));
    let empty = [&b"ANATHEMA-FIRM-1\n"[..], &[0; (64 << 10) - 16]].concat();
    refused("not what crates/anathema-core/data/firmware.json lists", &|f| f.extend([(fw, packed(&empty)), (txt, packed(b"x"))]));
    refused("no bin/m27aot in the kit", &|f| drop(f.remove("bin/m27aot")));
    refused("names a home folder: /Users/someone/", &|f| drop(f.insert("bin/m27aot", b"\0/Users/someone/src/a.rs\0".to_vec())));
    refused("not from Apple", &|f| drop(f.insert("recipe.json", recipe.to_string().replace("swcdn.apple.com", "10.0.2.2").into_bytes())));
    refused("does not know bin/x", &|f| drop(f.insert("files.txt", index.replace("bin/x", "bin/y").into_bytes())));

    // nothing but our own work. The first is how it nearly went out: a finished program, because the kit had no way to make it
    let unmade = recipe.to_string().replace(r#""place":{"bin/x":"bin/x.real"},"#, "");
    refused("files/bin/x.real in the kit is not on the list", &|f| {
        f.insert("recipe.json", unmade.clone().into_bytes());
        f.insert("files/bin/x.real", b"Apple's program, translated".to_vec());
    });
    refused("nothing in the kit makes /bin/x.real", &|f| drop(f.insert("recipe.json", unmade.clone().into_bytes())));
    // under a name of ours, with a hash in the build's list
    let kext = "assets/AnathemaFB.kext/Contents/MacOS/AnathemaFB";
    kit(&|f| drop(f.insert(kext, b"our driver".to_vec())));
    run(true).unwrap();
    refused("is a file of Apple's", &|f| drop(f.insert(kext, b"Apple's program, translated".to_vec())));
    refused("is a file of Apple's", &|f| drop(f.insert(kext, b"Apple's own".to_vec())));
    refused("is Apple's com.apple.thing", &|f| drop(f.insert(kext, signed("com.apple.thing"))));
    refused("is Apple's com.apple.thing", &|f| drop(f.insert(kext, universal(signed("com.apple.thing")))));
    kit(&|f| drop(f.insert(kext, signed("net.summyt.thing"))));
    run(true).unwrap();
    refused("is not crates/anathema-rootapply/data/init_featureflags.sh of this checkout", &|f| drop(f.insert("files/usr/libexec/init_featureflags", b"#!/bin/sh".to_vec())));
    refused("is not a list of programs", &|f| f.get_mut("trustcache.bin").unwrap().extend(b"more"));
    refused("is not a file index", &|f| f.get_mut("files.txt").unwrap().extend(b"more\n"));
    refused("too long to be ours", &|f| drop(f.insert("recipe.json", recipe.to_string().replace(r#""new":"ff""#, &format!(r#""new":"{}""#, "ff".repeat(2000))).into_bytes())));
    refused("holds more than a recipe", &|f| drop(f.insert("recipe.json", recipe.to_string().replace(r#""minutes":45"#, r#""more":"x""#).into_bytes())));
    // a file that nobody built
    kit(&|_| ());
    let l = std::fs::read_to_string(p("sums")).unwrap();
    std::fs::write(p("sums"), l.lines().filter(|l| !l.ends_with("m27aot")).map(|l| format!("{l}\n")).collect::<String>()).unwrap();
    assert!(run(true).unwrap_err().contains("is not what the build of tools/m27/aot made"));
    std::fs::write(p("sums"), l.lines().filter(|l| !l.ends_with("BOOTX64.EFI")).map(|l| format!("{l}\n")).collect::<String>()).unwrap();
    assert!(run(true).unwrap_err().contains("where does it come from?"));
    std::fs::write(p("sums"), l).unwrap();
    std::fs::write(p("out/programs.tar"), b"of an earlier run").unwrap();
    assert!(run(true).unwrap_err().contains("is not part of this release"));
}

/// The list of system programs as anathema-media writes it, with none in it.
fn program_list() -> Vec<u8> {
    let mut b = b"ANTC\x01\0\0\0".to_vec();
    b.resize(32, 0);
    let sha = sha_hex(&b);
    b.extend((0..32).map(|i| u8::from_str_radix(&sha[i * 2..i * 2 + 2], 16).unwrap()));
    b
}

/// A kext collection with a list of system programs (none) in the place for it.
fn listed_kc(kexts: &[u8]) -> Vec<u8> {
    let l = program_list();
    let n = (l.len() as u32).to_le_bytes();
    [kexts, b"AnathemaTCSlot1\0", &n, &n, &l].concat()
}

/// `started.json` as started-set.py writes it for an installation that is just this release; the list gets its boot files.
fn started_with(dir: &std::path::Path, list: &std::path::Path, kc: &std::path::Path, loader: &[u8]) {
    let mut l: serde_json::Value = serde_json::from_slice(&std::fs::read(list).unwrap()).unwrap();
    let mut before = serde_json::json!({});
    for f in ["EFI/BOOT/BOOTX64.EFI", "anathema/xcp.bin", "anathema/xcp2.bin", "anathema/xcp3.bin", "anathema/xmark.bin", "anathema/xkernel"] {
        before[f] = sha_hex(f.as_bytes()).into();
    }
    let mut boot = before.clone();
    boot["EFI/BOOT/BOOTX64.EFI"] = sha_hex(loader).into();
    l["boot"] = boot.clone();
    std::fs::write(list, l.to_string()).unwrap();
    let mut bare = std::fs::read(kc).unwrap();
    let at = bare.windows(16).position(|w| w == b"AnathemaTCSlot1\0").unwrap();
    bare[at + 20..].fill(0);
    let files: serde_json::Map<String, serde_json::Value> = l["files"].as_array().unwrap().iter().map(|f| (f["path"].as_str().unwrap().into(), serde_json::json!([f["new"], f["mode"].as_u64().unwrap_or(0), false, f["was"]]))).collect();
    let layer: serde_json::Map<String, serde_json::Value> = l["layer"]["files"].as_array().into_iter().flatten().map(|f| (f["path"].as_str().unwrap().into(), f["sha256"].clone())).collect();
    let s = serde_json::json!({"from": "0.1.2", "files": files, "boot": boot, "boot_before": before, "collection": sha_hex(&bare), "programs": [], "layer": layer});
    std::fs::write(dir.join("started.json"), s.to_string()).unwrap();
}

/// A set out of two builds: each file is fine by itself, and the system never started with them. On 2026-12-24 the list,
/// the cache and xcp3.bin of one were a test image's and the programs main's, and every start ended in a restart.
#[cfg(unix)]
#[test]
fn a_set_from_two_installations_never_goes_out() {
    let t = tempfile::tempdir().unwrap();
    let p = |n: &str| t.path().join(n);
    let list = r#"{"format":1,"version":"0.1.3","files":[{"path":"/bin/x","old":[],"new":"01"},{"path":"/bin/gone","old":["11"]}]}"#;
    let check = |change: &dyn Fn(&mut serde_json::Value, &mut serde_json::Value), kc: &[u8], more: &[(&str, &[u8])]| {
        std::fs::write(p("list"), list).unwrap();
        std::fs::write(p("kc"), listed_kc(b"kexts")).unwrap();
        started_with(t.path(), &p("list"), &p("kc"), b"loader");
        let read = |n: &str| serde_json::from_slice::<serde_json::Value>(&std::fs::read(p(n)).unwrap()).unwrap();
        let (mut l, mut s) = (read("list"), read("started.json"));
        change(&mut l, &mut s);
        std::fs::write(p("list"), l.to_string()).unwrap();
        std::fs::write(p("started.json"), s.to_string()).unwrap();
        std::fs::write(p("kc"), kc).unwrap();
        let mut c = Command::new("python3");
        c.arg("-I").arg(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/release/check-started.py")).args([p("started.json"), p("list"), p("kc")]);
        for (i, (to, data)) in more.iter().enumerate() {
            std::fs::write(p(&i.to_string()), data).unwrap();
            c.arg(format!("{to}={}", p(&i.to_string()).display()));
        }
        let o = c.output().unwrap();
        (o.status.success(), String::from_utf8_lossy(&o.stderr).into_owned())
    };
    let kc = listed_kc(b"kexts");
    let loader = ("EFI/BOOT/BOOTX64.EFI", &b"loader"[..]);
    let (ok, said) = check(&|_, _| (), &kc, &[loader]);
    assert!(ok, "{said}");
    let refused = |why: &str, r: (bool, String)| assert!(!r.0 && r.1.contains(why), "{why}: {}", r.1);
    refused("xcp3.bin is not the installation's", check(&|_, _| (), &kc, &[loader, ("anathema/xcp3.bin", b"a test image's")]));
    refused("xcp3.bin is missing", check(&|l, s| (l["boot"]["anathema/xcp3.bin"], s["boot"]["anathema/xcp3.bin"]) = ("22".into(), "22".into()), &kc, &[loader]));
    refused("BOOTX64.EFI is missing", check(&|_, _| (), &kc, &[]));
    refused("does not name the installation's boot files", check(&|l, _| drop(l.as_object_mut().unwrap().remove("boot")), &kc, &[loader]));
    refused("collection is not the installation's", check(&|_, _| (), &listed_kc(b"other kexts"), &[loader]));
    refused("lacks 1 programs", check(&|_, s| s["programs"] = serde_json::json!(["ab"]), &kc, &[loader]));
    refused("/bin/x is not the installation's", check(&|l, _| l["files"][0]["new"] = "02".into(), &kc, &[loader]));
    // launchd refuses a program without x
    refused("/bin/x has mode 644 in the list and 0 in", check(&|l, _| l["files"][0]["mode"] = 0o644.into(), &kc, &[loader]));
    refused("/bin/x: is it on the list of system programs", check(&|l, _| l["files"][0]["own"] = true.into(), &kc, &[loader]));
    refused("/bin/gone is another one in the installation and not in the list", check(&|l, _| drop(l["files"].as_array_mut().unwrap().pop()), &kc, &[loader]));
    refused("/v/x of the Metal layer is not", check(&|_, s| s["layer"]["/v/x"] = "02".into(), &kc, &[loader]));
    refused("/v/x of the Metal layer is not", check(&|l, _| l["layer"] = serde_json::json!({"files": [{"path": "/v/x", "sha256": "02"}]}), &kc, &[loader]));
    refused("/bin/x is in the list and is no change", check(&|_, s| drop(s["files"].as_object_mut().unwrap().remove("/bin/x")), &kc, &[loader]));
}

/// A thin program that is nothing but a signature with this identifier.
fn signed(id: &str) -> Vec<u8> {
    let mut b = thin(X86_64);
    b[16] = 1;
    for n in [0x1d_u32, 16, 48, 0] {
        b.extend_from_slice(&n.to_le_bytes());
    }
    for n in [0xfade_0cc0_u32, 0, 1, 0, 20, 0xfade_0c02, 0, 0, 0, 0, 24] {
        b.extend_from_slice(&n.to_be_bytes());
    }
    b.extend_from_slice(id.as_bytes());
    b.push(0);
    b
}

fn universal(one: Vec<u8>) -> Vec<u8> {
    let mut b: Vec<u8> = [0xcafe_babe_u32, 1, X86_64, 3, 28, one.len() as u32, 0].iter().flat_map(|n| n.to_be_bytes()).collect();
    b.extend(one);
    b
}

/// Without --private no kext collection, kernel or program of Apple's gets into the folder to upload.
#[cfg(unix)]
#[test]
fn apples_code_never_goes_out() {
    if openssl_major().is_none_or(|m| m < 3) {
        eprintln!("skipped: needs OpenSSL 3 or newer");
        return;
    }
    let t = tempfile::tempdir().unwrap();
    let p = |n: &str| t.path().join(n);
    let (key, _) = throwaway_key(t.path());
    std::fs::write(p("f"), b"x").unwrap();
    std::fs::write(p("macho"), thin(X86_64)).unwrap();
    std::fs::write(p("list.json"), r#"{"format":1,"version":"0.3.0","files":[{"path":"/bin/x","old":[],"new":"00"}]}"#).unwrap();
    let script = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/release/system-update.sh");
    let run = |extra: &[&str], files: &[(&str, &str)]| {
        let _ = std::fs::remove_dir_all(p("out"));
        let mut c = Command::new("bash");
        c.current_dir(t.path()).arg(&script).args(extra).args(["0.3.0", "out"]).arg(&key);
        let o = c.args(files.iter().map(|(f, to)| format!("{f}=esp:{to}"))).output().unwrap();
        let left = std::fs::read_dir(p("out")).map_or(0, |d| d.count());
        (o.status.success(), String::from_utf8_lossy(if o.status.success() { &o.stdout } else { &o.stderr }).into_owned(), left)
    };
    std::fs::write(p("g"), b"y").unwrap();
    let both = [("f", "anathema/XKC.bin:kexts"), ("g", "EFI/BOOT/BOOTX64.EFI:loader")];
    let (kernel, kc) = ([("f", "anathema/xkernel:kernel")], [("macho", "anathema/drivers.bin")]);
    let system = ["--system", "list.json", "--macos-version", "27.3", "--macos-build", "26C62"];
    let programs = ["--programs", "a", "b"];
    for (extra, files, why) in [(&[][..], &both[..], "holds Apple's kexts"), (&[], &kernel, "Apple's kernel"), (&[], &kc, "is a Mach-O file"), (&system, &both, "hands out Apple's kexts"), (&programs, &both, "packs Apple's programs")] {
        let (ok, said, left) = run(extra, files);
        assert!(!ok && said.contains(why) && left == 0, "{why}: {said}, {left} files");
    }
    let (ok, said, _) = run(&["--private"], &both);
    assert!(ok && said.contains("never upload it"), "{said}");
    let (ok, said, _) = run(&[], &[("f", "anathema/xargs.txt:boot-args")]);
    assert!(ok && !said.contains("PRIVATE"), "{said}");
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

    // what people are told goes along
    let out = run("1.0.0", "told", serde_json::json!([{"kext":"src/Net.kext","match":ok,"level":"approved","title":"My Network","version":"1.2","about":"Wired.","macos":["26C62"]}]));
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let told = manifest::parse(&std::fs::read(p("told/manifest.json")).unwrap()).unwrap();
    let f = &told.files[0];
    assert_eq!((f.level.as_deref(), f.title.as_deref(), f.version.as_deref(), f.about.as_deref(), f.macos.clone()),
        (Some("approved"), Some("My Network"), Some("1.2"), Some("Wired."), Some(vec!["26C62".to_string()])));

    for (i, spec) in [
        serde_json::json!([{"kext":"src/Bad.kext","match":ok}]),
        serde_json::json!([{"kext":"src/Net.kext","match":ok,"level":"new"}]),
        serde_json::json!([{"kext":"src/Net.kext","match":ok,"about":""}]),
        serde_json::json!([{"kext":"src/Net.kext","match":ok,"macos":["27.3"]}]),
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
