//! The firmware quirk layer. OVMF starts it before its own boot manager touches a variable (QEMU's -kernel); it reads
//! and changes Boot####, BootOrder and BootNext as the chosen kind of firmware would, then starts what that firmware
//! would choose. Command line: "<quirk>+<quirk>... <plan> [cold]", see run.py for the quirks and README.md for sources.
//! The plan has one letter per start: a = nobody presses a key, m = our system from the boot menu, o = the other one
//! from the boot menu, w = like m, but nobody touches our own menu after that, k = like a with somebody at the
//! keyboard (the countdown takes its time), p = like a, but run.py picks ours in OpenCore's picker, r = the board forgot everything, then as a, l = only list the entries.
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
use uefi::runtime::{self, ResetType, VariableAttributes};

const NETWORK: &str = "UEFI: IP";

/// More restarts than this until a system runs is a loop. The start menu may take 10 when neither clock nor counter help.
const LOOP: usize = 15;

/// The PC's clock as programs see it, set through the runtime services table. The starts of a run are seconds apart,
/// those of a real PC hours: each start of the plan is a day later here, and a restart within it 20 seconds. With
/// power-clock every start of the plan comes after a power-off that put the clock back to the same date. Waiting
/// for a tenth of a second or longer, which only a menu's countdown does, takes a fiftieth of the time.
mod clock {
    use super::*;
    use core::sync::atomic::{AtomicU32, AtomicUsize, Ordering::Relaxed};
    use uefi::table::system_table_raw;
    use uefi_raw::table::boot::BootServices;
    use uefi_raw::table::runtime::{RuntimeServices, TimeCapabilities};
    use uefi_raw::time::Time;

    /// what the boot counter says, when it isn't OVMF's own: that one is right, it goes up at every reset
    static COUNT: AtomicU32 = AtomicU32::new(0);
    static BROKEN: AtomicU32 = AtomicU32::new(0);
    static LOW: AtomicU32 = AtomicU32::new(0);

    unsafe extern "efiapi" fn count(value: *mut u64) -> Status {
        if BROKEN.load(Relaxed) == 1 {
            return Status::DEVICE_ERROR;
        }
        value.write((COUNT.load(Relaxed) as u64) << 32 | LOW.fetch_add(1, Relaxed) as u64);
        Status::SUCCESS
    }

    unsafe extern "efiapi" fn count_high(value: *mut u32) -> Status {
        if BROKEN.load(Relaxed) == 1 {
            return Status::DEVICE_ERROR;
        }
        value.write(COUNT.load(Relaxed));
        Status::SUCCESS
    }

    static STALL: AtomicUsize = AtomicUsize::new(0);
    /// day and second of this start; day 0: no clock
    static DAY: AtomicU32 = AtomicU32::new(0);
    static SECOND: AtomicU32 = AtomicU32::new(0);

    unsafe extern "efiapi" fn stall(us: usize) -> Status {
        let real: unsafe extern "efiapi" fn(usize) -> Status = core::mem::transmute(STALL.load(Relaxed));
        real(if us >= 100_000 { us / 50 } else { us })
    }

    unsafe extern "efiapi" fn get_time(time: *mut Time, _: *mut TimeCapabilities) -> Status {
        let day = DAY.load(Relaxed);
        if day == 0 {
            return Status::DEVICE_ERROR;
        }
        let second = SECOND.load(Relaxed);
        let mut t = Time::invalid();
        (t.year, t.month, t.day) = (2027, 1, day as u8);
        (t.hour, t.minute, t.second, t.nanosecond) = (12, (second / 60) as u8, (second % 60) as u8, 0);
        time.write(t);
        Status::SUCCESS
    }

