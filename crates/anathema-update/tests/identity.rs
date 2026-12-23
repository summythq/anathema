//! `set-identity` and `clear-identity`: the file the loader reads, and no value anywhere else.
mod common;
use anathema_update::updater::{Outcome, Updater};
use anathema_xboot::identity::Identity;
use common::*;
use serde_json::{json, Value};
use std::fs;

const FILE: &str = "anathema/xidentity";
const VALUES: [&str; 5] = ["Test1,2", "TESTSERIAL01", "TESTBOARDSERIAL01", "00112233-4455-6677-8899-AABBCCDDEEFF", "0A0B0C0D0E0F"];

struct Rig {
    env: Env,
    esp: Opener,
}

impl Rig {
    fn new() -> Rig {
        Rig { env: Env::new(), esp: Opener::new(standard_image()) }
    }
    fn ask(&self, name: &str, session: &str, body: Value) -> Outcome {
        let dir = self.env.root().join("Library/Anathema/Updates/requests");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(name), body.to_string()).unwrap();
        let mut u = Updater::new(self.env.root(), key().verifying_key(), &self.esp);
        u.owner_ok = &|_| true;
        u.session = session.into();
        let o = u.process_queue().remove(0);
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 0, "the request, which holds the values, is gone");
        o
    }
    fn set(&self, serial: &str, session: &str) -> Outcome {
        let v = json!({"model": VALUES[0], "serial": serial, "board_serial": VALUES[2], "uuid": VALUES[3], "rom": VALUES[4]});
        self.ask("1-a.json", session, json!({"action": "set-identity", "identity": v}))
    }
    fn result(&self) -> Value {
        serde_json::from_slice(&fs::read(self.env.root().join("Library/Anathema/Updates/identity.json")).unwrap()).unwrap()
    }
}

/// Every file under the root, the log included.
fn all_text(dir: &std::path::Path, out: &mut String) {
    for e in fs::read_dir(dir).unwrap().flatten() {
        if e.path().is_dir() {
            all_text(&e.path(), out);
        } else {
            out.push_str(&String::from_utf8_lossy(&fs::read(e.path()).unwrap()));
        }
    }
}

#[test]
fn set_writes_a_whole_file_and_no_value_reaches_the_normal_disk() {
    let r = Rig::new();
    assert_eq!(r.set(VALUES[1], "boot-1"), Outcome::Done);
    let esp = snapshot(&r.esp.mem);
    let want = Identity::new(VALUES[0], VALUES[1], VALUES[2], VALUES[3], VALUES[4]).unwrap();
    assert_eq!(Identity::parse(&esp[FILE]), Some(want));
    assert!(!esp.contains_key("anathema/xidentity.new"));
    let res = r.result();
    assert_eq!((&res["ok"], &res["on"], &res["session"], &res["request"]), (&json!(true), &json!(true), &json!("boot-1"), &json!("1-a.json")));
    let mut text = String::new();
    all_text(&r.env.root(), &mut text);
    assert!(text.contains("set-identity done"));
    for v in VALUES {
        assert!(!text.contains(v), "{v}");
    }
    assert!(!r.env.root().join("Library/Anathema/Updates/status.json").exists(), "the last update's result stays");
}

#[test]
fn clear_leaves_the_partition_as_it_was_with_no_value_in_free_space() {
    let r = Rig::new();
    let before = snapshot(&r.esp.mem);
    r.set(VALUES[1], "boot-1");
    r.set("TESTSERIAL02", "boot-1");
    assert_eq!(r.ask("2-b.json", "boot-2", json!({"action": "clear-identity"})), Outcome::Done);
    assert_eq!(snapshot(&r.esp.mem), before);
    let disk = r.esp.mem.data.lock().unwrap().clone();
    for v in ["TESTSERIAL01", "TESTSERIAL02", "TESTBOARDSERIAL01"] {
        assert!(!disk.windows(v.len()).any(|w| w == v.as_bytes()), "{v} is still on the disk");
    }
    assert_eq!((&r.result()["on"], &r.result()["session"]), (&json!(false), &json!("boot-2")));
    // removing what is not there is fine
    assert_eq!(r.ask("3-c.json", "boot-2", json!({"action": "clear-identity"})), Outcome::Done);
}

#[test]
fn half_an_identity_is_refused_and_the_old_one_stays() {
    let r = Rig::new();
    r.set(VALUES[1], "boot-1");
    let before = snapshot(&r.esp.mem);
    assert_eq!(r.set("", "boot-2"), Outcome::Failed);
    assert_eq!(r.ask("1-a.json", "boot-2", json!({"action": "set-identity"})), Outcome::Failed);
    assert_eq!(snapshot(&r.esp.mem), before);
    let res = r.result();
    assert_eq!((&res["ok"], &res["on"], &res["session"]), (&json!(false), &json!(true), &json!("boot-1")));
}

#[test]
fn a_write_that_fails_never_leaves_a_whole_looking_wrong_file() {
    for fail_at in 0..40 {
        let mut r = Rig::new();
        r.set(VALUES[1], "boot-1");
        r.esp.writes.store(0, std::sync::atomic::Ordering::SeqCst);
        r.esp.fail_at = Some(fail_at);
        let o = r.set("TESTSERIAL02", "boot-1");
        r.esp.fail_at = None;
        if let Some(f) = snapshot(&r.esp.mem).get(FILE) {
            let ids = [VALUES[1], "TESTSERIAL02"].map(|s| Identity::new(VALUES[0], s, VALUES[2], VALUES[3], VALUES[4]).unwrap());
            assert!(Identity::parse(f).is_none_or(|i| ids.contains(&i)), "write {fail_at}: {o:?}");
        }
        assert_eq!(r.set("TESTSERIAL02", "boot-1"), Outcome::Done, "trying again works after write {fail_at} failed");
    }
}
