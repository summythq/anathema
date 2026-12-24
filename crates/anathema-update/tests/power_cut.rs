//! The power goes away after any write an update or an undo makes to the boot partition, also when the drive had not yet
//! kept some of the writes since it was last told to. At each such moment the firmware must find a whole loader, and the
//! next starts must end with files of one version.
mod common;
use anathema_update::esp::EspOpener;
use anathema_update::updater::{Outcome, Updater};
use anathema_xboot::update::{mend, take_back, undo_damaged, Esp, Outcome as Loader, MAX_TRIES, PENDING, ROLLED_BACK};
use common::*;
use common::image::{start, Firmware, Image};
use fatfs::FatType::{self, Fat16, Fat32};
use std::collections::BTreeMap;

const SET: [&str; 4] = ["EFI/BOOT/BOOTX64.EFI", "anathema/xkernel", "anathema/xkc.bin", "anathema/xargs.txt"];

fn updater<'a>(env: &Env, op: &'a Opener, session: &str) -> Updater<'a> {
    let mut u = Updater::new(env.root(), key().verifying_key(), op);
    u.session = session.into();
    u
}

fn apply(env: &Env, op: &Opener) {
    let files = standard_update();
    let dir = env.staged("up");
    write_update(&dir, &manifest_json("0.2.0", Some("0.1.0"), &files), &files);
    assert_eq!(updater(env, op, "one").apply(dir.to_str().unwrap()), Outcome::Done);
}

fn set(all: &BTreeMap<String, Vec<u8>>) -> Vec<Option<Vec<u8>>> {
    SET.iter().map(|p| all.iter().find(|(k, _)| k.eq_ignore_ascii_case(p)).map(|(_, v)| v.clone())).collect()
}

/// What the drive can hold after a cut at each write of the log: all up to there, or of the writes since it last had to
/// keep everything only the newest. With what the watched files on the volume held then.
fn cuts(start: &Mem, op: &Opener, see: &mut dyn FnMut(&str, &Mem, &[Option<Vec<u8>>])) {
    let log = op.log.lock().unwrap();
    let (kept, mut open) = (start.deep_clone(), Vec::<&Write1>::new());
    let put = |m: &Mem, w: &Write1| m.data.lock().unwrap()[w.at as usize..][..w.data.len()].copy_from_slice(&w.data);
    let mut seen = 0;
    for (n, w) in log.iter().enumerate() {
        let Some(w) = w else {
            open.drain(..).for_each(|w| put(&kept, w));
            continue;
        };
        open.push(w);
        for only in [false, true] {
            let m = kept.deep_clone();
            open.iter().filter(|x| !only || std::ptr::eq(**x, w)).for_each(|x| put(&m, x));
            see(&format!("cut at {n}{}", if only { ", the writes before it lost" } else { "" }), &m, &w.files);
            seen += 1;
        }
    }
    assert!(seen > 20, "{seen}");
}

/// The files of the old version, of the new one, and none that is anything else.
fn whole_files(at: &str, m: &Mem, old: &[Option<Vec<u8>>], new: &[Option<Vec<u8>>]) {
    for (i, f) in set(&snapshot(m)).iter().enumerate() {
        assert!(*f == old[i] || *f == new[i], "{at}: {} is lost or torn", SET[i]);
    }
}

/// A new update, its undo and an update over one that was undone: no cut leaves a file missing or torn, and a system that
/// does not start any more gets the old files back from the loader.
#[test]
fn no_cut_loses_a_file() {
    [Fat16, Fat32].into_iter().for_each(no_cut_loses_a_file_on);
}

