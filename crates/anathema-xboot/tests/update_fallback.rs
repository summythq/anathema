use anathema_xboot::update::{check, recount, Esp, Outcome, PENDING, ROLLED_BACK};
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

/// An ESP right after an update: two replaced files with .prev, one new file with a marker.
fn updated(tries: u32) -> Mem {
    let mut m = Mem::default();
    for (p, d) in [
        (T[0], "boot-new"),
        ("EFI/BOOT/BOOTX64.EFI.prev", "boot-old"),
        (T[1], "kc-new"),
        ("anathema/xkc.bin.prev", "kc-old"),
        (T[2], "added"),
        ("anathema/xnew.bin.prev-absent", ""),
        ("anathema/xargs.txt", "args"),
    ] {
        m.files.insert(p.into(), d.into());
    }
    m.files.insert(PENDING.into(), pending(tries, &T));
    m
}

fn run(m: &mut Mem) -> Outcome {
    check(m, &mut String::new())
}

fn assert_old(m: &Mem) {
    assert_eq!(m.get(T[0]), Some(&b"boot-old"[..]));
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
    for bad in ["EFI/Microsoft/Boot/bootmgfw.efi", "anathema/../x", "anathema/a/b", "anathema/update-pending", "anathema/x.prev", "x"] {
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
    assert_eq!(m.get(T[0]), Some(&b"boot-new"[..]));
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
