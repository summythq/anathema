//! `\anathema\start.cfg` and the boot entries, as the start menu, the loader and the update helper read them.
//!
//! The installer writes `default`, `name`, `part` and `path`. The helper adds the app's requests (`once`, `want`), the
//! menu answers (`ask`, `starts`, `refused`). A menu from before these lines passes over them.
#![cfg_attr(not(test), no_std)]

extern crate alloc;

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

/// A start menu with this text in it follows the requests.
pub const MENU_KNOWS: &str = "anathema-start-once 1";
/// A loader with this text in it sends the start after macOS to the menu.
pub const LOADER_KNOWS: &str = "anathema-boot-next 1";
/// The size of the file once it can be changed: one sector, so a change is there whole or not at all.
pub const LEN: usize = 512;
/// The start menu's own place, which our boot entry names.
pub const MENU_PATH: &str = "\\EFI\\Anathema\\menu.efi";

/// Where the kernel's log stays in RAM over a restart, and in it the mark that macOS was shut down.
pub const LOG_AREA_PA: u64 = 0x600_0000;
pub const LOG_AREA_MAGIC: &[u8; 8] = b"ANXLOG01";
pub const HDR_HALT: u64 = 0x11;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Choice {
    MacOs,
    Other,
    Ask,
}

impl Choice {
    pub fn word(self) -> &'static str {
        match self {
            Choice::MacOs => "macos",
            Choice::Other => "other",
            Choice::Ask => "ask",
        }
    }
    pub fn of(word: &str) -> Option<Choice> {
        [Choice::MacOs, Choice::Other, Choice::Ask].into_iter().find(|c| c.word() == word)
    }
}

/// A settings file that is ours and whole.
#[derive(Clone, Debug, PartialEq)]
pub struct Cfg {
    pub macos_first: bool,
    pub name: String,
    /// the other system's boot partition, as the partition table stores its id
    pub partition: [u8; 16],
    pub path: String,
    pub ask: bool,
    pub once: Option<Choice>,
    pub want: Option<Choice>,
    /// what the menu last found the PC does by itself
    pub starts: Option<Choice>,
    /// the PC did not keep the boot order that was wanted
    pub refused: bool,
    /// none of this on this PC
    pub off: bool,
}

/// 32 hex digits.
pub fn id(value: &str) -> Option<[u8; 16]> {
    if value.len() != 32 || !value.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let mut id = [0u8; 16];
    for (i, b) in id.iter_mut().enumerate() {
        *b = u8::from_str_radix(&value[2 * i..2 * i + 2], 16).ok()?;
    }
    Some(id)
}

/// None for anything that is not wholly understood: such a file is never changed.
pub fn read(text: &str) -> Option<Cfg> {
    if !text.ends_with('\n') {
        return None;
    }
    let (mut default, mut name, mut partition, mut path) = (None, None, None, None);
    let (mut ask, mut once, mut want, mut starts, mut refused, mut off) = (None, None, None, None, None, None);
    fn put<T>(to: &mut Option<T>, v: T) -> Option<()> {
        to.replace(v).is_none().then_some(())
    }
    for line in text.lines().filter(|l| !l.is_empty()) {
        let (key, value) = line.split_once('=')?;
        let flag = |v: &str| matches!(v, "0" | "1").then_some(v == "1");
        match key {
            "default" => put(&mut default, Choice::of(value).filter(|c| *c != Choice::Ask)? == Choice::MacOs)?,
            "name" => put(&mut name, String::from(value))?,
            "part" => put(&mut partition, id(value)?)?,
            "path" => put(&mut path, String::from(value))?,
            "ask" => put(&mut ask, flag(value)?)?,
            "once" => put(&mut once, Choice::of(value).filter(|c| *c != Choice::Ask)?)?,
            "want" => put(&mut want, Choice::of(value)?)?,
            "starts" => put(&mut starts, Choice::of(value)?)?,
            "refused" => put(&mut refused, flag(value)?)?,
            "next" => put(&mut off, (value == "off").then_some(true)?)?,
            _ => return None,
        }
    }
    let (name, path) = (name.filter(|n| !n.is_empty())?, path.filter(|p: &String| p.starts_with('\\'))?);
    Some(Cfg {
        macos_first: default?,
        name,
        partition: partition?,
        path,
        ask: ask.unwrap_or(false),
        once,
        want,
        starts,
        refused: refused.unwrap_or(false),
        off: off.unwrap_or(false),
    })
}

