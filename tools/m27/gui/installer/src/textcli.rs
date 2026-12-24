//! `anathema-boot`: what the text installer (tools/m27/online) asks of this crate, so that drives are judged, other
//! systems found, boot files placed and the start menu set up by the same code in both installers. One command per
//! run, one JSON object on standard output, the log on standard error.
//!
//!   drives                          every drive, and why one is not offered
//!   find --disk sda [--beside]      the other system, and the question to ask about it
//!   place --disk sda --generation N --esp 1 --macos 2 --build 3 --out DIR --start other|macos [--beside]
//!                                   boot files, final partition table and boot entries, as the graphical one finishes
//!   change --disk sda [--start other|macos|drive]
//!                                   "Change which system starts first": what was found, or the change
//!   repair --disk sda               the start menu and the boot order put back as they were chosen
//!   once --disk sda                 one start of macOS
//!   account                         the rules for name, account name and password (JSON on standard input)
//!   keyboards                       the keyboard layouts
//!   keymap --layout de              makes the PC's own screen and keyboard type with that layout
//!
//! For a loader on an EFI partition that other systems use too: `--esp N` (its number on the drive) on change, repair
//! and once. `--menu FILE` says where the start menu is, when not in the installer image.

use crate::keymap::{self, DEAD};
use crate::model::*;
use serde_json::{json, Value};

/// The question before installing. None: there is nothing to choose.
pub fn question(other: &OtherSystem) -> Option<Value> {
    let choice = |value: &str, label: &str| json!({"value": value, "label": label});
    let after = |start| crate::model::after_line(other, start);
    match other {
        OtherSystem::Named { name, .. } => Some(json!({
            "title": WHICH_SYSTEM,
            "intro": [],
            "choices": [choice("other", &start_label(name, Start::Other)), choice("macos", &start_label(name, Start::MacOs))],
            "macos_note": anyway_line(name),
            "notes": if name.starts_with("OpenCore") { vec![OPENCORE_NOTE] } else { vec![] },
            "after": {"other": after(Start::Other), "macos": after(Start::MacOs)},
        })),
        OtherSystem::Unclear { on, old } => Some(json!({
            "title": WHICH_SYSTEM,
            "intro": [unread_line(on, *old)],
            "choices": [choice("other", ASK_EVERY_START), choice("macos", "macOS")],
            "macos_note": "",
            "notes": [],
            "after": {"other": after(Start::Other), "macos": after(Start::MacOs)},
        })),
        OtherSystem::Looking | OtherSystem::None => None,
    }
}

/// The question on an installation that is there already.
pub fn plan_question(plan: &BootMovePlan) -> Option<Value> {
    let other = match (&plan.other, &plan.unclear) {
        (Some(name), _) => OtherSystem::Named { name: name.clone(), on: String::new() },
        (None, Some((on, old))) => OtherSystem::Unclear { on: on.clone(), old: *old },
        (None, None) => return None,
    };
    question(&other)
}

/// What the Done screen of the graphical installer says about starting, in its order.
pub fn done_lines(outcome: Option<&Outcome>, entry: Option<&BootEntry>, beside: bool, vendor: &str) -> Vec<String> {
    match outcome {
        Some(o) => vec![installed_other_first(o, vendor).unwrap_or_else(|| start_text(o, vendor))],
        None if beside => vec![after_beside_text(entry)],
        None => vec![],
    }
}

/// The rules for what is present in `asked`.
pub fn account(asked: &Value) -> Value {
    let text = |k: &str| asked.get(k).and_then(Value::as_str);
    json!({
        "name": text("full_name").and_then(name_problem),
        "user": text("user").and_then(user_problem),
        "password": text("password").and_then(password_problem),
        "warning": text("password").filter(|p| !keymap::same_on_macos(text("layout").unwrap_or("us"), p)).map(|_| PASSWORD_KEYS_WARNING),
        "suggested": text("full_name").map(suggest_user),
    })
}

pub fn keyboards() -> Value {
    json!({"keyboards": keymap::layouts().iter().map(|l| json!({"id": l.id, "name": l.name})).collect::<Vec<_>>()})
}

// ---- the Linux console's own keymap -------------------------------------------------------------------------------

const KT_LATIN: u16 = 0;
const KT_LETTER: u16 = 11;
const KT_DEAD2: u16 = 13;

/// The character a dead key shows by itself. The tables name dead keys by their combining accent; the console's dead
/// keys carry 8 bits, and these are what it composes with.
fn spacing(accent: u32) -> Option<u32> {
    keymap::compositions().find(|&(a, base, _)| a == accent && base == u32::from(' ')).map(|(.., c)| c)
}

