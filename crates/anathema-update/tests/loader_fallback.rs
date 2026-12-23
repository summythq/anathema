//! The helper and the loader agree on the ESP: the real loader check runs on the image the real helper wrote.
mod common;
use anathema_update::updater::{Outcome, Updater};
use anathema_xboot::update::{check, Esp, Outcome as Loader};
use common::*;
use std::io::{Read, Write};

/// The loader's view of the test image.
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

fn updater<'a>(env: &Env, op: &'a Opener, session: &str) -> Updater<'a> {
    let mut u = Updater::new(env.root(), key().verifying_key(), op);
    u.session = session.into();
    u
}

fn apply(env: &Env, op: &Opener, version: &str) {
    let files = standard_update();
    let dir = env.staged(version);
    write_update(&dir, &manifest_json(version, Some("0.1.0"), &files), &files);
    assert_eq!(updater(env, op, "before-restart").apply(dir.to_str().unwrap()), Outcome::Done);
}

#[test]
fn an_update_that_never_boots_is_undone_and_reported() {
    let env = Env::new();
    let mem = standard_image();
    let before = snapshot(&mem);
    let op = Opener::new(mem.clone());
    apply(&env, &op, "0.2.0");

    let mut esp = Image(mem.clone());
    let mut log = String::new();
    for n in 1..=3 {
        assert_eq!(check(&mut esp, &mut log), Loader::Counted(n), "{log}");
    }
    assert_eq!(check(&mut esp, &mut log), Loader::RolledBack, "{log}");

    let u = updater(&env, &op, "after-fallback");
    assert_eq!(u.confirm(), Outcome::Done);
    let st = env.status();
    assert_eq!(st["state"], "rolled-back");
    assert_eq!(st["message"], "Update 0.2.0 did not start, so Anathema went back to 0.1.0.");
    assert_eq!(env.install()["system"], "0.1.0");
    assert!(env.install()["previous"].is_null());
    assert_eq!(snapshot(&mem), before);
    // and there is nothing left to undo
    assert_eq!(u.confirm(), Outcome::Nothing);
    assert_eq!(u.rollback(), Outcome::Failed);
}

#[test]
fn only_a_restart_confirms_an_update() {
    let env = Env::new();
    let mem = standard_image();
    let op = Opener::new(mem.clone());
    apply(&env, &op, "0.2.0");

    // launchd can start the helper again before the restart: that proves nothing
    assert_eq!(updater(&env, &op, "before-restart").confirm(), Outcome::Nothing);
    assert!(snapshot(&mem).contains_key("anathema/update-pending"));

    assert_eq!(check(&mut Image(mem.clone()), &mut String::new()), Loader::Counted(1));
    assert_eq!(updater(&env, &op, "after-restart").confirm(), Outcome::Done);
    assert_eq!(env.status()["state"], "confirmed");
    assert!(!snapshot(&mem).contains_key("anathema/update-pending"));
    assert_eq!(check(&mut Image(mem.clone()), &mut String::new()), Loader::Nothing);
}

/// The power goes after any one write of an installation, and the PC starts again: what runs is wholly the old system or
/// wholly the new one, the record says which, and Undo gives back the files from before.
#[test]
fn a_power_cut_at_any_write_leaves_one_whole_version() {
    let files = standard_update();
    let original = snapshot(&standard_image());
    let is_new = |s: &std::collections::BTreeMap<String, Vec<u8>>| files.iter().all(|f| s.get(&f.target.strip_prefix("esp:").unwrap().to_ascii_lowercase()) == Some(&f.data));
    let total = {
        let (env, op) = (Env::new(), Opener::new(standard_image()));
        apply(&env, &op, "0.2.0");
        op.writes.load(std::sync::atomic::Ordering::SeqCst)
    };
    let (mut old, mut new, mut interrupted) = (0, 0, 0);
    for cut in 0..total {
        let env = Env::new();
        let mem = standard_image();
        let dir = env.staged("0.2.0");
        write_update(&dir, &manifest_json("0.2.0", Some("0.1.0"), &files), &files);
        let mut op = Opener::new(mem.clone());
        op.fail_from = Some(cut);
        // the error path that puts things right needs the drive, which is gone too; its part outside the ESP is undone here
        let _ = updater(&env, &op, "before").apply(dir.to_str().unwrap());
        let targets: Vec<&str> = files.iter().map(|f| f.target.strip_prefix("esp:").unwrap()).collect();
        let comps: Vec<&str> = files.iter().map(|f| f.component).collect();
        let applied = env.root().join("Library/Anathema/Updates/applied.json");
        std::fs::create_dir_all(applied.parent().unwrap()).unwrap();
        std::fs::write(&applied, serde_json::to_vec(&serde_json::json!({"version": "0.2.0", "previous": "0.1.0", "targets": targets, "components": comps})).unwrap()).unwrap();

        // the FAT may have been cut in the middle of its own bookkeeping: that is not what this is about
        let Ok(loader) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| check(&mut Image(mem.clone()), &mut String::new()))) else { continue };
        let pending = loader == Loader::Counted(1);
        let op = Opener::new(mem.clone());
        let u = updater(&env, &op, "after");
        u.confirm();
        if env.status()["message"].as_str().unwrap_or("").contains("interrupted") {
            interrupted += 1;
        }
        let now = snapshot(&mem);
        match env.install()["system"].as_str().unwrap() {
            "0.1.0" => {
                old += 1;
                assert!(original.iter().all(|(k, v)| now.get(k) == Some(v)), "cut {cut}: the record says 0.1.0, the files are not all old");
            }
            "0.2.0" => {
                new += 1;
                assert!(is_new(&now), "cut {cut}: the record says 0.2.0, the files are not all new");
                assert_eq!(u.rollback(), Outcome::Done, "cut {cut}");
                let back = snapshot(&mem);
                assert!(original.iter().all(|(k, v)| back.get(k) == Some(v)), "cut {cut}: undo did not give back the old files");
                assert_eq!(env.install()["system"], "0.1.0");
            }
            v => panic!("cut {cut}: {v}"),
        }
        assert!(!snapshot(&mem).contains_key("anathema/update-pending"), "cut {cut}, pending {pending}");
        assert_eq!(u.confirm(), Outcome::Nothing, "cut {cut}");
    }
    assert!(old > 100 && new > 0 && interrupted > 5, "{old} old, {new} new, {interrupted} interrupted of {total}");
}

/// The queue asks for a steady login window before it calls an update good, and goes back to the requests when one
/// comes in meanwhile.
#[test]
fn an_update_is_not_good_before_the_login_window_is_steady() {
    let env = Env::new();
    let mem = standard_image();
    let op = Opener::new(mem.clone());
    apply(&env, &op, "0.2.0");
    assert_eq!(check(&mut Image(mem.clone()), &mut String::new()), Loader::Counted(1));
    let pending = || snapshot(&mem).contains_key("anathema/update-pending");
    let asked = std::cell::Cell::new(0);
    let settled = || {
        asked.set(asked.get() + 1);
        assert!(pending(), "still unconfirmed while it waits");
        asked.get() == 2
    };
    let mut u = updater(&env, &op, "after");
    u.settled = &settled;
    assert_eq!(u.process_queue(), [Outcome::Done]);
    assert_eq!(asked.get(), 2);
    assert!(!pending());
    // nothing to confirm: nothing to wait for
    assert_eq!(u.process_queue(), [Outcome::Nothing]);
    assert_eq!(asked.get(), 2);
}