/// `text` with these lines set, or with None taken out, as a file of [`LEN`] bytes. None when it does not fit.
pub fn changed(text: &str, lines: &[(&str, Option<&str>)]) -> Option<String> {
    let mut out: String = text
        .lines()
        .filter(|l| !l.is_empty() && !lines.iter().any(|(k, _)| l.split_once('=').is_some_and(|(key, _)| key == *k)))
        .map(|l| format!("{l}\n"))
        .collect();
    for (key, value) in lines {
        if let Some(value) = value {
            out.push_str(&format!("{key}={value}\n"));
        }
    }
    // empty lines fill the sector
    let fill = LEN.checked_sub(out.len())?;
    out.extend(core::iter::repeat_n('\n', fill));
    Some(out)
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
            let p: Vec<u16> = data.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).take_while(|u| *u != 0).collect();
            same_file = String::from_utf16_lossy(&p).trim_start_matches('\\').eq_ignore_ascii_case(path.trim_start_matches('\\'));
        }
        list = &list[n..];
    }
    same_partition && same_file
}

/// The entry to use for a system: one for exactly its file, in the order first, then among those the order does not
/// list. Only when there is none is one made, so they never pile up.
pub fn find_entry(order: &[u16], all: &[u16], matches: impl Fn(u16) -> bool) -> Option<u16> {
    order.iter().chain(all.iter()).copied().find(|n| matches(*n))
}

/// The boot order for a choice, as the installer makes it: macOS or asking, ours then the other; the other, it first
/// and ours last. Nothing that was in the order goes.
pub fn order_for(order: &[u16], ours: u16, other: u16, choice: Choice) -> Vec<u16> {
    let rest = order.iter().copied().filter(|n| *n != ours && *n != other);
    match choice {
        Choice::Other => [other].into_iter().chain(rest).chain([ours]).collect(),
        Choice::MacOs | Choice::Ask => [ours, other].into_iter().chain(rest).collect(),
    }
}

/// What the PC does by itself, by the first entry of the order that is switched on. `ours`: that entry starts us.
pub fn starts(ours: bool, other: bool, cfg: &Cfg) -> Option<Choice> {
    match (ours, other) {
        (true, _) if cfg.ask && !cfg.off => Some(Choice::Ask),
        (true, _) if cfg.macos_first => Some(Choice::MacOs),
        // our menu first, and it counts down to the other
        (true, _) | (_, true) => Some(Choice::Other),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OLD: &str = "default=other\nname=Windows on a drive\npart=01010101010101010101010101010101\npath=\\EFI\\Microsoft\\Boot\\bootmgfw.efi\n";

    #[test]
    fn a_file_that_is_not_wholly_understood_is_none() {
        let c = read(OLD).unwrap();
        assert!(!c.macos_first && !c.ask && c.once.is_none() && c.partition == [1; 16]);
        for bad in ["", "unread=a\ndefault=ask\n", "default=ask\nname=a\npart=01010101010101010101010101010101\npath=\\a\n"] {
            assert_eq!(read(bad), None, "{bad}");
        }
        for more in ["new=1\n", "once=ask\n", "want=x\n", "default=macos\n", "junk\n", "next=on\n"] {
            assert_eq!(read(&format!("{OLD}{more}")), None, "{more}");
        }
        assert_eq!(read(OLD.trim_end()), None, "cut short");
    }

    #[test]
    fn a_change_keeps_the_other_lines_and_fills_one_sector() {
        let a = changed(OLD, &[("once", Some("other"))]).unwrap();
        assert_eq!(a.len(), LEN);
        assert_eq!(read(&a).unwrap().once, Some(Choice::Other));
        let b = changed(&a, &[("once", None), ("default", Some("macos")), ("starts", Some("ask"))]).unwrap();
        let c = read(&b).unwrap();
        assert_eq!((b.len(), c.once, c.macos_first, c.starts, &c.name[..]), (LEN, None, true, Some(Choice::Ask), "Windows on a drive"));
        assert_eq!(changed(&format!("{OLD}{}", "x".repeat(500)), &[]), None);
    }

    #[test]
    fn the_order_moves_the_two_and_loses_nothing() {
        assert_eq!(order_for(&[3, 1, 2], 1, 3, Choice::MacOs), [1, 3, 2]);
        assert_eq!(order_for(&[1, 3, 2], 1, 3, Choice::Other), [3, 2, 1]);
        assert_eq!(order_for(&[2], 1, 3, Choice::Ask), [1, 3, 2]);
    }

    #[test]
    fn what_the_pc_does_by_itself() {
        let mut c = read(OLD).unwrap();
        assert_eq!((starts(true, false, &c), starts(false, true, &c), starts(false, false, &c)), (Some(Choice::Other), Some(Choice::Other), None));
        c.ask = true;
        assert_eq!((starts(true, false, &c), starts(false, true, &c)), (Some(Choice::Ask), Some(Choice::Other)));
    }
}