fn no_cut_loses_a_file_on(kind: FatType) {
    let (env, before) = (Env::new(), standard_fat(kind));
    let op = Opener::new(before.deep_clone());
    apply(&env, &op);
    let (old, new) = (set(&snapshot(&before)), set(&snapshot(&op.mem)));
    assert!(old != new && old.iter().chain(&new).all(|f| f.is_some()));
    cuts(&before, &op, &mut |at, m, _| {
        whole_files(at, m, &old, &new);
        // a cut before the update was noted leaves nothing to undo: the old files are in use
        let mut tries = 0;
        while Image(m.clone()).exists(PENDING) == Some(true) {
            if start(&mut Image(m.clone())) == Loader::Nothing {
                break; // the note itself was cut short: no file was touched yet
            }
            tries += 1;
            assert!(tries < 6, "{at}: still not undone");
        }
        assert_eq!(set(&snapshot(m)), old, "{at}: after the loader's undo");
    });

    assert_eq!(updater(&env, &op, "two").confirm(), Outcome::Done);
    let before = op.mem.deep_clone();
    op.log.lock().unwrap().clear();
    assert_eq!(updater(&env, &op, "two").rollback(), Outcome::Done);
    assert_eq!(set(&snapshot(&op.mem)), old);
    cuts(&before, &op, &mut |at, m, _| whole_files(at, m, &old, &new));
}

/// A start after a cut, on a Mac that comes up all the same. It must not go on with files of both versions, and what the
/// record says is installed must be what is on the boot partition.
#[test]
fn a_cut_never_leaves_files_of_two_versions() {
    let (env, before) = (Env::new(), standard_image());
    let (old_install, applied) = (env.install(), env.root().join("Library/Anathema/Updates/applied.json"));
    let mut op = Opener::new(before.deep_clone());
    op.watch = vec![env.install_path(), applied.clone()];
    let restart = |at: &str, m: &Mem, files: &[Option<Vec<u8>>], old: &[Option<Vec<u8>>], new: &[Option<Vec<u8>>]| {
        let e = Env::new();
        let updates = e.root().join("Library/Anathema/Updates");
        std::fs::create_dir_all(&updates).unwrap();
        std::fs::write(e.install_path(), files[0].as_ref().unwrap()).unwrap();
        if let Some(a) = &files[1] {
            std::fs::write(updates.join("applied.json"), a).unwrap();
        }
        let again = Opener::new(m.clone());
        start(&mut Image(m.clone()));
        let o = updater(&e, &again, "two").confirm();
        assert_ne!(o, Outcome::Failed, "{at}");
        let now = set(&snapshot(m));
        assert!(now == old || now == new, "{at}: files of two versions, and the helper says {}", if updates.join("status.json").exists() { e.status()["message"].to_string() } else { "nothing".into() });
        let says = e.install()["system"].clone();
        assert_eq!(says, if now == new { "0.2.0" } else { old_install["system"].as_str().unwrap() }, "{at}");
        assert!(!snapshot(m).keys().any(|k| k.ends_with("update-pending")), "{at}");
    };
    apply(&env, &op);
    let (old, new) = (set(&snapshot(&before)), set(&snapshot(&op.mem)));
    cuts(&before, &op, &mut |at, m, files| restart(&format!("update, {at}"), m, files, &old, &new));

    assert_eq!(updater(&env, &op, "two").confirm(), Outcome::Done);
    let before = op.mem.deep_clone();
    op.log.lock().unwrap().clear();
    assert_eq!(updater(&env, &op, "two").rollback(), Outcome::Done);
    cuts(&before, &op, &mut |at, m, files| restart(&format!("undo, {at}"), m, files, &old, &new));
}

/// The loader's own undo. The one that comes back may be from before this, and would remove and rename what it still finds
/// to do: once it is in place, nothing may be left for it.
#[test]
fn no_cut_in_the_loaders_undo_loses_a_file() {
    [Fat16, Fat32].into_iter().for_each(no_cut_in_the_loaders_undo_on);
}

