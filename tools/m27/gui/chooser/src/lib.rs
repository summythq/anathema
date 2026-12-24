//! The rules of the start menu, apart from the firmware so they can be tested on the host.
#![cfg_attr(not(test), no_std)]

extern crate alloc;

use alloc::string::String;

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
                if value.len() != 32 || !value.bytes().all(|b| b.is_ascii_hexdigit()) {
                    return None;
                }
                for (i, b) in s.partition.iter_mut().enumerate() {
                    *b = u8::from_str_radix(&value[2 * i..2 * i + 2], 16).ok()?;
                }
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
}

pub fn parse_unread(text: &str) -> Option<Unread> {
    let value = |key: &str| text.lines().find_map(|l| l.trim().strip_prefix(key)?.strip_prefix('='));
    let on: String = value("unread")?.chars().filter(|c| c.is_ascii() && !c.is_ascii_control()).take(80).collect();
    (!on.is_empty()).then(|| Unread { on, old: value("why") == Some("old"), macos: value("default") == Some("macos") })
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
        Item::MacOs | Item::Restart => ["", ""],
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

/// Whether the menu counts down: only to what was chosen. `readable`: the settings were understood (of either kind).
/// `macos`: macOS is the choice, by default or asked for this once. `other_ready`: the other system is there, has its
/// entry, and nothing is wrong with it. `stopped`: the loop guard.
pub fn counts_down(readable: bool, macos: bool, other_ready: bool, stopped: bool) -> bool {
    readable && !stopped && (macos || other_ready)
}

/// Whether a boot entry is switched on (the first bit of its attributes).
pub fn entry_active(value: &[u8]) -> bool {
    value.first().is_some_and(|a| a & 1 != 0)
}

/// Whether a boot entry (`value`: the variable without its attributes' four bytes, preceded by them) starts exactly
/// this file on this partition. Paths compare without case and without the first backslash.
pub fn entry_starts(value: &[u8], partition: &[u8; 16], path: &str) -> bool {
    let Some(len) = value.get(4..6).map(|b| u16::from_le_bytes([b[0], b[1]]) as usize) else { return false };
    let mut at = 6;
    while value.get(at..at + 2).is_some_and(|u| u != [0, 0]) {
        at += 2;
    }
    let Some(mut list) = value.get(at + 2..at + 2 + len) else { return false };
    let (mut same_partition, mut same_file) = (false, false);
    while list.len() >= 4 {
        let n = u16::from_le_bytes([list[2], list[3]]) as usize;
        if n < 4 || n > list.len() || list[0] == 0x7f {
            break;
        }
        let data = &list[4..n];
        if list[0] == 4 && list[1] == 1 {
            same_partition = data.get(20..36) == Some(&partition[..]);
        }
        if list[0] == 4 && list[1] == 4 {
            let p: alloc::vec::Vec<u16> = data.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).take_while(|u| *u != 0).collect();
            same_file = String::from_utf16_lossy(&p).trim_start_matches('\\').eq_ignore_ascii_case(path.trim_start_matches('\\'));
        }
        list = &list[n..];
    }
    same_partition && same_file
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

/// The entry to use for the other system: one for exactly its file, in the order first, then among those the order does
/// not list. Only when there is none is one made, so they never pile up.
pub fn find_entry(order: &[u16], all: &[u16], matches: impl Fn(u16) -> bool) -> Option<u16> {
    order.iter().chain(all.iter()).copied().find(|n| matches(*n))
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

/// The number for a new boot entry: in no entry, and not listed by the boot order or BootNext, which can still name one
/// that is gone (a new entry with that number would take over its place).
pub fn new_number(taken: &[u16]) -> Option<u16> {
    (0..=u16::MAX).find(|n| !taken.contains(n))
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
    fn the_menu_counts_down_only_to_what_was_chosen() {
        let ask = parse_unread("unread=500 GB drive\nwhy=old\ndefault=ask\n").unwrap();
        assert_eq!(ask, Unread { on: "500 GB drive".into(), old: true, macos: false });
        let mac = parse_unread("unread=a\nwhy=read\ndefault=macos\n").unwrap();
        assert!(mac.macos);
        assert_eq!(parse("unread=a\ndefault=macos\n"), None);
        assert_eq!(parse_unread("default=other\n"), None);
        // readable, macOS chosen, other ready, stopped by the guard
        for (what, readable, macos, other, stopped, down) in [
            ("other first", true, false, true, false, true),
            ("macOS first", true, true, true, false, true),
            ("macOS once, with an entry missing", true, true, false, false, true),
            ("unread, ask", true, false, false, false, false),
            ("unread, macOS", true, true, false, false, true),
            ("unread, asked for once", true, true, false, false, true),
            ("damaged", false, false, false, false, false),
            ("damaged, macOS once", false, true, false, false, false),
            ("entry missing, other first", true, false, false, false, false),
            ("stopped by the guard", true, false, true, true, false),
            ("stopped by the guard, macOS first", true, true, true, true, false),
        ] {
            assert_eq!(counts_down(readable, macos, other, stopped), down, "{what}");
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
