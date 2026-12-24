//! The safety net under system updates. The companion's helper writes `\anathema\update-pending` when it swaps
//! new files onto the ESP and removes it once macOS is up. If it is still there after [`MAX_TRIES`] boots, the
//! update never reached userspace, and the loader puts the `.prev` copies back.
//!
//! The `.prev` copies stay after a good update, and the helper then keeps the pending file as `\anathema\update-undo`:
//! which files belong together. When the kext collection's list of system programs turns out damaged later on
//! (trustlist.rs), the loader goes back to that set at once ([`undo_damaged`]).
//!
//! Every step is safe to lose power in. A firmware's rename is not: it takes the old name away first, and a loader
//! without a name is a PC that starts nothing. So the files trade places by one sector each (crates/anathema-fat), and
//! what is to be traded is written down before (`swap=` lines of [`ROLLED_BACK`]): the next start does the rest. The
//! pending file is gone by then, because the loader that comes back may be one that would still rename and remove.
//! The other files are written and removed the firmware's way, and a cut in that can leave a name that points to free
//! space. [`mend`] comes before every other write, or the marker would share that space with a log.
//! When anything is in doubt the boot goes on unchanged.

use alloc::boxed::Box;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use anathema_fat::{Disk, Fat, Swap};
use core::fmt::Write;

pub const PENDING: &str = "anathema/update-pending";
/// Tells the helper that the loader undid the update.
pub const ROLLED_BACK: &str = "anathema/update-rolled-back";
/// The pending file of the last update that started fine: what its `.prev` copies are.
pub const UNDO: &str = "anathema/update-undo";
pub const KEXT_COLLECTION: &str = "anathema/xkc.bin";
const KERNEL: &str = "anathema/xkernel";
pub const MAX_TRIES: u32 = 3;
/// In a pending file and in [`ROLLED_BACK`]: undone for a damaged kext collection, not for failing to start.
const DAMAGED: &str = "reason=damaged\n";
/// The fallback path every firmware tries. On a shared boot partition the file there can be another system's, so it
/// is only touched when [`is_ours`] says so. In a manifest and on a `target=` line this name means "our loader".
pub const LOADER: &str = "EFI/BOOT/BOOTX64.EFI";
/// Where the loader lives when the boot partition is shared with other systems.
pub const OWN_LOADER: &str = "EFI/Anathema/BOOTX64.EFI";
/// Printed by a loader that reads the `loader=` lines. One without it cannot undo an update of [`OWN_LOADER`].
pub const TWO_PLACES: &str = "anathema-xboot: loader at EFI/BOOT or EFI/Anathema\n";
/// The boot argument that tells the helper which of the two this start came from.
const STARTED: &str = "anxloader=";

fn has(data: &[u8], needle: &[u8]) -> bool {
    data.windows(needle.len()).any(|w| w == needle)
}

/// An EFI program that prints as our loader does and reads our kernel. Every loader shipped so far has both strings.
pub fn is_ours(data: &[u8]) -> bool {
    let kernel: Vec<u8> = "\\anathema\\xkernel".encode_utf16().flat_map(u16::to_le_bytes).collect();
    data.starts_with(b"MZ") && has(data, b"anathema-xboot: ") && has(data, &kernel)
}

pub fn knows_two_places(data: &[u8]) -> bool {
    has(data, TWO_PLACES.as_bytes())
}

/// Which of the two places a path the firmware loaded us from is. FAT ignores case.
pub fn place_of(path: &str) -> Option<&'static str> {
    let parts: Vec<&str> = path.split(['\\', '/']).filter(|p| !p.is_empty()).collect();
    let path = parts.join("/");
    [LOADER, OWN_LOADER].into_iter().find(|p| p.eq_ignore_ascii_case(&path))
}

