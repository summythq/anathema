//! The rules of the start menu, apart from the firmware so they can be tested on the host.
#![cfg_attr(not(test), no_std)]

extern crate alloc;

use alloc::string::String;
pub use anathema_startcfg::{entry_active, entry_starts, find_entry, id};

/// The installer finds this in the built program to know the file is ours.
pub const MARKER: &str = "anathema-start-menu 1";
pub const SECONDS: u32 = 10;
/// Two returns within this many seconds: the firmware does not do what BootNext asks.
pub const WINDOW: u64 = 90;
/// Sooner than this, nothing else has run; longer than the second, something has.
pub const SURELY_BACK: u64 = 30;
pub const SURELY_LATER: u64 = 600;
/// Restarts in a row without a clock after which the menu waits once, whatever a counter says.
pub const BLIND_LIMIT: u8 = 10;
/// Starts in a row each under `SURELY_LATER` after the attempt before, after which the menu waits once, whatever the
/// counter says: a slow direct return with a counter that lies looks like a start after something ran. High enough for
/// the few restarts in a row that system updates make.
pub const QUICK_LIMIT: u8 = 8;

/// How many quick starts in a row there have been, counting this one. A long gap starts over; without a working clock
/// nothing changes (`BLIND_LIMIT` is for that).
pub fn quick_now(last: Option<Attempt>, now: Option<u64>) -> u8 {
    let Some(a) = last else { return 0 };
    match (a.at, now) {
        (Some(then), Some(now)) if now > then => {
            if now - then < SURELY_LATER {
                a.quick.saturating_add(1)
            } else {
                0
            }
        }
        _ => a.quick,
    }
}

/// Whether a program is Anathema's kernel loader, told the way the updater tells it. The menu itself must never match:
/// an updater would take it for the loader and write over it.
pub fn is_loader(data: &[u8]) -> bool {
    let has = |n: &[u8]| data.windows(n.len()).any(|w| w == n);
    // put together while running, from halves the compiler cannot join, so that neither string is in this program
    use core::hint::black_box;
    // (stored back to front: stored forwards, the two halves ended up side by side)
    let prefix: alloc::vec::Vec<u8> = black_box(b" :toobx-amehtana").iter().rev().copied().collect();
    let kernel: alloc::vec::Vec<u8> = [black_box("\\anathema\\"), black_box("xkernel")].concat().encode_utf16().flat_map(u16::to_le_bytes).collect();
    data.starts_with(b"MZ") && has(&prefix) && has(&kernel)
}

/// `\anathema\start.cfg`, written by the installer: one `key=value` a line.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Settings {
    pub macos_first: bool,
    /// what to call the other system
    pub name: String,
    /// its boot partition's unique id as the partition table stores it
    pub partition: [u8; 16],
    /// its loader, with backslashes
    pub path: String,
}

pub fn parse(text: &str) -> Option<Settings> {
    let mut s = Settings::default();
    let (mut default, mut part) = (false, false);
    for line in text.lines() {
        let Some((key, value)) = line.trim().split_once('=') else { continue };
        match key {
            "default" => {
                s.macos_first = match value {
                    "macos" => true,
                    "other" => false,
                    _ => return None,
                };
                default = true;
            }
            "name" => s.name = value.chars().filter(|c| c.is_ascii() && !c.is_ascii_control()).take(80).collect(),
            "part" => {
                s.partition = id(value)?;
                part = true;
            }
            "path" => s.path = value.into(),
            _ => {}
        }
    }
    (default && part && !s.name.is_empty() && s.path.starts_with('\\')).then_some(s)
}

/// The settings of a PC where the menu has nothing of another drive to start.
#[derive(Debug, PartialEq)]
pub struct Unread {
    pub on: String,
    /// it was read, and holds an old kind of system
    pub old: bool,
    /// count down to macOS, instead of asking
    pub macos: bool,
    /// partitions of the drives this is about, to see whether any of them is still there. Empty: nothing can tell
    pub seen: alloc::vec::Vec<[u8; 16]>,
    /// how large those of them are (in bytes) on which the installer saw no partition
    pub sizes: alloc::vec::Vec<u64>,
}

/// What is known now about the drives the settings are about.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Meant {
    /// one of them is there and can be read, or nothing can tell
    Here,
    /// none can be read, and there is a drive that gives nothing but errors
    Unreadable,
    /// none is in the PC
    Gone,
}

/// `part`: a partition the settings name is there. `drives`: every drive but the menu's own, its size and whether its
/// first block could be read.
pub fn meant(seen: bool, sizes: &[u64], old: bool, part: bool, drives: &[(u64, bool)]) -> Meant {
    let broken = drives.iter().any(|d| !d.1);
    if part || drives.iter().any(|d| d.1 && sizes.contains(&d.0)) {
        Meant::Here
    } else if !seen && sizes.is_empty() {
        // settings from before the installer wrote what to look for: it could not read a drive then, and there is
        // none now that can be read
        if !old && broken && !drives.iter().any(|d| d.1) { Meant::Unreadable } else { Meant::Here }
    } else if broken {
        Meant::Unreadable
    } else {
        Meant::Gone
    }
}

