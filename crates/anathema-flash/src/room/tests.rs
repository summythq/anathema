use super::*;
use std::cell::{Cell, RefCell};

const GIB: u64 = 1 << 30;
const PG: &str = "11111111-2222-3333-4444-555555555555";

fn windows_part() -> Part {
    Part {
        number: 3,
        guid: PG.into(),
        offset: 250 * MIB,
        size: 900 * GIB,
        kind: BASIC_DATA.into(),
        letter: "C".into(),
        boot: true,
        volume: Some(Volume { fs: "NTFS".into(), label: "Windows".into(), free: 600 * GIB, healthy: true }),
        bitlocker: 2,
        min: Some(320 * GIB),
        error: String::new(),
    }
}

fn pc() -> Facts {
    let efi = Part { number: 1, guid: "0".into(), offset: MIB, size: 200 * MIB, kind: "c12a7328-f81f-11d2-ba4b-00a0c93ec93b".into(), ..Default::default() };
    let d = Drive { number: 0, path: "x".into(), model: "Disk".into(), guid: "dg".into(), size: 901 * GIB, sector: 512, bus: "nvme".into(), style: "GPT".into(), windows: true, serial: "S1".into(), external: false, read_only: false, parts: vec![efi, windows_part()] };
    Facts { drives: vec![d], elevated: true, ..Default::default() }
}

fn limits() -> Limits {
    Limits::default()
}

fn judged(change: impl FnOnce(&mut Facts)) -> Result<u64, &'static str> {
    let mut f = pc();
    change(&mut f);
    let d = &f.drives[0];
    judge(&f, d, d.parts.last().unwrap(), &limits()).map_err(|r| r.code)
}

#[test]
fn the_need_is_the_installers() {
    // ESP 512 MiB, macOS 40 GiB, the build area 64 GiB and one GiB; a change there changes this program too
    assert_eq!(limits().need, 512 * MIB + 105 * GIB + 2 * MIB);
}

/// The installer's own "not less than this for a system" is in its partition page (`offer.rs`). Once the installer has
/// that module, the file has to be there and say what is said here.
#[test]
fn what_windows_keeps_is_what_the_installer_leaves_a_system() {
    let source = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/m27/gui/installer/src");
    let lib = std::fs::read_to_string(source.join("lib.rs")).expect("the installer's lib.rs");
    let offer = std::fs::read_to_string(source.join("offer.rs"));
    let declared = lib.lines().any(|l| matches!(l.trim(), "mod offer;" | "pub mod offer;"));
    assert_eq!(declared, offer.is_ok(), "offer.rs and lib.rs don't agree about the installer's partition page");
    if declared {
        assert!(offer.unwrap().contains("const LEAVE: u64 = 32 * GIB;"), "the installer leaves a system another size now");
    }
    assert_eq!(limits().leave, 32 * GIB);
}

#[test]
fn a_plain_pc_is_offered() {
    let give = judged(|_| {}).unwrap();
    // Windows' own smallest size is what holds it here
    assert_eq!(give, 580 * GIB);
    let l = limits();
    assert_eq!(range(give, &l), Some((114 * GB, 622 * GB, 150 * GB)));
}

#[test]
fn windows_keeps_its_32_gib_and_some_free_space() {
    let mut p = windows_part();
    let l = limits();
    p.min = Some(GIB);
    // used 300 GiB, and 10 GB stay free
    assert_eq!(can_give(&p, &l).unwrap(), (600 * GIB - 10 * GB) / MIB * MIB);
    p.volume.as_mut().unwrap().free = p.size - GIB;
    assert_eq!(can_give(&p, &l).unwrap(), p.size - 32 * GIB);
}

#[test]
fn the_suggestion_stays_between_what_is_needed_and_what_there_is() {
    let l = limits();
    assert_eq!(range(130 * GB + 5, &l), Some((114 * GB, 130 * GB, 130 * GB)));
    assert_eq!(range(113 * GB, &l), None);
}

