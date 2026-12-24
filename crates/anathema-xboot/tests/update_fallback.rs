use anathema_xboot::update::{
    check, is_ours, knows_two_places, place_of, recount, started_from, undo_damaged, with_started_arg, Esp, Outcome, LOADER, OWN_LOADER,
    PENDING, ROLLED_BACK, TWO_PLACES, UNDO,
};
use std::collections::BTreeMap;

#[derive(Default)]
struct Mem {
    files: BTreeMap<String, Vec<u8>>,
    read_only: bool,
    /// writes, removes and renames left before the "power" goes; None = never
    fuel: Option<u32>,
    unreadable: Option<String>,
}

impl Mem {
    fn burn(&mut self) -> bool {
        if self.read_only {
            return false;
        }
        match &mut self.fuel {
            Some(0) => false,
            Some(n) => {
                *n -= 1;
                true
            }
            None => true,
        }
    }
    fn get(&self, p: &str) -> Option<&[u8]> {
        self.files.get(p).map(Vec::as_slice)
    }
}

impl Esp for Mem {
    fn read(&mut self, p: &str) -> Option<Vec<u8>> {
        if self.unreadable.as_deref() == Some(p) {
            return None;
        }
        self.files.get(p).cloned()
    }
    fn exists(&mut self, p: &str) -> Option<bool> {
        Some(self.files.contains_key(p))
    }
    fn write(&mut self, p: &str, data: &[u8]) -> bool {
        self.burn() && {
            self.files.insert(p.into(), data.to_vec());
            true
        }
    }
    fn remove(&mut self, p: &str) -> bool {
        self.burn() && self.files.remove(p).is_some()
    }
    fn rename(&mut self, from: &str, to: &str) -> bool {
        if !self.files.contains_key(from) || self.files.contains_key(to) || !self.burn() {
            return false;
        }
        let d = self.files.remove(from).unwrap();
        self.files.insert(to.into(), d);
        true
    }
}

fn pending(tries: u32, targets: &[&str]) -> Vec<u8> {
    let mut s = format!("version=0.2.0\nprevious=0.1.0\ntries={tries}\nsession=abc\n");
    for t in targets {
        s += &format!("target={t}\n");
    }
    (s + "end\n").into_bytes()
}

const T: [&str; 3] = ["EFI/BOOT/BOOTX64.EFI", "anathema/xkc.bin", "anathema/xnew.bin"];

/// Enough of a loader to be recognised as ours.
fn ours(tag: &str) -> Vec<u8> {
    let mut v = b"MZ".to_vec();
    v.extend(TWO_PLACES.as_bytes());
    v.extend("\\anathema\\xkernel".encode_utf16().flat_map(u16::to_le_bytes));
    v.extend(tag.as_bytes());
    v
}

/// An ESP right after an update: two replaced files with .prev, one new file with a marker.
fn updated(tries: u32) -> Mem {
    let mut m = Mem::default();
    for (p, d) in [
        (T[1], "kc-new"),
        ("anathema/xkc.bin.prev", "kc-old"),
        (T[2], "added"),
        ("anathema/xnew.bin.prev-absent", ""),
        ("anathema/xargs.txt", "args"),
    ] {
        m.files.insert(p.into(), d.into());
    }
    m.files.insert(T[0].into(), ours("boot-new"));
    m.files.insert("EFI/BOOT/BOOTX64.EFI.prev".into(), ours("boot-old"));
    m.files.insert(PENDING.into(), pending(tries, &T));
    m
}

fn run(m: &mut Mem) -> Outcome {
    check(m, &mut String::new())
}

fn assert_old(m: &Mem) {
    assert_eq!(m.get(T[0]), Some(&ours("boot-old")[..]));
    assert_eq!(m.get(T[1]), Some(&b"kc-old"[..]));
    assert_eq!(m.get(T[2]), None);
    assert_eq!(m.get("anathema/xnew.bin.prev-absent"), None);
    assert_eq!(m.get("anathema/xargs.txt"), Some(&b"args"[..]));
    assert_eq!(m.get(PENDING), None);
    assert_eq!(m.get(ROLLED_BACK), Some(&b"version=0.2.0\nprevious=0.1.0\n"[..]));
}