/// `args` saying where this start came from. An `anxloader=` already there is dropped: it would be a guess.
pub fn with_started_arg(args: &str, place: Option<&str>) -> String {
    let mut out: String = if args.contains(STARTED) {
        args.split_whitespace().filter(|t| !t.starts_with(STARTED)).collect::<Vec<_>>().join(" ")
    } else {
        args.into()
    };
    let value = match place {
        Some(LOADER) => "boot",
        Some(OWN_LOADER) => "anathema",
        _ => return out,
    };
    let arg = format!(" {STARTED}{value}");
    // the kernel's command line holds 1023 bytes
    if out.len() + arg.len() <= 1023 {
        out.push_str(&arg);
    }
    out
}

/// The place named by the running system's boot arguments.
pub fn started_from(args: &str) -> Option<&'static str> {
    match args.split_whitespace().find_map(|t| t.strip_prefix(STARTED))? {
        "boot" => Some(LOADER),
        "anathema" => Some(OWN_LOADER),
        _ => None,
    }
}

/// The ESP. Paths are relative, with `/`.
pub trait Esp {
    fn read(&mut self, path: &str) -> Option<Vec<u8>>;
    /// None when it cannot tell.
    fn exists(&mut self, path: &str) -> Option<bool>;
    fn write(&mut self, path: &str, data: &[u8]) -> bool;
    fn remove(&mut self, path: &str) -> bool;
    /// Moves a file within its directory; `to` must not exist.
    fn rename(&mut self, from: &str, to: &str) -> bool;
    /// The partition itself, with all that was written so far on the drive. A write to it is on the drive when it
    /// returns. None: only the firmware's own way is left, which a power cut can break.
    fn disk(&mut self) -> Option<Box<dyn Disk + '_>> {
        None
    }
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum Outcome {
    /// no update is waiting
    Nothing,
    /// this is boot number n of an unconfirmed update
    Counted(u32),
    /// the counter is gone, and [`take_back`] puts the previous files back: call it, then reset the machine
    RolledBack,
    /// the ESP would not take a write (or an old copy cannot be read): boot what is there
    Failed,
}

struct Pending<'a> {
    version: &'a str,
    previous: &'a str,
    tries: u32,
    targets: Vec<&'a str>,
    /// where the helper put the new loader, empty from a helper that only knew [`LOADER`]
    loaders: Vec<&'a str>,
    damaged: bool,
}

fn allowed(path: &str) -> bool {
    path == LOADER
        || path.strip_prefix("anathema/").is_some_and(|n| {
            !n.is_empty()
                && n.len() <= 40
                && n.bytes().all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
                && !n.bytes().all(|c| c == b'.')
                && !["update-pending", "update-rolled-back", "update-undo"].contains(&n)
                && ![".prev", ".new", ".prev-absent"].iter().any(|s| n.ends_with(s))
        })
}

/// Only a whole file counts: the last line is `end`, so a torn write is ignored.
fn parse(text: &str) -> Option<Pending<'_>> {
    let body = text.strip_suffix("end\n")?;
    let (mut version, mut previous, mut tries, mut targets) = (None, None, None, Vec::new());
    let mut loaders = Vec::new();
    for line in body.lines() {
        match line.split_once('=')? {
            ("version", v) => version = Some(v),
            ("previous", v) => previous = Some(v),
            ("tries", v) => tries = v.parse().ok(),
            ("target", v) if allowed(v) => targets.push(v),
            ("target", _) => return None,
            ("loader", v) if v == LOADER || v == OWN_LOADER => loaders.push(v),
            ("loader", _) => return None,
            _ => {}
        }
    }
    if targets.is_empty() {
        return None;
    }
    let damaged = body.lines().any(|l| l == DAMAGED.trim_end());
    Some(Pending { version: version?, previous: previous?, tries: tries?, targets, loaders, damaged })
}