#[test]
fn every_refusal() {
    let part = |change: fn(&mut Part)| judged(|f| change(f.drives[0].parts.last_mut().unwrap()));
    let volume = |change: fn(&mut Volume)| judged(|f| change(f.drives[0].parts.last_mut().unwrap().volume.as_mut().unwrap()));
    assert_eq!(judged(|f| f.drives[0].bus = "raid".into()), Err("raid"));
    assert_eq!(judged(|f| f.drives[0].bus = "spaces".into()), Err("spaces"));
    assert_eq!(judged(|f| f.drives[0].parts[0].kind = STORAGE_SPACES.into()), Err("spaces"));
    assert_eq!(judged(|f| f.drives[0].parts[0].kind = LDM_DATA.into()), Err("dynamic"));
    assert_eq!(judged(|f| f.drives[0].parts[0].kind = LDM_METADATA.into()), Err("dynamic"));
    for bus in ["usb", "sd", "scsi", "iscsi", "virtual", "file backed virtual", ""] {
        let mut f = pc();
        f.drives[0].bus = bus.into();
        assert_eq!(judge(&f, &f.drives[0], &f.drives[0].parts[1], &limits()).map_err(|r| r.code), Err("not-internal"), "{bus}");
    }
    assert_eq!(judged(|f| f.drives[0].style = "MBR".into()), Err("mbr"));
    assert_eq!(judged(|f| f.drives[0].external = true), Err("external"));
    assert_eq!(judged(|f| f.drives[0].read_only = true), Err("read-only"));
    assert_eq!(judged(|f| f.drives[0].sector = 4096), Err("sector"));
    assert_eq!(judged(|f| f.drives[0].serial = "  ".into()), Err("no-serial"));
    assert_eq!(judged(|f| f.other = Sleep::Asleep), Err("asleep"));
    assert!(judged(|f| f.other = Sleep::Unknown).is_ok());
    assert_eq!(judged(|f| f.restart_pending = true), Err("restart-pending"));
    assert_eq!(judged(|f| f.on_battery = true), Err("battery"));
    assert_eq!(volume(|v| v.fs = "ReFS".into()), Err("refs"));
    assert_eq!(volume(|v| v.fs = "FAT32".into()), Err("not-ntfs"));
    assert_eq!(volume(|v| v.healthy = false), Err("errors"));
    assert_eq!(volume(|v| v.free = 50 * GIB), Err("too-little"));
    assert_eq!(part(|p| p.letter.clear()), Err("not-ntfs"));
    assert_eq!(part(|p| p.bitlocker = 6), Err("bitlocker-locked"));
    assert_eq!(part(|p| p.bitlocker = 3), Err("bitlocker-busy"));
    assert_eq!(part(|p| p.bitlocker = 4), Err("bitlocker-busy"));
    assert_eq!(part(|p| p.min = None), Err("unknown"));
    assert_eq!(judged(|f| (f.elevated, f.drives[0].parts[1].min) = (false, None)), Err("needs-admin"));
    assert!(part(|p| p.bitlocker = BITLOCKER_UNKNOWN).is_ok());
    // an unlocked BitLocker volume can be made smaller
    assert!(part(|p| p.bitlocker = 1).is_ok());
}

#[test]
fn every_sentence_is_plain() {
    let mut f = pc();
    let mut all = Vec::new();
    f.drives[0].bus = "raid".into();
    all.extend(describe(&f, &limits()));
    f.drives[0].bus = "nvme".into();
    f.drives[0].parts[1].volume.as_mut().unwrap().healthy = false;
    all.extend(describe(&f, &limits()));
    for r in all {
        for key in ["why", "hint"] {
            let s = r[key].as_str().unwrap();
            assert!(!s.is_empty() && !s.contains(['\u{2014}', '\u{2013}', ';']), "{s}");
            assert!(!["NTFS", "GPT", "MBR", "NVMe", "partition"].iter().any(|w| s.contains(w)), "{s}");
        }
    }
}

#[test]
fn a_drive_refused_as_a_whole_without_a_volume_still_shows_why() {
    let mut f = pc();
    f.drives[0].parts.clear();
    f.drives[0].style = "MBR".into();
    let all = describe(&f, &limits());
    assert_eq!((all.len(), all[0]["reason"].as_str(), all[0]["ok"].as_bool()), (1, Some("mbr"), Some(false)));
    // a drive Windows is not on is never listed
    f.drives[0].windows = false;
    assert!(describe(&f, &limits()).is_empty());
}

#[test]
fn free_space_that_is_there_already_is_not_made_again() {
    let l = limits();
    let mut f = pc();
    // 106 GiB behind Windows
    f.drives[0].size += 106 * GIB;
    assert!(largest_free(&f.drives[0]) >= l.beside);
    let said = describe(&f, &l).remove(0);
    assert_eq!((said["reason"].as_str(), said["ok"].as_bool()), (Some("already"), Some(false)));
    assert_eq!(said["steps"].as_array().unwrap().len(), NEXT_STEPS.len());
    // also on a PC that could not be shrunk now
    f.on_battery = true;
    assert_eq!(describe(&f, &l)[0]["reason"], "already");
    refused(request(), How::default(), f, "already");
    // a little short is offered as before
    let mut f = pc();
    f.drives[0].size += 100 * GIB;
    assert!(describe(&f, &l)[0]["ok"].as_bool().unwrap());
}

