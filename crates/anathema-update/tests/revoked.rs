//! The signed list of withdrawn updates: a system update is only installed after it was checked against one.
//! The app update cases are in app.rs.
mod common;
use anathema_update::updater::{Outcome, Updater};
use common::*;
use serde_json::{json, Value};
use std::fs;
use std::path::PathBuf;

const COULD_NOT_CHECK: &str = "Anathema could not check whether this update was withdrawn. Try again later.";
const WITHDRAWN: &str = "This update was withdrawn.";

struct Rig {
    env: Env,
    esp: Opener,
}

impl Rig {
    fn new() -> Rig {
        Rig { env: Env::new(), esp: Opener::new(standard_image()) }
    }
    fn updater(&self) -> Updater<'_> {
        let mut u = Updater::new(self.env.root(), key().verifying_key(), &self.esp);
        u.session = "boot-1".into();
        u
    }
    fn stage(&self, version: &str) -> PathBuf {
        let files = standard_update();
        let dir = self.env.staged(version);
        let _ = fs::remove_dir_all(&dir);
        write_update(&dir, &manifest_json(version, None, &files), &files);
        dir
    }
    fn apply(&self, staged: &std::path::Path) -> Outcome {
        self.updater().apply(staged.to_str().unwrap())
    }
    fn serial_path(&self) -> PathBuf {
        self.env.root().join("Library/Anathema/revoked-serial")
    }
    fn serial(&self) -> Option<String> {
        fs::read_to_string(self.serial_path()).ok().map(|s| s.trim().to_string())
    }
    /// Refused with `message`, and nothing on the boot partition or in the install record moved.
    fn refused(&self, staged: &std::path::Path, message: &str, why: &str) {
        let before = snapshot(&self.esp.mem);
        assert_eq!(self.apply(staged), Outcome::Failed, "{why}");
        assert_eq!(self.env.status()["message"], message, "{why}");
        assert_eq!(snapshot(&self.esp.mem), before, "{why}");
        assert_eq!(self.env.install()["system"], "0.1.0", "{why}");
    }
}

#[test]
fn a_clean_list_lets_the_update_in_and_its_serial_is_remembered() {
    let r = Rig::new();
    let staged = r.stage("0.2.0");
    write_revoked(&staged, &revoked_json(7, &["0.3.0"], &["0.2.0"]));
    assert_eq!(r.apply(&staged), Outcome::Done, "another version, and the app channel, do not count: {}", r.env.status());
    assert_eq!(r.serial().as_deref(), Some("7"));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(fs::metadata(r.serial_path()).unwrap().permissions().mode() & 0o777, 0o600);
    }
}

#[test]
fn a_missing_list_or_signature_is_refused() {
    for name in ["revoked.json", "revoked.json.sig"] {
        let r = Rig::new();
        let staged = r.stage("0.2.0");
        fs::remove_file(staged.join(name)).unwrap();
        r.refused(&staged, COULD_NOT_CHECK, name);
        assert_eq!(r.serial(), None);
    }
}

#[cfg(unix)]
#[test]
fn a_list_behind_a_symlink_is_not_read() {
    let r = Rig::new();
    let staged = r.stage("0.2.0");
    fs::rename(staged.join("revoked.json"), staged.join("elsewhere")).unwrap();
    std::os::unix::fs::symlink(staged.join("elsewhere"), staged.join("revoked.json")).unwrap();
    r.refused(&staged, COULD_NOT_CHECK, "symlink");
}

#[test]
fn a_bad_signature_is_refused() {
    let r = Rig::new();
    let staged = r.stage("0.2.0");
    for sig in [sign_b64(b"other"), "%%".to_string(), String::new()] {
        fs::write(staged.join("revoked.json.sig"), &sig).unwrap();
        r.refused(&staged, COULD_NOT_CHECK, &sig);
    }
    assert_eq!(r.serial(), None);
}

#[test]
fn a_signed_list_that_is_not_one_is_refused() {
    let good = json!({"format":1,"kind":"revoked","serial":1,"revoked":{"system":[],"app":[],"drivers":[]}});
    let with = |pointer: &str, v: Value| {
        let mut m = good.clone();
        *m.pointer_mut(pointer).unwrap() = v;
        m
    };
    let without = |key: &str| {
        let mut m = good.clone();
        m.as_object_mut().unwrap().remove(key);
        m
    };
    let cases = [
        ("format", with("/format", json!(2))),
        ("kind", with("/kind", json!("app"))),
        ("no kind", without("kind")),
        ("no serial", without("serial")),
        ("serial zero", with("/serial", json!(0))),
        ("serial negative", with("/serial", json!(-1))),
        ("serial fraction", with("/serial", json!(1.5))),
        ("serial text", with("/serial", json!("2"))),
        ("serial huge", with("/serial", json!(u64::MAX))),
        ("no lists", without("revoked")),
        ("a channel missing", with("/revoked", json!({"system":[],"app":[]}))),
        ("not a list", with("/revoked/system", json!("0.2.0"))),
        ("bad version", with("/revoked/system", json!(["0.2"]))),
        ("leading zero", with("/revoked/app", json!(["0.02.0"]))),
        ("bad drivers version", with("/revoked/drivers", json!([2]))),
    ];
    let r = Rig::new();
    for (why, list) in cases {
        let staged = r.stage("0.2.0");
        write_revoked(&staged, &serde_json::to_vec(&list).unwrap());
        r.refused(&staged, COULD_NOT_CHECK, why);
    }
    assert_eq!(r.serial(), None);
}

