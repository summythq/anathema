//! The helper and the loader agree on the ESP: the real loader check runs on the image the real helper wrote.
mod common;
use anathema_update::updater::{Outcome, Updater};
use anathema_xboot::update::{check, undo_damaged, Esp, Outcome as Loader};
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

/// Months after a good update the kext collection turns out damaged: the loader goes back to the set from before it.
#[test]
fn a_damaged_kext_collection_goes_back_to_the_files_before_the_last_update() {
    let env = Env::new();
    let mem = standard_image();
    let before = snapshot(&mem);
    let op = Opener::new(mem.clone());
    apply(&env, &op, "0.2.0");
    let mut esp = Image(mem.clone());
    let mut log = String::new();
    assert_eq!(check(&mut esp, &mut log), Loader::Counted(1));
    assert_eq!(updater(&env, &op, "after-restart").confirm(), Outcome::Done);
    assert_eq!(check(&mut esp, &mut log), Loader::Nothing);

    let old = before["anathema/xkc.bin"].clone();
    // an earlier collection that is damaged too is no use, and then nothing changes
    let good = snapshot(&mem);
    assert_eq!(undo_damaged(&mut esp, |_| false, &mut log), Loader::Nothing);
    assert_eq!(snapshot(&mem), good);
    assert_eq!(undo_damaged(&mut esp, |kc| kc == old, &mut log), Loader::RolledBack, "{log}");

    let u = updater(&env, &op, "after-fallback");
    assert_eq!(u.confirm(), Outcome::Done);
    assert_eq!(env.status()["message"], "The startup files of 0.2.0 were damaged, so Anathema went back to 0.1.0.");
    assert_eq!(env.install()["system"], "0.1.0");
    assert_eq!(snapshot(&mem), before);
}

/// The installer's spare copy: the version stays, and the message does not call it an earlier one.
#[test]
fn the_spare_copy_of_a_fresh_install_is_not_an_earlier_version() {
    let env = Env::new();
    let mem = standard_image();
    let op = Opener::new(mem.clone());
    let v = env.install()["system"].as_str().unwrap().to_string();
    let mut esp = Image(mem.clone());
    let good = esp.read("anathema/xkc.bin").unwrap();
    assert!(esp.write("anathema/xkc.bin.prev", &good) && esp.write("anathema/xkc.bin", b"damaged"));
    assert!(esp.write("anathema/update-undo", format!("version={v}\nprevious={v}\ntries=0\ntarget=anathema/xkc.bin\nend\n").as_bytes()));
    assert_eq!(undo_damaged(&mut esp, |kc| kc == good, &mut String::new()), Loader::RolledBack);
    assert_eq!(updater(&env, &op, "after").confirm(), Outcome::Done);
    assert_eq!(env.status()["message"], "A startup file was damaged, so Anathema put its spare copy back.");
    assert_eq!(env.install()["system"], v.as_str());
    assert_eq!(esp.read("anathema/xkc.bin").unwrap(), good);
}
