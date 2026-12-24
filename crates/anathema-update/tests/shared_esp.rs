//! A boot partition shared with other systems: our loader is `EFI/Anathema/BOOTX64.EFI`, and whatever is at
//! `EFI/BOOT/BOOTX64.EFI` is not ours to touch unless it is our loader too.
mod common;
use anathema_update::updater::{Outcome, Updater};
use anathema_xboot::update::{check, Esp, Outcome as Loader, ROLLED_BACK};
use common::image::{start, Image};
use common::*;
use std::collections::BTreeMap;

const BOOT: &str = "efi/boot/bootx64.efi";
const BOOT_PREV: &str = "efi/boot/bootx64.efi.prev";
const OWN: &str = "efi/anathema/bootx64.efi";
const GRUB: &[u8] = b"MZ another system's fallback loader";

/// An installed system with `loaders` on it, next to Windows.
fn image(loaders: &[(&str, Vec<u8>)]) -> Mem {
    let args = format!("rd=uuid boot-uuid={UUID}\n").into_bytes();
    let mut files: Vec<(&str, &[u8])> = vec![
        ("EFI/Microsoft/Boot/bootmgfw.efi", b"windows"),
        ("anathema/xkc.bin", &[2u8; 9000]),
        ("anathema/xkernel", &[3u8; 5000]),
        ("anathema/xargs.txt", &args),
    ];
    files.extend(loaders.iter().map(|(p, d)| (*p, d.as_slice())));
    make_image(36, &files)
}

fn shared() -> Mem {
    image(&[("EFI/BOOT/BOOTX64.EFI", GRUB.to_vec()), ("EFI/Anathema/BOOTX64.EFI", fake_loader(1, 3000))])
}

fn both() -> Mem {
    image(&[("EFI/BOOT/BOOTX64.EFI", fake_loader(1, 3000)), ("EFI/Anathema/BOOTX64.EFI", fake_loader(2, 3000))])
}

fn single() -> Mem {
    image(&[("EFI/BOOT/BOOTX64.EFI", fake_loader(1, 3000))])
}

fn updater<'a>(env: &Env, op: &'a Opener) -> Updater<'a> {
    let mut u = Updater::new(env.root(), key().verifying_key(), op);
    u.session = String::new();
    u
}

fn stage(env: &Env, version: &str, files: &[UpFile]) -> String {
    let dir = env.staged(version);
    write_update(&dir, &manifest_json(version, Some("0.1.0"), files), files);
    dir.to_str().unwrap().to_string()
}

fn apply(env: &Env, op: &Opener, started: Option<&'static str>) -> Outcome {
    let mut u = updater(env, op);
    u.started_from = started;
    u.apply(&stage(env, "0.2.0", &standard_update()))
}

fn new_loader() -> Vec<u8> {
    standard_update().remove(0).data
}

/// Three starts that never reach macOS, and the one that gives up.
fn never_boots(mem: &Mem) {
    let mut esp = Image(mem.clone());
    for _ in 0..4 {
        start(&mut esp);
    }
}

fn traded(mem: &Mem) -> Vec<anathema_fat::Swap> {
    anathema_fat::swaps(&String::from_utf8(Image(mem.clone()).read(ROLLED_BACK).unwrap_or_default()).unwrap())
}

/// Everything but the counter's own traces, and what an update that was undone left for the helper to remove. A pending
/// file cut short while being written is ignored by the loader.
fn files(mem: &Mem) -> BTreeMap<String, Vec<u8>> {
    let mut s = snapshot(mem);
    traded(mem).iter().for_each(|t| drop(s.remove(&t.from.to_ascii_lowercase())));
    s.retain(|k, v| !k.ends_with(".new") && k != "anathema/update-rolled-back" && !(k == "anathema/update-pending" && !v.ends_with(b"end\n")));
    s
}

#[test]
fn the_chooser_and_its_settings_survive_update_and_rollback() {
    let env = Env::new();
    let menu = b"MZ anathema-start-menu 1".to_vec();
    let mem = image(&[
        ("EFI/BOOT/BOOTX64.EFI", menu.clone()),
        ("EFI/Anathema/menu.efi", menu),
        ("EFI/Anathema/.contentVisibility", b"Disabled".to_vec()),
        ("EFI/Anathema/BOOTX64.EFI", fake_loader(1, 3000)),
        ("anathema/start.cfg", b"default=other\nname=Windows\npart=00112233445566778899aabbccddeeff\npath=\\EFI\\Microsoft\\Boot\\bootmgfw.efi\n".to_vec()),
    ]);
    let before = snapshot(&mem);
    assert_eq!(apply(&env, &Opener::new(mem.clone()), None), Outcome::Done);
    let after = snapshot(&mem);
    assert_eq!(after[OWN], new_loader());
    never_boots(&mem);
    let restored = snapshot(&mem);
    assert_eq!(restored[OWN], before[OWN]);
    for p in [BOOT, "efi/anathema/menu.efi", "efi/anathema/.contentvisibility", "anathema/start.cfg"] {
        assert_eq!(after[p], before[p]);
        assert_eq!(restored[p], before[p]);
    }
}