    pub fn install(quirks: &[String], step: usize, extra: usize, hurry: bool) {
        let has = |q: &str| quirks.iter().any(|x| x == q);
        DAY.store(if has("no-clock") { 0 } else if has("same-clock") || has("power-clock") { 1 } else { step as u32 + 1 }, Relaxed);
        SECOND.store(if has("same-clock") { 0 } else { extra as u32 * if has("slow-return") { 90 } else { 20 } }, Relaxed);
        // the other system restarts the PC by itself after 50 seconds each time, as an update of Windows does
        if has("quick") {
            DAY.store(1, Relaxed);
            SECOND.store(step as u32 * 50 + extra as u32 * 20, Relaxed);
        }
        unsafe {
            let st = system_table_raw().unwrap().as_ref();
            if has("count-warm") || has("count-double") {
                // counted here at every reset. A start of the plan follows a warm restart by the system that ran before,
                // which count-warm doesn't count; a restart by the menu is a cold one
                let one = if has("count-double") { 2 } else { (extra > 0) as u16 };
                let c = get("Count", &SIM).map(|v| words(&v)[0]).unwrap_or(100) + one;
                set("Count", &SIM, &bytes(&[c]));
                COUNT.store(c as u32, Relaxed);
                (*st.boot_services.cast::<BootServices>()).get_next_monotonic_count = count;
                (*st.runtime_services.cast::<RuntimeServices>()).get_next_high_monotonic_count = count_high;
            }
            if has("count-same") || has("count-error") || has("count-zero") {
                // count-zero: from 0 again after every power-off, so only restarts within a start are counted
                COUNT.store(if has("count-zero") { extra as u32 } else { 7 }, Relaxed);
                BROKEN.store(has("count-error") as u32, Relaxed);
                (*st.boot_services.cast::<BootServices>()).get_next_monotonic_count = count;
                (*st.runtime_services.cast::<RuntimeServices>()).get_next_high_monotonic_count = count_high;
            }
            let mut now = 0u64;
            let status = ((*st.boot_services.cast::<BootServices>()).get_next_monotonic_count)(&mut now);
            say!("COUNT {} {status}", now >> 32);
            (*st.runtime_services.cast::<RuntimeServices>()).get_time = get_time;
            let bs = st.boot_services.cast::<BootServices>();
            if STALL.load(Relaxed) == 0 {
                STALL.store((*bs).stall as usize, Relaxed);
            }
            (*bs).stall = if hurry { stall } else { core::mem::transmute(STALL.load(Relaxed)) };
        }
    }
}

/// Says each time a program writes the menu's lasting note, so that realmenu.py can count: the PC keeps it in flash.
mod writes {
    use super::*;
    use core::sync::atomic::{AtomicUsize, Ordering::Relaxed};
    use uefi::table::system_table_raw;
    use uefi_raw::table::runtime::RuntimeServices;
    use uefi_raw::Guid;

    const WATCHED: &uefi::CStr16 = uefi::cstr16!("AnathemaCameBack");
    static REAL: AtomicUsize = AtomicUsize::new(0);
    /// a board that says yes to a new boot order and keeps the old one
    pub static KEEPS_ORDER: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
    /// and one that says yes to taking BootNext away and keeps it
    pub static HOLDS_NEXT: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
    type SetVariable = unsafe extern "efiapi" fn(*const u16, *const Guid, VariableAttributes, usize, *const u8) -> Status;

    unsafe extern "efiapi" fn set_variable(name: *const u16, vendor: *const Guid, a: VariableAttributes, size: usize, data: *const u8) -> Status {
        if size > 0 && uefi::CStr16::from_ptr(name.cast()) == WATCHED {
            say!("WRITE {WATCHED}");
        }
        if KEEPS_ORDER.load(Relaxed) && uefi::CStr16::from_ptr(name.cast()) == uefi::cstr16!("BootOrder") {
            return Status::SUCCESS;
        }
        if size == 0 && HOLDS_NEXT.load(Relaxed) && uefi::CStr16::from_ptr(name.cast()) == uefi::cstr16!("BootNext") {
            return Status::SUCCESS;
        }
        let real: SetVariable = core::mem::transmute(REAL.load(Relaxed));
        real(name, vendor, a, size, data)
    }