/// Whether macOS is all this PC can start, so that asking would be for nothing at every start. `chosen`: the other
/// system is the one that starts by itself. Then macOS takes its place only where its drive was taken out, and never
/// because that drive has gone bad.
pub fn only_macos(meant: Meant, chosen: bool) -> bool {
    meant == Meant::Gone || meant == Meant::Unreadable && !chosen
}

pub fn parse_unread(text: &str) -> Option<Unread> {
    let value = |key: &str| text.lines().find_map(|l| l.trim().strip_prefix(key)?.strip_prefix('='));
    let on: String = value("unread")?.chars().filter(|c| c.is_ascii() && !c.is_ascii_control()).take(80).collect();
    // one line that is not an id, and nothing is known for sure about which drives are meant
    let seen = text.lines().filter_map(|l| l.trim().strip_prefix("seen=")).map(id).collect::<Option<_>>();
    let sizes = text.lines().filter_map(|l| l.trim().strip_prefix("size=")).map(|v| v.parse().ok()).collect::<Option<_>>();
    let (seen, sizes) = seen.zip(sizes).unwrap_or_default();
    (!on.is_empty()).then(|| Unread { on, old: value("why") == Some("old"), macos: value("default") == Some("macos"), seen, sizes })
}

/// Whether "without restarting" is offered. It starts the other system another way than its own boot entry does, so
/// only where a restart is known not to do it: no entry to ask for, or a restart that came back to the menu on this PC.
pub fn offers_direct(has_entry: bool, came_back: bool) -> bool {
    !has_entry || came_back
}

/// A line of the menu that can be chosen.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Item {
    /// the other system, by restarting into it
    Other,
    MacOs,
    /// the other system started right away, for a PC that does not restart into it
    Direct,
    Restart,
    /// choosing how big the picture of macOS is
    Size,
}

/// The system without its drive: "Windows" for "Windows on 500 GB Samsung drive". For the lines that have to fit a
/// small screen; the list above or below names the drive.
pub fn short(name: &str) -> &str {
    name.split(" on ").next().unwrap_or(name)
}

/// What a line says. `name` is the other system as the settings call it, for example "Windows on 500 GB Samsung drive".
pub fn label(item: Item, name: &str) -> String {
    let text = match item {
        Item::Other => String::from(name),
        Item::MacOs => return "macOS".into(),
        // the drive is named on the other line of the same system: without it this one fits a small screen
        Item::Direct => alloc::format!("{} without restarting", short(name)),
        Item::Restart => "Restart this PC".into(),
        Item::Size => "Screen size for macOS".into(),
    };
    let mut c = text.chars();
    c.next().map(|f| f.to_ascii_uppercase()).into_iter().chain(c).collect()
}

/// What the chosen line does, in two lines under the list: the two ways to the other system are only told apart by it.
pub fn help(item: Item, windows: bool) -> [&'static str; 2] {
    match item {
        Item::Other => ["Restarts the PC, then it starts as usual.", ""],
        // the recovery key is BitLocker's: nothing to do with any other system
        Item::Direct => ["Use if restarting brings you back here.", if windows { "Windows may ask for its recovery key." } else { "" }],
        Item::MacOs | Item::Restart | Item::Size => ["", ""],
    }
}

/// Whether the other system is Windows, by its loader.
pub fn is_windows(path: &str) -> bool {
    path.to_ascii_lowercase().ends_with("\\bootmgfw.efi")
}

/// Whether a partition with this first sector is encrypted by BitLocker (device encryption is the same thing).
pub fn is_bitlocker(sector: &[u8]) -> bool {
    sector.get(3..11) == Some(b"-FVE-FS-")
}

/// What is asked before an encrypted Windows is started without a restart. Its key is bound to what the firmware ran
/// before Windows' own loader, and this way that is this menu too: Windows then asks for the recovery key. Once it
/// is typed the key is bound to this way, and the usual way asks for it (seen with Windows 11 26300).
pub const LOCKED: [&str; 5] = [
    "This Windows is encrypted by BitLocker.",
    "Started without restarting, it asks for",
    "its 48-digit recovery key, and once more",
    "when it next starts the usual way.",
    "The PC's own boot menu needs no key.",
];
pub const LOCKED_ANSWERS: [&str; 2] = ["Go back", "I have the recovery key: start Windows"];

/// The most characters a line of the picture may have: what fits a screen 640 pixels wide, with its margins.
pub const LINE: usize = 41;

/// A text as lines of at most `LINE` characters, broken between words. A line of the list ("2  name") goes on under
/// its name.
pub fn wrap(text: &str) -> alloc::vec::Vec<String> {
    let number = text.split_once("  ").filter(|(n, _)| n.len() == 1 && n.as_bytes()[0].is_ascii_digit());
    let indent = if number.is_some() { "   " } else { "" };
    let (mut lines, mut line) = (alloc::vec::Vec::new(), String::new());
    if let Some((n, _)) = number {
        line.push_str(n);
        line.push_str("  ");
    }
    let mut empty = true;
    for word in number.map_or(text, |(_, rest)| rest).split(' ') {
        let mut word = word;
        if !empty && line.len() + 1 + word.len() > LINE {
            lines.push(core::mem::replace(&mut line, String::from(indent)));
            empty = true;
        }
        if !empty {
            line.push(' ');
        }
        // a word longer than a line is cut (the settings keep only ASCII)
        while line.len() + word.len() > LINE {
            let at = (0..=LINE - line.len()).rev().find(|i| word.is_char_boundary(*i)).unwrap_or(0);
            line.push_str(&word[..at]);
            word = &word[at..];
            lines.push(core::mem::replace(&mut line, String::from(indent)));
        }
        line.push_str(word);
        empty = false;
    }
    lines.push(line);
    lines
}