/// Whether `record` ([`UNDO`]) names the installer's spare copy of the kext collection (anathema-core kc.rs) and still holds
/// after an update that replaced `targets`, or after undoing it. The spare is a copy of the installed collection, so it
/// fits until an update brings another collection or kernel. The record of an update never outlives the next one: its
/// `.prev` files belong together.
pub fn spare_stays<'a>(record: &[u8], targets: impl IntoIterator<Item = &'a str>) -> bool {
    core::str::from_utf8(record).ok().and_then(parse).is_some_and(|r| r.version == r.previous && r.targets == [KEXT_COLLECTION])
        && !targets.into_iter().any(|t| [KEXT_COLLECTION, KERNEL].iter().any(|k| t.eq_ignore_ascii_case(k)))
}

/// The very first at a start: finishes the removal of files that a power cut left half removed (anathema-fat). True: there
/// were some, so reset the machine, the firmware may still hold what was there before.
pub fn mend(esp: &mut impl Esp, log: &mut String) -> bool {
    let Some(mut fat) = esp.disk().and_then(|d| Fat::open(d).ok()) else { return false };
    match fat.mend() {
        Ok(names) if names.is_empty() => false,
        Ok(names) => {
            let _ = writeln!(log, "half removed before a power cut, gone now: {}", names.join(", "));
            true
        }
        Err(e) => {
            let _ = writeln!(log, "{e}");
            false
        }
    }
}

/// Run once per boot, before anything else is read from the ESP. `log` gets a line for the boot log.
pub fn check(esp: &mut impl Esp, log: &mut String) -> Outcome {
    let Some(raw) = esp.read(PENDING) else { return half_back(esp, log) };
    let text = core::str::from_utf8(&raw).unwrap_or("");
    let Some(p) = parse(text) else {
        let _ = writeln!(log, "update-pending is not readable, ignored");
        return half_back(esp, log);
    };
    if p.tries < MAX_TRIES {
        let n = p.tries + 1;
        if !esp.write(PENDING, with_tries(text, n).as_bytes()) {
            let _ = writeln!(log, "update {}: cannot count this boot", p.version);
            return Outcome::Failed;
        }
        let _ = writeln!(log, "update {}: unconfirmed boot {n} of {MAX_TRIES}", p.version);
        return Outcome::Counted(n);
    }
    roll_back(esp, &p, text, log)
}

fn with_tries(text: &str, n: u32) -> String {
    text.lines().map(|l| if l.starts_with("tries=") { format!("tries={n}\n") } else { format!("{l}\n") }).collect()
}

/// The pending file `raw` with another count, None if it is not a whole one. For a start that stops to ask something
/// before the kernel: that says nothing about the update, and three such stops must not undo it.
pub fn recount(raw: &[u8], n: u32) -> Option<String> {
    let text = core::str::from_utf8(raw).ok()?;
    parse(text).map(|_| with_tries(text, n))
}

/// The kext collection cannot be used (`usable` says so for a collection's bytes): puts the files from before the last
/// update back, if their kext collection is still here and usable. The old set goes back as a whole, because the kernel,
/// the loader and the collection belong together. `Nothing`: there is no such set, and nothing was changed.
/// An unconfirmed update that left the installer's spare copy valid is undone together with putting that copy back.
pub fn undo_damaged(esp: &mut impl Esp, usable: impl Fn(&[u8]) -> bool, log: &mut String) -> Outcome {
    // an update that is still unconfirmed, else the last good one
    let mut whole = |f| esp.read(f).and_then(|r| String::from_utf8(r).ok()).filter(|t| parse(t).is_some());
    let (pending, record) = (whole(PENDING), whole(UNDO));
    let spare = match (&pending, &record) {
        (Some(p), Some(r)) => parse(p).is_some_and(|p| spare_stays(r.as_bytes(), p.targets)),
        _ => false,
    };
    let counted = pending.is_some();
    let Some(raw) = pending.or(record) else { return Outcome::Nothing };
    let mut body: String = raw.strip_suffix("end\n").unwrap_or_default().into();
    if spare {
        let _ = writeln!(body, "target={KEXT_COLLECTION}");
    }
    let prev = format!("{KEXT_COLLECTION}.prev");
    if !body.lines().any(|l| l.strip_prefix("target=") == Some(KEXT_COLLECTION)) || !esp.read(&prev).is_some_and(|kc| usable(&kc)) {
        let _ = writeln!(log, "no usable earlier kext collection to go back to");
        return Outcome::Nothing;
    }
    // as a pending file that is out of tries, so `check` finishes the job after a power cut. One that is there already is
    // not written again: cut short, that would lose it, and as it is the next start ends up here once more.
    let mut text = with_tries(&body, MAX_TRIES);
    if !text.contains(DAMAGED) {
        text.push_str(DAMAGED);
    }
    text.push_str("end\n");
    if !counted && !esp.write(PENDING, text.as_bytes()) {
        let _ = writeln!(log, "cannot write {PENDING}: nothing put back");
        return Outcome::Failed;
    }
    match parse(&text) {
        Some(p) => roll_back(esp, &p, &text, log),
        None => Outcome::Failed,
    }
}