#[test]
fn an_update_on_a_shared_esp_leaves_the_other_loader() {
    let env = Env::new();
    let mem = shared();
    let op = Opener::new(mem.clone());
    assert_eq!(apply(&env, &op, None), Outcome::Done);
    let after = snapshot(&mem);
    assert_eq!(after[BOOT], GRUB);
    assert_eq!(after[OWN], new_loader());
    assert!(!after.contains_key(BOOT_PREV));
    // and the next one, which clears the old undo files first
    let u = updater(&env, &op);
    assert_eq!(u.confirm(), Outcome::Done);
    assert_eq!(u.apply(&stage(&env, "0.3.0", &standard_update())), Outcome::Done);
    assert_eq!(snapshot(&mem)[BOOT], GRUB);
}

#[test]
fn fat_names_are_found_in_any_case() {
    let env = Env::new();
    let mem = image(&[("efi/boot/bootx64.efi", GRUB.to_vec()), ("efi/ANATHEMA/bootx64.efi", fake_loader(1, 3000))]);
    let op = Opener::new(mem.clone());
    assert_eq!(apply(&env, &op, None), Outcome::Done);
    assert_eq!(snapshot(&mem)[BOOT], GRUB);
    assert_eq!(snapshot(&mem)[OWN], new_loader());
}

#[test]
fn another_systems_undo_file_is_never_deleted() {
    // in every case it stays, whether or not the update goes in
    let foreign = ("EFI/BOOT/BOOTX64.EFI.prev", b"their backup".to_vec());
    for (boot, own, ok) in [
        (GRUB.to_vec(), true, true),
        (fake_loader(1, 3000), true, true),
        // ours was put over theirs by an old helper, and there is nowhere else to update
        (fake_loader(1, 3000), false, false),
    ] {
        let env = Env::new();
        let mut loaders = vec![("EFI/BOOT/BOOTX64.EFI", boot.clone()), foreign.clone()];
        if own {
            loaders.push(("EFI/Anathema/BOOTX64.EFI", fake_loader(2, 3000)));
        }
        let mem = image(&loaders);
        let before = snapshot(&mem);
        let op = Opener::new(mem.clone());
        assert_eq!(apply(&env, &op, None) == Outcome::Done, ok);
        let after = snapshot(&mem);
        assert_eq!(after[BOOT_PREV], foreign.1);
        assert_eq!(after[BOOT], boot);
        if !ok {
            assert_eq!(after, before);
            assert!(env.status()["message"].as_str().unwrap().contains("would delete it"));
        }
    }
}

#[test]
fn without_our_loader_the_update_is_refused_and_nothing_changes() {
    for loaders in [
        vec![("EFI/BOOT/BOOTX64.EFI", GRUB.to_vec())],
        vec![("EFI/BOOT/BOOTX64.EFI", GRUB.to_vec()), ("EFI/Anathema/BOOTX64.EFI", b"broken".to_vec())],
    ] {
        let env = Env::new();
        let mem = image(&loaders);
        let before = snapshot(&mem);
        let op = Opener::new(mem.clone());
        assert_eq!(apply(&env, &op, None), Outcome::Failed);
        assert_eq!(snapshot(&mem), before);
        assert_eq!(op.writes.load(std::sync::atomic::Ordering::SeqCst), 0);
        assert!(env.status()["message"].as_str().unwrap().contains("belongs to another system"));
        assert_eq!(env.install()["system"], "0.1.0");
    }
}

#[test]
fn an_update_without_a_loader_does_not_care() {
    let env = Env::new();
    let mem = image(&[("EFI/BOOT/BOOTX64.EFI", GRUB.to_vec())]);
    let op = Opener::new(mem.clone());
    let files = vec![standard_update().remove(1)];
    assert_eq!(updater(&env, &op).apply(&stage(&env, "0.2.0", &files)), Outcome::Done);
    assert_eq!(snapshot(&mem)[BOOT], GRUB);
}