/// What is said when a system did not start: no codes, and what to do. `refused`: the PC would not let it start,
/// which is what Secure Boot does.
pub fn not_started(what: &str, macos: bool, refused: bool) -> String {
    let next = match (refused, macos) {
        (true, _) => "If Windows uses BitLocker, save its recovery key first. Then turn Secure Boot off in the PC's setup screen.",
        (false, true) => "Restart this PC and try again.",
        (false, false) => "Choose it in the PC's boot menu instead.",
    };
    alloc::format!("{what} could not be started.\n{next}")
}

/// Whether the menu counts down: to what was chosen, or to macOS when it is all there is. `readable`: the
/// settings were understood (of either kind). `macos`: macOS is the choice, by default or asked for this once.
/// `other_ready`: the other system is there, has its entry, and nothing is wrong with it. `alone`: see
/// `only_macos`. `stopped`: the loop guard.
pub fn counts_down(readable: bool, macos: bool, other_ready: bool, alone: bool, stopped: bool) -> bool {
    readable && !stopped && (macos || other_ready || alone)
}

/// What a boot entry hands to the program it starts: the bytes behind its path. Empty where there are none, or where
/// the value is not an entry.
pub fn entry_options(value: &[u8]) -> &[u8] {
    let Some(len) = value.get(4..6).map(|b| u16::from_le_bytes([b[0], b[1]]) as usize) else { return &[] };
    let mut at = 6;
    loop {
        match value.get(at..at + 2) {
            Some([0, 0]) => break,
            Some(_) => at += 2,
            None => return &[],
        }
    }
    value.get(at + 2 + len..).unwrap_or(&[])
}

/// What the installer writes.
pub fn write(s: &Settings) -> String {
    let part: String = s.partition.iter().map(|b| alloc::format!("{b:02x}")).collect();
    alloc::format!("default={}\nname={}\npart={part}\npath={}\n", if s.macos_first { "macos" } else { "other" }, s.name, s.path)
}

/// Whether a path names OpenCore's own program.
pub fn is_opencore(path: &str) -> bool {
    let p = path.to_ascii_lowercase();
    p.ends_with("opencore.efi") || p.contains("\\efi\\oc\\")
}

/// A clock that can be trusted to say what happened a minute ago. None: the firmware gave no time, or a date before
/// this program was written, which is what a PC with an empty clock battery comes up with (often the same at every
/// start).
pub fn usable_clock(year: u16, month: u8, seconds: u64) -> Option<u64> {
    ((year, month) >= (2026, 12)).then_some(seconds)
}

// ---- the loop guard ------------------------------------------------------------------------------------------------
// A firmware that does not do what BootNext asks starts this menu again. It has to be noticed, and a PC on which the
// other system simply ran must never be taken for one that loops.

/// What was remembered just before restarting into the other system.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Attempt {
    /// restarts in a row that are known to have come straight back
    pub returns: u8,
    /// restarts in a row after which nothing could tell
    pub unsure: u8,
    /// the entry asked for
    pub entry: u16,
    /// restarts in a row made without a usable clock
    pub blind: u8,
    /// restarts in a row that each came soon after the one before, by a working clock
    pub quick: u8,
    /// the boot counter (high 32 bits of GetNextMonotonicCount) and the clock at that moment, where there are any
    pub boot: Option<u32>,
    pub at: Option<u64>,
}