#[test]
fn no_update_pending_touches_nothing() {
    let mut m = Mem::default();
    m.files.insert("anathema/xkernel".into(), b"k".to_vec());
    let before = m.files.clone();
    assert_eq!(run(&mut m), Outcome::Nothing);
    assert_eq!(m.files, before);
}

#[test]
fn three_tries_then_the_old_files_come_back() {
    let mut m = updated(0);
    for n in 1..=3 {
        assert_eq!(run(&mut m), Outcome::Counted(n));
        assert_eq!(m.get(T[1]), Some(&b"kc-new"[..]));
    }
    assert_eq!(run(&mut m), Outcome::RolledBack);
    assert_old(&m);
    assert_eq!(run(&mut m), Outcome::Nothing);
}

// what the loader does around the question about copied drives: the start counts only if it goes on
#[test]
fn starts_that_stop_at_a_question_do_not_undo_the_update() {
    let mut m = updated(0);
    for _ in 0..10 {
        assert_eq!(run(&mut m), Outcome::Counted(1));
        let back = recount(m.get(PENDING).unwrap(), 0).unwrap();
        assert_eq!(back.as_bytes(), pending(0, &T));
        m.files.insert(PENDING.into(), back.into_bytes());
    }
    for n in 1..=3 {
        assert_eq!(run(&mut m), Outcome::Counted(n));
        // stopped, then gone on with C: it counts after all
        let back = recount(m.get(PENDING).unwrap(), n - 1).unwrap();
        let on = recount(back.as_bytes(), n).unwrap();
        assert_eq!(on.as_bytes(), pending(n, &T));
        m.files.insert(PENDING.into(), on.into_bytes());
    }
    assert_eq!(run(&mut m), Outcome::RolledBack);
    assert_old(&m);
    let full = pending(1, &T);
    assert_eq!(recount(&full[..full.len() - 5], 0), None);
}

#[test]
fn a_torn_or_older_pending_file_is_left_alone() {
    let full = pending(3, &T);
    for text in [&full[..full.len() - 5], &b"version=0.2.0\nprevious=0.1.0\ntries=0\n"[..], &b""[..], &b"\xff\xfe"[..]] {
        let mut m = updated(3);
        m.files.insert(PENDING.into(), text.to_vec());
        let before = m.files.clone();
        assert_eq!(run(&mut m), Outcome::Nothing);
        assert_eq!(m.files, before);
    }
}

#[test]
fn a_target_outside_the_allowed_places_is_refused() {
    for bad in ["EFI/Microsoft/Boot/bootmgfw.efi", "anathema/../x", "anathema/a/b", "anathema/update-pending", "anathema/update-undo", "anathema/x.prev", "x"] {
        let mut m = updated(3);
        m.files.insert(PENDING.into(), pending(3, &[T[1], bad]));
        let before = m.files.clone();
        assert_eq!(run(&mut m), Outcome::Nothing, "{bad}");
        assert_eq!(m.files, before, "{bad}");
    }
}

#[test]
fn read_only_esp_boots_as_it_is() {
    for tries in [0, 3] {
        let mut m = updated(tries);
        m.read_only = true;
        let before = m.files.clone();
        assert_eq!(run(&mut m), Outcome::Failed);
        assert_eq!(m.files, before);
    }
}

#[test]
fn power_loss_at_any_point_of_the_restore_is_finished_on_a_later_boot() {
    for fuel in 0..12 {
        let mut m = updated(3);
        m.fuel = Some(fuel);
        let first = run(&mut m);
        // nothing is ever lost: each replaced file is at its place or still in .prev
        for p in [T[0], T[1]] {
            assert!(m.get(p).is_some() || m.get(&format!("{p}.prev")).is_some(), "fuel {fuel}: {p}");
        }
        if first != Outcome::RolledBack {
            m.fuel = None;
            assert_eq!(run(&mut m), Outcome::RolledBack, "fuel {fuel}");
        }
        assert_old(&m);
    }
}

#[test]
fn an_unreadable_old_copy_means_nothing_is_swapped() {
    let mut m = updated(3);
    m.unreadable = Some("anathema/xkc.bin.prev".into());
    let before = m.files.clone();
    assert_eq!(run(&mut m), Outcome::Failed);
    assert_eq!(m.files, before);
}

