//! What a person reads when the loader does not start macOS: what happened, and what to do now. The technical reason
//! is shown only on asking, and goes to \anathema\boot.log with the same advice.

use core::fmt;

pub struct Stop {
    pub happened: &'static str,
    pub todo: &'static [&'static str],
}

const RESTART: &str = "Restart the PC and try again.";
// Installing erases a drive, and nobody whose macOS does not start can save their files from it first: help comes
// before it, and it comes last.
const HELP: &str = "Get help first: anathema.summyt.net/help";
const AGAIN: &str = "Only if nothing else helps, install again. That erases the drive you\nchoose, with your files on it.";
const REPORT: &str = "If it happens again, report it to the Anathema project and attach\nthe file boot.log from the anathema folder on the start-up partition.";

/// The boot partition cannot be opened, or a file on it cannot be read.
pub const UNREADABLE: Stop = Stop { happened: "The files macOS starts from could not be read.", todo: &[RESTART, "If macOS is on a USB drive, try another USB port.", HELP, AGAIN] };
pub const DAMAGED: Stop = Stop { happened: "A file macOS needs to start is damaged.", todo: &[RESTART, HELP, AGAIN] };
pub const PROCESSOR: Stop = Stop {
    happened: "This copy of macOS was set up for a different processor.",
    todo: &["If this drive came from another PC, start it in that PC.", HELP, AGAIN],
};
pub const TEST_FILES: Stop = Stop { happened: "A test version of the start-up files is damaged, so it was not used.", todo: &["Restart the PC. It goes back to the normal files by itself."] };
pub const START_FILES: Stop = Stop {
    happened: "The files macOS starts from are damaged.",
    todo: &[RESTART, "After a system update, restart a few more times. The PC then goes\nback to the version from before the update.", HELP, AGAIN],
};
pub const MISMATCH: Stop = Stop {
    happened: "The start-up files on this PC do not belong together.",
    todo: &["If you replaced a file by hand, put the old one back.", HELP, AGAIN],
};
pub const NO_ROOM: Stop = Stop {
    happened: "There was no room in this PC's memory to start macOS.",
    todo: &[RESTART, "If you just added a device or changed a firmware setting,\nundo that and try again.", REPORT],
};
pub const CRASHED: Stop = Stop { happened: "Anathema's start-up program ran into a problem.", todo: &[RESTART, REPORT] };

pub const ALL: [&Stop; 8] = [&UNREADABLE, &DAMAGED, &PROCESSOR, &TEST_FILES, &START_FILES, &MISMATCH, &NO_ROOM, &CRASHED];

/// The page. It takes no memory to write, so the panic handler can show it too.
impl fmt::Display for Stop {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "\n  macOS was not started.\n\n  {}\n\n  What to do:\n", self.happened)?;
        for (i, step) in self.todo.iter().enumerate() {
            for (n, line) in step.split('\n').enumerate() {
                match n {
                    0 => writeln!(f, "  {}. {line}", i + 1)?,
                    _ => writeln!(f, "     {line}")?,
                }
            }
        }
        Ok(())
    }
}

/// Under the page.
pub const PAGE_FOOT: &str = "\n  Press D for details, or Enter to leave this page.\n";
/// Under the details.
pub const BACK_FOOT: &str = "\n  Press Enter to go back.\n";

/// The technical reason, on a screen of its own: under the page a long one would push the advice off an 80 by 25
/// console. Wrapped between words. It takes no memory to write either.
pub struct Details<'a>(pub &'a str);

const WIDTH: usize = 76;

impl fmt::Display for Details<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("\n  Details:\n\n")?;
        for paragraph in self.0.trim_end().lines() {
            let mut used = 0;
            f.write_str("  ")?;
            for word in paragraph.split_whitespace() {
                let len = word.chars().count();
                if used > 0 && used + 1 + len > WIDTH {
                    f.write_str("\n  ")?;
                    used = 0;
                } else if used > 0 {
                    f.write_str(" ")?;
                    used += 1;
                }
                f.write_str(word)?;
                used += len;
            }
            f.write_str("\n")?;
        }
        Ok(())
    }
}

/// The lines for boot.log.
pub struct Log<'a>(pub &'a Stop, pub &'a str);

impl fmt::Display for Log<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "anathema-xboot: macOS was not started: {}\n  shown: {}", self.1, self.0.happened)?;
        for step in self.0.todo {
            f.write_str(" ")?;
            for (n, line) in step.split('\n').enumerate() {
                write!(f, "{}{line}", if n == 0 { "" } else { " " })?;
            }
        }
        f.write_str("\n")
    }
}