#[test]
fn the_bitlocker_key_is_the_first_thing_said_and_asked_when_in_doubt() {
    assert!(NEXT_STEPS[0].contains("BitLocker") && NEXT_STEPS[0].contains("recovery key"));
    let mut f = pc();
    f.drives[0].parts[1].bitlocker = BITLOCKER_UNKNOWN;
    let said = describe(&f, &limits()).remove(0);
    assert_eq!((said["bitlocker"].as_bool(), said["bitlocker_unknown"].as_bool()), (Some(true), Some(true)));
    refused(request(), How::default(), f.clone(), "room-consent");
    run(&Request { recovery_key: true, ..request() }, How::default(), f).0.unwrap();
}

#[test]
fn a_hibernated_windows_is_told_from_one_that_was_shut_down() {
    let dir = tempfile::tempdir().unwrap();
    let root = format!("{}{}", dir.path().display(), std::path::MAIN_SEPARATOR);
    assert_eq!(hibernated(&root), Sleep::None);
    for (head, is) in [(&b"hibr1234"[..], Sleep::Asleep), (b"HIBR", Sleep::Asleep), (b"wake1234", Sleep::None), (b"\0\0\0\0", Sleep::None), (b"hi", Sleep::None)] {
        std::fs::write(dir.path().join("hiberfil.sys"), head).unwrap();
        assert_eq!(hibernated(&root), is, "{head:?}");
    }
    // there, and not to be read
    std::fs::remove_file(dir.path().join("hiberfil.sys")).unwrap();
    std::fs::create_dir(dir.path().join("hiberfil.sys")).unwrap();
    assert_eq!(hibernated(&root), Sleep::Unknown);
    let mut f = pc();
    f.other = Sleep::Unknown;
    assert!(describe(&f, &limits())[0]["warning"].as_str().unwrap().contains("Shift"));
}

fn guid_bytes(s: &str) -> [u8; 16] {
    let h: Vec<u8> = s.replace('-', "").as_bytes().chunks(2).map(|c| u8::from_str_radix(std::str::from_utf8(c).unwrap(), 16).unwrap()).collect();
    [h[3], h[2], h[1], h[0], h[5], h[4], h[7], h[6], h[8], h[9], h[10], h[11], h[12], h[13], h[14], h[15]]
}

fn table_of(p: &Part) -> Table {
    let mut header = vec![0u8; 92];
    header[..8].copy_from_slice(b"EFI PART");
    header[84..88].copy_from_slice(&128u32.to_le_bytes());
    let mut entries = vec![7u8; 4 * 128];
    let e = &mut entries[128..256];
    e[16..32].copy_from_slice(&guid_bytes(&p.guid));
    e[32..40].copy_from_slice(&(p.offset / 512).to_le_bytes());
    e[40..48].copy_from_slice(&((p.offset + p.size) / 512 - 1).to_le_bytes());
    Table { mbr: vec![1; 512], header, entries }
}

#[test]
fn only_a_moved_end_passes_the_read_back() {
    let p = windows_part();
    assert_eq!(guid_text(&guid_bytes(PG)), PG);
    let before = table_of(&p);
    check_table(&before, &p, 512).unwrap();
    let mut smaller = p.clone();
    smaller.size -= 100 * GIB;
    let mut after = table_of(&smaller);
    after.header[16..20].fill(9);
    after.header[88..92].fill(9);
    assert_eq!(only_the_end_moved(&before, &after, &p, 512), Ok(smaller.size));

    for at in [0, 127, 128 + 32, 128 + 48, 128, 128 + 16 + 1, 300] {
        let mut bad = after.clone();
        bad.entries[at] ^= 1;
        assert!(only_the_end_moved(&before, &bad, &p, 512).is_err(), "entry byte {at}");
    }
    let mut bad = after.clone();
    bad.mbr[500] ^= 1;
    assert!(only_the_end_moved(&before, &bad, &p, 512).is_err());
    let mut bad = after.clone();
    bad.header[40] ^= 1;
    assert!(only_the_end_moved(&before, &bad, &p, 512).is_err());
    assert!(only_the_end_moved(&before, &before, &p, 512).is_err(), "nothing moved");
    let mut bigger = p.clone();
    bigger.size += GIB;
    assert!(only_the_end_moved(&before, &table_of(&bigger), &p, 512).is_err());
}

/// A pretend Windows that resizes the pretend table.
struct Pretend {
    facts: RefCell<Facts>,
    resized: Cell<Option<u64>>,
    looks: Cell<u32>,
}

#[derive(Clone, Copy, Default)]
struct How {
    errors: bool,
    refuses: bool,
    wrecks: bool,
    goes_away: bool,
    changes_between: bool,
}

fn request() -> Request {
    let f = pc();
    let d = &f.drives[0];
    Request { disk: 0, volume: token(d, &d.parts[1]), bytes: 150 * GB, confirm: "shrink C".into(), backup: true, recovery_key: false }
}