/// One entry of the console's keymap, as KDSKBENT takes it in Unicode mode. None: the console has no way to say it.
fn value(c: u32) -> Option<u16> {
    if c >= DEAD {
        let accent = spacing(c - DEAD)?;
        // an accent beyond 8 bits can't be a dead key here: it is typed as itself
        return if accent <= 0xff { Some(KT_DEAD2 << 8 | accent as u16) } else { value(accent) };
    }
    match c {
        0 => None,
        1..=0xff => {
            let kind = if char::from_u32(c).is_some_and(char::is_alphabetic) { KT_LETTER } else { KT_LATIN };
            Some(kind << 8 | c as u16)
        }
        // what a code point up to here is given as; the kernel turns it back
        0x100..=0xefff => Some(c as u16 ^ 0xf000),
        _ => None,
    }
}

/// The keys a layout sets: (table, key code, value). The tables are plain, Shift, AltGr and Shift with AltGr, and the
/// key codes of the console are those the layouts are written in.
pub fn console_keys(layout: &keymap::Layout) -> Vec<(u8, u8, u16)> {
    let mut out = vec![];
    for (code, level) in layout.keys() {
        let Ok(code) = u8::try_from(code) else { continue };
        for table in 0..4usize {
            // as the graphical installer types: AltGr with nothing on it gives the plain character
            let c = if table >= 2 && level[table] == 0 { level[table - 2] } else { level[table] };
            if let Some(v) = value(c) {
                out.push((table as u8, code, v));
            }
        }
    }
    out.sort();
    out
}

/// (accent, base, result) for the dead keys of a layout, the accent as the dead key carries it.
pub fn console_compositions(layout: &keymap::Layout) -> Vec<[u32; 3]> {
    let used: Vec<(u32, u32)> = layout.keys().flat_map(|(_, l)| l).filter(|&c| c >= DEAD).filter_map(|c| spacing(c - DEAD).filter(|s| *s <= 0xff).map(|s| (c - DEAD, s))).collect();
    let mut out: Vec<[u32; 3]> = keymap::compositions().filter_map(|(a, base, c)| used.iter().find(|u| u.0 == a).map(|u| [u.1, base, c])).collect();
    out.sort();
    out.dedup();
    // letters first: the table has 256 places
    out.sort_by_key(|[_, base, _]| !char::from_u32(*base).is_some_and(|c| c.is_ascii_alphabetic() || c == ' '));
    out.truncate(256);
    out
}

#[cfg(target_os = "linux")]
mod linux {
    use super::*;
    use crate::gpt;
    use crate::platform::linux::{disks, target, Linux};
    use crate::platform::{Platform, Target};
    use std::fs::{File, OpenOptions};
    use std::io::Read;
    use std::os::fd::AsRawFd;
    use std::path::{Path, PathBuf};

    fn note(line: &str) {
        eprintln!("{line}");
    }