#[test]
fn an_update_that_died_before_its_swap_keeps_the_files_it_never_replaced() {
    let mut m = updated(3);
    m.files.remove("EFI/BOOT/BOOTX64.EFI.prev");
    assert_eq!(run(&mut m), Outcome::RolledBack);
    assert_eq!(m.get(T[0]), Some(&ours("boot-new")[..]));
    assert_eq!(m.get(T[1]), Some(&b"kc-old"[..]));
}

#[test]
fn nothing_to_restore_clears_the_counter_without_a_reset() {
    let mut m = updated(3);
    for p in ["EFI/BOOT/BOOTX64.EFI.prev", "anathema/xkc.bin.prev", "anathema/xnew.bin.prev-absent"] {
        m.files.remove(p);
    }
    assert_eq!(run(&mut m), Outcome::Nothing);
    assert_eq!(m.get(PENDING), None);
    assert_eq!(m.get(T[1]), Some(&b"kc-new"[..]));
}

const PREV: &str = "EFI/BOOT/BOOTX64.EFI.prev";
const OWN_PREV: &str = "EFI/Anathema/BOOTX64.EFI.prev";

/// After an update that wrote the loader to `places`, with the third try behind it. What is not in `places` at the
/// fallback path is another system's, with its own old copy beside it.
fn updated_at(places: &[&str]) -> Mem {
    let mut m = updated(3);
    if !places.contains(&LOADER) {
        m.files.insert(LOADER.into(), b"grub".to_vec());
        m.files.insert(PREV.into(), b"grub-old".to_vec());
    }
    if places.contains(&OWN_LOADER) {
        m.files.insert(OWN_LOADER.into(), ours("own-new"));
        m.files.insert(OWN_PREV.into(), ours("own-old"));
    }
    let mut text = String::from_utf8(pending(3, &T)).unwrap();
    let lines: String = places.iter().map(|p| format!("loader={p}\n")).collect();
    text = text.replace("end\n", &(lines + "end\n"));
    m.files.insert(PENDING.into(), text.into_bytes());
    m
}

#[test]
fn every_layout_is_restored_after_a_power_cut_anywhere() {
    for places in [&[LOADER][..], &[OWN_LOADER], &[OWN_LOADER, LOADER]] {
        for fuel in 0..16 {
            let mut m = updated_at(places);
            m.fuel = Some(fuel);
            if run(&mut m) != Outcome::RolledBack {
                m.fuel = None;
                assert_eq!(run(&mut m), Outcome::RolledBack, "{places:?} fuel {fuel}");
            }
            assert_eq!(m.get(T[1]), Some(&b"kc-old"[..]), "{places:?} fuel {fuel}");
            assert_eq!(m.get(PENDING), None);
            if places.contains(&LOADER) {
                assert_eq!(m.get(LOADER), Some(&ours("boot-old")[..]), "{places:?} fuel {fuel}");
            } else {
                assert_eq!(m.get(LOADER), Some(&b"grub"[..]));
                assert_eq!(m.get(PREV), Some(&b"grub-old"[..]));
            }
            if places.contains(&OWN_LOADER) {
                assert_eq!(m.get(OWN_LOADER), Some(&ours("own-old")[..]), "{places:?} fuel {fuel}");
                assert_eq!(m.get(OWN_PREV), None);
            }
        }
    }
}

#[test]
fn a_loader_another_system_installed_since_is_not_rolled_over() {
    let mut m = updated(3);
    m.files.insert(LOADER.into(), b"windows".to_vec());
    assert_eq!(run(&mut m), Outcome::RolledBack);
    assert_eq!(m.get(LOADER), Some(&b"windows"[..]));
    assert_eq!(m.get(PREV), Some(&ours("boot-old")[..]));
    assert_eq!(m.get(T[1]), Some(&b"kc-old"[..]));
}

// a helper from before two places wrote over the other system's loader and names no `loader=`: undoing gives it back
#[test]
fn an_old_helper_on_a_shared_esp_is_undone() {
    let mut m = updated(3);
    m.files.insert(PREV.into(), b"grub".to_vec());
    m.files.insert(OWN_LOADER.into(), ours("own"));
    assert_eq!(run(&mut m), Outcome::RolledBack);
    assert_eq!(m.get(LOADER), Some(&b"grub"[..]));
    assert_eq!(m.get(OWN_LOADER), Some(&ours("own")[..]));
}

