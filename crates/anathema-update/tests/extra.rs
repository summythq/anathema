//! The helper's side of the added drivers, and with the loader's: the whole cycle on a FAT image, and what a system
//! update does to such an install.
mod common;
use anathema_update::updater::{Outcome, Updater};
use anathema_xboot::drivers::{choose, Phase, State, PLAIN, STATE};
use anathema_xboot::update::{check, Esp, Outcome as Loader};
use common::*;
use std::cell::Cell;
use std::io::{Read, Write};
use std::time::Duration;

struct Image(Mem);

impl Image {
    fn fs(&self) -> fatfs::FileSystem<Mem> {
        fatfs::FileSystem::new(self.0.clone(), fatfs::FsOptions::new()).unwrap()
    }
}

impl Esp for Image {
    fn read(&mut self, p: &str) -> Option<Vec<u8>> {
        let fs = self.fs();
        let mut f = fs.root_dir().open_file(p).ok()?;
        let mut out = Vec::new();
        f.read_to_end(&mut out).ok()?;
        Some(out)
    }
    fn exists(&mut self, p: &str) -> Option<bool> {
        Some(self.fs().root_dir().open_file(p).is_ok())
    }
    fn write(&mut self, p: &str, data: &[u8]) -> bool {
        let fs = self.fs();
        let Ok(mut f) = fs.root_dir().create_file(p) else { return false };
        f.truncate().is_ok() && f.write_all(data).is_ok()
    }
    fn remove(&mut self, p: &str) -> bool {
        self.fs().root_dir().remove(p).is_ok()
    }
    fn rename(&mut self, from: &str, to: &str) -> bool {
        let fs = self.fs();
        let root = fs.root_dir();
        root.rename(from, &root, to).is_ok()
    }
}

/// An install with added drivers, as the installer leaves it.
fn install(phase: Phase) -> Mem {
    let mem = standard_image();
    let mut esp = Image(mem.clone());
    assert!(esp.write(PLAIN, &[3u8; 7000]));
    let ids = vec!["net.summyt.anathema.rge".to_string()];
    assert!(esp.write(STATE, State { phase, tries: 0, ids }.text().as_bytes()));
    mem
}

fn updater<'a>(env: &Env, op: &'a Opener, args: &str, user: &'a dyn Fn() -> Option<u32>) -> Updater<'a> {
    let mut u = Updater::new(env.root(), key().verifying_key(), op);
    u.boot_args = args.into();
    u.console_user = user;
    u.settle = Duration::from_millis(5);
    u.poll = Duration::from_millis(1);
    u
}

fn state(mem: &Mem) -> State {
    State::parse(&Image(mem.clone()).read(STATE).unwrap()).unwrap()
}

#[test]
fn confirmed_only_after_somebody_stayed_logged_in() {
    let env = Env::new();
    let mem = install(Phase::Trying);
    assert!(choose(&mut Image(mem.clone()), false).extra);
    let op = Opener::new(mem.clone());
    // the login window for a while, a login that does not last, then one that does
    let polls = Cell::new(0);
    let user = || {
        polls.set(polls.get() + 1);
        assert_eq!(state(&mem).phase, Phase::Trying, "not confirmed early");
        match polls.get() {
            ..=10 | 14 => None,
            _ => Some(501),
        }
    };
    let u = updater(&env, &op, "-v anxdrivers=1 serial=3", &user);
    assert_eq!(u.confirm_drivers(), Outcome::Done);
    assert_eq!(polls.get(), 14 + 5);
    assert_eq!(state(&mem).phase, Phase::Confirmed);
    assert_eq!(state(&mem).ids, ["net.summyt.anathema.rge"]);
    assert!(choose(&mut Image(mem.clone()), false).extra);
}

