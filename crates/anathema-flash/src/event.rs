//! The JSON-lines events every front end reads (apps/shared/CONTRACT.md): one object per line, `event` names it.
//! Unknown events and fields must be ignored by readers.

use serde_json::{json, Value};
use std::sync::Mutex;

#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    /// A new stage; `progress` events belong to the latest one.
    Step { id: &'static str, title: String },
    Progress { done: u64, total: u64, unit: &'static str },
    Log(String),
    Warn(String),
    /// A drive that could take the image. `ok` is false for the ones that are listed but may not be written.
    Disk { disk: Value },
    /// The image is on disk and verified: where, its digest.
    Fetched { path: String, sha256: String, version: String },
    Next(Vec<String>),
    /// A Windows volume that could give room to macOS, or why it can't (`room::describe`).
    Room { room: Value },
    /// Windows made its partition smaller: the bytes now empty, the partition's new size.
    RoomMade { freed: u64, size: u64 },
    /// What this build can add to the drive: whether it can, which macOS, the bytes to download, the smallest drive.
    Macos { available: bool, build: String, download: u64, drive: u64 },
    /// The copy of macOS is in the cache and every block of it was checked.
    MacosFetched { path: String, bytes: u64 },
    /// `text` and `hint` are for the person; `details` is the raw error, for whoever is asked for help. `wrote` says
    /// whether anything had been written to the drive.
    Error { code: String, text: String, hint: String, wrote: bool, details: String },
    Done,
}

impl Event {
    pub fn to_json(&self) -> Value {
        match self {
            Event::Step { id, title } => json!({"event": "step", "id": id, "title": title}),
            Event::Progress { done, total, unit } => json!({"event": "progress", "done": done, "total": total, "unit": unit}),
            Event::Log(t) => json!({"event": "log", "level": "info", "text": t}),
            Event::Warn(t) => json!({"event": "warn", "text": t}),
            Event::Disk { disk } => {
                let mut v = disk.clone();
                v["event"] = "disk".into();
                v
            }
            Event::Fetched { path, sha256, version } => json!({"event": "fetched", "path": path, "sha256": sha256, "version": version}),
            Event::Next(steps) => json!({"event": "next", "steps": steps}),
            Event::Room { room } => {
                let mut v = room.clone();
                v["event"] = "room".into();
                v
            }
            Event::RoomMade { freed, size } => json!({"event": "room-made", "freed": freed, "size": size}),
            Event::Macos { available, build, download, drive } => json!({"event": "macos", "available": available, "build": build, "download": download, "drive": drive}),
            Event::MacosFetched { path, bytes } => json!({"event": "macos-fetched", "path": path, "bytes": bytes}),
            Event::Error { code, text, hint, wrote, details } => json!({"event": "error", "code": code, "text": text, "hint": hint, "wrote": wrote, "details": details}),
            Event::Done => json!({"event": "done"}),
        }
    }

    pub fn from_json(v: &Value) -> Option<Event> {
        let s = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or_default().to_string();
        Some(match v.get("event")?.as_str()? {
            "step" => Event::Step { id: leak(&s("id")), title: s("title") },
            "progress" => Event::Progress {
                done: v.get("done").and_then(Value::as_u64).unwrap_or(0),
                total: v.get("total").and_then(Value::as_u64).unwrap_or(0),
                unit: leak(&s("unit")),
            },
            "log" => Event::Log(s("text")),
            "warn" => Event::Warn(s("text")),
            "disk" => Event::Disk { disk: v.clone() },
            "room" => Event::Room { room: v.clone() },
            "room-made" => Event::RoomMade { freed: v.get("freed").and_then(Value::as_u64).unwrap_or(0), size: v.get("size").and_then(Value::as_u64).unwrap_or(0) },
            "fetched" => Event::Fetched { path: s("path"), sha256: s("sha256"), version: s("version") },
            "next" => Event::Next(v.get("steps").and_then(Value::as_array).map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default()),
            "macos" => {
                let n = |k: &str| v.get(k).and_then(Value::as_u64).unwrap_or(0);
                Event::Macos { available: v.get("available").and_then(Value::as_bool).unwrap_or(false), build: s("build"), download: n("download"), drive: n("drive") }
            }
            "macos-fetched" => Event::MacosFetched { path: s("path"), bytes: v.get("bytes").and_then(Value::as_u64).unwrap_or(0) },
            "error" => Event::Error { code: s("code"), text: s("text"), hint: s("hint"), wrote: v.get("wrote").and_then(Value::as_bool).unwrap_or(false), details: s("details") },
            "done" => Event::Done,
            _ => return None,
        })
    }
}

/// The ids and units are a closed set; reading one from a child process gives it the static lifetime.
fn leak(s: &str) -> &'static str {
    const KNOWN: &[&str] = &["sums", "download", "verify-image", "disks", "unmount", "write", "readback", "macos", "write-macos", "readback-macos", "table", "room-check", "room-shrink", "room-verify", "bytes", ""];
    KNOWN.iter().find(|k| **k == s).copied().unwrap_or("other")
}

/// Why something stopped, in words for the person.
#[derive(Debug, Clone, PartialEq)]
pub struct Failure {
    pub code: String,
    pub text: String,
    pub hint: String,
    pub wrote: bool,
    pub details: String,
}

impl Failure {
    pub fn new(code: &str, text: impl Into<String>, hint: impl Into<String>) -> Failure {
        Failure { code: code.into(), text: text.into(), hint: hint.into(), wrote: false, details: String::new() }
    }
    /// The raw error, for Details.
    pub fn details(mut self, d: impl std::fmt::Display) -> Failure {
        self.details = d.to_string();
        self
    }
    /// Something had been written to the drive when this happened.
    pub fn wrote(mut self, yes: bool) -> Failure {
        self.wrote = yes;
        self
    }
    pub fn event(&self) -> Event {
        Event::Error { code: self.code.clone(), text: self.text.clone(), hint: self.hint.clone(), wrote: self.wrote, details: self.details.clone() }
    }
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.text)
    }
}

/// Where events go. The CLI prints them, the TUI queues them for its screen, tests collect them.
pub trait Sink: Send {
    fn emit(&mut self, e: Event);

    fn step(&mut self, id: &'static str, title: impl Into<String>)
    where
        Self: Sized,
    {
        self.emit(Event::Step { id, title: title.into() });
    }
    fn log(&mut self, t: impl Into<String>)
    where
        Self: Sized,
    {
        self.emit(Event::Log(t.into()));
    }
}

/// Prints each event as one JSON line on stdout. A reader that went away must not abort a half written drive.
pub struct JsonLines;

impl Sink for JsonLines {
    fn emit(&mut self, e: Event) {
        use std::io::Write;
        let mut out = std::io::stdout().lock();
        let _ = writeln!(out, "{}", e.to_json());
        let _ = out.flush();
    }
}

/// Keeps every event, for tests.
#[derive(Default)]
pub struct Collect(pub std::sync::Arc<Mutex<Vec<Event>>>);

impl Sink for Collect {
    fn emit(&mut self, e: Event) {
        self.0.lock().unwrap().push(e);
    }
}

impl<F: FnMut(Event) + Send> Sink for F {
    fn emit(&mut self, e: Event) {
        self(e)
    }
}