#[test]
fn an_unknown_loader_line_is_not_readable() {
    let mut m = updated_at(&[OWN_LOADER]);
    let text = String::from_utf8(m.files[PENDING].clone()).unwrap().replace("loader=EFI/Anathema", "loader=EFI/Microsoft");
    m.files.insert(PENDING.into(), text.into_bytes());
    let before = m.files.clone();
    assert_eq!(run(&mut m), Outcome::Nothing);
    assert_eq!(m.files, before);
}

#[test]
fn a_loader_is_recognised() {
    assert!(is_ours(&ours("x")) && knows_two_places(&ours("x")));
    assert!(!is_ours(b"MZ some other loader"));
    assert!(!is_ours(&ours("x")[2..]), "not an EFI program");
    assert!(!is_ours(b"MZ anathema-xboot: "), "both strings are needed");
}

/// CI runs this on the loader it built: `ANATHEMA_LOADER_EFI=... cargo test -p anathema-xboot built_loader`.
#[test]
fn built_loader_is_recognised() {
    let Ok(path) = std::env::var("ANATHEMA_LOADER_EFI") else { return };
    let data = std::fs::read(path).unwrap();
    assert!(is_ours(&data), "the helper would not know this loader");
    assert!(knows_two_places(&data), "the helper would not put this loader on a shared boot partition");
}

#[test]
fn the_start_place_goes_through_the_boot_arguments() {
    assert_eq!(place_of("\\EFI\\BOOT\\BOOTX64.EFI"), Some(LOADER));
    assert_eq!(place_of("/\\efi\\anathema/\\bootx64.efi"), Some(OWN_LOADER));
    assert_eq!(place_of("\\anathema.efi"), None);
    assert_eq!(place_of(""), None);
    for place in [LOADER, OWN_LOADER] {
        assert_eq!(started_from(&with_started_arg("-v  debug=1", Some(place))), Some(place));
    }
    assert_eq!(with_started_arg("-v  debug=1", None), "-v  debug=1");
    assert_eq!(with_started_arg("-v anxloader=boot", None), "-v");
    assert_eq!(with_started_arg("anxloader=boot -v", Some(OWN_LOADER)), "-v anxloader=anathema");
    let long = "a".repeat(1020);
    assert_eq!(with_started_arg(&long, Some(LOADER)), long);
    assert_eq!(started_from("-v anxloader=elsewhere"), None);
}

/// The ESP long after a good update: the helper made the pending file the undo record, the .prev copies are still there.
fn confirmed() -> Mem {
    let mut m = updated(1);
    let record = m.files.remove(PENDING).unwrap();
    m.files.insert(UNDO.into(), record);
    m
}

fn undo(m: &mut Mem) -> Outcome {
    undo_damaged(m, |kc| kc == b"kc-old", &mut String::new())
}

fn assert_undone(m: &Mem) {
    let mut m = Mem { files: m.files.clone(), ..Mem::default() };
    assert_eq!(m.files.insert(ROLLED_BACK.into(), b"version=0.2.0\nprevious=0.1.0\n".to_vec()).as_deref(), Some(&b"version=0.2.0\nprevious=0.1.0\nreason=damaged\n"[..]));
    assert_old(&m);
    assert_eq!(m.get(UNDO), None);
}

#[test]
fn a_damaged_collection_goes_back_to_the_set_before_the_last_update() {
    let mut m = confirmed();
    assert_eq!(undo(&mut m), Outcome::RolledBack);
    assert_undone(&m);
    assert_eq!(run(&mut m), Outcome::Nothing);
    // once: the old copies are used up
    let after = m.files.clone();
    assert_eq!(undo(&mut m), Outcome::Nothing);
    assert_eq!(m.files, after);
    // an update that has not been confirmed yet goes back at once, not after three starts
    let mut m = updated(1);
    assert_eq!(undo(&mut m), Outcome::RolledBack);
    assert_undone(&m);
}