/// `text`: the pending file `p` is from, as the next start has to find it if this one renames.
fn roll_back(esp: &mut impl Esp, p: &Pending, text: &str, log: &mut String) -> Outcome {
    let _ = if p.damaged {
        writeln!(log, "the kext collection of {} is damaged: going back to {}", p.version, p.previous)
    } else {
        writeln!(log, "update {} did not start {MAX_TRIES} times: going back to {}", p.version, p.previous)
    };
    // the loader last: until it is swapped, this one is still here to finish after a power cut
    let mut targets = p.targets.clone();
    targets.retain(|t| *t != LOADER);
    if targets.len() < p.targets.len() {
        if p.loaders.is_empty() {
            targets.push(LOADER);
        } else {
            targets.extend(&p.loaders);
        }
    }
    // (target, true: there is an old copy, false: there was no file before the update). A target with neither was
    // never swapped, or is already back.
    let mut plan: Vec<(&str, bool)> = Vec::new();
    for t in targets {
        let prev = format!("{t}.prev");
        // another system may have put its loader there since: that file and the old copy beside it stay
        if t == LOADER && esp.exists(t) != Some(false) {
            match esp.read(t) {
                // empty: made by `trade` below, before a power cut
                Some(d) if d.is_empty() || is_ours(&d) => {}
                Some(_) => {
                    let _ = writeln!(log, "{t} is not Anathema's loader, left alone");
                    continue;
                }
                None => return Outcome::Failed,
            }
        }
        match (esp.exists(&prev), esp.exists(&format!("{t}.prev-absent"))) {
            (Some(true), _) => {
                // read every old copy first: a half-restored set is worse than the new one
                if esp.read(&prev).is_none() {
                    let _ = writeln!(log, "{prev} cannot be read, nothing changed");
                    return Outcome::Failed;
                }
                plan.push((t, true));
            }
            (Some(false), Some(true)) => plan.push((t, false)),
            (Some(false), Some(false)) => {}
            _ => return Outcome::Failed,
        }
    }
    if plan.is_empty() {
        // either a power cut after the last move, or there never was anything to go back to
        let finished = esp.exists(ROLLED_BACK) == Some(true);
        return match clear(esp, p, false) {
            true if finished => Outcome::RolledBack,
            true => Outcome::Nothing,
            false => Outcome::Failed,
        };
    }
    let swaps = match trade(esp, &plan) {
        Ok(s) => s,
        Err(e) => {
            let _ = writeln!(log, "{e}: the files are renamed, keep the power on");
            if esp.read(PENDING).as_deref() != Some(text.as_bytes()) && !esp.write(PENDING, text.as_bytes()) {
                return Outcome::Failed;
            }
            Vec::new()
        }
    };
    let mut marker = format!("version={}\nprevious={}\n{}", p.version, p.previous, if p.damaged { DAMAGED } else { "" });
    for s in &swaps {
        let _ = writeln!(marker, "swap={s}");
    }
    if !swaps.is_empty() {
        marker.push_str("end\n");
    }
    if !esp.write(ROLLED_BACK, marker.as_bytes()) {
        return Outcome::Failed;
    }
    for (t, has_prev) in plan {
        if has_prev && !swaps.is_empty() {
            continue; // take_back does it
        }
        let done = (esp.exists(t) == Some(false) || esp.remove(t))
            && if has_prev { esp.rename(&format!("{t}.prev"), t) } else { esp.remove(&format!("{t}.prev-absent")) };
        if !done {
            let _ = writeln!(log, "could not put {t} back");
            return Outcome::Failed;
        }
    }
    // only a reset with the counter really gone, or every boot would reset again
    if clear(esp, p, !swaps.is_empty()) {
        Outcome::RolledBack
    } else {
        Outcome::Failed
    }
}

