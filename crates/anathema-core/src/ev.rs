//! The JSON-lines events on stdout (docs/installer-spec.md). Everything else goes to stderr.

use serde_json::{json, Value};
use std::io::Write;
use std::sync::Mutex;
use std::time::{Duration, Instant};

static LOG: Mutex<Option<std::fs::File>> = Mutex::new(None);

/// Where events go when a program uses anathema-core as a library instead of reading its stdout.
type Sink = Box<dyn Fn(&Value) + Send + Sync>;
static SINK: Mutex<Option<Sink>> = Mutex::new(None);

/// Sends every event to `f` instead of stdout. The events are the JSON objects of docs/installer-spec.md.
/// `f` runs on whichever thread emitted the event, so it must be quick and must not call back into this crate.
pub fn set_sink(f: impl Fn(&Value) + Send + Sync + 'static) {
    *SINK.lock().unwrap() = Some(Box::new(f));
}

/// Back to stdout.
pub fn clear_sink() {
    *SINK.lock().unwrap() = None;
}

/// Also appends every event to `path` (the build log that `report` collects).
pub fn log_to(path: &std::path::Path) {
    if let Ok(f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        *LOG.lock().unwrap() = Some(f);
    }
}

pub fn emit(v: Value) {
    let line = v.to_string();
    match SINK.lock().unwrap().as_ref() {
        Some(sink) => sink(&v),
        None => {
            let mut out = std::io::stdout().lock();
            // a front end that went away must not abort a half written stick
            let _ = writeln!(out, "{line}");
            let _ = out.flush();
        }
    }
    if let Some(f) = LOG.lock().unwrap().as_mut() {
        let _ = writeln!(f, "{line}");
    }
}

thread_local! {
    /// The step a progress event belongs to when it does not say: the last one this thread began (steps run on
    /// several threads side by side).
    static CURRENT: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) };
}

fn now_s() -> f64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

/// A step begins. `t` is the wall clock (seconds since 1970), for a front end's time estimates.
pub fn step(id: &str, title: &str) {
    CURRENT.with(|c| *c.borrow_mut() = id.to_string());
    emit(json!({"event": "step", "id": id, "title": title, "t": now_s()}));
}

/// A step is over (`secs` from its `step` event; `skipped`: it was already done).
pub fn step_end(id: &str, secs: f64, skipped: bool) {
    emit(json!({"event": "step_end", "id": id, "secs": secs, "skipped": skipped, "t": now_s()}));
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

/// Progress events, at most two a second (and always the last one). Each says which step it belongs to (steps can
/// run side by side; a part of a step is named `step/part`, so a front end that does not know it folds it into
/// `step`), and once there is enough to go on, the rate (units a second, over the last ~10 s) and the seconds left
/// at that rate.
pub struct Progress {
    unit: &'static str,
    step: String,
    /// false: `total` is only an upper bound (a front end should not let a bar run backwards)
    exact: bool,
    last: Option<Instant>,
    /// (when, done) samples for the rate
    window: std::collections::VecDeque<(Instant, u64)>,
}

impl Progress {
    /// Progress of the step begun last.
    pub fn new(unit: &'static str) -> Self {
        Self::for_step(&CURRENT.with(|c| c.borrow().clone()), unit)
    }

    /// Progress of `step` (a part of the work that runs beside the current step).
    pub fn for_step(step: &str, unit: &'static str) -> Self {
        Progress { unit, step: step.to_string(), exact: true, last: None, window: Default::default() }
    }

    /// The total is an upper bound, not the real amount (the event says `"total_exact": false`).
    pub fn upper_bound(mut self) -> Self {
        self.exact = false;
        self
    }

    pub fn at(&mut self, done: u64, total: u64) {
        let now = Instant::now();
        self.window.push_back((now, done));
        while self.window.len() > 2 && self.window.front().is_some_and(|(t, _)| now.duration_since(*t) > Duration::from_secs(10)) {
            self.window.pop_front();
        }
        if done >= total || self.last.is_none_or(|t| t.elapsed() >= Duration::from_millis(500)) {
            self.last = Some(now);
            let mut v = json!({"event": "progress", "step": self.step, "done": done, "total": total, "unit": self.unit});
            if !self.exact {
                v["total_exact"] = json!(false);
            }
            if let (Some(&(t0, d0)), true) = (self.window.front(), done < total) {
                let secs = now.duration_since(t0).as_secs_f64();
                if secs >= 2.0 && done > d0 {
                    let rate = (done - d0) as f64 / secs;
                    v["rate"] = json!(rate);
                    v["eta_s"] = json!(((total - done) as f64 / rate).round());
                }
            }
            emit(v);
        }
    }
}

/// Progress reported by anathema-media (extraction, compression, the volume write), per stage name.
pub fn media_progress() {
    let stages: Mutex<std::collections::HashMap<String, Progress>> = Mutex::new(Default::default());
    anathema_media::progress::set(move |stage: &str, done: u64, total: u64, unit: &'static str| {
        let mut m = stages.lock().unwrap();
        m.entry(stage.to_string()).or_insert_with(|| Progress::for_step(stage, unit)).at(done, total);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A progress event names its step: the one its own thread began, so steps running side by side stay apart.
    #[test]
    fn progress_names_the_step_of_its_thread() {
        let got: std::sync::Arc<Mutex<Vec<Value>>> = Default::default();
        let g = got.clone();
        set_sink(move |v| g.lock().unwrap().push(v.clone()));
        step("extract", "Extracting");
        // the sink is the whole program's: another test's steps can end while this one runs
        step_end("esp", 0.1, false);
        let other = std::thread::spawn(|| {
            step("kernel", "Preparing the kernel");
            Progress::new("bytes").at(5, 10);
            step_end("kernel", 1.5, false);
        });
        other.join().unwrap();
        Progress::new("files").at(10, 10);
        Progress::for_step("aot/early", "binaries").upper_bound().at(1, 3);
        clear_sink();
        let v = got.lock().unwrap();
        let prog: Vec<(&str, &str)> = v.iter().filter(|e| e["event"] == "progress").map(|e| (e["step"].as_str().unwrap(), e["unit"].as_str().unwrap())).collect();
        assert!(prog.contains(&("kernel", "bytes")) && prog.contains(&("extract", "files")) && prog.contains(&("aot/early", "binaries")), "{prog:?}");
        assert!(v.iter().any(|e| e["step"] == "aot/early" && e["total_exact"] == false));
        assert!(v.iter().filter(|e| e["step"] == "kernel" && e["event"] == "progress").all(|e| e.get("total_exact").is_none()));
        let end = v.iter().find(|e| e["event"] == "step_end" && e["secs"] == 1.5).unwrap();
        assert_eq!((end["id"].as_str(), end["secs"].as_f64(), end["skipped"].as_bool()), (Some("kernel"), Some(1.5), Some(false)));
        assert!(v.iter().filter(|e| e["event"] == "step").all(|e| e["t"].as_f64().is_some_and(|t| t > 1.7e9)));
    }
}