fn no_cut_in_the_loaders_undo_on(kind: FatType) {
    let (env, op) = (Env::new(), Opener::new(standard_fat(kind)));
    let old = set(&snapshot(&op.mem));
    apply(&env, &op);
    let new = set(&snapshot(&op.mem));
    for n in 1..=MAX_TRIES {
        assert_eq!(start(&mut Firmware(&op)), Loader::Counted(n));
    }
    let before = op.mem.deep_clone();
    op.log.lock().unwrap().clear();
    assert_eq!(start(&mut Firmware(&op)), Loader::RolledBack);
    assert_eq!(set(&snapshot(&op.mem)), old);
    assert_eq!(start(&mut Firmware(&op)), Loader::Nothing, "a reset at every start");

    cuts(&before, &op, &mut |at, m, _| {
        let at = &format!("{kind:?}, {at}");
        whole_files(at, m, &old, &new);
        if set(&snapshot(m))[0] == old[0] {
            assert_eq!(set(&snapshot(m)), old, "{at}: the old loader is back before the other files");
            assert_eq!(Image(m.clone()).exists(PENDING), Some(false), "{at}: the old loader would go on in its own way");
            // an older helper, and the next update: no copy may share its contents with a file in use
            let later = m.deep_clone();
            for (p, _) in snapshot(&later).iter().filter(|(p, _)| p.ends_with(".prev") || **p == *ROLLED_BACK) {
                assert!(Image(later.clone()).remove(p), "{at}: {p}");
            }
            assert_eq!(set(&snapshot(&later)), old, "{at}: after its undo files were removed");
        }
        let mut starts = 0;
        while start(&mut Image(m.clone())) != Loader::Nothing {
            starts += 1;
            assert!(starts < 6, "{at}: still not undone");
        }
        assert_eq!(set(&snapshot(m)), old, "{at}: after the next starts");
        assert_eq!(updater(&Env::new(), &Opener::new(m.clone()), "two").confirm(), Outcome::Done, "{at}: nobody says it went back");
    });
}

/// The installer's spare copy of the kext collection outlives an update of the loader alone, however its undo is cut.
#[test]
fn no_cut_in_the_undo_of_a_loader_costs_the_spare_collection() {
    let (env, op) = (Env::new(), Opener::new(standard_image()));
    let mut esp = Image(op.mem.clone());
    let good = esp.read("anathema/xkc.bin").unwrap();
    assert!(esp.write("anathema/xkc.bin.prev", &good));
    assert!(esp.write("anathema/update-undo", b"version=0.1.0\nprevious=0.1.0\ntries=0\ntarget=anathema/xkc.bin\nend\n"));
    let old = set(&snapshot(&op.mem));
    let mut files = standard_update();
    files.truncate(1);
    let dir = env.staged("up");
    write_update(&dir, &manifest_json("0.2.0", Some("0.1.0"), &files), &files);
    assert_eq!(updater(&env, &op, "one").apply(dir.to_str().unwrap()), Outcome::Done);
    let new = set(&snapshot(&op.mem));
    assert!(old[0] != new[0] && old[1..] == new[1..]);
    while start(&mut Firmware(&op)) != Loader::Counted(MAX_TRIES) {}
    let before = op.mem.deep_clone();
    op.log.lock().unwrap().clear();
    assert_eq!(start(&mut Firmware(&op)), Loader::RolledBack);
    cuts(&before, &op, &mut |at, m, _| {
        whole_files(at, m, &old, &new);
        let mut esp = Image(m.clone());
        while start(&mut esp) != Loader::Nothing {}
        assert_eq!(updater(&Env::new(), &Opener::new(m.clone()), "two").confirm(), Outcome::Done, "{at}");
        assert_eq!(set(&snapshot(m)), old, "{at}");
        assert!(esp.write("anathema/xkc.bin", b"damaged"));
        assert_eq!(undo_damaged(&mut esp, |kc| kc == good, &mut String::new()), Loader::RolledBack, "{at}: the spare copy is lost");
        assert!(take_back(&mut esp, &mut String::new()), "{at}");
        assert_eq!(set(&snapshot(m)), old, "{at}: the spare copy");
    });
}

