//! The helper and the loader agree on the ESP: the real loader check runs on the image the real helper wrote.
mod common;
use anathema_update::updater::{Outcome, Updater};
use anathema_xboot::update::{take_back, undo_damaged, Esp, Outcome as Loader};
use common::image::{start, Image};
use common::*;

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
    for n in 1..=3 {
        assert_eq!(start(&mut esp), Loader::Counted(n));
    }
    assert_eq!(start(&mut esp), Loader::RolledBack);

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

    assert_eq!(start(&mut Image(mem.clone())), Loader::Counted(1));
    assert_eq!(updater(&env, &op, "after-restart").confirm(), Outcome::Done);
    assert_eq!(env.status()["state"], "confirmed");
    assert!(!snapshot(&mem).contains_key("anathema/update-pending"));
    assert_eq!(start(&mut Image(mem.clone())), Loader::Nothing);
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
    assert_eq!(start(&mut esp), Loader::Counted(1));
    assert_eq!(updater(&env, &op, "after-restart").confirm(), Outcome::Done);
    assert_eq!(start(&mut esp), Loader::Nothing);

    let old = before["anathema/xkc.bin"].clone();
    // an earlier collection that is damaged too is no use, and then nothing changes
    let good = snapshot(&mem);
    assert_eq!(undo_damaged(&mut esp, |_| false, &mut log), Loader::Nothing);
    assert_eq!(snapshot(&mem), good);
    assert_eq!(undo_damaged(&mut esp, |kc| kc == old, &mut log), Loader::RolledBack, "{log}");
    assert!(take_back(&mut esp, &mut log), "{log}");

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
    assert!(take_back(&mut esp, &mut String::new()));
    assert_eq!(updater(&env, &op, "after").confirm(), Outcome::Done);
    assert_eq!(env.status()["message"], "A startup file was damaged, so Anathema put its spare copy back.");
    assert_eq!(env.install()["system"], v.as_str());
    assert_eq!(esp.read("anathema/xkc.bin").unwrap(), good);
}

const SPARE: &str = "anathema/xkc.bin.prev";
const RECORD: &str = "anathema/update-undo";

/// A fresh install as the installer leaves it: a spare copy of the kext collection and its record.
fn fresh() -> (Env, Mem, Vec<u8>) {
    let (env, mem) = (Env::new(), standard_image());
    let mut esp = Image(mem.clone());
    let good = esp.read("anathema/xkc.bin").unwrap();
    assert!(esp.write(SPARE, &good));
    assert!(esp.write(RECORD, b"version=0.1.0\nprevious=0.1.0\ntries=0\ntarget=anathema/xkc.bin\nend\n"));
    (env, mem, good)
}

fn apply_only(env: &Env, op: &Opener, version: &str, only: &str) {
    let mut files = standard_update();
    files.push(UpFile { name: "xkernel", target: "esp:anathema/xkernel", component: "kernel", data: vec![14u8; 900] });
    files.retain(|f| f.name == only);
    let dir = env.staged(version);
    write_update(&dir, &manifest_json(version, Some("0.1.0"), &files), &files);
    assert_eq!(updater(env, op, "before-restart").apply(dir.to_str().unwrap()), Outcome::Done, "{}", env.status());
}

fn damage(mem: &Mem, good: &[u8]) -> Loader {
    let mut esp = Image(mem.clone());
    assert!(esp.write("anathema/xkc.bin", b"damaged"));
    let o = undo_damaged(&mut esp, |kc| kc == good, &mut String::new());
    assert!(o != Loader::RolledBack || take_back(&mut esp, &mut String::new()));
    o
}

/// An update with nothing but a loader leaves the spare copy usable, and using it does not touch that update.
#[test]
fn an_update_without_a_kext_collection_keeps_the_spare_copy() {
    let (env, mem, good) = fresh();
    let op = Opener::new(mem.clone());
    apply_only(&env, &op, "0.2.0", "BOOTX64.EFI");
    assert_eq!(start(&mut Image(mem.clone())), Loader::Counted(1));
    assert_eq!(updater(&env, &op, "after-restart").confirm(), Outcome::Done);
    assert!(!snapshot(&mem).contains_key("anathema/update-pending"));
    let new_loader = snapshot(&mem)["efi/boot/bootx64.efi"].clone();

    assert_eq!(damage(&mem, &good), Loader::RolledBack);
    assert_eq!(updater(&env, &op, "after-fallback").confirm(), Outcome::Done);
    assert_eq!(env.status()["message"], "A startup file was damaged, so Anathema put its spare copy back.");
    assert_eq!(env.install()["system"], "0.2.0");
    let files = snapshot(&mem);
    assert_eq!((&files["anathema/xkc.bin"], &files["efi/boot/bootx64.efi"]), (&good, &new_loader));
    assert!(!files.contains_key(RECORD) && !files.contains_key(SPARE));
    // the update itself can still be undone
    assert_eq!(updater(&env, &op, "after-fallback").rollback(), Outcome::Done);
    assert_eq!(env.install()["system"], "0.1.0");
}