#[test]
fn a_signed_manifest_is_not_a_list_and_a_signed_list_is_not_a_manifest() {
    let r = Rig::new();
    let staged = r.stage("0.2.0");
    write_revoked(&staged, &fs::read(staged.join("manifest.json")).unwrap());
    r.refused(&staged, COULD_NOT_CHECK, "manifest as list");

    let staged = r.stage("0.2.0");
    let list = fs::read(staged.join("revoked.json")).unwrap();
    fs::write(staged.join("manifest.json"), &list).unwrap();
    fs::write(staged.join("manifest.json.sig"), sign_b64(&list)).unwrap();
    assert_eq!(r.apply(&staged), Outcome::Failed);
    assert!(r.env.status()["message"].as_str().unwrap().starts_with("This update is not valid"), "{}", r.env.status());
}

#[test]
fn a_withdrawn_version_is_refused() {
    let r = Rig::new();
    let staged = r.stage("0.2.0");
    write_revoked(&staged, &revoked_json(4, &["0.1.5", "0.2.0"], &[]));
    r.refused(&staged, WITHDRAWN, "listed");
    assert_eq!(r.serial().as_deref(), Some("4"), "the list itself was good");
    // the same folder with the older, empty list is a replay
    write_revoked(&staged, &revoked_json(3, &[], &[]));
    r.refused(&staged, COULD_NOT_CHECK, "replay");
    assert_eq!(r.serial().as_deref(), Some("4"));
}

#[test]
fn an_equal_or_higher_serial_is_accepted_and_a_lower_one_is_not() {
    let r = Rig::new();
    fs::write(r.serial_path(), "5\n").unwrap();
    let staged = r.stage("0.2.0");
    write_revoked(&staged, &revoked_json(4, &[], &[]));
    r.refused(&staged, COULD_NOT_CHECK, "lower");
    write_revoked(&staged, &revoked_json(5, &[], &[]));
    assert_eq!(r.apply(&staged), Outcome::Done, "{}", r.env.status());
}

#[test]
fn an_unreadable_serial_record_refuses() {
    let r = Rig::new();
    fs::write(r.serial_path(), "lots").unwrap();
    r.refused(&r.stage("0.2.0"), COULD_NOT_CHECK, "damaged record");
}

#[test]
fn a_request_in_the_queue_is_checked_too() {
    let r = Rig::new();
    let staged = r.stage("0.2.0");
    write_revoked(&staged, &revoked_json(2, &["0.2.0"], &[]));
    let spool = r.env.root().join("Library/Anathema/Updates/requests");
    fs::create_dir_all(&spool).unwrap();
    fs::write(spool.join("a.json"), json!({"action":"apply","staged":staged}).to_string()).unwrap();
    let mut u = r.updater();
    u.owner_ok = &|_| true;
    assert_eq!(u.process_queue(), [Outcome::Failed]);
    assert_eq!(r.env.status()["message"], WITHDRAWN);
}

#[test]
fn undo_needs_no_list() {
    let r = Rig::new();
    assert_eq!(r.apply(&r.stage("0.2.0")), Outcome::Done);
    fs::write(r.serial_path(), "damaged").unwrap();
    assert_eq!(r.updater().rollback(), Outcome::Done, "{}", r.env.status());
}

#[test]
fn an_update_may_not_bring_its_own_list_files() {
    for name in ["revoked.json", "revoked.json.sig"] {
        let r = Rig::new();
        let files = vec![UpFile { name, target: "esp:anathema/x.bin", component: "other", data: vec![1] }];
        let dir = r.env.staged("0.2.0");
        write_update(&dir, &manifest_json("0.2.0", None, &files), &files);
        write_revoked(&dir, &revoked_json(1, &[], &[]));
        assert_eq!(r.apply(&dir), Outcome::Failed);
        assert!(r.env.status()["message"].as_str().unwrap().contains("bad file name"), "{}", r.env.status());
    }
}
