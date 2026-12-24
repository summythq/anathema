//! "Make room for macOS": Windows makes one of its own partitions smaller, so that the installer on the USB drive finds
//! empty space. Windows does the work through its storage API (`MSFT_Partition.Resize`, what Disk Management uses). This
//! program never reads or changes a file system, and never writes a partition table: it asks, checks, and reads the
//! table back afterwards.
//!
//! This module holds the rules and the order of steps and touches nothing by itself, so it is tested on any system.
//! `room_windows` asks Windows.

use crate::event::{Event, Failure, Sink};

pub const MIB: u64 = 1 << 20;
const GB: u64 = 1_000_000_000;

/// GPT partition types.
pub const BASIC_DATA: &str = "ebd0a0a2-b9e5-4433-87c0-68b6b72699c7";
const LDM_METADATA: &str = "5808c8aa-7e8f-42e0-85d2-e1e90434cfb3";
const LDM_DATA: &str = "af9b60a0-1431-4f62-bc68-3311714a69ad";
const STORAGE_SPACES: &str = "e75caf8f-f680-4cee-afa3-b001e56efc2d";

/// The sizes the rules go by.
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    /// what the installer needs in one piece next to other things (`build.rs` reads it from the installer)
    pub need: u64,
    /// a Windows partition is not made smaller than this (`LEAVE` in the installer's `offer.rs`)
    pub leave: u64,
    /// free space that stays on the Windows drive, so that it can still update and start
    pub keep_free: u64,
    /// what is suggested when Windows can give it
    pub suggest: u64,
    /// free space of this size in one piece is what the installer offers as it is (its `regions`)
    pub beside: u64,
}

impl Default for Limits {
    fn default() -> Limits {
        // two MiB more than the installer's own number: it rounds a free stretch inwards to whole MiB
        let beside = env!("ANATHEMA_NEED_BESIDE").parse::<u64>().expect("set by build.rs");
        Limits { need: beside + 2 * MIB, leave: 32 << 30, keep_free: 10 * GB, suggest: 150 * GB, beside }
    }
}

pub const BITLOCKER_UNKNOWN: u32 = u32::MAX;

/// The person is asked for the recovery key.
fn wants_key(p: &Part) -> bool {
    matches!(p.bitlocker, 1 | 3 | 4 | 5 | 6 | BITLOCKER_UNKNOWN)
}

/// Another Windows on this PC. One that is asleep (hibernated, or shut down with Fast Startup) may still have the drive
/// open, and writes what it remembers of it when it wakes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Sleep {
    #[default]
    None,
    /// there may be one, and it can't be told
    Unknown,
    Asleep,
}

/// What the volume at `root` (ending in a separator) says about the Windows on it, as the installer reads it: a
/// `hiberfil.sys` that begins with "hibr" is a system that will go on from there.
pub fn hibernated(root: &str) -> Sleep {
    use std::io::{ErrorKind, Read};
    let mut head = [0u8; 4];
    match std::fs::File::open(format!("{root}hiberfil.sys")).and_then(|mut f| f.read_exact(&mut head)) {
        Ok(()) if head.eq_ignore_ascii_case(b"hibr") => Sleep::Asleep,
        Ok(()) => Sleep::None,
        Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::UnexpectedEof) => Sleep::None,
        Err(_) => Sleep::Unknown,
    }
}