#[test]
fn with_ours_in_both_places_the_one_that_started_is_updated() {
    for (started, boot, own) in [
        (Some("EFI/BOOT/BOOTX64.EFI"), true, false),
        (Some("EFI/Anathema/BOOTX64.EFI"), false, true),
        (None, true, true),
    ] {
        let env = Env::new();
        let mem = both();
        let before = snapshot(&mem);
        let op = Opener::new(mem.clone());
        assert_eq!(apply(&env, &op, started), Outcome::Done);
        let after = snapshot(&mem);
        assert_eq!(after[BOOT], if boot { new_loader() } else { before[BOOT].clone() }, "{started:?}");
        assert_eq!(after[OWN], if own { new_loader() } else { before[OWN].clone() }, "{started:?}");
        assert_eq!(updater(&env, &op).rollback(), Outcome::Done);
        assert_eq!(files(&mem), before, "{started:?}");
    }
}

#[test]
fn the_start_place_counts_only_if_ours_is_there() {
    let env = Env::new();
    let mem = shared();
    let op = Opener::new(mem.clone());
    assert_eq!(apply(&env, &op, Some("EFI/BOOT/BOOTX64.EFI")), Outcome::Done);
    assert_eq!(snapshot(&mem)[BOOT], GRUB);
    assert_eq!(snapshot(&mem)[OWN], new_loader());
}

#[test]
fn a_loader_we_could_not_recognise_later_is_not_installed() {
    let mut old = new_loader();
    let at = old.windows(2).position(|w| w == b": ").unwrap() + 2;
    old[at] = b'x'; // still ours, but from before two places
    for (mem, data, ok) in [(single(), b"MZ junk".to_vec(), false), (shared(), old.clone(), false), (single(), old.clone(), true)] {
        let env = Env::new();
        let before = snapshot(&mem);
        let op = Opener::new(mem.clone());
        let files = vec![UpFile { name: "BOOTX64.EFI", target: "esp:EFI/BOOT/BOOTX64.EFI", component: "loader", data }];
        assert_eq!(updater(&env, &op).apply(&stage(&env, "0.2.0", &files)) == Outcome::Done, ok);
        if !ok {
            assert_eq!(snapshot(&mem), before);
        }
    }
}

#[test]
fn both_rollbacks_restore_every_layout() {
    for mem in [single(), shared(), both()] {
        let before = snapshot(&mem);
        for by_loader in [true, false] {
            let env = Env::new();
            let mem = mem.deep_clone();
            let op = Opener::new(mem.clone());
            assert_eq!(apply(&env, &op, None), Outcome::Done);
            if by_loader {
                never_boots(&mem);
                assert_eq!(updater(&env, &op).confirm(), Outcome::Done);
                assert_eq!(env.status()["state"], "rolled-back");
            } else {
                assert_eq!(updater(&env, &op).rollback(), Outcome::Done);
            }
            assert_eq!(files(&mem), before);
        }
    }
}

#[test]
fn a_rollback_leaves_a_loader_installed_since_by_another_system() {
    let env = Env::new();
    let mem = single();
    let op = Opener::new(mem.clone());
    assert_eq!(apply(&env, &op, None), Outcome::Done);
    assert!(Image(mem.clone()).write("EFI/BOOT/BOOTX64.EFI", GRUB));
    assert_eq!(updater(&env, &op).rollback(), Outcome::Done);
    let after = snapshot(&mem);
    assert_eq!(after[BOOT], GRUB);
    assert!(after.contains_key(BOOT_PREV));
    assert_eq!(after["anathema/xkc.bin"], vec![2u8; 9000]);
}

/// The power goes at every write of an update, then the machine never reaches macOS.
#[test]
fn a_cut_update_is_undone_in_every_layout() {
    for (name, mem0) in [("single", single()), ("shared", shared()), ("both", both())] {
        let before = snapshot(&mem0);
        let mut n = 0;
        loop {
            let env = Env::new();
            let mem = mem0.deep_clone();
            let mut op = Opener::new(mem.clone());
            op.fail_from = Some(n);
            let done = apply(&env, &op, None) == Outcome::Done;
            if name == "shared" {
                assert_eq!(snapshot(&mem)[BOOT], GRUB, "{name} cut at {n}");
            }
            never_boots(&mem);
            assert_eq!(files(&mem), before, "{name} cut at {n}");
            if done {
                break;
            }
            n += 1;
        }
        assert!(n > 10);
    }
}