    fn arg<'a>(args: &'a [String], name: &str) -> Option<&'a str> {
        args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).map(String::as_str)
    }
    fn need<'a>(args: &'a [String], name: &str) -> Result<&'a str, String> {
        arg(args, name).ok_or_else(|| format!("{name} is missing"))
    }

    fn disk(id: &str) -> Result<Disk, String> {
        disks::list().into_iter().find(|d| d.id == id).ok_or_else(|| "the drive is no longer there".into())
    }

    fn start_of(word: &str) -> Result<Start, String> {
        match word {
            "other" => Ok(Start::Other),
            "macos" => Ok(Start::MacOs),
            _ => Err(format!("{word:?} is not a choice")),
        }
    }

    fn drives() -> Value {
        let all = disks::list();
        let list: Vec<Value> = all
            .iter()
            .map(|d| {
                let code = |r: &Refusal| match r {
                    Refusal::TooSmall { .. } => "TooSmall".to_string(),
                    Refusal::Sector(_) => "Sector".to_string(),
                    other => format!("{other:?}"),
                };
                json!({
                    "id": d.id, "model": d.model, "serial": d.serial, "size": d.size, "generation": d.generation,
                    "friendly": drive_name(&all, d), "table": d.table, "unrecognised": d.unrecognised,
                    "refusal": d.refusal.as_ref().map(code), "why": d.refusal.as_ref().map(refusal_text),
                    "beside_refusal": d.beside_refusal().as_ref().map(code), "beside_why": d.beside_refusal().as_ref().map(refusal_text),
                    "blank_partitions": d.parts.iter().filter(|p| p.blank && !p.reserved).map(|p| p.number).collect::<Vec<_>>(),
                    "installed": d.loader && d.systems.iter().any(|s| s == "macOS (Anathema)"),
                })
            })
            .collect();
        json!({ "drives": list })
    }

    fn find(args: &[String]) -> Result<Value, String> {
        let disk = disk(need(args, "--disk")?)?;
        // only whether the drive is erased whole matters to the look
        let place = if args.iter().any(|a| a == "--beside") { Place::Beside(Region { start: 0, size: 0, partition: None }) } else { Place::Whole };
        let other = target::other_system(&disk, &place);
        Ok(json!({ "other": other, "question": question(&other) }))
    }

    /// The partitions the text installer made, as the finishing step of the graphical one wants them.
    fn target_of(args: &[String]) -> Result<Target, String> {
        let disk = disk(need(args, "--disk")?)?;
        if disk.generation != need(args, "--generation")? {
            return Err("the drive was removed or replaced".into());
        }
        let dev = File::open(Path::new("/dev").join(&disk.id)).map_err(|e| format!("opening the drive: {e}"))?;
        let entries = gpt::entries_to_look_at(&dev, disk.size / 512);
        let (mut numbers, mut unique, mut sizes) = ([0u32; 3], [[0u8; 16]; 3], [0u64; 3]);
        for (i, (flag, name)) in [("--esp", gpt::NAME_ESP), ("--macos", gpt::NAME_MACOS), ("--build", gpt::NAME_BUILD)].into_iter().enumerate() {
            let n: u32 = need(args, flag)?.parse().map_err(|_| format!("{flag} is not a number"))?;
            let e = entries.iter().find(|e| e.number == n && e.name == name).ok_or_else(|| format!("partition {n} is not the {name:?} partition"))?;
            (numbers[i], unique[i], sizes[i]) = (n, e.unique, (e.last + 1 - e.first) * 512);
        }
        let node = |n: u32| PathBuf::from("/dev").join(disks::part_name(&disk.id, n));
        let place = if args.iter().any(|a| a == "--beside") { Place::Beside(Region { start: 0, size: 0, partition: None }) } else { Place::Whole };
        Ok(Target { layout: Layout { esp: sizes[0], macos: sizes[1], scratch: sizes[2] }, work: target::WORK.into(), esp_dev: node(numbers[0]), macos_dev: node(numbers[1]), place, numbers, unique, disk })
    }

    fn place(args: &[String]) -> Result<Value, String> {
        let target = target_of(args)?;
        let out = PathBuf::from(need(args, "--out")?);
        target::choose_start(start_of(need(args, "--start")?)?);
        let done = (|| {
            // refuses when that partition is not on the chosen drive any more
            let mut esp = target.clone();
            esp.macos_dev = target.esp_dev.clone();
            target::volume_target(&esp)?;
            // 32 bit also below 512 MiB: the drive list only reads FAT32
            let made = std::process::Command::new("mkfs.vfat").args(["-F", "32", "-n", "EFI"]).arg(&target.esp_dev).output().map_err(|e| format!("mkfs.vfat: {e}"))?;
            if !made.status.success() {
                return Err(format!("mkfs.vfat: {}", String::from_utf8_lossy(&made.stderr).trim()));
            }
            target::write_system(&target, &out, &|_, _| {}, &note)
        })();
        if let Err(e) = done {
            let _ = target::finish(&target, false, &note);
            return Err(e);
        }
        target::finish(&target, true, &note)?;
        let (entry, outcome) = (target::last_boot_entry(), target::last_outcome());
        let said = done_lines(outcome.as_ref(), entry.as_ref(), matches!(target.place, Place::Beside(_)), &Linux::new().vendor());
        Ok(json!({ "boot_entry": entry, "outcome": outcome, "said": said }))
    }

    fn change(args: &[String]) -> Result<Value, String> {
        let disk = disk(need(args, "--disk")?)?;
        match arg(args, "--start") {
            None => {
                let plan = target::boot_move_plan(&disk)?;
                Ok(json!({ "question": plan_question(&plan), "plan": plan }))
            }
            Some("drive") => Ok(json!({ "said": target::boot_move(&disk, None, &note)? })),
            Some(word) => Ok(json!({ "said": target::boot_move(&disk, Some(start_of(word)?), &note)? })),
        }
    }

    #[repr(C)]
    struct Entry {
        table: u8,
        index: u8,
        value: u16,
    }
    #[repr(C)]
    struct Compositions {
        count: u32,
        all: [[u32; 3]; 256],
    }

    fn keymap_to_console(id: &str) -> Result<Value, String> {
        const KDGKBENT: libc::c_ulong = 0x4B46;
        const KDSKBENT: libc::c_ulong = 0x4B47;
        const KDSKBMODE: libc::c_ulong = 0x4B45;
        const KDSKBDIACRUC: libc::c_ulong = 0x4BFB;
        const K_UNICODE: libc::c_ulong = 3;
        const K_HOLE: u16 = 0x0200;
        let layout = keymap::find(id).ok_or("there is no such keyboard layout")?;
        let console = OpenOptions::new().read(true).write(true).open("/dev/tty0").map_err(|e| format!("/dev/tty0: {e}"))?;
        let fd = console.as_raw_fd();
        let failed = || format!("setting the keyboard: {}", std::io::Error::last_os_error());
        if unsafe { libc::ioctl(fd, KDSKBMODE as libc::Ioctl, K_UNICODE) } != 0 {
            return Err(failed());
        }
        let set = |table: u8, index: u8, value: u16| {
            let e = Entry { table, index, value };
            (unsafe { libc::ioctl(fd, KDSKBENT as libc::Ioctl, &e) } == 0).then_some(()).ok_or_else(failed)
        };
        let get = |table: u8, index: u8| {
            let mut e = Entry { table, index, value: 0 };
            (unsafe { libc::ioctl(fd, KDGKBENT as libc::Ioctl, &mut e) } == 0).then_some(e.value)
        };
        // a table that did not exist is all holes, Shift and AltGr themselves too: they would stick down
        for index in 1..=127u8 {
            let Some(plain) = get(0, index).filter(|v| *v != K_HOLE) else { continue };
            for table in 1..4u8 {
                if get(table, index).is_none_or(|v| v == K_HOLE) {
                    set(table, index, plain)?;
                }
            }
        }
        for (table, index, value) in console_keys(layout) {
            set(table, index, value)?;
        }
        let list = console_compositions(layout);
        let mut all = Compositions { count: list.len() as u32, all: [[0; 3]; 256] };
        all.all[..list.len()].copy_from_slice(&list);
        if unsafe { libc::ioctl(fd, KDSKBDIACRUC as libc::Ioctl, &all) } != 0 {
            return Err(failed());
        }
        Ok(json!({ "layout": layout.id, "name": layout.name }))
    }

    pub fn run(args: &[String]) -> Result<Value, String> {
        let rest = args.get(1..).unwrap_or_default();
        std::fs::create_dir_all("/run/anathema").map_err(|e| e.to_string())?;
        if let Some(menu) = arg(rest, "--menu") {
            target::use_menu(menu.into());
        }
        // (place has its own --esp: the boot partition it makes)
        if let Some(n) = arg(rest, "--esp").filter(|_| args.first().is_some_and(|c| c != "place")) {
            target::use_esp(n.parse().map_err(|_| "--esp is not a number".to_string())?);
        }
        match args.first().map(String::as_str) {
            Some("drives") => Ok(drives()),
            Some("find") => find(rest),
            Some("place") => place(rest),
            Some("change") => change(rest),
            Some("repair") => {
                let disk = disk(need(rest, "--disk")?)?;
                let start = target::saved_start(&disk)?;
                Ok(json!({ "start": start, "said": target::boot_move(&disk, Some(start), &note)? }))
            }
            Some("once") => target::start_macos_once(&disk(need(rest, "--disk")?)?, &note).map(|()| json!({})),
            Some("account") => {
                let mut text = String::new();
                std::io::stdin().read_to_string(&mut text).map_err(|e| e.to_string())?;
                serde_json::from_str(&text).map(|v| account(&v)).map_err(|e| format!("not JSON: {e}"))
            }
            Some("keyboards") => Ok(keyboards()),
            Some("keymap") => keymap_to_console(need(rest, "--layout")?),
            _ => Err("usage: anathema-boot drives | find | place | change | repair | once | account | keyboards | keymap".into()),
        }
    }
}

