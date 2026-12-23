//! The firmware quirk layer. OVMF starts it before its own boot manager touches a variable (QEMU's -kernel); it reads
//! and changes Boot####, BootOrder and BootNext as the chosen kind of firmware would, then starts what that firmware
//! would choose. Command line: "<quirk>+<quirk>... <plan> [cold]", see run.py for the quirks and README.md for sources.
//! The plan has one letter per start: a = nobody presses a key, m = our system from the boot menu, o = the other one
//! from the boot menu, p = like a, but run.py picks ours in OpenCore's picker, r = the board forgot everything, then as a, l = only list the entries.
#![no_main]
#![no_std]
extern crate alloc;

use alloc::string::{String, ToString};
use alloc::vec::Vec;
use alloc::{format, vec};
use fwsim_efi::disk::{Drives, Target};
use fwsim_efi::*;
use uefi::boot;
use uefi::prelude::*;
use uefi::proto::loaded_image::LoadedImage;
use uefi::runtime::{self, ResetType};

/// More restarts than this until a system runs is a loop.
const LOOP: usize = 6;

struct Pc {
    quirks: Vec<String>,
    d: Drives,
}

#[entry]
fn main() -> Status {
    let line = {
        let image = boot::open_protocol_exclusive::<LoadedImage>(boot::image_handle()).unwrap();
        String::from_utf16_lossy(&words(image.load_options_as_bytes().unwrap_or_default())).trim_end_matches('\0').to_string()
    };
    let mut args = line.split_whitespace().filter(|a| !a.starts_with("initrd="));
    let quirks: Vec<String> = args.next().unwrap_or("book").split('+').map(String::from).collect();
    let plan: Vec<char> = args.next().unwrap_or("l").chars().collect();
    let cold = args.next() == Some("cold");
    let mut pc = Pc { quirks, d: Drives::new() };

    // OVMF's own setup program is not something a board lists between the systems
    for n in entries() {
        if entry(n).is_some_and(|e| e.partition.is_none()) {
            pc.remove(n);
        }
    }

    // which start this is, and how many restarts it took, has to last over a real restart
    let number = |name: &str| get(name, &SIM).map(|v| words(&v)[0] as usize);
    loop {
        let step = number("Step").unwrap_or(0);
        let extra = number("Extra").unwrap_or(0) + 1;
        if get(AGAIN, &SIM).is_some() {
            delete(AGAIN, &SIM);
            if extra <= LOOP {
                set("Extra", &SIM, &bytes(&[extra as u16]));
                say!("RESTART {extra}");
                pc.start('a');
                continue;
            }
            say!("RUN loop");
        }
        delete("Extra", &SIM);
        let Some(&letter) = plan.get(step) else { break };
        set("Step", &SIM, &bytes(&[step as u16 + 1]));
        set(NOW, &SIM, &bytes(&[step as u16 + 1]));
        say!("STEP {step} {letter}");
        if letter == 'l' {
            pc.list();
            continue;
        }
        if cold {
            set(COLD, &SIM, &[1]);
        }
        if letter == 'm' || letter == 'p' {
            set(KEY, &SIM, &[1]);
        } else {
            delete(KEY, &SIM);
        }
        pc.start(letter);
        if cold {
            runtime::reset(ResetType::COLD, Status::SUCCESS, None);
        }
    }
    for v in ["Step", NOW, KEY, COLD, SELF_FIRST] {
        delete(v, &SIM);
    }
    say!("END");
    runtime::reset(ResetType::SHUTDOWN, Status::SUCCESS, None);
    Status::SUCCESS
}

fn hash(v: &[u8]) -> [u8; 8] {
    v.iter().fold(0xcbf29ce484222325u64, |h, b| (h ^ *b as u64).wrapping_mul(0x100000001b3)).to_le_bytes()
}

impl Pc {
    fn has(&self, quirk: &str) -> bool {
        self.quirks.iter().any(|q| q == quirk)
    }

    fn own(&self, number: u16) -> bool {
        entry(number).is_some_and(|e| e.optional.ends_with(&OWN) || e.label == "UEFI OS")
    }

    fn add_own(&mut self, label: &str, t: &Target, first: bool) {
        let mut list = self.d.partitions[t.partition].node.clone();
        let file: Vec<u8> = t.path.encode_utf16().chain([0]).flat_map(|u| u.to_le_bytes()).collect();
        list.extend([4, 4]);
        list.extend((file.len() as u16 + 4).to_le_bytes());
        list.extend(file);
        list.extend([0x7f, 0xff, 4, 0]);
        let mut v = 1u32.to_le_bytes().to_vec();
        v.extend((list.len() as u16).to_le_bytes());
        v.extend(label.encode_utf16().chain([0]).flat_map(|u| u.to_le_bytes()));
        v.extend(list);
        if !self.has("no-mark") {
            v.extend(OWN);
        }
        let used = entries();
        let n = (0..=u16::MAX).find(|n| !used.contains(n)).unwrap();
        set(&boot_name(n), &GLOBAL, &v);
        let mut o = order();
        if first {
            o.insert(0, n);
        } else {
            o.push(n);
        }
        set_order(&o);
    }