/// An undo from macOS cut at every write can be run again.
#[test]
fn a_cut_undo_can_be_run_again_on_a_shared_esp() {
    for mem0 in [shared(), both()] {
        let before = snapshot(&mem0);
        let mut n = 0;
        loop {
            let env = Env::new();
            let mem = mem0.deep_clone();
            let mut op = Opener::new(mem.clone());
            assert_eq!(apply(&env, &op, None), Outcome::Done);
            assert_eq!(updater(&env, &op).confirm(), Outcome::Done);
            op.fail_from = Some(op.writes.load(std::sync::atomic::Ordering::SeqCst) + n);
            let done = updater(&env, &op).rollback() == Outcome::Done;
            op.fail_from = None;
            if !done {
                assert_eq!(updater(&env, &op).rollback(), Outcome::Done, "cut at {n}");
            }
            assert_eq!(files(&mem), before, "cut at {n}");
            if done {
                break;
            }
            n += 1;
        }
    }
}

/// A kext collection with a place for the list of system programs (tools/m27/kext/AnathemaAMFI/build.sh) holding `list`.
fn collection(fill: u8, list: &[u8]) -> Vec<u8> {
    let mut b = vec![fill; 3000];
    b.extend(b"AnathemaTCSlot1\0");
    b.extend(1024u32.to_le_bytes());
    b.extend((list.len() as u32).to_le_bytes());
    b.extend(list);
    b.resize(3000 + 24 + 1024, 0);
    b.extend(vec![fill; 2000]);
    b
}

fn trust_list() -> Vec<u8> {
    let mut b = [&b"ANTC"[..], &1u32.to_le_bytes(), &[7; 16], &1u32.to_le_bytes(), &[0; 4], &[9; 22]].concat();
    let sum = <sha2::Sha256 as sha2::Digest>::digest(&b);
    b.extend(sum);
    b
}

/// The installed list goes into the new collection and the loader only where it is ours, in one update. With our loader
/// in both places there are more targets than files, so each target has to be checked against its own file.
#[test]
fn the_trust_list_is_carried_in_every_layout() {
    for (name, mem) in [("shared", shared()), ("both", both()), ("single", single())] {
        let old = collection(2, &trust_list());
        assert!(Image(mem.clone()).write("anathema/xkc.bin", &old));
        let before = snapshot(&mem);
        let (env, op) = (Env::new(), Opener::new(mem.clone()));
        let mut up = standard_update();
        up.iter_mut().find(|f| f.name == "xkc.bin").unwrap().data = collection(9, &[]);
        assert_eq!(updater(&env, &op).apply(&stage(&env, "0.2.0", &up)), Outcome::Done, "{name}: {}", env.status());
        let after = snapshot(&mem);
        assert_eq!(after["anathema/xkc.bin"], collection(9, &trust_list()), "{name}: the new collection with this Mac's list");
        assert_eq!(after["anathema/xkc.bin.prev"], old, "{name}");
        if name == "shared" {
            assert_eq!(after[BOOT], GRUB);
            assert!(!after.contains_key(BOOT_PREV));
        } else {
            assert_eq!(after[BOOT], new_loader(), "{name}");
        }
        if name != "single" {
            assert_eq!(after[OWN], new_loader(), "{name}");
        }
        never_boots(&mem);
        let back = files(&mem);
        for f in ["anathema/xkc.bin", BOOT, OWN] {
            assert_eq!(back.get(f), before.get(f), "{name}: {f} after the loader's rollback");
        }
    }
}

#[test]
fn a_list_that_cannot_be_carried_changes_nothing_on_a_shared_esp() {
    let mem = shared();
    assert!(Image(mem.clone()).write("anathema/xkc.bin", &collection(2, &trust_list())));
    let before = snapshot(&mem);
    let (env, op) = (Env::new(), Opener::new(mem.clone()));
    // the standard update's collection has no place for a list
    assert_eq!(updater(&env, &op).apply(&stage(&env, "0.2.0", &standard_update())), Outcome::Failed);
    assert!(env.status()["message"].as_str().unwrap().contains("list of system programs"));
    assert_eq!(snapshot(&mem), before);
}

/// The power goes when one of the two loaders is back, and that one starts this Mac: the helper brings back the other.
#[test]
fn a_way_back_cut_between_two_loaders_is_finished_in_macos() {
    let (env, mem) = (Env::new(), both());
    let before = snapshot(&mem);
    let op = Opener::new(mem.clone());
    assert_eq!(apply(&env, &op, None), Outcome::Done);
    let mut esp = Image(mem.clone());
    while check(&mut esp, &mut String::new()) != Loader::RolledBack {}
    let swaps = traded(&mem);
    let (last, first) = swaps.split_last().unwrap();
    for s in first {
        assert_eq!(anathema_fat::Fat::open(mem.clone()).unwrap().finish(s, &mut || Ok(())), Ok(true));
    }
    assert!(last.path.ends_with(".EFI"));
    assert_ne!(files(&mem), before);
    assert_eq!(updater(&env, &op).confirm(), Outcome::Done);
    assert_eq!(snapshot(&mem), before);
}