#[cfg(target_os = "linux")]
pub use linux::run;

#[cfg(not(target_os = "linux"))]
pub fn run(args: &[String]) -> Result<Value, String> {
    match args.first().map(String::as_str) {
        Some("keyboards") => Ok(keyboards()),
        _ => Err("this works on the installer's Linux only".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_other_system_is_the_preselected_choice_in_the_graphical_words() {
        let q = question(&OtherSystem::Named { name: "Windows on Disk".into(), on: "Disk".into() }).unwrap();
        assert_eq!(q["title"], "Which system should start when you turn on this PC?");
        assert_eq!(q["choices"][0]["value"], "other", "first is the preselected one");
        assert_eq!(q["choices"][0]["label"], start_label("Windows on Disk", Start::Other));
        assert_eq!(q["choices"][1]["value"], "macos");
        assert_eq!(q["notes"].as_array().unwrap().len(), 0);
        assert!(question(&OtherSystem::Named { name: "OpenCore on Disk".into(), on: "Disk".into() }).unwrap()["notes"][0].is_string());
        let q = question(&OtherSystem::Unclear { on: "Disk".into(), old: true }).unwrap();
        assert_eq!(q["choices"][0]["label"], "Ask me at every start");
        assert!(question(&OtherSystem::None).is_none());
    }

    #[test]
    fn the_change_menu_asks_only_where_there_is_something_to_choose() {
        let plan = |other: Option<&str>, unclear: Option<(&str, bool)>| BootMovePlan { can_go_back: true, other: other.map(str::to_string), unclear: unclear.map(|(a, b)| (a.to_string(), b)), found: vec![], list: vec![] };
        assert_eq!(plan_question(&plan(Some("Ubuntu on Disk"), None)).unwrap()["choices"][0]["value"], "other");
        assert_eq!(plan_question(&plan(None, Some(("Disk", false)))).unwrap()["choices"][1]["label"], "macOS");
        assert!(plan_question(&plan(None, None)).is_none());
    }

    #[test]
    fn done_says_what_the_graphical_one_says() {
        let o = Outcome { other: "Windows".into(), asked: Start::Other, kept: true, unread: false, old: false };
        assert_eq!(done_lines(Some(&o), None, false, "Dell Inc."), vec![installed_other_first(&o, "Dell Inc.").unwrap()]);
        let mac = Outcome { asked: Start::MacOs, ..o };
        assert_eq!(done_lines(Some(&mac), None, true, ""), vec![start_text(&mac, "")]);
        assert_eq!(done_lines(None, None, true, ""), vec![after_beside_text(None)]);
        assert!(done_lines(None, None, false, "").is_empty());
    }

    #[test]
    fn the_account_rules_are_the_graphical_ones() {
        let a = account(&json!({"full_name": "Zoë Öberg"}));
        assert_eq!((a["name"].clone(), a["suggested"].clone(), a["user"].clone()), (Value::Null, json!("zoe"), Value::Null));
        assert!(account(&json!({"full_name": "  "}))["name"].is_string());
        for bad in ["", "1a", "root", "a b", "Admin"] {
            assert!(account(&json!({ "user": bad }))["user"].is_string(), "{bad}");
        }
        assert!(account(&json!({"password": "abc"}))["password"].is_string());
        let a = account(&json!({"password": "a<bc", "layout": "de"}));
        assert_eq!((a["password"].clone(), a["warning"].clone()), (Value::Null, json!(PASSWORD_KEYS_WARNING)));
        assert!(account(&json!({"password": "abcd", "layout": "us"}))["warning"].is_null());
    }

    #[test]
    fn the_console_types_what_the_graphical_installer_types() {
        let find = |id: &str, table: u8, code: u8| console_keys(keymap::find(id).unwrap()).into_iter().find(|e| e.0 == table && e.1 == code).map(|e| e.2);
        // German: y and z swapped, as letters so that Caps Lock turns them; AltGr+Q is @
        assert_eq!(find("de", 0, 21), Some(0x0b00 | u16::from(b'z')));
        assert_eq!(find("de", 1, 44), Some(0x0b00 | u16::from(b'Y')));
        assert_eq!(find("de", 2, 16), Some(u16::from(b'@')));
        let de = keymap::find("de").unwrap();
        let (code, level) = de.keys().find(|(_, l)| l[0] != 0 && l[2] == 0).expect("a key with nothing on AltGr");
        assert_eq!(find("de", 2, code as u8), value(level[0]), "nothing on AltGr gives the plain character");
        // the dead accent and what it makes
        assert_eq!(find("de", 0, 13), Some(0x0d00 | 0xb4));
        assert!(console_compositions(keymap::find("de").unwrap()).contains(&[0xb4, u32::from('e'), u32::from('é')]));
        // beyond Latin-1
        assert_eq!(value(0x20ac), Some(0x20ac ^ 0xf000));
        assert_eq!(value(0), None);
        for l in keymap::layouts() {
            assert!(!console_keys(l).is_empty(), "{}", l.id);
        }
    }
}
