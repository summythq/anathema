#![cfg(unix)]
//! Driver staging and the new-macOS-build request: what the helper writes on the boot partition and what it refuses.
mod common;
use anathema_update::updater::{Outcome, Updater};
use common::*;
use serde_json::{json, Value};
use std::fs;
use std::path::{Path, PathBuf};

const RUNNING: &str = "27D5105a";

struct Rig {
    env: Env,
    esp: Opener,
}

fn manifest(version: &str, files: &[(&str, &[u8])]) -> Vec<u8> {
    let fl: Vec<Value> = files
        .iter()
        .map(|(n, d)| json!({"name":n,"target":format!("esp:anathema/drivers/{n}"),"component":"kexts","sha256":sha_hex(d),"size":d.len(),
            "match":{"acpi":["PNP0C50"]}}))
        .collect();
    serde_json::to_vec(&json!({"format":1,"kind":"drivers","version":version,"files":fl})).unwrap()
}

impl Rig {
    fn new() -> Rig {
        Rig { env: Env::new(), esp: Opener::new(standard_image()) }
    }
    /// `listed` are the files of the manifest, `present` what is in the staged folder.
    fn stage_dir(&self, version: &str, listed: &[(&str, &[u8])], present: &[(&str, &[u8])]) -> PathBuf {
        let d = self.env.staged("drivers");
        let _ = fs::remove_dir_all(&d);
        write_update(&d, &manifest(version, listed), &[]);
        for (n, data) in present {
            fs::write(d.join(n), data).unwrap();
        }
        d
    }
    fn updater(&self) -> Updater<'_> {
        let mut u = Updater::new(self.env.root(), key().verifying_key(), &self.esp);
        u.build = RUNNING.into();
        u.session = "boot-1".into();
        u
    }
    fn stage(&self, dir: &Path) -> Outcome {
        self.updater().stage_drivers(dir.to_str().unwrap())
    }
    fn stage_all(&self, version: &str, files: &[(&str, &[u8])]) -> Outcome {
        self.stage(&self.stage_dir(version, files, files))
    }
    fn files(&self) -> std::collections::BTreeMap<String, Vec<u8>> {
        snapshot(&self.esp.mem)
    }
    fn version(&self) -> Option<String> {
        fs::read_to_string(self.env.root().join("Library/Anathema/drivers-version")).ok().map(|s| s.trim().to_string())
    }
    fn message(&self) -> String {
        self.env.status()["message"].as_str().unwrap().to_string()
    }
}

#[test]
fn stages_the_present_drivers_with_the_signed_manifest() {
    let r = Rig::new();
    let listed: &[(&str, &[u8])] = &[("A.kext.tar", b"aaaa"), ("B.kext.tar", b"bbbb")];
    let dir = r.stage_dir("1.0.0", listed, &listed[..1]);
    assert_eq!(r.stage(&dir), Outcome::Done, "{}", r.message());
    let f = r.files();
    assert_eq!(f["anathema/drivers/a.kext.tar"], b"aaaa");
    assert!(!f.contains_key("anathema/drivers/b.kext.tar"), "only the matched one");
    assert_eq!(f["anathema/drivers/manifest.json"], fs::read(dir.join("manifest.json")).unwrap());
    assert_eq!(f["anathema/drivers/manifest.json.sig"], fs::read(dir.join("manifest.json.sig")).unwrap());
    // the installer checks the withdrawal again, so the list goes along
    assert_eq!(f["anathema/drivers/revoked.json"], fs::read(dir.join("revoked.json")).unwrap());
    assert_eq!(f["anathema/drivers/revoked.json.sig"], fs::read(dir.join("revoked.json.sig")).unwrap());
    assert!(!f.keys().any(|k| k.ends_with(".new")));
    assert_eq!(r.version().as_deref(), Some("1.0.0"));
    let s = r.env.status();
    assert_eq!((s["state"].as_str(), s["action"].as_str()), (Some("done"), Some("stage-drivers")));
    use std::os::unix::fs::PermissionsExt;
    let md = fs::metadata(r.env.root().join("Library/Anathema/drivers-version")).unwrap();
    assert_eq!(md.permissions().mode() & 0o777, 0o600);
    // nothing else on the boot partition moved
    for (p, d) in standard_files() {
        assert_eq!(f[&p.to_ascii_lowercase()], d, "{p}");
    }
}