/// An unconfirmed update of the loader alone, and then the collection is found damaged: the earlier loader and the
/// installer's spare collection go back together, whenever the power fails, and never does the way back get lost.
#[test]
fn no_cut_stops_a_loader_and_the_spare_collection_from_going_back() {
    let (env, op) = (Env::new(), Opener::new(standard_image()));
    let mut esp = Image(op.mem.clone());
    let good = esp.read("anathema/xkc.bin").unwrap();
    assert!(esp.write("anathema/xkc.bin.prev", &good));
    assert!(esp.write("anathema/update-undo", b"version=0.1.0\nprevious=0.1.0\ntries=0\ntarget=anathema/xkc.bin\nend\n"));
    let old = set(&snapshot(&op.mem));
    let mut files = standard_update();
    files.truncate(1);
    let dir = env.staged("up");
    write_update(&dir, &manifest_json("0.2.0", Some("0.1.0"), &files), &files);
    assert_eq!(updater(&env, &op, "one").apply(dir.to_str().unwrap()), Outcome::Done);
    assert_eq!(start(&mut Firmware(&op)), Loader::Counted(1));
    assert!(esp.write("anathema/xkc.bin", b"damaged"));
    let new = set(&snapshot(&op.mem));
    // the loader up to the kernel: false, it stops
    let boot = |esp: &mut dyn FnMut() -> (Loader, bool)| (0..8).find_map(|_| Some(esp()).filter(|(o, _)| *o != Loader::RolledBack).map(|(_, up)| up));
    fn once(esp: &mut impl Esp, good: &[u8]) -> (Loader, bool) {
        if start(esp) == Loader::RolledBack {
            return (Loader::RolledBack, false);
        }
        if esp.read("anathema/xkc.bin").as_deref() == Some(good) {
            return (Loader::Nothing, true);
        }
        let o = undo_damaged(esp, |kc| kc == good, &mut String::new());
        (o, o == Loader::RolledBack && take_back(esp, &mut String::new()))
    }
    let before = op.mem.deep_clone();
    op.log.lock().unwrap().clear();
    assert_eq!(boot(&mut || once(&mut Firmware(&op), &good)), Some(true));
    assert_eq!(set(&snapshot(&op.mem)), old);
    cuts(&before, &op, &mut |at, m, _| {
        whole_files(at, m, &old, &new);
        assert_eq!(boot(&mut || once(&mut Image(m.clone()), &good)), Some(true), "{at}: the loader stops");
        assert_eq!(set(&snapshot(m)), old, "{at}");
        assert_eq!(updater(&Env::new(), &Opener::new(m.clone()), "two").confirm(), Outcome::Done, "{at}");
        assert_eq!(set(&snapshot(m)), old, "{at}: after the helper");
        assert!(!snapshot(m).keys().any(|k| k.contains(".prev") || k.contains("update-")), "{at}: {:?}", snapshot(m).keys());
    });
}

/// The loader went back, or an update was cut half way, and the power goes again while the helper takes care of it:
/// somebody still says so.
#[test]
fn no_second_cut_loses_the_message() {
    let (env, mut op) = (Env::new(), Opener::new(standard_image()));
    let applied = env.root().join("Library/Anathema/Updates/applied.json");
    op.watch = vec![env.install_path(), applied.clone()];
    let (before, old) = (op.mem.deep_clone(), set(&snapshot(&op.mem)));
    apply(&env, &op);
    let (new, mut half) = (set(&snapshot(&op.mem)), None);
    cuts(&before, &op, &mut |_, m, files| {
        let now = set(&snapshot(m));
        if half.is_none() && now != old && now != new {
            half = Some(m.deep_clone());
            std::fs::write(env.install_path(), files[0].as_ref().unwrap()).unwrap();
            std::fs::write(&applied, files[1].as_ref().unwrap()).unwrap();
        }
    });
    no_cut_loses_the_message(&env, Opener::new(half.unwrap()), "Installing update 0.2.0 was interrupted, so the earlier version was restored. Restart your Mac to finish.");

    let (env, op) = (Env::new(), Opener::new(standard_image()));
    apply(&env, &op);
    while start(&mut Firmware(&op)) != Loader::RolledBack {}
    no_cut_loses_the_message(&env, op, "Update 0.2.0 did not start, so Anathema went back to 0.1.0.");
}

