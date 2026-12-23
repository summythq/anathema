//! When a started system counts as working: the login window or a session has been up for two minutes on end.

use std::path::Path;
use std::time::{Duration, Instant};

/// How long the same WindowServer has to be there, with a loginwindow beside it.
pub const STEADY: Duration = Duration::from_secs(120);
const EVERY: Duration = Duration::from_secs(5);

/// The WindowServer seen last, and since when it has been there without a break.
#[derive(Default)]
pub struct Watch {
    since: Option<(u32, Duration)>,
}

impl Watch {
    /// `now` on any clock that only goes forward; `server`: WindowServer's pid while loginwindow runs too.
    pub fn see(&mut self, now: Duration, server: Option<u32>) -> bool {
        self.since = match (server, self.since) {
            (Some(p), Some((q, t))) if p == q => Some((q, t)),
            (Some(p), _) => Some((p, now)),
            (None, _) => None,
        };
        self.since.is_some_and(|(_, t)| now.saturating_sub(t) >= STEADY)
    }
}

fn pid(name: &str) -> Option<u32> {
    let o = std::process::Command::new("/usr/bin/pgrep").args(["-x", name]).output().ok()?;
    String::from_utf8_lossy(&o.stdout).lines().next()?.trim().parse().ok()
}

/// A request the app has finished writing (see `Updater::process_queue`).
fn asked(requests: &Path) -> bool {
    std::fs::read_dir(requests).is_ok_and(|d| d.flatten().any(|e| !e.file_name().to_string_lossy().starts_with('.')))
}

/// Waits for a steady login window. False when a request came in: launchd starts no second helper while this one runs.
pub fn wait(requests: &Path) -> bool {
    let t = Instant::now();
    let mut w = Watch::default();
    loop {
        if asked(requests) {
            return false;
        }
        if w.see(t.elapsed(), pid("loginwindow").and_then(|_| pid("WindowServer"))) {
            return true;
        }
        std::thread::sleep(EVERY);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_window_server_that_stays_counts() {
        let s = Duration::from_secs;
        let mut w = Watch::default();
        assert!(!w.see(s(0), None));
        assert!(!w.see(s(200), None), "time alone is not enough");
        assert!(!w.see(s(205), Some(70)));
        assert!(!w.see(s(300), Some(70)));
        // it crashed and came back, over and over
        assert!(!w.see(s(320), Some(91)));
        assert!(!w.see(s(330), None));
        assert!(!w.see(s(335), Some(102)));
        assert!(!w.see(s(454), Some(102)));
        assert!(w.see(s(455), Some(102)));
    }

    #[test]
    fn a_request_ends_the_wait() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join(".half.tmp"), b"").unwrap();
        assert!(!asked(d.path()));
        std::fs::write(d.path().join("r.json"), b"{}").unwrap();
        assert!(asked(d.path()) && !wait(d.path()));
    }
}
