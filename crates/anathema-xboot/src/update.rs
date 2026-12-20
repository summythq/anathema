//! The safety net under system updates. The companion's helper writes `\anathema\update-pending` when it swaps
//! new files onto the ESP and removes it once macOS is up. If it is still there after [`MAX_TRIES`] boots, the
//! update never reached userspace, and the loader puts the `.prev` copies back.
//!
//! Every step is safe to lose power in: files are moved with a rename (no copy, no extra space), and the pending
//! file goes last, so the next boot finishes the job. When anything is in doubt the boot goes on unchanged.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt::Write;

pub const PENDING: &str = "anathema/update-pending";
/// Tells the helper that the loader undid the update.
pub const ROLLED_BACK: &str = "anathema/update-rolled-back";
pub const MAX_TRIES: u32 = 3;
const LOADER: &str = "EFI/BOOT/BOOTX64.EFI";

/// The ESP. Paths are relative, with `/`.
pub trait Esp {
    fn read(&mut self, path: &str) -> Option<Vec<u8>>;
    /// None when it cannot tell.
    fn exists(&mut self, path: &str) -> Option<bool>;
    fn write(&mut self, path: &str, data: &[u8]) -> bool;
    fn remove(&mut self, path: &str) -> bool;
    /// Moves a file within its directory; `to` must not exist.
    fn rename(&mut self, from: &str, to: &str) -> bool;
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum Outcome {
    /// no update is waiting
    Nothing,
    /// this is boot number n of an unconfirmed update
    Counted(u32),
    /// the previous files are back and the counter is gone: reset the machine
    RolledBack,
    /// the ESP would not take a write (or an old copy cannot be read): boot what is there
    Failed,
}

struct Pending<'a> {
    version: &'a str,
    previous: &'a str,
    tries: u32,
    targets: Vec<&'a str>,
}

fn allowed(path: &str) -> bool {
    path == LOADER
        || path.strip_prefix("anathema/").is_some_and(|n| {
            !n.is_empty()
                && n.len() <= 40
                && n.bytes().all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
                && !n.bytes().all(|c| c == b'.')
                && !["update-pending", "update-rolled-back"].contains(&n)
                && ![".prev", ".new", ".prev-absent"].iter().any(|s| n.ends_with(s))
        })
}

/// Only a whole file counts: the last line is `end`, so a torn write is ignored.
fn parse(text: &str) -> Option<Pending<'_>> {
    let body = text.strip_suffix("end\n")?;
    let (mut version, mut previous, mut tries, mut targets) = (None, None, None, Vec::new());
    for line in body.lines() {
        match line.split_once('=')? {
            ("version", v) => version = Some(v),
            ("previous", v) => previous = Some(v),
            ("tries", v) => tries = v.parse().ok(),
            ("target", v) if allowed(v) => targets.push(v),
            ("target", _) => return None,
            _ => {}
        }
    }
    if targets.is_empty() {
        return None;
    }
    Some(Pending { version: version?, previous: previous?, tries: tries?, targets })
}

/// Run once per boot, before anything else is read from the ESP. `log` gets a line for the boot log.
pub fn check(esp: &mut impl Esp, log: &mut String) -> Outcome {
    let Some(raw) = esp.read(PENDING) else { return Outcome::Nothing };
    let Some(text) = core::str::from_utf8(&raw).ok() else { return Outcome::Nothing };
    let Some(p) = parse(text) else {
        let _ = writeln!(log, "update-pending is not readable, ignored");
        return Outcome::Nothing;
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
    roll_back(esp, &p, log)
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

fn roll_back(esp: &mut impl Esp, p: &Pending, log: &mut String) -> Outcome {
    let _ = writeln!(log, "update {} did not start {MAX_TRIES} times: going back to {}", p.version, p.previous);
    // the loader last: until it is swapped, this one is still here to finish after a power cut
    let mut targets = p.targets.clone();
    targets.sort_by_key(|t| *t == LOADER);
    // (target, true: there is an old copy, false: there was no file before the update). A target with neither was
    // never swapped, or is already back.
    let mut plan: Vec<(&str, bool)> = Vec::new();
    for t in targets {
        let prev = format!("{t}.prev");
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
        return match clear(esp) {
            true if finished => Outcome::RolledBack,
            true => Outcome::Nothing,
            false => Outcome::Failed,
        };
    }
    let marker = format!("version={}\nprevious={}\n", p.version, p.previous);
    if !esp.write(ROLLED_BACK, marker.as_bytes()) {
        return Outcome::Failed;
    }
    for (t, has_prev) in plan {
        let done = (esp.exists(t) == Some(false) || esp.remove(t))
            && if has_prev { esp.rename(&format!("{t}.prev"), t) } else { esp.remove(&format!("{t}.prev-absent")) };
        if !done {
            let _ = writeln!(log, "could not put {t} back");
            return Outcome::Failed;
        }
    }
    // only a reset with the counter really gone, or every boot would reset again
    if clear(esp) {
        Outcome::RolledBack
    } else {
        Outcome::Failed
    }
}

fn clear(esp: &mut impl Esp) -> bool {
    esp.remove(PENDING);
    esp.exists(PENDING) == Some(false)
}
