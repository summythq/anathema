//! Errors and waits in words a person can follow: the core's error codes become a message, one thing to do and one
//! button; the raw text and codes stay under "Details". Step ids get plain names and the wait gets a time estimate.

use std::time::Instant;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Act {
    TryAgain,
    ChooseStick,
    GoBack,
}

impl Act {
    pub fn label(self) -> &'static str {
        match self {
            Act::TryAgain => "Try again",
            Act::ChooseStick => "Choose another stick",
            Act::GoBack => "Go back",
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
}

const FALLBACK: (&str, &str, Act) = ("Something went wrong.", "Try again. If it keeps happening, make a report on the last screen.", Act::TryAgain);

/// Every error code the core sends.
fn entry(code: &str) -> Option<(&'static str, &'static str, Act)> {
    Some(match code {
        "license" => ("Apple's license could not be checked.", "Check your internet connection, then try again.", Act::TryAgain),
        "space" => ("There is not enough free space on this PC.", "Free up some space, then come back to this step.", Act::GoBack),
        "assets" => ("This app is missing some files it needs.", "Download the installer again.", Act::GoBack),
        "fetch" => ("macOS could not be downloaded from Apple.", "Check your internet connection, then try again.", Act::TryAgain),
        "args" => ("The app asked for something it could not do.", "Try again. If it keeps happening, download the installer again.", Act::TryAgain),
        "platform" => ("This PC cannot do this step.", "Go back and check your choices.", Act::GoBack),
        "confirm" => ("The safety check did not pass, so nothing was written.", "Go back and confirm the stick again.", Act::GoBack),
        "disk" => ("That disk could not be used.", "Choose another stick.", Act::ChooseStick),
        "system-disk" => ("That is the disk this PC runs from.", "Choose another stick. Nothing was written.", Act::ChooseStick),
        "fixed-disk" => ("That disk is built into a computer, not a removable stick.", "Choose another stick. Nothing was written.", Act::ChooseStick),
        "too-small" => ("That stick is too small.", "Choose a stick of 32 GB or more. Nothing was written.", Act::ChooseStick),
        "admin" => ("Administrator access is needed to write the stick.", "Nothing was written. Try again and approve the prompt when your system asks.", Act::TryAgain),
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

/// Plain names for the core's step ids. Unknown ids keep the core's own title.
pub fn step_title(id: &str, core: &str) -> String {
    match id {
        "catalog" => "Looking for macOS on Apple's servers\u{2026}",
        "license" => "Checking Apple's license\u{2026}",
        "download" => "Downloading macOS from Apple\u{2026}",
        "checksum" => "Checking the download\u{2026}",
        "extract" => "Unpacking macOS\u{2026}",
        "aot" => "Preparing macOS for this PC\u{2026}",
        "root" => "Putting the system together\u{2026}",
        "apfs" => "Writing the macOS volume\u{2026}",
        "kernel" => "Preparing the startup files\u{2026}",
        "esp" => "Setting up the boot partition\u{2026}",
        "write" => "Writing the stick\u{2026}",
        "verify" => "Reading the stick back\u{2026}",
        _ => return core.to_string(),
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

    /// "about N minutes left", or None until ten seconds of data and the guess is sensible.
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
        for c in ["license", "space", "assets", "fetch", "args", "platform", "confirm", "disk", "system-disk", "fixed-disk", "too-small", "admin", "failed"] {
            let f = failure(c, "raw text", "", Some(1), "");
            assert_ne!(f.message, FALLBACK.0, "{c}");
            assert!(f.details.contains("raw text") && f.details.contains(c));
            assert!(!f.message.contains(c) || c == "license");
        }
        assert_eq!(failure("nope", "x", "", None, "").message, FALLBACK.0);
    }

    #[test]
    fn estimate_needs_data() {
        let mut e = Eta::default();
        e.samples = vec![(0.0, 0.1), (20.0, 0.3)];
        assert_eq!(e.text_at(20.0).as_deref(), Some("about 2 minutes left"));
        assert!(e.text_at(5.0).is_none());
    }
}