    fn remove(&self, number: u16) {
        let mut o = order();
        o.retain(|n| *n != number);
        set_order(&o);
        delete(&boot_name(number), &GLOBAL);
    }

    /// What the firmware does to the variables before it chooses.
    fn change(&mut self) {
        // its own entries whose file is gone
        for n in entries() {
            if self.own(n) && self.d.target(n).is_none() {
                self.remove(n);
            }
        }
        if self.has("drop-named") {
            for n in entries() {
                if !self.own(n) && !entry(n).and_then(|e| e.path).is_some_and(|p| p.eq_ignore_ascii_case(MICROSOFT)) {
                    self.remove(n);
                }
            }
        }
        if self.has("clean-dead") {
            let there = |g: Option<[u8; 16]>| self.d.partitions.iter().any(|p| Some(p.guid) == g);
            let mut o = order();
            o.retain(|n| entry(*n).is_some_and(|e| there(e.partition)));
            set_order(&o);
            for n in entries() {
                if !entry(n).is_some_and(|e| there(e.partition)) {
                    self.remove(n);
                }
            }
        }
        if self.has("capitals") {
            for n in entries() {
                let mut v = get(&boot_name(n), &GLOBAL).unwrap();
                if let Some(p) = entry(n).and_then(|e| e.path) {
                    let old = bytes(&p.encode_utf16().collect::<Vec<u16>>());
                    let new = bytes(&p.to_ascii_uppercase().encode_utf16().collect::<Vec<u16>>());
                    if let Some(at) = v.windows(old.len()).rposition(|w| w == old) {
                        v[at..at + old.len()].copy_from_slice(&new);
                        set(&boot_name(n), &GLOBAL, &v);
                    }
                }
            }
        }
        if self.has("own-anew") {
            for n in entries() {
                if self.own(n) {
                    self.remove(n);
                }
            }
        }
        // named entries nobody has seen here before
        let seen = get("Seen", &SIM);
        let mut now = vec![0; 8]; // never empty: writing an empty variable deletes it
        let mut new = Vec::new();
        for n in order() {
            if self.own(n) {
                continue;
            }
            let h = hash(&get(&boot_name(n), &GLOBAL).unwrap_or_default());
            now.extend(h);
            if seen.as_ref().is_some_and(|s| !s.chunks(8).any(|c| c == h)) {
                new.push(n);
            }
        }
        set("Seen", &SIM, &now);
        if self.has("new-first") && !new.is_empty() {
            let mut o = order();
            o.retain(|n| !new.contains(n));
            new.extend(o);
            set_order(&new);
        }
        // entries outside the order that nothing points at
        if self.has("prune-unlisted") {
            let next = get("BootNext", &GLOBAL).map(|v| words(&v)[0]);
            let o = order();
            for n in entries() {
                if !o.contains(&n) && next != Some(n) {
                    self.remove(n);
                }
            }
        }
        if self.has("deactivate-named") {
            for n in entries() {
                if !self.own(n) && !entry(n).and_then(|e| e.path).is_some_and(|p| [MICROSOFT, FALLBACK].iter().any(|k| p.eq_ignore_ascii_case(k))) {
                    let mut v = get(&boot_name(n), &GLOBAL).unwrap();
                    v[0] &= !1;
                    set(&boot_name(n), &GLOBAL, &v);
                }
            }
        }
        // an empty order is filled from what is on the drives
        let empty = order().is_empty();
        if empty || self.has("uefi-last") || self.has("uefi-first") {
            for t in self.d.files() {
                if !empty && t.path != FALLBACK {
                    continue;
                }
                let there = entries().into_iter().any(|n| {
                    (!self.has("uefi-double") || self.own(n))
                        && self.d.target(n).is_some_and(|x| x.partition == t.partition && x.path.eq_ignore_ascii_case(&t.path))
                });
                if !there {
                    let label = if t.path == FALLBACK { "UEFI OS" } else { "Windows Boot Manager" };
                    self.add_own(label, &t, !empty && self.has("uefi-first"));
                }
            }
        }
        // the order made anew from the setup's list of drives
        let old = get("Drives", &SIM);
        let drives = self.drives();
        let new_drive = old.is_some_and(|o| o.len() < drives.len() * 8);
        if self.has("setup-order") || (self.has("new-drive-first") && new_drive) {
            let mut o = order();
            o.sort_by_key(|n| {
                let drive = self.d.target(*n).map(|t| self.d.partitions[t.partition].drive.clone());
                drives.iter().position(|d| Some(&self.d.partitions[d.partition].drive) == drive.as_ref()).unwrap_or(usize::MAX)
            });
            set_order(&o);
        }
    }

