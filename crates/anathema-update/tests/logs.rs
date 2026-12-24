#![cfg(unix)]
//! `export-logs`: the start log and the install log go to the account that asked, and nobody else.
mod common;
use anathema_update::updater::{Outcome, Updater};
use common::*;
use serde_json::{json, Value};
use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::PathBuf;
use std::sync::atomic::Ordering;

struct Rig {
    env: Env,
    esp: Opener,
}

impl Rig {
    fn new(extra: &[(&str, &[u8])]) -> Rig {
        let base = standard_files();
        let mut files: Vec<(&str, &[u8])> = base.iter().map(|(p, d)| (*p, d.as_slice())).collect();
        files.extend_from_slice(extra);
        Rig { env: Env::new(), esp: Opener::new(make_image(36, &files)) }
    }
    fn ask(&self, name: &str) -> Vec<Outcome> {
        let dir = self.env.root().join("Library/Anathema/Updates/requests");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(name), br#"{"action":"export-logs"}"#).unwrap();
        let mut u = Updater::new(self.env.root(), key().verifying_key(), &self.esp);
        u.owner_ok = &|_| true;
        u.serials = &|| vec!["S4EVNF0M812345".into()];
        u.process_queue()
    }
    fn out(&self) -> PathBuf {
        self.env.root().join("Library/Anathema/Updates/logs")
    }
    fn index(&self) -> Value {
        serde_json::from_slice(&fs::read(self.out().join("index.json")).unwrap()).unwrap()
    }
}

#[test]
fn both_logs_are_handed_to_the_asker_alone_and_the_boot_partition_is_not_written() {
    let r = Rig::new(&[
        ("anathema/boot.log", b"anathema-xboot boot log\n"),
        ("anathema-install-log/installer.log", b"installed\n"),
        ("anathema/report.txt", b"not asked for"),
    ]);
    let me = fs::metadata(r.env.root()).unwrap().uid();
    let outcomes = r.ask("1-a.json");
    assert_eq!(outcomes[0], Outcome::Done);
    assert_eq!(r.index(), json!({"request": "1-a.json", "files": ["boot.log", "installer.log"], "read": true}));
    assert_eq!(fs::read(r.out().join("boot.log")).unwrap(), b"anathema-xboot boot log\n");
    assert_eq!(fs::read(r.out().join("installer.log")).unwrap(), b"installed\n");
    assert!(!r.out().join("report.txt").exists());
    let dir = fs::metadata(r.out()).unwrap();
    assert_eq!((dir.permissions().mode() & 0o777, dir.uid()), (0o700, me));
    for name in ["boot.log", "installer.log", "index.json"] {
        assert_eq!(fs::metadata(r.out().join(name)).unwrap().permissions().mode() & 0o777, 0o600, "{name}");
    }
    assert_eq!(r.esp.writes.load(Ordering::SeqCst), 0, "nothing is written to the boot partition");
    assert!(!r.env.root().join("Library/Anathema/Updates/status.json").exists(), "the last update's result stays");
}

#[test]
fn a_missing_log_is_left_out_and_an_old_folder_or_link_is_replaced() {
    let r = Rig::new(&[("anathema/boot.log", b"start\n")]);
    let elsewhere = r.env.dir.path().join("elsewhere");
    fs::create_dir_all(&elsewhere).unwrap();
    fs::write(elsewhere.join("keep"), b"x").unwrap();
    fs::create_dir_all(r.out().parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(&elsewhere, r.out()).unwrap();
    r.ask("2-b.json");
    assert_eq!(r.index()["files"], json!(["boot.log"]));
    assert_eq!(fs::read(elsewhere.join("keep")).unwrap(), b"x");
    assert!(!elsewhere.join("boot.log").exists());
    fs::write(r.out().join("installer.log"), b"stale").unwrap();
    r.ask("3-c.json");
    assert_eq!(r.index()["request"], "3-c.json");
    assert!(!r.out().join("installer.log").exists());
}

#[test]
fn only_the_end_of_a_very_long_log_is_kept_from_a_whole_line_on() {
    let mut long = Vec::new();
    for i in 0..200_000 {
        long.extend(format!("line number {i:08} of the log\n").into_bytes());
    }
    let r = Rig::new(&[("anathema/boot.log", &long)]);
    r.ask("4-d.json");
    let got = fs::read_to_string(r.out().join("boot.log")).unwrap();
    assert!(got.len() <= 2 << 20 && got.len() > (2 << 20) - 100);
    assert!(got.starts_with("line number ") && got.ends_with("00199999 of the log\n"));
}

/// The made-up lines the app's tests use, with their names, addresses and serial numbers.
fn private() -> Value {
    serde_json::from_str(include_str!("fixtures/private.json")).unwrap()
}

#[test]
fn nothing_private_is_ever_written_where_another_account_than_root_can_read_it() {
    let p = private();
    let lines = p["lines"].as_str().unwrap().as_bytes();
    let r = Rig::new(&[("anathema/boot.log", lines), ("anathema-install-log/installer.log", lines)]);
    // the names as this PC records them
    let root = r.env.root();
    fs::create_dir_all(root.join("Users/jdoe")).unwrap();
    let account = root.join("private/var/db/dslocal/nodes/Default/users");
    fs::create_dir_all(&account).unwrap();
    let plist = |v: &str| format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?><plist version=\"1.0\"><dict>{v}</dict></plist>");
    fs::write(account.join("jdoe.plist"), plist("<key>name</key><array><string>jdoe</string></array><key>realname</key><array><string>Jane Quimby Doe</string></array>")).unwrap();
    let prefs = root.join("Library/Preferences/SystemConfiguration");
    fs::create_dir_all(&prefs).unwrap();
    fs::write(prefs.join("preferences.plist"), plist("<key>System</key><dict><key>System</key><dict><key>ComputerName</key><string>Jane\u{2019}s Mac Pro</string></dict><key>Network</key><dict><key>HostNames</key><dict><key>LocalHostName</key><string>Janes-Mac-Pro</string></dict></dict></dict>")).unwrap();
    assert_eq!(r.ask("5-e.json")[0], Outcome::Done);
    for name in ["boot.log", "installer.log"] {
        let got = fs::read_to_string(r.out().join(name)).unwrap().to_lowercase();
        for secret in p["secrets"].as_array().unwrap() {
            let secret = secret.as_str().unwrap();
            assert!(!got.contains(&secret.to_lowercase()), "{secret} is still in {name}:\n{got}");
        }
    }
}

#[test]
fn what_developers_need_stays() {
    for line in private()["keep"].as_array().unwrap() {
        let line = line.as_str().unwrap();
        let who = anathema_update::clean::Known {
            users: vec!["anathema".into(), "al".into()],
            computers: vec!["mac".into()],
            serials: Vec::new(),
        };
        assert_eq!(anathema_update::clean::Cleaner::new(&who).unwrap().clean(line), line);
    }
}

#[test]
fn serial_numbers_are_found_in_the_registry_listing() {
    let listing = "    |   \"IOPlatformSerialNumber\" = \"C02ZX9ABCDEF\"\n  | \"Serial Number\" = \"  S4EVNF0M812345  \"\n  | \"model\" = \"Disk\"\n";
    assert_eq!(anathema_update::clean::ioreg_serials(listing), ["C02ZX9ABCDEF", "S4EVNF0M812345"]);
}