/// While that update is unconfirmed, everything goes back to before it.
#[test]
fn a_damaged_collection_during_an_unconfirmed_loader_update_undoes_both() {
    let (env, mem, good) = fresh();
    let op = Opener::new(mem.clone());
    let loader = snapshot(&mem)["efi/boot/bootx64.efi"].clone();
    apply_only(&env, &op, "0.2.0", "BOOTX64.EFI");
    assert_eq!(start(&mut Image(mem.clone())), Loader::Counted(1));
    assert_eq!(damage(&mem, &good), Loader::RolledBack);
    assert_eq!(updater(&env, &op, "after-fallback").confirm(), Outcome::Done);
    assert_eq!(env.status()["message"], "The startup files of 0.2.0 were damaged, so Anathema went back to 0.1.0.");
    assert_eq!(env.install()["system"], "0.1.0");
    let files = snapshot(&mem);
    assert_eq!((&files["anathema/xkc.bin"], &files["efi/boot/bootx64.efi"]), (&good, &loader));
    assert_eq!(files.keys().filter(|k| k.contains(".prev") || k.contains("update-")).count(), 0, "{:?}", files.keys());
}

/// Undoing such an update, by the loader or by the user, leaves the spare copy usable too.
#[test]
fn undoing_an_update_without_a_kext_collection_keeps_the_spare_copy() {
    for by_loader in [true, false] {
        let (env, mem, good) = fresh();
        let op = Opener::new(mem.clone());
        let before = snapshot(&mem);
        apply_only(&env, &op, "0.2.0", "BOOTX64.EFI");
        let mut esp = Image(mem.clone());
        if by_loader {
            for n in 1..=3 {
                assert_eq!(start(&mut esp), Loader::Counted(n));
            }
            assert_eq!(start(&mut esp), Loader::RolledBack);
            assert_eq!(updater(&env, &op, "after-fallback").confirm(), Outcome::Done);
            assert_eq!(env.status()["message"], "Update 0.2.0 did not start, so Anathema went back to 0.1.0.");
        } else {
            assert_eq!(start(&mut esp), Loader::Counted(1));
            assert_eq!(updater(&env, &op, "after-restart").confirm(), Outcome::Done);
            assert_eq!(updater(&env, &op, "after-restart").rollback(), Outcome::Done);
        }
        assert_eq!(snapshot(&mem), before, "by_loader {by_loader}");
        assert_eq!(damage(&mem, &good), Loader::RolledBack);
        assert_eq!(updater(&env, &op, "after-damage").confirm(), Outcome::Done);
        assert_eq!(env.status()["message"], "A startup file was damaged, so Anathema put its spare copy back.");
        assert_eq!(env.install()["system"], "0.1.0");
    }
}

/// The spare copy fits the installed kernel and is a copy of the installed collection: an update of either ends it.
#[test]
fn an_update_of_the_kernel_or_the_collection_ends_the_spare_copy() {
    let (env, mem, good) = fresh();
    let op = Opener::new(mem.clone());
    apply_only(&env, &op, "0.2.0", "xkernel");
    assert!(!snapshot(&mem).contains_key(RECORD));
    assert_eq!(damage(&mem, &good), Loader::Nothing);

    let (env, mem, good) = fresh();
    let op = Opener::new(mem.clone());
    apply_only(&env, &op, "0.2.0", "xkc.bin");
    assert!(!snapshot(&mem).contains_key(RECORD));
    assert_eq!(start(&mut Image(mem.clone())), Loader::Counted(1));
    assert_eq!(updater(&env, &op, "after-restart").confirm(), Outcome::Done);
    // now it is the record of that update
    assert!(String::from_utf8(snapshot(&mem)[RECORD].clone()).unwrap().starts_with("version=0.2.0\nprevious=0.1.0\n"));
    assert_eq!(damage(&mem, &good), Loader::RolledBack);
    assert_eq!(updater(&env, &op, "after-fallback").confirm(), Outcome::Done);
    assert_eq!(env.install()["system"], "0.1.0");
}