#[test]
fn unstage_removes_the_whole_staged_set() {
    let r = Rig::new();
    let before = r.files();
    assert_eq!(r.stage_all("1.0.0", &[("A.kext.tar", b"one")]), Outcome::Done);
    assert_eq!(r.stage_all("1.1.0", &[("A.kext.tar", b"two"), ("B.kext.tar", b"new")]), Outcome::Done);
    assert_eq!(r.files()["anathema/drivers/a.kext.tar.prev"], b"one");

    assert_eq!(r.updater().unstage_drivers(), Outcome::Done, "{}", r.message());
    assert_eq!(r.files(), before, "tars, manifest, list and .prev files");
    assert_eq!(r.version(), None);
    assert!(!r.env.root().join("Library/Anathema/Updates/drivers-applied.json").exists());
    assert_eq!(r.env.status()["action"], "unstage-drivers");
    assert_eq!(r.updater().unstage_drivers(), Outcome::Failed);
}

#[test]
fn a_new_stage_removes_the_tars_it_does_not_include() {
    let r = Rig::new();
    assert_eq!(r.stage_all("1.0.0", &[("A.kext.tar", b"one"), ("C.kext.tar", b"old")]), Outcome::Done);
    assert_eq!(r.stage_all("1.1.0", &[("A.kext.tar", b"two"), ("C.kext.tar", b"old2")]), Outcome::Done);
    assert_eq!(r.stage_all("1.2.0", &[("A.kext.tar", b"three"), ("B.kext.tar", b"new")]), Outcome::Done, "{}", r.message());
    let f = r.files();
    assert!(!f.keys().any(|k| k.contains("c.kext.tar")), "{:?}", f.keys());
    assert_eq!(f["anathema/drivers/a.kext.tar"], b"three");
    assert_eq!(f["anathema/drivers/b.kext.tar"], b"new");
    let record: Value = serde_json::from_slice(&fs::read(r.env.root().join("Library/Anathema/Updates/drivers-applied.json")).unwrap()).unwrap();
    let mut removed: Vec<String> = record["removed"].as_array().unwrap().iter().map(|v| v.as_str().unwrap().to_ascii_lowercase()).collect();
    removed.sort();
    assert_eq!(removed, ["c.kext.tar", "c.kext.tar.prev"]);
}

#[test]
fn refuses_a_version_that_is_not_newer() {
    let r = Rig::new();
    assert_eq!(r.stage_all("1.0.0", &[("A.kext.tar", b"one")]), Outcome::Done);
    let before = r.files();
    for v in ["1.0.0", "0.9.0"] {
        assert_eq!(r.stage_all(v, &[("A.kext.tar", b"two")]), Outcome::Failed);
        assert!(r.message().contains("not newer"), "{}", r.message());
    }
    assert_eq!(r.files(), before);
}