/// What this start can see.
#[derive(Clone, Copy, Debug)]
pub struct Seen {
    pub boot_next: Option<u16>,
    pub boot: Option<u32>,
    pub now: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Came {
    /// straight back: the other system did not run
    Back,
    /// something ran in between
    Later,
    Unknown,
}

/// Whether the other system ran since `a`, asked in the order of what can be trusted: BootNext still set (the firmware
/// passed it over), the boot counter (up by one at each reset), the clock, and else nobody knows.
pub fn came(a: &Attempt, s: &Seen) -> Came {
    if s.boot_next == Some(a.entry) {
        return Came::Back;
    }
    // a clock that works settles the clear cases whatever the counter says: firmware counts differently from the book
    if let (Some(then), Some(now)) = (a.at, s.now) {
        if now > then && now - then < SURELY_BACK {
            return Came::Back;
        }
        if now > then && now - then > SURELY_LATER {
            return Came::Later;
        }
    }
    if let (Some(then), Some(now)) = (a.boot, s.boot) {
        match now.checked_sub(then) {
            Some(1) => return Came::Back,
            Some(n) if n > 1 => return Came::Later,
            // the same or lower: this counter does not count
            _ => {}
        }
    }
    match (a.at, s.now) {
        (Some(then), Some(now)) if now > then => {
            if now - then < WINDOW {
                Came::Back
            } else {
                Came::Later
            }
        }
        _ => Came::Unknown,
    }
}

/// The counts after this start: (straight back, could not tell).
pub fn counted(last: Option<Attempt>, s: &Seen) -> (u8, u8) {
    match last {
        None => (0, 0),
        Some(a) => match came(&a, s) {
            Came::Back => (a.returns.saturating_add(1), a.unsure),
            Came::Unknown => (a.returns, a.unsure.saturating_add(1)),
            Came::Later => (0, 0),
        },
    }
}

/// Whether to stop restarting by itself: twice known to have come straight back, or three times in a row where it
/// could not be told.
pub fn looping((returns, unsure): (u8, u8), blind: u8) -> bool {
    returns >= 2 || returns.saturating_add(unsure) >= 3 || blind >= BLIND_LIMIT
}

/// How many restarts in a row will have been made without a clock, once this one is made.
pub fn blind_after(last: Option<Attempt>, now: Option<u64>) -> u8 {
    if moved(last, now) {
        0
    } else {
        last.map_or(0, |a| a.blind).saturating_add(1)
    }
}

/// Whether the clock can be seen to work: there is a time, and it is later than at the last restart. (A clock that
/// stands still is as good as none.)
pub fn moved(last: Option<Attempt>, now: Option<u64>) -> bool {
    now.is_some_and(|now| last.and_then(|a| a.at).is_none_or(|at| now > at))
}

impl Attempt {
    pub fn bytes(&self) -> [u8; 21] {
        let mut b = [0u8; 21];
        b[0] = self.returns;
        b[1] = self.unsure;
        b[2..4].copy_from_slice(&self.entry.to_le_bytes());
        b[4] = u8::from(self.boot.is_some()) | (u8::from(self.at.is_some()) << 1);
        b[5..9].copy_from_slice(&self.boot.unwrap_or(0).to_le_bytes());
        b[9..17].copy_from_slice(&self.at.unwrap_or(0).to_le_bytes());
        b[17..19].copy_from_slice(b"a4");
        b[19] = self.blind;
        b[20] = self.quick;
        b
    }
    pub fn read(b: &[u8]) -> Option<Attempt> {
        if b.len() != 21 || &b[17..19] != b"a4" {
            return None;
        }
        Some(Attempt {
            returns: b[0],
            unsure: b[1],
            entry: u16::from_le_bytes([b[2], b[3]]),
            blind: b[19],
            quick: b[20],
            boot: (b[4] & 1 != 0).then(|| u32::from_le_bytes([b[5], b[6], b[7], b[8]])),
            at: (b[4] & 2 != 0).then(|| u64::from_le_bytes(b[9..17].try_into().unwrap_or_default())),
        })
    }
}

mod sizes;

/// The sizes to offer: no more than fit a small screen with the other lines.
pub fn sizes(modes: &[(usize, usize)]) -> alloc::vec::Vec<(usize, usize)> {
    sizes::pick(modes, 7)
}

/// `\anathema\xgop`, as the loader reads it.
pub fn parse_size(text: &str) -> Option<(usize, usize)> {
    let (w, h) = text.trim().split_once(['x', 'X'])?;
    Some((w.trim().parse().ok()?, h.trim().parse().ok()?))
}

/// The menu is back sooner than this after it started macOS with a size not yet proven: macOS did not get far.
pub const SIZE_FAILED_WITHIN: u64 = 300;

/// A size somebody chose, until a start of macOS has lasted with it.
#[derive(Clone, Debug, PartialEq)]
pub struct Trial {
    /// when macOS was started with it, by the clock; 0 while it has not been
    pub started: u64,
    /// what `xgop` held before, empty for no file
    pub before: alloc::vec::Vec<u8>,
}

#[derive(Debug, PartialEq)]
pub enum Verdict {
    NotStartedYet,
    /// go back to what was there before
    Failed,
    Good,
}

impl Trial {
    pub fn bytes(&self) -> alloc::vec::Vec<u8> {
        let mut b = self.started.to_le_bytes().to_vec();
        b.extend(&self.before);
        b
    }
    pub fn read(b: &[u8]) -> Option<Trial> {
        Some(Trial { started: u64::from_le_bytes(b.get(..8)?.try_into().ok()?), before: b[8..].to_vec() })
    }
    pub fn judge(&self, now: Option<u64>) -> Verdict {
        match now {
            _ if self.started == 0 => Verdict::NotStartedYet,
            Some(now) if now >= self.started && now - self.started < SIZE_FAILED_WITHIN => Verdict::Failed,
            _ => Verdict::Good,
        }
    }
}

/// The number for a new boot entry: in no entry, and not listed by the boot order or BootNext, which can still name one
/// that is gone (a new entry with that number would take over its place).
pub fn new_number(taken: &[u16]) -> Option<u16> {
    (0..=u16::MAX).find(|n| !taken.contains(n))
}

#[cfg(test)]
mod size_tests {
    use super::*;

    #[test]
    fn sizes_are_offered_largest_first_without_tiny_ones() {
        assert_eq!(sizes(&[(800, 600), (1024, 768), (1920, 1080), (1024, 768)]), [(1920, 1080), (1024, 768)]);
        assert_eq!(sizes(&[(640, 480), (800, 600)]), [(800, 600), (640, 480)]);
        assert_eq!(sizes(&(0..20).map(|i| (1024 + i, 768)).collect::<alloc::vec::Vec<_>>()).len(), 7);
    }