#[test]
fn a_start_without_the_drivers_confirms_nothing() {
    for (phase, args) in [(Phase::Trying, "-v serial=3"), (Phase::Trying, "anxdrivers=10"), (Phase::BackedOut, "anxdrivers=1"), (Phase::Confirmed, "anxdrivers=1")] {
        let env = Env::new();
        let mem = install(phase);
        let before = snapshot(&mem);
        let op = Opener::new(mem.clone());
        let user = || Some(501);
        assert_eq!(updater(&env, &op, args, &user).confirm_drivers(), Outcome::Nothing, "{phase:?} {args}");
        assert_eq!(snapshot(&mem), before);
    }
    // an ordinary install
    let env = Env::new();
    let op = Opener::new(standard_image());
    let user = || Some(501);
    assert_eq!(updater(&env, &op, "anxdrivers=1", &user).confirm_drivers(), Outcome::Nothing);
}

#[test]
fn a_request_ends_the_wait_and_the_queue_runs_the_wait_after_its_jobs() {
    let env = Env::new();
    let mem = install(Phase::Trying);
    let op = Opener::new(mem.clone());
    let dir = env.root().join("Library/Anathema/Updates/requests");
    std::fs::create_dir_all(&dir).unwrap();
    let user = || {
        std::fs::write(dir.join("later.json"), b"{}").unwrap();
        None
    };
    assert_eq!(updater(&env, &op, "anxdrivers=1", &user).confirm_drivers(), Outcome::Nothing);
    assert_eq!(state(&mem).phase, Phase::Trying);
    std::fs::remove_file(dir.join("later.json")).unwrap();
    // nothing queued: the ordinary confirm, then this one
    let user = || Some(501);
    assert_eq!(updater(&env, &op, "anxdrivers=1", &user).process_queue(), [Outcome::Nothing, Outcome::Done]);
    assert_eq!(state(&mem).phase, Phase::Confirmed);
}

/// A system update replaces xkc.bin with a collection without the trailer, so the loader just starts it. Neither the
/// backed out drivers come back nor is the plain collection touched, also when the update itself is undone.
#[test]
fn a_system_update_keeps_the_plain_collection_and_brings_no_driver_back() {
    for undone in [false, true] {
        let env = Env::new();
        let mem = install(Phase::BackedOut);
        let before = snapshot(&mem);
        let op = Opener::new(mem.clone());
        let files = standard_update();
        let dir = env.staged("0.2.0");
        write_update(&dir, &manifest_json("0.2.0", Some("0.1.0"), &files), &files);
        let user = || Some(501);
        let mut u = updater(&env, &op, "", &user);
        u.session = "before-restart".into();
        assert_eq!(u.apply(dir.to_str().unwrap()), Outcome::Done);
        if undone {
            let mut log = String::new();
            for _ in 0..3 {
                check(&mut Image(mem.clone()), &mut log);
            }
            assert_eq!(check(&mut Image(mem.clone()), &mut log), Loader::RolledBack);
        }
        let after = snapshot(&mem);
        for f in [PLAIN, STATE] {
            assert_eq!(after[f], before[f], "{f}");
        }
        assert_eq!(after["anathema/xkc.bin"] == before["anathema/xkc.bin"], undone);
        // the record still says backed out, whatever is in xkc.bin now
        assert!(!choose(&mut Image(mem.clone()), false).extra);
        // the next start after it says that the drivers went, and keeps that where a report finds it
        u.session = "after-restart".into();
        assert_eq!(u.confirm(), Outcome::Done);
        let record = String::from_utf8(Image(mem.clone()).read(STATE).unwrap()).unwrap();
        let log = std::fs::read_to_string(env.root().join("Library/Logs/Anathema/updater.log")).unwrap();
        assert_eq!(record.contains("dropped=0.2.0\n"), !undone, "{record}");
        assert_eq!(log.contains("does not include the added drivers: net.summyt.anathema.rge"), !undone, "{log}");
        assert_eq!(state(&mem).phase, Phase::BackedOut);
    }
}

/// An update cannot name the files that keep the way back.
#[test]
fn no_update_targets_the_plain_collection_or_the_record() {
    use anathema_update::manifest::esp_path;
    for name in ["xkc-plain.bin", "XKC-Plain.bin", "drivers-state", "no-extra-drivers"] {
        assert!(esp_path(&format!("esp:anathema/{name}")).is_err(), "{name}");
    }
}