#[test]
fn refuses_what_does_not_match_the_signed_manifest() {
    let r = Rig::new();
    let listed: &[(&str, &[u8])] = &[("A.kext.tar", b"aaaa")];
    let before = r.files();
    for present in [
        &[("A.kext.tar", &b"aaab"[..])][..],
        &[("A.kext.tar", &b"aaaaa"[..])][..],
        &[("A.kext.tar", &b"aa"[..])][..],
        &[("A.kext.tar", &b"aaaa"[..]), ("Evil.kext.tar", &b"x"[..])][..],
        &[("A.kext.tar", &b"aaaa"[..]), ("evil.TAR", &b"x"[..])][..],
        &[][..],
    ] {
        assert_eq!(r.stage(&r.stage_dir("1.0.0", listed, present)), Outcome::Failed, "{present:?}");
    }
    // a symlink in place of a driver
    let dir = r.stage_dir("1.0.0", listed, &[]);
    fs::write(r.env.dir.path().join("outside"), b"aaaa").unwrap();
    std::os::unix::fs::symlink(r.env.dir.path().join("outside"), dir.join("A.kext.tar")).unwrap();
    assert_eq!(r.stage(&dir), Outcome::Failed);
    // a changed manifest
    let dir = r.stage_dir("1.0.0", listed, listed);
    fs::write(dir.join("manifest.json"), manifest("2.0.0", listed)).unwrap();
    assert_eq!(r.stage(&dir), Outcome::Failed);
    assert!(r.message().contains("not trusted"), "{}", r.message());
    assert_eq!(r.stage(Path::new("relative")), Outcome::Failed);
    assert_eq!(r.files(), before);
    assert_eq!(r.version(), None);
}

#[test]
fn only_a_drivers_manifest_is_staged_and_drivers_are_not_a_system_update() {
    let r = Rig::new();
    let dir = r.env.staged("sys");
    write_update(&dir, &manifest_json("0.2.0", None, &standard_update()), &standard_update());
    assert_eq!(r.stage(&dir), Outcome::Failed);
    let files: &[(&str, &[u8])] = &[("A.kext.tar", b"aaaa")];
    let dir = r.stage_dir("9.0.0", files, files);
    assert_eq!(r.updater().apply(dir.to_str().unwrap()), Outcome::Failed);
    assert_eq!(r.updater().apply_app(dir.to_str().unwrap()), Outcome::Failed);
}

#[test]
fn refused_while_a_system_update_waits_for_a_restart() {
    let r = Rig::new();
    let mut files = standard_files();
    files.push(("anathema/update-pending", b"version=0.2.0\nend\n".to_vec()));
    let refs: Vec<(&str, &[u8])> = files.iter().map(|(p, d)| (*p, d.as_slice())).collect();
    let esp = Opener::new(make_image(36, &refs));
    let r = Rig { env: r.env, esp };
    let before = r.files();
    assert_eq!(r.stage_all("1.0.0", &[("A.kext.tar", b"one")]), Outcome::Failed);
    assert!(r.message().contains("Restart"), "{}", r.message());
    assert_eq!(r.files(), before);
}

#[test]
fn a_full_boot_partition_is_noticed_first() {
    let r = Rig::new();
    let big = vec![5u8; 40 << 20];
    let before = r.files();
    assert_eq!(r.stage_all("1.0.0", &[("A.kext.tar", &big)]), Outcome::Failed);
    assert!(r.message().contains("free space"), "{}", r.message());
    assert_eq!(r.files(), before);
}

#[test]
fn a_write_failure_at_any_point_restores_what_was_there() {
    let base = Rig::new();
    assert_eq!(base.stage_all("1.0.0", &[("A.kext.tar", b"one")]), Outcome::Done);
    assert_eq!(base.stage_all("1.1.0", &[("A.kext.tar", b"two"), ("C.kext.tar", &[9u8; 2000])]), Outcome::Done);
    let image = base.esp.mem.deep_clone();
    let before = snapshot(&image);
    let new: &[(&str, &[u8])] = &[("A.kext.tar", &[7u8; 3000]), ("B.kext.tar", b"new")];
    let mut failed = 0;
    for n in 0..200 {
        let r = Rig { env: Env::new(), esp: Opener { fail_at: Some(n), ..Opener::new(image.deep_clone()) } };
        let o = r.stage_all("1.2.0", new);
        if o == Outcome::Done {
            break;
        }
        failed += 1;
        // one injected failure: restoring works, every file is as before, old undo copies included. A rename torn in
        // the middle can leave a stray short name ("MANIFE~1.SIG") behind, which nothing reads.
        let mut got = r.files();
        got.retain(|k, _| before.contains_key(k) || !k.contains('~'));
        assert_eq!(got, before, "write {n}: {}", r.message());
        assert_eq!(r.version(), None, "write {n}");
    }
    assert!(failed > 5, "{failed}");
}