fn no_cut_loses_the_message(env: &Env, mut op: Opener, says: &str) {
    let updates = env.root().join("Library/Anathema/Updates");
    op.watch = vec![env.install_path(), updates.join("applied.json"), updates.join("status.json")];
    op.log.lock().unwrap().clear();
    let before = op.mem.deep_clone();
    assert_eq!(updater(env, &op, "two").confirm(), Outcome::Done);
    assert!(!snapshot(&op.mem).keys().any(|k| k.ends_with(".prev") || k.contains("/update-")));
    let last = env.install();
    assert_eq!(last["system"], "0.1.0");
    cuts(&before, &op, &mut |at, m, files| {
        let e = Env::new();
        let updates = e.root().join("Library/Anathema/Updates");
        std::fs::create_dir_all(&updates).unwrap();
        for (path, f) in [e.install_path(), updates.join("applied.json"), updates.join("status.json")].iter().zip(files) {
            f.iter().for_each(|f| std::fs::write(path, f).unwrap());
        }
        updater(&e, &Opener::new(m.clone()), "three").confirm();
        assert_eq!((e.status()["message"].as_str(), e.install()), (Some(says), last.clone()), "{at}");
    });
}

/// Removing a file is several writes, its space first and its name last. After a cut the name must not stay behind for a
/// place that the next file gets; and another system's files are not ours to put right.
#[test]
fn a_removal_that_was_cut_is_finished_before_anything_is_written() {
    const GONE: [&str; 3] = ["anathema/update-pending", "anathema/a longer name than eight.log", "EFI/BOOT/BOOTX64.EFI.prev"];
    const OTHERS: &str = "EFI/BOOT/another system.efi";
    for kind in [Fat16, Fat32] {
        let mut files = vec![("anathema/xkc.bin", vec![1u8; 3000]), ("EFI/BOOT/BOOTX64.EFI", vec![2; 2000]), (OTHERS, vec![9; 1500])];
        files.extend(GONE.map(|p| (p, vec![5; 200_000])));
        let op = Opener::new(make_fat(kind, if kind == Fat16 { 16 } else { 36 }, &files.iter().map(|(p, d)| (*p, &d[..])).collect::<Vec<_>>()));
        let before = op.mem.deep_clone();
        for p in GONE.iter().chain([&OTHERS]) {
            assert!(Firmware(&op).remove(p));
        }
        let (mut taken, mut left) = (0, 0);
        cuts(&before, &op, &mut |at, m, _| {
            let at = &format!("{kind:?}, {at}");
            let mut esp = Image(m.clone());
            let there = |esp: &mut Image| [&GONE[..], &[OTHERS]].concat().iter().map(|p| esp.exists(p).unwrap()).collect::<Vec<_>>();
            let (was, mut log) = (there(&mut esp), String::new());
            let mended = mend(&mut esp, &mut log);
            let is = there(&mut esp);
            assert_eq!((was != is, was[3]), (mended, is[3]), "{at}: {log}");
            assert!(!mend(&mut esp, &mut String::new()), "{at}: a reset at every start");
            taken += usize::from(mended);
            left += usize::from(mended && is[..3].contains(&true));
            for p in GONE.iter().zip(&is).filter(|(_, is)| **is).map(|(p, _)| p) {
                assert_eq!(esp.read(p).unwrap(), vec![5; 200_000], "{at}: {p}");
            }
            // new files, and what is left of the old ones removed: no file loses its contents
            assert!(esp.write("anathema/new 1", &[7; 100_000]) && esp.write("anathema/new 2", &[8; 100_000]), "{at}");
            for p in GONE.iter().zip(&is).filter(|(_, is)| **is).map(|(p, _)| p) {
                assert!(esp.remove(p), "{at}");
            }
            assert!(esp.write("anathema/new 3", &[6; 100_000]), "{at}");
            for (p, d) in [("anathema/new 1", vec![7; 100_000]), ("anathema/new 2", vec![8; 100_000]), ("anathema/xkc.bin", vec![1; 3000]), ("EFI/BOOT/BOOTX64.EFI", vec![2; 2000])] {
                assert!(esp.read(p) == Some(d), "{at}: {p} is damaged");
            }
        });
        assert!(taken > 3 && left > 0, "{kind:?}: {taken} {left}");
    }
}