    #[test]
    fn usual_sizes_come_before_the_firmwares_odd_ones() {
        let odd = [(4096, 2160), (3200, 2400), (2800, 2100), (2560, 2048), (2048, 2048), (2000, 2000), (2048, 1536), (1920, 1440), (1600, 1200)];
        let usual = [(1920, 1080), (2560, 1440), (3840, 2160)];
        let got = sizes(&[&odd[..], &usual[..]].concat());
        assert_eq!(got.len(), 7);
        assert!(usual.iter().all(|u| got.contains(u)));
    }

    #[test]
    fn a_size_goes_back_only_after_a_start_that_did_not_get_far() {
        let t = |started| Trial { started, before: b"1024x768".to_vec() };
        assert_eq!(t(0).judge(Some(1000)), Verdict::NotStartedYet);
        assert_eq!(t(1000).judge(Some(1100)), Verdict::Failed);
        assert_eq!(t(1000).judge(Some(1000 + SIZE_FAILED_WITHIN)), Verdict::Good);
        // no clock, or one that went back: nothing is taken away
        assert_eq!(t(1000).judge(None), Verdict::Good);
        assert_eq!(t(1000).judge(Some(5)), Verdict::Good);
        assert_eq!(Trial::read(&t(7).bytes()), Some(t(7)));
        assert_eq!(Trial::read(&[1, 2]), None);
        assert_eq!(parse_size(" 1440X900\n"), Some((1440, 900)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_come_back_as_written_and_anything_else_is_nothing() {
        let s = Settings { macos_first: false, name: "Windows on Samsung SSD 870".into(), partition: [0xab; 16], path: "\\EFI\\Microsoft\\Boot\\bootmgfw.efi".into() };
        assert_eq!(parse(&write(&s)), Some(s));
        for bad in ["", "default=other", "default=both\nname=a\npart=00000000000000000000000000000000\npath=\\a", "default=other\nname=a\npart=zz\npath=\\a"] {
            assert_eq!(parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn a_drive_named_with_its_serial_number_keeps_its_whole_name() {
        let name = "Windows Boot Manager on 2 TB Western Digital drive (serial ending 512345)";
        let s = Settings { macos_first: false, name: name.into(), partition: [1; 16], path: "\\a".into() };
        assert_eq!(parse(&write(&s)).unwrap().name, name);
    }

    #[test]
    fn a_drive_that_went_bad_does_not_hold_up_macos() {
        const A: u64 = 500_107_862_016;
        const B: u64 = 1_000_204_886_016;
        // what is meant: partitions, sizes, an old system; a partition is there; the drives there -> what it is, and
        // whether macOS starts by itself where the menu was to ask, and where the other system is the default
        for (what, seen, sizes, old, part, drives, is, ask, chosen) in [
            ("its partition is there", true, &[][..], false, true, &[(A, true)][..], Meant::Here, false, false),
            ("taken out", true, &[], false, false, &[], Meant::Gone, true, true),
            ("taken out, another drive is fine", true, &[], false, false, &[(B, true)], Meant::Gone, true, true),
            ("went bad", true, &[], false, false, &[(A, false)], Meant::Unreadable, true, false),
            ("an old system's drive went bad", true, &[], true, false, &[(A, false)], Meant::Unreadable, true, false),
            ("never could be read", false, &[A], false, false, &[(A, false)], Meant::Unreadable, true, false),
            ("can be read again", false, &[A], false, false, &[(A, true)], Meant::Here, false, false),
            ("never could be read, taken out", false, &[A], false, false, &[(B, true)], Meant::Gone, true, true),
            ("one bad, the other one is back", true, &[A], false, true, &[(A, false), (B, true)], Meant::Here, false, false),
            ("old settings, still bad", false, &[], false, false, &[(A, false)], Meant::Unreadable, true, false),
            ("old settings, a readable drive may be it", false, &[], false, false, &[(A, false), (B, true)], Meant::Here, false, false),
            ("old settings, nothing there", false, &[], false, false, &[], Meant::Here, false, false),
            ("old settings, an old system", false, &[], true, false, &[(A, false)], Meant::Here, false, false),
        ] {
            let got = meant(seen, sizes, old, part, drives);
            assert_eq!((got, only_macos(got, false), only_macos(got, true)), (is, ask, chosen), "{what}");
        }
    }

    #[test]
    fn the_menu_counts_down_only_to_what_was_chosen() {
        let ask = parse_unread("unread=500 GB drive\nwhy=old\ndefault=ask\n").unwrap();
        assert_eq!(ask, Unread { on: "500 GB drive".into(), old: true, macos: false, seen: alloc::vec![], sizes: alloc::vec![] });
        let ids = |lines: &str| parse_unread(&alloc::format!("unread=a\n{lines}")).unwrap().seen;
        assert_eq!(ids("seen=09090909090909090909090909090909\nseen=01000000000000000000000000000000\n"), alloc::vec![[9; 16], [1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]]);
        // a damaged line: what is left could miss the drive that is still there
        assert!(ids("seen=09090909090909090909090909090909\nseen=0909\n").is_empty());
        let both = |lines: &str| parse_unread(&alloc::format!("unread=a\n{lines}")).map(|u| (u.seen.len(), u.sizes)).unwrap();
        assert_eq!(both("seen=09090909090909090909090909090909\nsize=500107862016\n"), (1, alloc::vec![500107862016]));
        assert_eq!(both("seen=09090909090909090909090909090909\nsize=5x\n"), (0, alloc::vec![]));
        assert_eq!(both("seen=0909\nsize=5\n"), (0, alloc::vec![]));
        let mac = parse_unread("unread=a\nwhy=read\ndefault=macos\n").unwrap();
        assert!(mac.macos);
        assert_eq!(parse("unread=a\ndefault=macos\n"), None);
        assert_eq!(parse_unread("default=other\n"), None);
        // readable, macOS chosen, other ready, other drive gone, stopped by the guard
        for (what, readable, macos, other, gone, stopped, down) in [
            ("other first", true, false, true, false, false, true),
            ("macOS first", true, true, true, false, false, true),
            ("macOS once, with an entry missing", true, true, false, false, false, true),
            ("unread, ask", true, false, false, false, false, false),
            ("unread, macOS", true, true, false, false, false, true),
            ("unread, asked for once", true, true, false, false, false, true),
            ("damaged", false, false, false, false, false, false),
            ("damaged, macOS once", false, true, false, false, false, false),
            ("entry missing, other first", true, false, false, false, false, false),
            ("other drive not in the PC", true, false, false, true, false, true),
            ("damaged, nothing to be gone", false, false, false, true, false, false),
            ("stopped by the guard", true, false, true, false, true, false),
            ("stopped by the guard, macOS first", true, true, true, false, true, false),
        ] {
            assert_eq!(counts_down(readable, macos, other, gone, stopped), down, "{what}");
        }
    }

    #[test]
    fn an_entry_for_that_file_is_used_again_listed_or_not() {
        let mut v = alloc::vec![1u8, 0, 0, 0, 0, 0, b'W', 0, 0, 0];
        let mut list = alloc::vec![4u8, 1, 42, 0];
        list.extend([0; 20]);
        list.extend([7u8; 16]);
        list.extend([2, 2]);
        let path: alloc::vec::Vec<u8> = "EFI\\MS\\a.efi\0".encode_utf16().flat_map(u16::to_le_bytes).collect();
        list.extend([4, 4]);
        list.extend((path.len() as u16 + 4).to_le_bytes());
        list.extend(&path);
        list.extend([0x7f, 0xff, 4, 0]);
        v[4..6].copy_from_slice(&(list.len() as u16).to_le_bytes());
        v.extend(list);
        assert!(entry_starts(&v, &[7; 16], "\\efi\\ms\\A.EFI"));
        assert!(entry_active(&v) && !entry_active(&[0; 8]) && !entry_active(&[]));
        assert_eq!(entry_options(&v), b"");
        assert_eq!(entry_options(&[&v[..], b"WINDOWS"].concat()), b"WINDOWS");
        assert_eq!(entry_options(&v[..7]), b"");
        assert!(!entry_starts(&v, &[8; 16], "\\EFI\\MS\\a.efi"));
        assert_eq!(find_entry(&[3, 4], &[4, 9], |n| n == 9), Some(9), "outside the order");
        assert_eq!(find_entry(&[9, 4], &[4, 9], |n| n == 9 || n == 4), Some(9), "the order first");
        assert_eq!(find_entry(&[3], &[3], |_| false), None);
    }

    #[test]
    fn without_restarting_is_offered_only_where_the_restart_does_not_do_it() {
        assert!(!offers_direct(true, false));
        assert!(offers_direct(true, true) && offers_direct(false, false) && offers_direct(false, true));
    }

    #[test]
    fn the_two_ways_to_the_other_system_can_be_told_apart() {
        let name = "Windows on 500 GB Samsung drive";
        assert_eq!(label(Item::Other, name), name);
        assert_eq!(label(Item::Direct, name), "Windows without restarting");
        assert_eq!(short(name), "Windows");
        assert_eq!(label(Item::Direct, "the system on 1 TB drive"), "The system without restarting");
        assert_eq!(label(Item::Other, "the system on 1 TB drive"), "The system on 1 TB drive");
        assert!(help(Item::Other, true)[0].contains("Restarts") && help(Item::Direct, true)[0].contains("brings you back"));
        assert!(help(Item::Direct, true)[1].contains("recovery key"));
        assert_eq!(help(Item::Direct, false)[1], "", "a Linux has no recovery key to ask for");
        assert!(is_windows("\\EFI\\Microsoft\\Boot\\BOOTMGFW.EFI") && !is_windows("\\EFI\\debian\\shimx64.efi"));
        // the simulator finds the countdown by " in ": no line under the list may have it
        for item in [Item::Other, Item::MacOs, Item::Direct, Item::Restart] {
            for windows in [false, true] {
                // one line each, so that the list does not move when another line is chosen
                assert!(help(item, windows).iter().all(|l| !l.contains(" in ") && l.len() <= LINE), "{item:?}");
            }
        }
    }

    #[test]
    fn an_encrypted_windows_is_told_by_its_first_sector() {
        // the first bytes of C: of a Windows 11 build 26300, before and after BitLocker was turned on
        assert!(!is_bitlocker(b"\xeb\x52\x90NTFS    \0\x02\x08\0\0"));
        assert!(is_bitlocker(b"\xeb\x58\x90-FVE-FS-\0\x02\x08\0\0"));
        assert!(!is_bitlocker(b"") && !is_bitlocker(b"-FVE-FS-"));
        assert!(LOCKED.iter().all(|l| l.len() <= LINE && !l.contains(" in ")), "one line each");
        assert!(LOCKED_ANSWERS.iter().all(|l| l.len() + 3 <= LINE));
    }

    #[test]
    fn every_text_fits_the_narrowest_screen() {
        let long = "Windows Boot Manager on 500 GB Samsung drive ending in 1234567890ABCDEFGHIJKLMNO";
        let longest: String = long.chars().chain(core::iter::repeat('x')).take(80).collect();
        let one_word = "x".repeat(80);
        let mut texts: alloc::vec::Vec<String> = [
            "Which system should start?",
            "Starting macOS",
            "This PC does not restart into the other system by itself.",
            "This PC did not take the request to restart.",
            "Choose another line.",
            "The start-up settings could not be read.",
            "Run the Anathema installer again to set them.",
            "It can still be started without restarting.",
            "Choose it in the PC's boot menu.",
            "Check that its drive is plugged in.",
            "Its system is in the PC's boot menu.",
            "A drive in this PC could not be read.",
            "macOS starts without it.",
            "Arrows and Enter, or the number",
            "This is normal.",
        ]
        .map(String::from)
        .to_vec();
        for name in [long, &longest, &one_word] {
            for f in ["1  {}", "Starting {} in 10", "Restarting into {}...", "{} was not found.", "This PC can't restart into {}.", "{}: could not be read."] {
                texts.push(f.replace("{}", name));
            }
            texts.push(alloc::format!("3  {}", label(Item::Direct, name)));
        }
        for what in ["macOS", "Windows"] {
            for refused in [false, true] {
                texts.extend(not_started(what, false, refused).lines().map(String::from));
            }
        }
        for t in texts {
            let lines = wrap(&t);
            assert!(lines.iter().all(|l| l.len() <= LINE), "{t:?}: {lines:?}");
            // nothing is lost but the spaces at the breaks
            let bare = |s: &str| s.chars().filter(|c| *c != ' ').collect::<String>();
            assert_eq!(bare(&lines.concat()), bare(&t));
        }
        assert_eq!(wrap("1  Windows Boot Manager on 500 GB Samsung drive"), ["1  Windows Boot Manager on 500 GB Samsung", "   drive"]);
    }

    #[test]
    fn a_system_that_did_not_start_is_said_without_codes() {
        for (macos, refused) in [(false, false), (false, true), (true, false), (true, true)] {
            let said = not_started("Windows", macos, refused);
            assert!(said.starts_with("Windows could not be started.\n"), "{said}");
            assert!(!said.contains('_') && !said.contains('('), "{said}");
            assert_eq!(said.contains("Secure Boot"), refused);
        }
    }

    #[test]
    fn opencore_is_told_by_its_path() {
        assert!(is_opencore("\\EFI\\OC\\OpenCore.efi") && is_opencore("\\EFI\\oc\\Bootstrap.efi"));
        assert!(!is_opencore("\\EFI\\Microsoft\\Boot\\bootmgfw.efi") && !is_opencore(""));
    }

    fn attempt(returns: u8, unsure: u8, boot: Option<u32>, at: Option<u64>) -> Attempt {
        Attempt { returns, unsure, entry: 7, blind: 0, quick: 0, boot, at }
    }
    fn seen(boot_next: Option<u16>, boot: Option<u32>, now: Option<u64>) -> Seen {
        Seen { boot_next, boot, now }
    }

    #[test]
    fn boot_next_still_set_is_a_direct_return_whatever_else_says() {
        let a = attempt(0, 0, Some(10), Some(1000));
        assert_eq!(came(&a, &seen(Some(7), Some(50), Some(900_000))), Came::Back);
        assert_eq!(came(&a, &seen(Some(3), Some(12), None)), Came::Later, "somebody else's next start says nothing");
    }

    #[test]
    fn the_boot_counter_tells_without_a_clock() {
        let a = attempt(0, 0, Some(10), None);
        assert_eq!(came(&a, &seen(None, Some(11), None)), Came::Back);
        assert_eq!(came(&a, &seen(None, Some(12), None)), Came::Later);
        for broken in [Some(10), Some(3), None] {
            assert_eq!(came(&a, &seen(None, broken, None)), Came::Unknown, "{broken:?}");
        }
        // it goes before the clock
        let a = attempt(0, 0, Some(10), Some(1000));
        assert_eq!(came(&a, &seen(None, Some(13), Some(1100))), Came::Later, "between 30 s and 10 min the counter decides");
        assert_eq!(came(&a, &seen(None, Some(13), Some(1010))), Came::Back, "under 30 s the clock does");
        assert_eq!(came(&a, &seen(None, Some(11), Some(5000))), Came::Later);
    }

    #[test]
    fn the_clock_is_asked_only_when_the_counter_does_not_know() {
        let a = attempt(0, 0, None, Some(1000));
        assert_eq!(came(&a, &seen(None, None, Some(1030))), Came::Back);
        assert_eq!(came(&a, &seen(None, None, Some(5000))), Came::Later);
        for broken in [Some(1000), Some(500), None] {
            assert_eq!(came(&a, &seen(None, None, broken)), Came::Unknown, "{broken:?}");
        }
    }

    const GOOD: u8 = 0;
    const STUCK: u8 = 1;
    const NONE: u8 = 2;
    /// a counter that a warm restart does not raise: after the other system ran, only one up
    const LAZY: u8 = 3;
    /// a counter that goes up by two at each reset
    const DOUBLE: u8 = 4;

    /// Plays starts against a firmware: what it does with the counter and the clock, and whether the other system ran.
    /// Returns at which start (1 based) the menu stopped restarting.
    fn play(starts: u32, ran: bool, counter: u8, clock: u8, keeps_next: bool) -> Option<u32> {
        play_at(starts, ran, counter, clock, keeps_next, if ran { 40_000 } else { 20 })
    }

    /// `play`, with the time between two starts given.
    fn play_at(starts: u32, ran: bool, counter: u8, clock: u8, keeps_next: bool, gap: u64) -> Option<u32> {
        let (mut last, mut boot, mut now) = (None, 100u32, 10_000u64);
        for n in 1..=starts {
            let s = Seen {
                boot_next: (keeps_next && last.is_some()).then_some(7),
                boot: match counter { STUCK => Some(100), NONE => None, _ => Some(boot) },
                now: match clock { GOOD => Some(now), STUCK => Some(10_000), _ => None },
            };
            let counts = counted(last, &s);
            let before = blind_after(last, s.now);
            let quick = quick_now(last, s.now);
            if looping(counts, before.saturating_sub(1)) || quick >= QUICK_LIMIT {
                return Some(n);
            }
            last = Some(Attempt { returns: counts.0, unsure: counts.1, entry: 7, blind: before, quick, boot: s.boot, at: s.now });
            // the other system ran: another reset and much later; or straight back
            boot += match counter {
                LAZY => 1,
                DOUBLE => if ran { 4 } else { 2 },
                _ => if ran { 2 } else { 1 },
            };
            now += gap;
        }
        None
    }

    #[test]
    fn a_slow_direct_return_with_a_lying_counter_is_stopped_all_the_same() {
        // the firmware deletes BootNext and ignores it, and coming back takes a minute and a half
        for counter in [DOUBLE, NONE, STUCK] {
            let stopped = play_at(50, false, counter, GOOD, false, 90).expect("an endless loop");
            assert!(stopped <= u32::from(QUICK_LIMIT) + 1, "counter {counter}: {stopped}");
        }
    }

    #[test]
    fn a_healthy_pc_that_restarts_six_times_in_ten_minutes_never_waits() {
        assert_eq!(play_at(6, true, GOOD, GOOD, false, 100), None);
        // and a long gap starts the count again
        let a = Attempt { quick: 7, ..attempt(0, 0, Some(10), Some(1000)) };
        assert_eq!(quick_now(Some(a), Some(1599)), 8);
        assert_eq!(quick_now(Some(a), Some(1600)), 0);
        assert_eq!(quick_now(Some(a), None), 7);
    }

    #[test]
    fn with_a_clock_that_works_every_kind_of_counter_behaves() {
        for counter in [GOOD, STUCK, NONE, LAZY, DOUBLE] {
            assert_eq!(play(50, true, counter, GOOD, false), None, "counter {counter}");
            assert_eq!(play(50, false, counter, GOOD, false), Some(3), "counter {counter}");
        }
    }

    #[test]
    fn three_normal_starts_in_a_row_never_stop_the_menu() {
        for counter in [GOOD, STUCK, NONE, LAZY, DOUBLE] {
            for clock in [GOOD, STUCK, NONE] {
                // a counter that reads a warm restart as none, with no clock: may ask, at the third start
                let may_ask = counter == LAZY && clock != GOOD;
                assert_eq!(play(if may_ask { 2 } else { 3 }, true, counter, clock, false), None, "counter {counter} clock {clock}");
            }
        }
    }

    #[test]
    fn a_firmware_that_ignores_the_request_never_restarts_for_ever() {
        for counter in [GOOD, STUCK, NONE, LAZY, DOUBLE] {
            for clock in [GOOD, STUCK, NONE] {
                for keeps_next in [false, true] {
                    let stopped = play(50, false, counter, clock, keeps_next).expect("an endless loop");
                    // (a clock that stands still is only found out at the second restart: one more)
                    assert!(stopped <= u32::from(BLIND_LIMIT) + 2, "counter {counter} clock {clock} keeps {keeps_next}: {stopped}");
                }
            }
        }
    }

    #[test]
    fn the_sources_can_change_between_starts_and_a_normal_start_clears_the_count() {
        let back = counted(Some(attempt(0, 1, Some(10), None)), &seen(None, Some(11), None));
        assert_eq!(back, (1, 1));
        assert!(!looping(back, 0));
        assert!(looping(counted(Some(attempt(back.0, back.1, None, Some(1000))), &seen(None, None, Some(1020))), 0));
        assert_eq!(counted(Some(attempt(1, 1, Some(10), None)), &seen(None, Some(20), None)), (0, 0));
        let a = attempt(1, 2, Some(9), None);
        assert_eq!(Attempt::read(&a.bytes()), Some(a));
        assert_eq!(Attempt::read(b"old"), None);
    }

    #[test]
    fn a_new_entry_never_takes_a_number_that_is_spoken_for() {
        assert_eq!(new_number(&[1, 0, 3]), Some(2));
        assert_eq!(new_number(&[]), Some(0));
    }
}