#[test]
fn requests_from_the_queue() {
    let r = Rig::new();
    let files: &[(&str, &[u8])] = &[("A.kext.tar", b"one")];
    let dir = r.stage_dir("1.0.0", files, files);
    let requests = r.env.root().join("Library/Anathema/Updates/requests");
    fs::create_dir_all(&requests).unwrap();
    fs::write(requests.join("1.json"), serde_json::to_vec(&json!({"action":"stage-drivers","staged":dir})).unwrap()).unwrap();
    assert_eq!(r.updater().process_queue(), [Outcome::Done]);
    fs::write(requests.join("2.json"), br#"{"action":"unstage-drivers"}"#).unwrap();
    assert_eq!(r.updater().process_queue(), [Outcome::Done]);
    fs::write(requests.join("2.json"), br#"{"action":"cancel-build"}"#).unwrap();
    assert_eq!(r.updater().process_queue(), [Outcome::Done]);
    for bad in [r#"{"action":"stage-drivers"}"#, r#"{"action":"want-build"}"#] {
        fs::write(requests.join("3.json"), bad).unwrap();
        assert_eq!(r.updater().process_queue(), [Outcome::Failed]);
    }
}

// ------------------------------------------------------------- withdrawn

const COULD_NOT_CHECK: &str = "Anathema could not check whether this update was withdrawn. Try again later.";
const WITHDRAWN: &str = "This update was withdrawn.";

#[test]
fn drivers_need_a_good_list() {
    let files: &[(&str, &[u8])] = &[("A.kext.tar", b"one")];
    let r = Rig::new();
    let before = r.files();
    for name in ["revoked.json", "revoked.json.sig"] {
        let dir = r.stage_dir("1.0.0", files, files);
        fs::remove_file(dir.join(name)).unwrap();
        assert_eq!(r.stage(&dir), Outcome::Failed, "{name}");
        assert_eq!(r.message(), COULD_NOT_CHECK, "{name}");
    }
    let dir = r.stage_dir("1.0.0", files, files);
    fs::write(dir.join("revoked.json.sig"), sign_b64(b"other")).unwrap();
    assert_eq!(r.stage(&dir), Outcome::Failed);
    assert_eq!(r.message(), COULD_NOT_CHECK);
    assert_eq!(r.files(), before);
    assert_eq!(r.version(), None);
}

#[test]
fn withdrawn_drivers_and_replayed_lists_are_refused() {
    let files: &[(&str, &[u8])] = &[("A.kext.tar", b"one")];
    let r = Rig::new();
    let before = r.files();
    let dir = r.stage_dir("1.0.0", files, files);
    write_revoked(&dir, &revoked_all(4, &[], &[], &["1.0.0"]));
    assert_eq!(r.stage(&dir), Outcome::Failed);
    assert_eq!(r.message(), WITHDRAWN);
    write_revoked(&dir, &revoked_all(3, &[], &[], &[]));
    assert_eq!(r.stage(&dir), Outcome::Failed);
    assert_eq!(r.message(), COULD_NOT_CHECK);
    assert_eq!(r.files(), before);
    // the other channels do not count
    write_revoked(&dir, &revoked_all(5, &["1.0.0"], &["1.0.0"], &[]));
    assert_eq!(r.stage(&dir), Outcome::Done, "{}", r.message());
}

#[test]
fn want_build_obeys_the_system_list() {
    let r = Rig::new();
    let before = r.files();
    let dir = staged_build(&r, "0.2.0", Some("26C62"));
    write_revoked(&dir, &revoked_all(4, &["0.2.0"], &[], &[]));
    assert_eq!(r.updater().want_build(dir.to_str().unwrap()), Outcome::Failed);
    assert_eq!(r.message(), WITHDRAWN);
    write_revoked(&dir, &revoked_all(3, &[], &[], &[]));
    assert_eq!(r.updater().want_build(dir.to_str().unwrap()), Outcome::Failed);
    assert_eq!(r.message(), COULD_NOT_CHECK);
    fs::remove_file(dir.join("revoked.json")).unwrap();
    assert_eq!(r.updater().want_build(dir.to_str().unwrap()), Outcome::Failed);
    assert_eq!(r.message(), COULD_NOT_CHECK);
    assert_eq!(r.files(), before);
}

// ------------------------------------------------------------- new builds

fn build_manifest(version: &str, build: Option<&str>) -> Vec<u8> {
    let mut v: Value = serde_json::from_slice(&manifest_json(version, None, &standard_update())).unwrap();
    if let Some(b) = build {
        v["macos"] = json!({"version":"27.3","build":b});
    }
    serde_json::to_vec(&v).unwrap()
}

fn staged_build(r: &Rig, version: &str, build: Option<&str>) -> PathBuf {
    let d = r.env.staged("build");
    let _ = fs::remove_dir_all(&d);
    write_update(&d, &build_manifest(version, build), &standard_update());
    d
}

#[test]
fn another_build_is_not_asked_for_while_drivers_are_stored() {
    let r = Rig::new();
    r.env.store_driver("1.0.0");
    let dir = staged_build(&r, "0.2.0", Some("26D1"));
    let before = r.files();
    assert_eq!(r.updater().want_build(dir.to_str().unwrap()), Outcome::Failed);
    assert!(r.message().contains("added drivers"), "{}", r.message());
    assert_eq!(r.files(), before);
}

#[test]
fn want_build_writes_the_build_string() {
    let r = Rig::new();
    let dir = staged_build(&r, "0.2.0", Some("26C62"));
    let requests = r.env.root().join("Library/Anathema/Updates/requests");
    fs::create_dir_all(&requests).unwrap();
    fs::write(requests.join("1.json"), serde_json::to_vec(&json!({"action":"want-build","staged":dir})).unwrap()).unwrap();
    assert_eq!(r.updater().process_queue(), [Outcome::Done], "{}", r.message());
    let f = r.files();
    assert_eq!(f["anathema/wanted-build.txt"], b"26C62\n");
    assert_eq!(f["anathema/xkc.bin"], vec![2u8; 9000], "no file of the new build is written");
    // the installer can check the request itself: the exact signed bytes
    for name in PROOF {
        assert_eq!(f[&format!("anathema/wanted/{name}")], fs::read(dir.join(name)).unwrap(), "{name}");
    }
    assert!(!f.keys().any(|k| k.ends_with(".new")));
    assert_eq!(r.env.status()["action"], "want-build");
    // asking again replaces it
    let dir = staged_build(&r, "0.3.0", Some("26D1"));
    assert_eq!(r.updater().want_build(dir.to_str().unwrap()), Outcome::Done);
    assert_eq!(r.files()["anathema/wanted-build.txt"], b"26D1\n");
    assert_eq!(r.files()["anathema/wanted/manifest.json"], fs::read(dir.join("manifest.json")).unwrap());
}

const PROOF: [&str; 4] = ["manifest.json", "manifest.json.sig", "revoked.json", "revoked.json.sig"];

#[test]
fn cancel_build_removes_the_request_and_its_proof() {
    let r = Rig::new();
    let before = r.files();
    let dir = staged_build(&r, "0.2.0", Some("26C62"));
    assert_eq!(r.updater().want_build(dir.to_str().unwrap()), Outcome::Done, "{}", r.message());
    for _ in 0..2 {
        // again with nothing there is fine
        assert_eq!(r.updater().cancel_build(), Outcome::Done, "{}", r.message());
        assert_eq!(r.files(), before);
        assert_eq!(r.env.status()["action"], "cancel-build");
    }
}

#[test]
fn a_failed_want_build_never_leaves_a_request_without_its_proof() {
    let base = Rig::new();
    let dir = staged_build(&base, "0.2.0", Some("26C62"));
    assert_eq!(base.updater().want_build(dir.to_str().unwrap()), Outcome::Done);
    let image = base.esp.mem.deep_clone();
    let mut failed = 0;
    for n in 0..200 {
        let r = Rig { env: Env::new(), esp: Opener { fail_at: Some(n), ..Opener::new(image.deep_clone()) } };
        let dir = staged_build(&r, "0.3.0", Some("26D1"));
        if r.updater().want_build(dir.to_str().unwrap()) == Outcome::Done {
            break;
        }
        failed += 1;
        let f = r.files();
        if let Some(wanted) = f.get("anathema/wanted-build.txt") {
            let proof = f.get("anathema/wanted/manifest.json").expect("a request has its manifest");
            let m: Value = serde_json::from_slice(proof).unwrap();
            assert_eq!(format!("{}\n", m["macos"]["build"].as_str().unwrap()).as_bytes(), wanted, "write {n}");
        }
    }
    assert!(failed > 0, "{failed}");
}

#[test]
fn want_build_refuses() {
    let r = Rig::new();
    let before = r.files();
    for (version, build) in [("0.2.0", None), ("0.2.0", Some(RUNNING)), ("0.1.0", Some("26C62"))] {
        let dir = staged_build(&r, version, build);
        assert_eq!(r.updater().want_build(dir.to_str().unwrap()), Outcome::Failed, "{version} {build:?}");
    }
    let dir = staged_build(&r, "0.2.0", Some("26C62"));
    fs::write(dir.join("manifest.json"), build_manifest("0.2.0", Some("26C63"))).unwrap();
    assert_eq!(r.updater().want_build(dir.to_str().unwrap()), Outcome::Failed);
    let files: &[(&str, &[u8])] = &[("A.kext.tar", b"aaaa")];
    let dir = r.stage_dir("9.0.0", files, files);
    assert_eq!(r.updater().want_build(dir.to_str().unwrap()), Outcome::Failed);
    assert_eq!(r.files(), before);
}

#[test]
fn a_system_update_for_another_build_is_never_applied() {
    for running in [RUNNING, ""] {
        let r = Rig::new();
        let before = r.files();
        let dir = staged_build(&r, "0.2.0", Some("26C62"));
        let mut u = r.updater();
        u.build = running.into();
        assert_eq!(u.apply(dir.to_str().unwrap()), Outcome::Failed);
        assert!(r.message().contains("26C62") && r.message().contains("Installer"), "{}", r.message());
        assert_eq!(r.files(), before);
    }
    let r = Rig::new();
    let dir = staged_build(&r, "0.2.0", Some(RUNNING));
    assert_eq!(r.updater().apply(dir.to_str().unwrap()), Outcome::Done, "{}", r.message());
}

#[test]
fn a_file_name_cannot_forge_log_lines() {
    let r = Rig::new();
    let files: &[(&str, &[u8])] = &[("A.kext.tar", b"one")];
    let dir = r.stage_dir("1.0.0", files, files);
    fs::write(dir.join("x\nFORGED.tar"), b"x").unwrap();
    assert_eq!(r.stage(&dir), Outcome::Failed);
    let log = fs::read_to_string(r.env.root().join("Library/Logs/Anathema/updater.log")).unwrap();
    assert!(log.contains("FORGED"), "{log}");
    assert!(!log.lines().any(|l| l.starts_with("FORGED")), "{log}");
}
