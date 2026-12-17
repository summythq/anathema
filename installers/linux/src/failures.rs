//! Errors and waits in words a person can follow: the core's error codes become a message, one thing to do and one
//! button; the raw text and codes stay under "Details". Step ids get plain names and the wait gets a time estimate.

use std::time::Instant;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Act {
    TryAgain,
    ChooseDrive,
    GoBack,
    /// after a failed write: back to the Confirm screen, so nothing is erased without a fresh confirmation
    ConfirmAgain,
}

impl Act {
    pub fn label(self) -> &'static str {
        match self {
            Act::TryAgain => "Try again",
            Act::ChooseDrive => "Choose another USB drive",
            Act::GoBack => "Go back",
            Act::ConfirmAgain => "Confirm again",
        }
    }
}

#[derive(Clone, PartialEq, Debug)]
pub struct UserFail {
    pub message: String,
    pub todo: String,
    pub action: Act,
    pub details: String,
}

impl UserFail {
    pub fn plain(message: &str, todo: &str, action: Act) -> UserFail {
        UserFail { message: message.into(), todo: todo.into(), action, details: String::new() }
    }

    /// For the write screen: "Try again" there would erase without asking.
    pub fn after_write(mut self) -> UserFail {
        if self.action == Act::TryAgain {
            self.action = Act::ConfirmAgain;
        }
        self
    }
}

const FALLBACK: (&str, &str, Act) = (
    "Something went wrong.",
    "Try again. If it keeps happening, copy the details below and ask on the Anathema Discord.",
    Act::TryAgain,
);

/// Every error code the core sends, and the ones the app raises itself (DESIGN.md 7.1).
fn entry(code: &str) -> Option<(&'static str, &'static str, Act)> {
    Some(match code {
        "license" => ("Apple\u{2019}s license couldn\u{2019}t be checked.", "Check your internet connection, then try again.", Act::TryAgain),
        "network" => ("You appear to be offline.", "Connect to the internet, then try again.", Act::TryAgain),
        "timeout" => ("This step is taking too long.", "Check your connection, then try again.", Act::TryAgain),
        "space" => ("There isn\u{2019}t enough free space.", "Free up some space, then come back to this step.", Act::GoBack),
        "assets" => ("This app is missing some files it needs.", "Download the installer again.", Act::GoBack),
        "fetch" => ("macOS couldn\u{2019}t be downloaded from Apple.", "Check your internet connection, then try again. What was already downloaded is kept.", Act::TryAgain),
        "args" => ("The app asked for something it couldn\u{2019}t do.", "Try again. If it keeps happening, download the installer again.", Act::TryAgain),
        "platform" => ("This PC can\u{2019}t do this step.", "Go back and check your choices.", Act::GoBack),
        "confirm" => ("The safety check didn\u{2019}t pass, so nothing was written.", "Go back and confirm the USB drive again.", Act::GoBack),
        "disk" => ("That drive couldn\u{2019}t be used.", "Choose another USB drive.", Act::ChooseDrive),
        "system-disk" => ("That is the drive this PC runs from.", "Choose another USB drive. Nothing was written.", Act::ChooseDrive),
        "fixed-disk" => ("That drive is built into a computer, not a removable USB drive.", "Choose another USB drive. Nothing was written.", Act::ChooseDrive),
        "too-small" => ("That USB drive is too small.", "Choose a drive of 32 GB or more. Nothing was written.", Act::ChooseDrive),
        "drive-gone" => ("The USB drive was removed or changed.", "Nothing was written. Choose the drive again.", Act::ChooseDrive),
        "admin" => ("Administrator access is needed to write the USB drive.", "Nothing was written. Try again and approve the prompt when Linux asks.", Act::TryAgain),
        "verify" => ("The USB drive didn\u{2019}t save the data correctly.", "Try a different drive or USB port.", Act::ChooseDrive),
        "failed" => ("It stopped before it finished.", "Try again. It picks up where it stopped.", Act::TryAgain),
        _ => return None,
    })
}

/// `code`, `text` and `hint` come from the core's last `error` event; `exit` and `tail` from the process.
pub fn failure(code: &str, text: &str, hint: &str, exit: Option<i32>, tail: &str) -> UserFail {
    let (message, todo, action) = entry(code).unwrap_or(FALLBACK);
    let mut lines: Vec<String> = Vec::new();
    for (label, v) in [("Code", code), ("", text), ("", hint)] {
        if !v.is_empty() {
            lines.push(if label.is_empty() { v.to_string() } else { format!("{label}: {v}") });
        }
    }
    if let Some(e) = exit {
        lines.push(format!("Exit code: {e}"));
    }
    if !tail.trim().is_empty() {
        lines.push(tail.trim().to_string());
    }
    UserFail { message: message.into(), todo: todo.into(), action, details: lines.join("\n") }
}