    pub fn install() {
        unsafe {
            let rt = system_table_raw().unwrap().as_ref().runtime_services.cast::<RuntimeServices>();
            REAL.store((*rt).set_variable as usize, Relaxed);
            (*rt).set_variable = set_variable;
        }
    }
}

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
    writes::install();
    writes::KEEPS_ORDER.store(pc.has("keep-order"), core::sync::atomic::Ordering::Relaxed);
    writes::HOLDS_NEXT.store(pc.has("holds-next"), core::sync::atomic::Ordering::Relaxed);

    // OVMF's own setup program is not something a board lists between the systems
    for n in entries() {
        if entry(n).is_some_and(|e| e.partition.is_none()) {
            if !entry(n).is_some_and(|e| e.label.starts_with(NETWORK)) {
                pc.remove(n);
            }
        }
    }
    // a board that also starts from its network card: two entries, which find nothing there
    if pc.has("network") && !entries().into_iter().any(|n| entry(n).is_some_and(|e| e.label.starts_with(NETWORK))) {
        for kind in ["4", "6"] {
            let mut v = vec![1, 0, 0, 0, 4, 0];
            v.extend(format!("{NETWORK}{kind} network card\0").encode_utf16().flat_map(u16::to_le_bytes));
            v.extend([0x7f, 0xff, 4, 0]);
            let used = entries();
            let n = (0..=u16::MAX).find(|n| !used.contains(n)).unwrap();
            set(&boot_name(n), &GLOBAL, &v);
            set_order(&[order(), vec![n]].concat());
        }
    }

    // which start this is, and how many restarts it took, has to last over a real restart
    let number = |name: &str| get(name, &SIM).map(|v| words(&v)[0] as usize);
    loop {
        let step = number("Step").unwrap_or(0);
        let extra = number("Extra").unwrap_or(0) + 1;
        if get(AGAIN, &SIM).is_some() || get(PENDING, &SIM).is_some() {
            delete(AGAIN, &SIM);
            delete(PENDING, &SIM);
            if extra <= LOOP {
                set("Extra", &SIM, &bytes(&[extra as u16]));
                say!("RESTART {extra}");
                // (Step is already the next one: a restart belongs to the start of the plan before it, on the same day)
                clock::install(&pc.quirks, step.saturating_sub(1), extra, get(KEY, &SIM).is_none());
                if cold {
                    set(PENDING, &SIM, &[1]);
                }
                pc.start('a');
                continue;
            }
            say!("RUN loop");
            break;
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
        // somebody who picks macOS needs the countdown to be as long as it is
        clock::install(&pc.quirks, step, 0, !matches!(letter, 'm' | 'p' | 'k'));
        if cold {
            set(PENDING, &SIM, &[1]);
        }
        pc.start(letter);
        if cold {
            delete(PENDING, &SIM); // nothing was started
            runtime::reset(ResetType::COLD, Status::SUCCESS, None);
        }
    }
    for v in ["Step", "Extra", NOW, KEY, COLD, SELF_FIRST, PENDING] {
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
        // every entry it did not make goes at every start. "keep-asked": all but the one BootNext asks for
        if self.has("drop-all") {
            let next = get("BootNext", &GLOBAL).map(|v| words(&v)[0]).filter(|_| self.has("keep-asked"));
            for n in entries() {
                if !self.own(n) && next != Some(n) {
                    self.remove(n);
                }
            }
        }
        if self.has("clean-dead") {
            let there = |g: Option<[u8; 16]>| self.d.partitions.iter().any(|p| Some(p.guid) == g);
            let there = |n: u16| entry(n).is_some_and(|e| there(e.partition) || e.label.starts_with(NETWORK));
            let mut o = order();
            o.retain(|n| there(*n));
            set_order(&o);
            for n in entries() {
                if !there(n) {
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
        // the internal drives as the setup sorts them (here by port), each with its named entries before "UEFI OS"
        if self.has("sort-drives") {
            let mut o = order();
            o.sort_by_key(|n| (!entry(*n).is_some_and(|e| e.label.starts_with(NETWORK)), entry(*n).and_then(|e| self.d.partitions.iter().find(|p| Some(p.guid) == e.partition)).map(|p| p.drive.clone()), self.own(*n)));
            set_order(&o);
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
        if letter == 'm' || letter == 'w' || letter == 'o' {
            let menu = self.menu();
            let wanted = menu.into_iter().find(|t| self.d.name(t.partition, &t.path).is_some_and(|n| n == "ours" || n.starts_with("menu")) == (letter != 'o'));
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
            // Fast Boot: only the drive that is started from gets its drivers
            if self.has("fast-boot") {
                self.d.only(t.partition);
            }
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