fn run(req: &Request, how: How, facts: Facts) -> (Result<(), Failure>, Option<u64>, Vec<Event>) {
    let w = Pretend { facts: RefCell::new(facts), resized: Cell::new(None), looks: Cell::new(0) };
    let look = || {
        w.looks.set(w.looks.get() + 1);
        let mut f = w.facts.borrow().clone();
        if how.changes_between && w.looks.get() > 1 {
            f.drives[0].parts[1].size -= MIB;
        }
        Ok(f)
    };
    let check = |_: &Drive, _: &Part| Ok(!how.errors);
    let resize = |_: &Drive, _: &Part, new: u64| {
        if how.refuses {
            return Err("no".to_string());
        }
        w.resized.set(Some(new));
        Ok(())
    };
    let table = |_: &Drive| {
        let mut p = windows_part();
        if let Some(new) = w.resized.get() {
            if how.goes_away {
                return Err("gone".to_string());
            }
            p.size = new;
        }
        let mut t = table_of(&p);
        if how.wrecks && w.resized.get().is_some() {
            t.entries[0] ^= 1;
        }
        Ok(t)
    };
    let env = Env { facts: &look, check: &check, resize: &resize, table: &table, limits: limits() };
    let mut events = Vec::new();
    let r = make(&env, req, &mut |e| events.push(e));
    (r, w.resized.get(), events)
}

fn refused(req: Request, how: How, facts: Facts, code: &str) {
    let (r, resized, events) = run(&req, how, facts);
    let f = r.unwrap_err();
    assert_eq!((f.code.as_str(), f.wrote, resized), (code, false, None), "{f:?}");
    assert!(f.hint.starts_with("Nothing was changed."), "{}", f.hint);
    assert!(!events.iter().any(|e| matches!(e, Event::Done)));
}

#[test]
fn room_is_made() {
    let (r, resized, events) = run(&request(), How::default(), pc());
    r.unwrap();
    let new = resized.unwrap();
    let was = windows_part().size;
    assert!(new % MIB == 0 && was - new >= 150 * GB && was - new < 150 * GB + MIB);
    assert!(events.contains(&Event::RoomMade { freed: was - new, size: new }));
    assert_eq!(events.last(), Some(&Event::Done));
}

#[test]
fn nothing_is_resized_without_every_consent() {
    refused(Request { backup: false, ..request() }, How::default(), pc(), "room-consent");
    for typed in ["", "shrink", "shrink D", "C"] {
        refused(Request { confirm: typed.into(), ..request() }, How::default(), pc(), "room-consent");
    }
    let mut f = pc();
    f.drives[0].parts[1].bitlocker = 1;
    refused(request(), How::default(), f.clone(), "room-consent");
    run(&Request { recovery_key: true, ..request() }, How::default(), f).0.unwrap();
}

#[test]
fn nothing_is_resized_when_anything_is_off() {
    refused(Request { disk: 1, ..request() }, How::default(), pc(), "room-changed");
    for volume in ["", "dg.x.1.1"] {
        refused(Request { volume: volume.into(), ..request() }, How::default(), pc(), "room-changed");
    }
    refused(request(), How { changes_between: true, ..Default::default() }, pc(), "room-changed");
    refused(Request { bytes: limits().need - 1, ..request() }, How::default(), pc(), "room-amount");
    refused(Request { bytes: 700 * GB, ..request() }, How::default(), pc(), "room-amount");
    refused(Request { bytes: u64::MAX, ..request() }, How::default(), pc(), "room-amount");
    refused(request(), How { errors: true, ..Default::default() }, pc(), "errors");
    let mut f = pc();
    f.on_battery = true;
    refused(request(), How::default(), f, "battery");
    let mut f = pc();
    let twin = f.drives[0].parts[1].clone();
    f.drives[0].parts.push(twin);
    refused(request(), How::default(), f, "room-changed");
    let mut f = pc();
    f.drives[0].parts[1].offset += MIB;
    let req = Request { volume: token(&f.drives[0], &f.drives[0].parts[1]), ..request() };
    refused(req, How::default(), f, "room-table");
}

#[test]
fn what_is_said_when_windows_or_the_drive_fails() {
    let failed = |how: How| run(&request(), how, pc()).0.unwrap_err();
    let f = failed(How { refuses: true, ..Default::default() });
    assert_eq!((f.code.as_str(), f.wrote), ("room-windows", false));
    let f = failed(How { wrecks: true, ..Default::default() });
    assert_eq!((f.code.as_str(), f.wrote), ("room-table", true));
    let f = failed(How { goes_away: true, ..Default::default() });
    assert_eq!((f.code.as_str(), f.wrote), ("room-gone", true));
}