/// Plain names for the core's step ids (DESIGN.md 7.2). An unknown id is `Working\u{2026}`, never the core's own text.
pub fn step_title(id: &str) -> String {
    match id {
        "catalog" => "Looking for macOS on Apple\u{2019}s servers\u{2026}",
        "license" => "Checking Apple\u{2019}s license\u{2026}",
        "download" => "Downloading macOS from Apple\u{2026}",
        "checksum" => "Checking the download\u{2026}",
        "extract" => "Unpacking macOS\u{2026}",
        "aot" => "Preparing macOS for this PC\u{2026}",
        "root" => "Putting the system together\u{2026}",
        "apfs" => "Writing the macOS volume\u{2026}",
        "kernel" => "Preparing the startup files\u{2026}",
        "esp" => "Setting up the boot partition\u{2026}",
        "validate" => "Checking the installer\u{2026}",
        "write" => "Writing the USB drive\u{2026}",
        "verify" => "Reading the USB drive back\u{2026}",
        _ => "Working\u{2026}",
    }
    .to_string()
}

/// A rough time-left guess from how fast the current step has gone over the last half minute.
#[derive(Default)]
pub struct Eta {
    start: Option<Instant>,
    samples: Vec<(f64, f64)>,
}

impl Eta {
    pub fn reset(&mut self) {
        self.start = None;
        self.samples.clear();
    }

    pub fn add(&mut self, fraction: f64) {
        let now = Instant::now();
        let t = now.duration_since(*self.start.get_or_insert(now)).as_secs_f64();
        self.samples.push((t, fraction));
        self.samples.retain(|(s, _)| t - s <= 30.0);
    }

    /// "about N minutes left", or None until ten seconds of data and the guess is sensible (the caller then says
    /// "Estimating the time\u{2026}").
    pub fn text(&self) -> Option<String> {
        self.text_at(self.start?.elapsed().as_secs_f64())
    }

    fn text_at(&self, t: f64) -> Option<String> {
        let (first, last) = (self.samples.first()?, self.samples.last()?);
        if t < 10.0 || last.0 - first.0 <= 1.0 || last.1 <= first.1 || last.1 >= 1.0 {
            return None;
        }
        let rate = (last.1 - first.1) / (last.0 - first.0);
        let secs = (1.0 - last.1) / rate;
        if !secs.is_finite() || secs <= 0.0 {
            return None;
        }
        let m = ((secs / 60.0).round() as u64).max(1);
        Some(if m == 1 { "about 1 minute left".into() } else { format!("about {m} minutes left") })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_core_code_has_words_and_a_button() {
        for c in ["license", "network", "timeout", "space", "assets", "fetch", "args", "platform", "confirm", "disk", "system-disk", "fixed-disk", "too-small", "drive-gone", "admin", "failed"] {
            let f = failure(c, "raw text", "", Some(1), "");
            assert_ne!(f.message, FALLBACK.0, "{c}");
            assert!(f.details.contains("raw text") && f.details.contains(c));
        }
        assert_eq!(failure("nope", "x", "", None, "").message, FALLBACK.0);
    }

    #[test]
    fn no_message_has_developer_words() {
        for c in ["license", "network", "timeout", "space", "assets", "fetch", "args", "platform", "confirm", "disk", "system-disk", "fixed-disk", "too-small", "drive-gone", "admin", "failed", ""] {
            let f = failure(c, "x", "", None, "");
            for w in ["stick", "disk", "exception", "stderr", "stdin", "timeout", "exit code"] {
                assert!(!f.message.to_lowercase().contains(w) && !f.todo.to_lowercase().replace("chosen", "").contains(w), "{c}: {w}");
            }
        }
        assert_eq!(step_title("nope"), "Working\u{2026}");
    }

    #[test]
    fn estimate_needs_data() {
        let mut e = Eta::default();
        e.samples = vec![(0.0, 0.1), (20.0, 0.2)];
        assert_eq!(e.text_at(20.0).as_deref(), Some("about 3 minutes left"));
        assert!(e.text_at(5.0).is_none());
    }
}