/// The second update was cut while it removed the undo files of the first. The next try writes its files into the space that
/// became free, and must not lose it to a name that was still there.
#[test]
fn an_update_goes_in_after_one_that_was_cut_in_a_removal() {
    let (env, op) = (Env::new(), Opener::new(standard_image()));
    apply(&env, &op);
    assert_eq!(updater(&env, &op, "two").confirm(), Outcome::Done);
    let mut files = standard_update();
    files.iter_mut().for_each(|f| f.data = if f.component == "loader" { fake_loader(21, 5000) } else { vec![22; f.data.len() + 900] });
    let again = |e: &Env, op: &Opener| {
        let dir = e.staged("up2");
        write_update(&dir, &manifest_json("0.3.0", Some("0.1.0"), &files), &files);
        updater(e, op, "two").apply(dir.to_str().unwrap())
    };
    let (before, first, install) = (op.mem.deep_clone(), set(&snapshot(&op.mem)), std::fs::read(env.install_path()).unwrap());
    op.log.lock().unwrap().clear();
    assert_eq!(again(&env, &op), Outcome::Done);
    let (second, mut tried) = (set(&snapshot(&op.mem)), 0);
    cuts(&before, &op, &mut |at, m, _| {
        if Image(m.clone()).exists(PENDING) == Some(true) || !mend(&mut Image(m.deep_clone()), &mut String::new()) {
            return;
        }
        tried += 1;
        let (e, op) = (Env::new(), Opener::new(m.clone()));
        std::fs::write(e.install_path(), &install).unwrap();
        assert_eq!(again(&e, &op), Outcome::Done, "{at}: {}", e.status()["message"]);
        assert_eq!(set(&snapshot(m)), second, "{at}");
        assert_eq!(updater(&e, &op, "three").confirm(), Outcome::Done, "{at}");
        assert_eq!(updater(&e, &op, "three").rollback(), Outcome::Done, "{at}: {}", e.status()["message"]);
        assert_eq!(set(&snapshot(m)), first, "{at}");
    });
    assert!(tried > 2, "{tried}");
}

/// For an installer: the last file gets its name by one write, and only a file that has no long name.
#[test]
fn a_name_is_one_write() {
    for kind in [Fat16, Fat32] {
        let files: [(&str, &[u8]); 2] = [("EFI/BOOT/BOOTX64.LDR", &[7; 3000]), ("EFI/BOOT/a longer name.ldr", &[8; 700])];
        let op = Opener::new(make_fat(kind, if kind == Fat16 { 16 } else { 36 }, &files));
        let mut fat = anathema_fat::Fat::open(op.open().unwrap()).unwrap();
        assert_eq!((fat.is_folder("efi/boot"), fat.is_folder("EFI/BOOT/BOOTX64.LDR"), fat.is_folder("EFI/no")), (Ok(true), Ok(false), Ok(false)));
        fat.name("EFI/BOOT/BOOTX64.LDR", b"BOOTX64 EFI").unwrap();
        assert!(fat.name("EFI/BOOT/a longer name.ldr", b"OTHER   EFI").is_err());
        assert_eq!(op.log.lock().unwrap().len(), 1);
        let after = snapshot(&op.mem);
        assert_eq!(after.len(), 2);
        assert_eq!((&after["efi/boot/bootx64.efi"][..], &after["efi/boot/a longer name.ldr"][..]), (files[0].1, files[1].1));
    }
}
