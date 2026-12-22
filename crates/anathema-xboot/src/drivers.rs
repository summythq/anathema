//! The way back from added drivers (docs/anathema-drivers.md). An install with drivers the person ticked has two
//! kernel collections: `\anathema\xkc.bin`, with them and marked by a trailer, and `\anathema\xkc-plain.bin`, what
//! the install would have had without them. The loader only chooses which one to read; it never moves them.
//!
//! The record of tries is written before the kernel starts and the update helper marks it confirmed once somebody has
//! used the system. Whenever anything is in doubt (no record, a torn one, a partition that takes no write) the plain
//! collection starts. An `xkc.bin` without the trailer (every other install, or one a system update has replaced) is
//! loaded as it always was.

use crate::update::{Esp, MAX_TRIES};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt::Write;

pub const PLAIN: &str = "anathema/xkc-plain.bin";
pub const STATE: &str = "anathema/drivers-state";
/// A file with this name makes the loader start without the added drivers.
pub const MARKER: &str = "anathema/no-extra-drivers";
/// Added to the command line when the added drivers are in the collection that starts: the helper confirms only then.
pub const BOOT_ARG: &str = "anxdrivers=1";
const MAGIC: &[u8; 8] = b"ANXDRV1\n";
const TRAILER_MAX: usize = 8 * 1024;

/// What the installer appends to the collection with the added drivers.
#[derive(Debug, Default, PartialEq, Eq, Clone)]
pub struct Trailer {
    pub ids: Vec<String>,
    /// boot arguments the added drivers need; only used when they are loaded
    pub args: Vec<String>,
}

impl Trailer {
    /// Text, its length, the magic: found from the end of the file.
    pub fn bytes(&self) -> Vec<u8> {
        let mut text = String::new();
        for id in &self.ids {
            let _ = writeln!(text, "id={id}");
        }
        for a in &self.args {
            let _ = writeln!(text, "arg={a}");
        }
        let mut out = text.into_bytes();
        let len = out.len() as u32;
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(MAGIC);
        out
    }
}

/// The length of the collection itself and the trailer, None when `blob` has none.
pub fn split(blob: &[u8]) -> Option<(usize, Trailer)> {
    let rest = blob.strip_suffix(MAGIC)?;
    let (rest, len) = rest.split_at_checked(rest.len().checked_sub(4)?)?;
    let len = u32::from_le_bytes(len.try_into().ok()?) as usize;
    if len > TRAILER_MAX {
        return None;
    }
    let body = rest.len().checked_sub(len)?;
    let text = core::str::from_utf8(&rest[body..]).ok()?;
    let mut t = Trailer::default();
    for line in text.lines() {
        match line.split_once('=')? {
            ("id", v) => t.ids.push(v.into()),
            ("arg", v) => t.args.push(v.into()),
            _ => {}
        }
    }
    Some((body, t))
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum Phase {
    Trying,
    Confirmed,
    BackedOut,
}

#[derive(Debug, PartialEq, Eq, Clone)]
pub struct State {
    pub phase: Phase,
    /// starts of the added drivers that have not been confirmed
    pub tries: u32,
    pub ids: Vec<String>,
}

impl State {
    pub fn new(ids: &[String]) -> State {
        State { phase: Phase::Trying, tries: 0, ids: ids.to_vec() }
    }

    pub fn text(&self) -> String {
        let phase = match self.phase {
            Phase::Trying => "trying",
            Phase::Confirmed => "confirmed",
            Phase::BackedOut => "backed-out",
        };
        let mut s = format!("state={phase}\ntries={}\n", self.tries);
        for id in &self.ids {
            let _ = writeln!(s, "id={id}");
        }
        s.push_str("end\n");
        s
    }

    /// Only a whole file counts: the last line is `end`, so a torn write is not a state.
    pub fn parse(bytes: &[u8]) -> Option<State> {
        let body = core::str::from_utf8(bytes).ok()?.strip_suffix("end\n")?;
        let (mut phase, mut tries, mut ids) = (None, None, Vec::new());
        for line in body.lines() {
            match line.split_once('=')? {
                ("state", "trying") => phase = Some(Phase::Trying),
                ("state", "confirmed") => phase = Some(Phase::Confirmed),
                ("state", "backed-out") => phase = Some(Phase::BackedOut),
                ("state", _) => return None,
                ("tries", v) => tries = v.parse().ok(),
                ("id", v) => ids.push(v.into()),
                _ => {}
            }
        }
        Some(State { phase: phase?, tries: tries?, ids })
    }
}

#[derive(Debug, PartialEq, Eq, Clone)]
pub struct Choice {
    /// load `xkc.bin` with the added drivers; false: `xkc-plain.bin`
    pub extra: bool,
    /// Some(n): this start was counted as try n
    pub counted: Option<u32>,
    pub why: String,
}

fn choice(extra: bool, counted: Option<u32>, why: impl Into<String>) -> Choice {
    Choice { extra, counted, why: why.into() }
}

impl Choice {
    /// The one line for the screen and the logs.
    pub fn line(&self, t: &Trailer) -> String {
        let what = if self.extra { "starting with the added drivers" } else { "starting without the added drivers" };
        format!("{what} ({}): {}", t.ids.join(", "), self.why)
    }
}

fn save(esp: &mut impl Esp, s: &State) -> bool {
    let text = s.text();
    // read back: a partition that says it wrote and did not must not start the drivers
    esp.write(STATE, text.as_bytes()) && esp.read(STATE).as_deref() == Some(text.as_bytes())
}

/// Which collection to start, for an `xkc.bin` with a trailer. Writes the try before it says "with the drivers".
pub fn choose(esp: &mut impl Esp, key: bool) -> Choice {
    if esp.exists(PLAIN) != Some(true) {
        return choice(true, None, "there is no xkc-plain.bin to start instead");
    }
    // cannot tell counts as there: the person may have put it there to get back in
    if esp.exists(MARKER) != Some(false) {
        return choice(false, None, "anathema/no-extra-drivers is on the boot partition");
    }
    if key {
        return choice(false, None, "N was pressed at start");
    }
    let Some(s) = esp.read(STATE).and_then(|b| State::parse(&b)) else {
        return choice(false, None, "the record of their starts is missing or unreadable");
    };
    match s.phase {
        Phase::Confirmed => choice(true, None, "they have started fine before"),
        Phase::BackedOut => choice(false, None, "they did not start before and were backed out"),
        Phase::Trying if s.tries < MAX_TRIES => {
            let n = s.tries + 1;
            if save(esp, &State { tries: n, ..s }) {
                choice(true, Some(n), format!("unconfirmed start {n} of {MAX_TRIES}"))
            } else {
                choice(false, None, "the boot partition cannot be written")
            }
        }
        Phase::Trying => {
            // the ids stay in the record, for reports
            let kept = save(esp, &State { phase: Phase::BackedOut, ..s });
            let why = format!("they did not start {MAX_TRIES} times");
            choice(false, None, if kept { why } else { why + ", and the boot partition cannot be written" })
        }
    }
}

/// The state file `raw` with another count. For a start that stops to ask something before the kernel.
pub fn recount(raw: &[u8], n: u32) -> Option<String> {
    let s = State::parse(raw)?;
    Some(State { tries: n, ..s }.text())
}