const SLEEP_UNKNOWN: &str = "Anathema couldn't tell if another Windows on this PC is asleep. If there is one, shut it down fully first: start it, open the Start menu, then hold Shift while you choose Shut down.";

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Volume {
    /// "NTFS", "ReFS", "" when locked or not recognised
    pub fs: String,
    pub label: String,
    pub free: u64,
    /// Windows says the volume is healthy and working
    pub healthy: bool,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Part {
    pub number: u32,
    /// the partition's own id in the table, lowercase, without braces
    pub guid: String,
    pub offset: u64,
    pub size: u64,
    pub kind: String,
    /// "C", or "" without one
    pub letter: String,
    /// Windows runs from it
    pub boot: bool,
    pub volume: Option<Volume>,
    /// `System.Volume.BitLockerProtection`: 0 can't be protected, 1 on, 2 off, 3 encrypting, 4 decrypting, 5 suspended,
    /// 6 locked, or `BITLOCKER_UNKNOWN` when Windows did not say, which counts as on
    pub bitlocker: u32,
    /// the smallest size Windows says it can give this partition
    pub min: Option<u64>,
    /// why Windows did not say
    pub error: String,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Drive {
    pub number: u32,
    /// opened only to read the table back
    pub path: String,
    pub model: String,
    pub guid: String,
    pub size: u64,
    pub sector: u64,
    /// lowercase `BusType` of Windows
    pub bus: String,
    /// "GPT", "MBR", "RAW"
    pub style: String,
    /// Windows runs or starts from it
    pub windows: bool,
    pub serial: String,
    /// it can be taken out or plugged in while the PC runs, or Windows did not say
    pub external: bool,
    pub read_only: bool,
    pub parts: Vec<Part>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Facts {
    pub drives: Vec<Drive>,
    pub restart_pending: bool,
    pub on_battery: bool,
    pub elevated: bool,
    pub other: Sleep,
}

/// The primary partition table as it is on the drive.
#[derive(Debug, Clone, PartialEq)]
pub struct Table {
    pub mbr: Vec<u8>,
    pub header: Vec<u8>,
    pub entries: Vec<u8>,
}

/// What the flow asks of the system. Tests put their own in.
pub struct Env<'a> {
    pub facts: &'a dyn Fn() -> Result<Facts, String>,
    /// Windows' own check of the volume, which changes nothing: true when it found no errors
    pub check: &'a dyn Fn(&Drive, &Part) -> Result<bool, String>,
    /// Windows makes the partition this size. It looks again that the partition is the one described here.
    pub resize: &'a dyn Fn(&Drive, &Part, u64) -> Result<(), String>,
    pub table: &'a dyn Fn(&Drive) -> Result<Table, String>,
    pub limits: Limits,
}

pub fn token(d: &Drive, p: &Part) -> String {
    format!("{}.{}.{}.{}", d.guid, p.guid, p.offset, p.size)
}

/// What the person types: short, and of this volume only.
pub fn confirm_text(p: &Part) -> String {
    format!("shrink {}", p.letter.to_uppercase())
}

#[derive(Debug, Clone, PartialEq)]
pub struct Refusal {
    pub code: &'static str,
    pub why: String,
    pub hint: String,
}

fn refusal(code: &'static str, why: impl Into<String>, hint: impl Into<String>) -> Refusal {
    Refusal { code, why: why.into(), hint: hint.into() }
}

fn name_of(p: &Part) -> String {
    if p.letter.is_empty() {
        "this drive".into()
    } else {
        format!("drive {}:", p.letter.to_uppercase())
    }
}

/// What is left to do when this drive can never be shared.
const ELSEWHERE: &str = "Nothing was changed. You can still use the USB drive to put macOS on another drive or another PC.";

/// Reasons that are about the drive: the installer's own rules for a drive it installs beside something on.
fn drive_refusal(d: &Drive) -> Option<Refusal> {
    let has = |kinds: &[&str]| d.parts.iter().any(|p| kinds.contains(&p.kind.as_str()));
    Some(if d.bus == "raid" {
        refusal("raid", "This PC runs its drive in RAID mode, which the installer can't share.", ELSEWHERE)
    } else if d.bus == "spaces" || has(&[STORAGE_SPACES]) {
        refusal("spaces", "This drive is part of Storage Spaces, which joins drives together.", ELSEWHERE)
    } else if has(&[LDM_METADATA, LDM_DATA]) {
        refusal("dynamic", "This is a dynamic disk, a special Windows setup the installer can't share.", ELSEWHERE)
    } else if !matches!(d.bus.as_str(), "nvme" | "sata" | "ata") {
        refusal("not-internal", "This drive isn't built into the PC.", ELSEWHERE)
    } else if d.external {
        refusal("external", "This drive can be taken out while the PC runs, so the installer won't share it.", ELSEWHERE)
    } else if d.read_only {
        refusal("read-only", "This drive is locked against changes.", ELSEWHERE)
    } else if d.sector != 512 {
        refusal("sector", "This drive stores data in a newer way that the installer can't use yet.", ELSEWHERE)
    } else if d.serial.trim().is_empty() {
        refusal("no-serial", "This drive has no serial number, so the installer can't be sure which drive it is.", ELSEWHERE)
    } else if d.style != "GPT" {
        refusal("mbr", "This drive is set up in an older way that the installer can't share.", ELSEWHERE)
    } else {
        return None;
    })
}

/// Reasons that are about the PC as it is now.
fn pc_refusal(f: &Facts) -> Option<Refusal> {
    Some(if f.other == Sleep::Asleep {
        refusal("asleep", "Another Windows on this PC is only asleep, and may still be using the drive.", "Start that Windows, open the Start menu, then hold Shift while you choose Shut down. Come back and choose Look again.")
    } else if f.restart_pending {
        refusal("restart-pending", "Windows needs to restart first.", "An update is waiting. Restart the PC, open Anathema and choose Make room for macOS.")
    } else if f.on_battery {
        refusal("battery", "Plug the PC into power first.", "This should not stop half way. Plug in the charger, then choose Look again.")
    } else {
        return None;
    })
}

/// The largest free piece of the drive, cut to whole MiB as the installer cuts it (its `regions`).
pub fn largest_free(d: &Drive) -> u64 {
    let (first, last) = (34 * 512u64, d.size.saturating_sub(34 * 512));
    let mut parts: Vec<&Part> = d.parts.iter().collect();
    parts.sort_by_key(|p| p.offset);
    let (mut at, mut most) = (first, 0);
    for (start, size) in parts.iter().map(|p| (p.offset, p.size)).chain([(last, 0)]) {
        let (lo, hi) = (at.div_ceil(MIB) * MIB, start.min(last) / MIB * MIB);
        most = most.max(hi.saturating_sub(lo));
        at = at.max(start.saturating_add(size));
    }
    most
}

/// What stands against this volume, before asking how much it can give.
fn volume_refusal(p: &Part) -> Option<Refusal> {
    let name = name_of(p);
    let fs = p.volume.as_ref().map(|v| v.fs.as_str()).unwrap_or_default();
    Some(if p.bitlocker == 6 {
        refusal("bitlocker-locked", format!("BitLocker has locked {name}"), "Unlock it in File Explorer, then choose Look again.")
    } else if matches!(p.bitlocker, 3 | 4) {
        refusal("bitlocker-busy", format!("BitLocker is still working on {name}"), "Wait until it has finished, then choose Look again.")
    } else if fs.eq_ignore_ascii_case("refs") {
        refusal("refs", format!("Windows can't make {name} smaller, because it uses the ReFS format."), ELSEWHERE)
    } else if p.volume.is_none() {
        return None;
    } else if !fs.eq_ignore_ascii_case("ntfs") || p.kind != BASIC_DATA || p.letter.is_empty() {
        refusal("not-ntfs", format!("Windows can't make {name} smaller, because of the way it is formatted."), ELSEWHERE)
    } else if !p.volume.as_ref().is_some_and(|v| v.healthy) {
        errors(p)
    } else {
        return None;
    })
}

fn errors(p: &Part) -> Refusal {
    let name = name_of(p);
    refusal(
        "errors",
        format!("Windows found errors on {name}"),
        "Let Windows repair it first. In File Explorer, right click the drive, choose Properties, then Tools, then Check. Restart the PC and try again.",
    )
}

/// The most Windows can give up, in bytes, in whole MiB.
pub fn can_give(p: &Part, l: &Limits) -> Option<u64> {
    let (min, v) = (p.min?, p.volume.as_ref()?);
    let used = p.size.saturating_sub(v.free);
    let floor = min.max(l.leave).max(used.saturating_add(l.keep_free));
    Some(p.size.saturating_sub(floor) / MIB * MIB)
}

/// The range a person chooses from, in whole GB: what macOS needs rounded up, what Windows can give rounded down.
pub fn range(give: u64, l: &Limits) -> Option<(u64, u64, u64)> {
    let (least, most) = (l.need.div_ceil(GB) * GB, give / GB * GB);
    (most >= least).then(|| (least, most, l.suggest.clamp(least, most)))
}

fn gb(n: u64) -> u64 {
    n / GB
}

fn too_little(give: u64, l: &Limits) -> Refusal {
    refusal(
        "too-little",
        format!("Windows can only give {} GB, and macOS needs {} GB.", gb(give), l.need.div_ceil(GB)),
        "Empty the Recycle Bin and move large files to another drive, then choose Look again. Windows also has files it can't move, so it often gives less than what is free.",
    )
}

/// Everything that stands in the way of this partition. `Ok` holds the bytes Windows can give. "already" is not in the
/// way of anything: the installer has its room, and nothing is to be shrunk.
pub fn judge(f: &Facts, d: &Drive, p: &Part, l: &Limits) -> Result<u64, Refusal> {
    if let Some(r) = drive_refusal(d) {
        return Err(r);
    }
    // only with rights: without them Windows may leave partitions out, and their places would look free
    if f.elevated && largest_free(d) >= l.beside {
        return Err(refusal("already", "There is already enough free space on this drive for macOS.", "Nothing needs to change."));
    }
    if let Some(r) = pc_refusal(f).or_else(|| volume_refusal(p)) {
        return Err(r);
    }
    match can_give(p, l) {
        Some(give) if range(give, l).is_some() => Ok(give),
        Some(give) => Err(too_little(give, l)),
        None if !f.elevated => Err(needs_admin()),
        None => Err(refusal("unknown", "Windows didn't say how much this drive can give.", "Nothing was changed. Restart the PC and try again.")),
    }
}

/// Without administrator rights Windows does not say everything: the app asks for them and looks again.
fn needs_admin() -> Refusal {
    refusal("needs-admin", "Windows needs your permission to look at this drive.", "Allow it when Windows asks.")
}

/// The partitions worth showing: volumes with a letter or a data type on the drives Windows is on, the one Windows runs
/// from first. A drive refused as a whole with none of those still shows once, with its reason.
fn candidates(f: &Facts) -> Vec<(&Drive, Option<&Part>)> {
    let mut out: Vec<(&Drive, Option<&Part>)> = Vec::new();
    for d in f.drives.iter().filter(|d| d.windows) {
        let mut parts: Vec<&Part> = d.parts.iter().filter(|p| !p.letter.is_empty()).collect();
        parts.sort_by_key(|p| (!p.boot, p.offset));
        if parts.is_empty() {
            out.push((d, None));
        }
        out.extend(parts.into_iter().map(|p| (d, Some(p))));
    }
    out.sort_by_key(|(_, p)| !p.is_some_and(|p| p.boot));
    out
}

/// What is on the drive, for the bar.
fn pieces(d: &Drive, chosen: Option<&Part>) -> serde_json::Value {
    let mut parts: Vec<&Part> = d.parts.iter().collect();
    parts.sort_by_key(|p| p.offset);
    parts
        .into_iter()
        .map(|p| {
            let fs = p.volume.as_ref().map(|v| v.fs.as_str()).unwrap_or_default();
            let kind = if chosen.is_some_and(|c| c.number == p.number) {
                "this"
            } else if !p.letter.is_empty() || !fs.is_empty() && p.kind == BASIC_DATA {
                "data"
            } else {
                "system"
            };
            serde_json::json!({"offset": p.offset, "size": p.size, "kind": kind, "letter": p.letter})
        })
        .collect()
}

/// The `room` events of the listing.
pub fn describe(f: &Facts, l: &Limits) -> Vec<serde_json::Value> {
    candidates(f)
        .into_iter()
        .map(|(d, p)| {
            let judged = match p {
                Some(p) => judge(f, d, p, l),
                None => Err(drive_refusal(d).or_else(|| pc_refusal(f)).unwrap_or_else(|| {
                    if f.elevated {
                        refusal("not-ntfs", "There is no Windows drive here that can be made smaller.", ELSEWHERE)
                    } else {
                        // without rights Windows may not say what is on the drive at all
                        needs_admin()
                    }
                })),
            };
            let free = p.and_then(|p| p.volume.as_ref()).map(|v| v.free).unwrap_or(0);
            let size = p.map(|p| p.size).unwrap_or(0);
            let give = p.and_then(|p| can_give(p, l)).unwrap_or(0);
            let (least, most, suggest) = judged.as_ref().ok().and_then(|g| range(*g, l)).unwrap_or((l.need.div_ceil(GB) * GB, 0, 0));
            let (reason, why, hint) = match &judged {
                Ok(_) => ("", String::new(), String::new()),
                Err(r) => (r.code, r.why.clone(), r.hint.clone()),
            };
            let already = reason == "already";
            serde_json::json!({
                "disk": d.number,
                "free": if already { largest_free(d) } else { 0 },
                "steps": if already { NEXT_STEPS } else { &[] },
                "warning": if f.other == Sleep::Unknown { SLEEP_UNKNOWN } else { "" },
                "bitlocker_unknown": p.is_some_and(|p| p.bitlocker == BITLOCKER_UNKNOWN),
                "volume": p.map(|p| token(d, p)).unwrap_or_default(),
                "letter": p.map(|p| p.letter.to_uppercase()).unwrap_or_default(),
                "label": p.and_then(|p| p.volume.as_ref()).map(|v| v.label.clone()).unwrap_or_default(),
                "model": d.model,
                "disk_size": d.size,
                "size": size,
                "used": size.saturating_sub(free),
                "can_give": give,
                "least": least,
                "most": most,
                "suggest": suggest,
                "bitlocker": p.is_some_and(wants_key),
                "confirm": p.map(confirm_text).unwrap_or_default(),
                "ok": judged.is_ok(),
                "reason": reason,
                "why": why,
                "hint": hint,
                "parts": pieces(d, p),
            })
        })
        .collect()
}

pub fn list(env: &Env, out: &mut dyn Sink) -> Result<(), Failure> {
    let facts = (env.facts)().map_err(|e| Failure::new("room-look", "Windows couldn't look at the drives.", "Nothing was changed. Restart the PC and try again.").details(e))?;
    for room in describe(&facts, &env.limits) {
        out.emit(Event::Room { room });
    }
    out.emit(Event::Done);
    Ok(())
}

/// What `room make` was told, all of it by the person through the app.
#[derive(Debug, Clone, Default)]
pub struct Request {
    pub disk: u32,
    /// `token` as the listing gave it
    pub volume: String,
    /// how much to free
    pub bytes: u64,
    /// `confirm_text`, typed
    pub confirm: String,
    /// "I have a backup of my files, or I accept that they could be lost"
    pub backup: bool,
    /// "I have my recovery key", asked when BitLocker is on
    pub recovery_key: bool,
}

pub const NEXT_STEPS: &[&str] = &[
    "If this PC uses BitLocker or device encryption, save the recovery key first. Windows can ask for it later.",
    "Plug in the Anathema USB drive, if it isn't already.",
    "Restart like this: open the Start menu, then hold Shift while you choose Shut down.",
    "Turn Secure Boot off in the PC's setup screen (BIOS), if you haven't yet.",
    "Turn the PC on, open the boot menu (usually F12, F11, F10, Esc or Del) and choose the USB drive.",
    "In the installer, choose the drive with Windows, then use its free space. Everything else on it stays.",
];

fn nothing(code: &str, text: impl Into<String>, hint: impl Into<String>) -> Failure {
    Failure::new(code, text, format!("Nothing was changed. {}", hint.into()).trim_end().to_string())
}

/// The drive and partition the person picked, as they are now, or why that can't be said.
fn find<'a>(f: &'a Facts, req: &Request) -> Option<(&'a Drive, &'a Part)> {
    let d = f.drives.iter().find(|d| d.number == req.disk && d.windows)?;
    let mut found = d.parts.iter().filter(|p| token(d, p) == req.volume);
    let p = found.next()?;
    // two partitions that can't be told apart are not one that was picked
    found.next().is_none().then_some((d, p))
}

fn changed() -> Failure {
    nothing("room-changed", "The drive changed since you looked at it.", "Choose Try again and check the plan.")
}

pub fn make(env: &Env, req: &Request, out: &mut dyn Sink) -> Result<(), Failure> {
    let l = env.limits;
    if !req.backup {
        return Err(nothing("room-consent", "The backup box wasn't ticked.", ""));
    }
    out.emit(Event::Step { id: "room-check", title: "Checking your drive".into() });
    let look = || (env.facts)().map_err(|e| nothing("room-look", "Windows couldn't look at the drives.", "Restart the PC and try again.").details(e));
    let checked = |f: &Facts| -> Result<(Drive, Part, u64), Failure> {
        let (d, p) = find(f, req).ok_or_else(changed)?;
        if !req.confirm.trim().eq_ignore_ascii_case(&confirm_text(p)) {
            return Err(nothing("room-consent", "What was typed doesn't match.", format!("Type {} to go on.", confirm_text(p))));
        }
        let give = judge(f, d, p, &l).map_err(|r| nothing(r.code, r.why, r.hint))?;
        if wants_key(p) && !req.recovery_key {
            return Err(nothing("room-consent", "The recovery key box wasn't ticked.", ""));
        }
        if req.bytes < l.need || req.bytes > give {
            return Err(nothing("room-amount", "Windows can't give that much any more.", "Choose Try again and pick a new size."));
        }
        Ok((d.clone(), p.clone(), p.size - req.bytes))
    };
    let (d, p, _) = checked(&look()?)?;
    match (env.check)(&d, &p) {
        Ok(true) => {}
        Ok(false) => {
            let r = errors(&p);
            return Err(nothing(r.code, r.why, r.hint));
        }
        Err(e) => return Err(nothing("room-check", "Windows couldn't check the drive for errors.", "Restart the PC and try again.").details(e)),
    }

    // the check takes a while: everything is looked at once more, right before
    let (d, p, wanted) = checked(&look()?)?;
    // Windows gets a size in whole MiB, rounded down, and never below what it said it can do
    let new = wanted / MIB * MIB;
    if p.min.is_none_or(|min| new < min) || new >= p.size {
        return Err(nothing("room-amount", "Windows can't give that much any more.", "Choose Try again and pick a new size."));
    }
    let before = (env.table)(&d).map_err(|e| nothing("room-table", "Anathema couldn't read how the drive is divided up.", "Restart the PC and try again.").details(e))?;
    check_table(&before, &p, d.sector).map_err(|e| nothing("room-table", "The drive is divided up in a way Anathema doesn't expect.", "Copy the details and ask in the Anathema Discord.").details(e))?;

    out.emit(Event::Step { id: "room-shrink", title: "Making room".into() });
    out.emit(Event::Log(format!("disk {} partition {}: {} to {} bytes", d.number, p.number, p.size, new)));
    let resized = (env.resize)(&d, &p, new);

    out.emit(Event::Step { id: "room-verify", title: "Checking the result".into() });
    let after = (env.table)(&d);
    let after = match (&resized, after) {
        (_, Ok(t)) => t,
        (r, Err(e)) => {
            let e = format!("{e}; {}", r.as_ref().err().cloned().unwrap_or_default());
            return Err(Failure::new("room-gone", "The drive stopped answering.", "Restart the PC. If Windows asks to check the drive, let it. Then try again.").details(e).wrote(true));
        }
    };
    if let Err(e) = resized {
        if after == before {
            // the table is as it was; Windows may still have moved files about, so "nothing was changed" would say too much
            return Err(Failure::new("room-windows", "Windows didn't make the drive smaller. Your files are where they were.", "Restart the PC and try again. If it happens again, choose a smaller size.").details(e));
        }
        return Err(Failure::new("room-part", "Windows stopped before it finished.", "Restart the PC. If Windows asks to check the drive, let it. Then try again before you install macOS.").details(e).wrote(true));
    }
    let size = only_the_end_moved(&before, &after, &p, d.sector).map_err(|e| {
        Failure::new("room-table", "The drive isn't divided up as it should be now.", "Don't install macOS yet. Copy the details and ask in the Anathema Discord.").details(e).wrote(true)
    })?;
    if size.abs_diff(new) > MIB {
        return Err(Failure::new("room-size", "Windows made the drive another size than asked.", "Don't install macOS yet. Choose Try again to look at the drive.").details(format!("asked for {new}, got {size}")).wrote(true));
    }
    out.emit(Event::RoomMade { freed: p.size - size, size });
    out.emit(Event::Next(NEXT_STEPS.iter().map(|s| s.to_string()).collect()));
    out.emit(Event::Done);
    Ok(())
}

fn le(b: &[u8]) -> u64 {
    b.iter().rev().fold(0, |n, &x| n << 8 | u64::from(x))
}

/// A GUID as the table stores it, in the usual text form.
pub fn guid_text(b: &[u8]) -> String {
    let hex = |i: &[usize]| i.iter().map(|&i| format!("{:02x}", b[i])).collect::<String>();
    format!("{}-{}-{}-{}-{}", hex(&[3, 2, 1, 0]), hex(&[5, 4]), hex(&[7, 6]), hex(&[8, 9]), hex(&[10, 11, 12, 13, 14, 15]))
}

/// Which entry of the table is this partition, and how large the entries are.
fn entry_of(t: &Table, p: &Part, sector: u64) -> Result<(usize, usize), String> {
    if t.header.len() < 92 || &t.header[..8] != b"EFI PART" || sector == 0 {
        return Err("no GPT header".into());
    }
    let size = le(&t.header[84..88]) as usize;
    if size < 128 || t.entries.len() % size != 0 {
        return Err(format!("odd entry size {size}"));
    }
    let found: Vec<usize> = t.entries.chunks(size).enumerate().filter(|(_, e)| guid_text(&e[16..32]) == p.guid).map(|(i, _)| i).collect();
    let [i] = found[..] else { return Err(format!("{} entries with the partition's id", found.len())) };
    Ok((i, size))
}

/// The table says about the partition what Windows says.
fn check_table(t: &Table, p: &Part, sector: u64) -> Result<(), String> {
    let (i, n) = entry_of(t, p, sector)?;
    let e = &t.entries[i * n..][..n];
    let (first, last) = (le(&e[32..40]), le(&e[40..48]));
    if first.checked_mul(sector) != Some(p.offset) || last.checked_sub(first).and_then(|s| (s + 1).checked_mul(sector)) != Some(p.size) {
        return Err(format!("the table has sectors {first} to {last}, Windows says offset {} size {}", p.offset, p.size));
    }
    Ok(())
}

/// Nothing differs but where this partition ends (and the two checksums that follow from it). Gives its new size.
pub fn only_the_end_moved(before: &Table, after: &Table, p: &Part, sector: u64) -> Result<u64, String> {
    let (i, n) = entry_of(before, p, sector)?;
    if before.mbr != after.mbr {
        return Err("the first sector changed".into());
    }
    if before.header.len() != after.header.len() || before.entries.len() != after.entries.len() {
        return Err("the table has another shape".into());
    }
    if let Some(at) = (0..before.header.len()).find(|&at| before.header[at] != after.header[at] && !(16..20).contains(&at) && !(88..92).contains(&at)) {
        return Err(format!("byte {at} of the table header changed"));
    }
    let ends = i * n + 40..i * n + 48;
    if let Some(at) = (0..before.entries.len()).find(|&at| before.entries[at] != after.entries[at] && !ends.contains(&at)) {
        return Err(format!("byte {} of entry {} changed", at % n, at / n + 1));
    }
    let (first, was, is) = (le(&before.entries[i * n + 32..][..8]), le(&before.entries[ends.clone()]), le(&after.entries[ends]));
    if is >= was || is <= first {
        return Err(format!("the partition ended at sector {was} and now at {is}"));
    }
    Ok((is - first + 1) * sector)
}

#[cfg(test)]
mod tests;
