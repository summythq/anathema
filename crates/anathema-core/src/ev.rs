//! The JSON-lines events on stdout (docs/installer-spec.md). Everything else goes to stderr.

use serde_json::{json, Value};
use std::io::Write;
use std::sync::Mutex;
use std::time::{Duration, Instant};

static LOG: Mutex<Option<std::fs::File>> = Mutex::new(None);

/// Also appends every event to `path` (the build log that `report` collects).
pub fn log_to(path: &std::path::Path) {
    if let Ok(f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        *LOG.lock().unwrap() = Some(f);
    }
}

pub fn emit(v: Value) {
    let line = v.to_string();
    let mut out = std::io::stdout().lock();
    // a front end that went away must not abort a half written stick
    let _ = writeln!(out, "{line}");
    let _ = out.flush();
    if let Some(f) = LOG.lock().unwrap().as_mut() {
        let _ = writeln!(f, "{line}");
    }
}

pub fn step(id: &str, title: &str) {
    emit(json!({"event": "step", "id": id, "title": title}));
}

pub fn log(text: impl AsRef<str>) {
    emit(json!({"event": "log", "level": "info", "text": text.as_ref()}));
}

pub fn warn(text: impl AsRef<str>) {
    emit(json!({"event": "warn", "text": text.as_ref()}));
}

pub fn error(code: &str, text: &str, hint: &str) {
    emit(json!({"event": "error", "code": code, "text": text, "hint": hint}));
}

/// Progress events, at most two a second (and always the last one).
pub struct Progress {
    unit: &'static str,
    last: Option<Instant>,
}

impl Progress {
    pub fn new(unit: &'static str) -> Self {
        Progress { unit, last: None }
    }

    pub fn at(&mut self, done: u64, total: u64) {
        if done >= total || self.last.is_none_or(|t| t.elapsed() >= Duration::from_millis(500)) {
            self.last = Some(Instant::now());
            emit(json!({"event": "progress", "done": done, "total": total, "unit": self.unit}));
        }
    }
}