    /// The drives with something to start, the one that got it last first. Kept over restarts.
    fn drives(&mut self) -> Vec<Target> {
        let old = get("Drives", &SIM).unwrap_or_default();
        let mut files = self.d.files();
        files.extend(order().into_iter().filter_map(|n| self.d.target(n)));
        let mut first: Vec<Target> = Vec::new();
        for t in files {
            if !first.iter().any(|x| self.d.partitions[x.partition].drive == self.d.partitions[t.partition].drive) {
                first.push(t);
            }
        }
        let key = |t: &Target| hash(&self.d.partitions[t.partition].drive);
        let mut sorted: Vec<Target> = first.iter().filter(|t| !old.chunks(8).any(|c| c == key(t))).cloned().collect();
        for c in old.chunks(8) {
            sorted.extend(first.iter().filter(|t| key(t) == c).cloned());
        }
        set("Drives", &SIM, &sorted.iter().flat_map(key).collect::<Vec<u8>>());
        sorted
    }

    fn allowed(&self, t: &Target) -> bool {
        !(self.has("ignore-named") || self.has("drop-named")) || [MICROSOFT, FALLBACK].iter().any(|p| t.path.eq_ignore_ascii_case(p))
    }

    fn ordered(&mut self) -> Vec<Target> {
        let o = order().into_iter().filter(|n| entry(*n).is_some_and(|e| e.active)).collect::<Vec<_>>();
        let targets: Vec<Target> = o.into_iter().filter_map(|n| self.d.target(n)).collect();
        targets.into_iter().filter(|t| self.allowed(t)).collect()
    }

    /// The boot menu: the boot order, then the files the firmware finds by itself.
    fn menu(&mut self) -> Vec<Target> {
        let mut v = self.ordered();
        for t in self.d.files() {
            if !v.iter().any(|x| x.partition == t.partition && x.path.eq_ignore_ascii_case(&t.path)) {
                v.push(t);
            }
        }
        v
    }

    /// The third time in a row that an entry is chosen in the boot menu, it goes first.
    fn count(&mut self, t: &Target) {
        let Some(n) = t.number else { return };
        let old = words(&get("Chosen", &SIM).unwrap_or_default());
        let times = if old.first() == Some(&n) { old[1] + 1 } else { 1 };
        set("Chosen", &SIM, &bytes(&[n, times]));
        if times == 3 {
            let mut o = order();
            o.retain(|x| *x != n);
            o.insert(0, n);
            set_order(&o);
        }
    }

    fn start(&mut self, letter: char) {
        if letter == 'r' {
            for n in entries() {
                delete(&boot_name(n), &GLOBAL);
            }
            for v in ["BootOrder", "BootNext"] {
                delete(v, &GLOBAL);
            }
            for v in ["Seen", "Drives"] {
                delete(v, &SIM);
            }
        }
        self.change();
        if self.has("self-first") {
            set(SELF_FIRST, &SIM, &[1]);
        }
        let mut choice: Vec<Target> = Vec::new();
        if letter == 'm' || letter == 'o' {
            let menu = self.menu();
            let wanted = menu.into_iter().find(|t| self.d.name(t.partition, &t.path).is_some_and(|n| n == "ours" || n.starts_with("menu")) == (letter == 'm'));
            let Some(t) = wanted else {
                say!("RUN -");
                return;
            };
            if self.has("f12-default") {
                self.count(&t);
            }
            choice.push(t);
        } else {
            if let Some(n) = get("BootNext", &GLOBAL).map(|v| words(&v)[0]) {
                if !self.has("keep-next") {
                    delete("BootNext", &GLOBAL);
                }
                let ignored = self.has("ignore-next") || (self.has("next-listed-only") && !(order().contains(&n) && entry(n).is_some_and(|e| e.active)));
                choice.extend(self.d.target(n).filter(|t| self.allowed(t) && !ignored));
            }
            if self.has("by-drive") {
                let known = self.d.files();
                choice.extend(self.drives().into_iter().filter(|t| known.contains(t)));
            }
            choice.extend(self.ordered());
            choice.extend(self.d.files());
        }
        for t in choice {
            if self.d.run(&t) {
                return;
            }
        }
        say!("RUN nothing");
    }

    /// One line per entry: number, place in the order, who made it, label, what it starts.
    fn list(&mut self) {
        let next = get("BootNext", &GLOBAL).map(|v| words(&v)[0]);
        let o = order();
        let mut all = o.clone();
        all.extend(entries().into_iter().filter(|n| !o.contains(n)));
        for n in all {
            let Some(e) = entry(n) else { continue };
            let what = match self.d.target(n) {
                Some(t) => self.d.name(t.partition, &t.path).unwrap_or_default(),
                None => "nothing".into(),
            };
            let place = o.iter().position(|x| *x == n).map(|p| format!("{}", p + 1)).unwrap_or("-".into());
            let own = if self.own(n) { "firmware" } else { "named" };
            let next = if next == Some(n) { " NEXT" } else { "" };
            say!("ENTRY {place}|{}|{own}|{what}|{}{next}", e.label, e.path.unwrap_or_default());
        }
    }
}