#[test]
fn nothing_usable_to_go_back_to_changes_nothing() {
    let without = |f: &str| {
        let mut m = confirmed();
        m.files.remove(f);
        m
    };
    let mut damaged_too = confirmed();
    damaged_too.files.insert("anathema/xkc.bin.prev".into(), b"kc-bad".to_vec());
    let mut not_a_target = confirmed();
    not_a_target.files.insert(UNDO.into(), pending(1, &[T[0], T[2]]));
    let mut torn = confirmed();
    torn.files.get_mut(UNDO).unwrap().truncate(40);
    for mut m in [Mem::default(), without(UNDO), without("anathema/xkc.bin.prev"), damaged_too, not_a_target, torn] {
        let before = m.files.clone();
        assert_eq!(undo(&mut m), Outcome::Nothing);
        assert_eq!(m.files, before);
    }
    let mut m = confirmed();
    m.read_only = true;
    let before = m.files.clone();
    assert_eq!(undo(&mut m), Outcome::Failed);
    assert_eq!(m.files, before);
}

#[test]
fn power_loss_while_going_back_from_a_damaged_collection_is_finished_on_the_next_start() {
    for fuel in 0..14 {
        let mut m = confirmed();
        m.fuel = Some(fuel);
        let first = undo(&mut m);
        m.fuel = None;
        if first != Outcome::RolledBack && run(&mut m) != Outcome::RolledBack {
            // cut before the record of the going back was written: the damaged collection is found again
            assert_eq!(undo(&mut m), Outcome::RolledBack, "fuel {fuel}");
        }
        assert_undone(&m);
    }
}

/// The undo record keeps where the loader went, so a damaged collection goes back in every layout and another system's
/// loader stays.
#[test]
fn a_damaged_collection_goes_back_in_every_layout() {
    for places in [&[LOADER][..], &[OWN_LOADER], &[OWN_LOADER, LOADER]] {
        let mut m = updated_at(places);
        let record = m.files.remove(PENDING).unwrap();
        m.files.insert(UNDO.into(), record);
        assert_eq!(undo(&mut m), Outcome::RolledBack, "{places:?}");
        assert_eq!(m.get(T[1]), Some(&b"kc-old"[..]), "{places:?}");
        assert_eq!(m.get(LOADER), Some(if places.contains(&LOADER) { ours("boot-old") } else { b"grub".to_vec() }).as_deref(), "{places:?}");
        if places.contains(&OWN_LOADER) {
            assert_eq!(m.get(OWN_LOADER), Some(&ours("own-old")[..]), "{places:?}");
        } else {
            assert_eq!(m.get(OWN_LOADER), None);
        }
        assert_eq!((m.get(PENDING), m.get(UNDO)), (None, None), "{places:?}");
    }
}

/// An unconfirmed loader update on a fresh install, whose spare collection and its record are still there.
fn loader_update_with_spare() -> Mem {
    let mut m = updated(1);
    m.files.remove(T[2]);
    m.files.remove("anathema/xnew.bin.prev-absent");
    m.files.insert(PENDING.into(), pending(1, &[LOADER]));
    m.files.insert(UNDO.into(), b"version=0.1.0\nprevious=0.1.0\ntries=0\ntarget=anathema/xkc.bin\nend\n".to_vec());
    m
}

#[test]
fn power_loss_while_a_loader_update_and_the_spare_collection_go_back_is_finished_on_the_next_start() {
    for fuel in 0..14 {
        let mut m = loader_update_with_spare();
        m.fuel = Some(fuel);
        let first = undo(&mut m);
        m.fuel = None;
        if first != Outcome::RolledBack && run(&mut m) != Outcome::RolledBack {
            assert_eq!(undo(&mut m), Outcome::RolledBack, "fuel {fuel}");
        }
        assert_undone(&m);
    }
}

#[test]
fn power_loss_while_only_the_loader_update_goes_back_keeps_the_spare_collection() {
    for fuel in 0..14 {
        let mut m = loader_update_with_spare();
        m.files.insert(PENDING.into(), pending(3, &[LOADER]));
        let record = m.files[UNDO].clone();
        m.fuel = Some(fuel);
        let first = run(&mut m);
        m.fuel = None;
        if first != Outcome::RolledBack {
            assert_eq!(run(&mut m), Outcome::RolledBack, "fuel {fuel}");
        }
        assert_eq!(m.get(LOADER), Some(&ours("boot-old")[..]));
        assert_eq!((m.get(UNDO), m.get("anathema/xkc.bin.prev")), (Some(&record[..]), Some(&b"kc-old"[..])), "fuel {fuel}");
        assert_eq!(undo(&mut m), Outcome::RolledBack, "fuel {fuel}");
        assert_eq!(m.get(T[1]), Some(&b"kc-old"[..]));
    }
}