/// What [`take_back`] is to do for the targets with an old copy, in their order.
fn trade(esp: &mut impl Esp, plan: &[(&str, bool)]) -> Result<Vec<Swap>, String> {
    let back = || plan.iter().filter(|(_, has_prev)| *has_prev).map(|(t, _)| *t);
    if back().next().is_none() {
        return Ok(Vec::new());
    }
    for t in back() {
        // an older helper renamed, and a cut there left no file: a name for the old copy to come to
        if esp.exists(t) == Some(false) && !esp.write(t, b"") {
            return Err(format!("{t} cannot be made"));
        }
    }
    let mut fat = Fat::open(esp.disk().ok_or("no way to the partition itself")?)?;
    back().map(|t| fat.swap(t, &format!("{t}.prev"))).collect()
}

/// The swaps of a whole marker file.
fn swaps(esp: &mut impl Esp) -> Vec<Swap> {
    let raw = esp.read(ROLLED_BACK).unwrap_or_default();
    core::str::from_utf8(&raw).map(anathema_fat::swaps).unwrap_or_default()
}

/// No update is waiting, but the power may have gone while the previous files were put back.
fn half_back(esp: &mut impl Esp, log: &mut String) -> Outcome {
    let swaps = swaps(esp);
    if swaps.is_empty() {
        return Outcome::Nothing;
    }
    let Some(mut fat) = esp.disk().and_then(|d| Fat::open(d).ok()) else { return Outcome::Nothing };
    // a file that is not the one it was has been changed by somebody else since: it stays
    if swaps.iter().any(|s| fat.is_done(s) == Ok(false)) {
        let _ = writeln!(log, "the way back to the previous files was cut short: going on");
        return Outcome::RolledBack;
    }
    Outcome::Nothing
}

/// After [`Outcome::RolledBack`], and last of all before the reset: the firmware does not see these writes, and one of
/// its own after them can put an old sector over them. False: do not reset, or every start would.
pub fn take_back(esp: &mut impl Esp, log: &mut String) -> bool {
    let swaps = swaps(esp);
    if swaps.is_empty() {
        return true; // all done by renaming
    }
    let mut fat = match esp.disk().ok_or_else(|| "the partition is gone".into()).and_then(Fat::open) {
        Ok(f) => f,
        Err(e) => {
            let _ = writeln!(log, "{e}");
            return false;
        }
    };
    for s in &swaps {
        if fat.is_done(s) == Ok(false) {
            if let Err(e) = fat.finish(s, &mut || Ok(())) {
                let _ = writeln!(log, "could not put {} back: {e}", s.path);
                return false;
            }
        }
    }
    true
}

fn clear(esp: &mut impl Esp, p: &Pending, noted: bool) -> bool {
    // renamed: the .prev copies are used up, so what described them goes first. `noted`, to be done by take_back: the
    // record goes last, because the pending file alone does not say that the spare collection goes back too
    if noted {
        esp.remove(PENDING);
    }
    if !esp.read(UNDO).is_some_and(|r| spare_stays(&r, p.targets.iter().copied())) {
        esp.remove(UNDO);
    }
    if !noted {
        esp.remove(PENDING);
    }
    esp.exists(PENDING) == Some(false)
}
