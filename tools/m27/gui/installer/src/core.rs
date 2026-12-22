//! Runs `anathema-core` and reads its event stream (docs/installer-spec.md): JSON lines on stdout, one object per
//! event. Anything else it prints (its helpers write plain text) is passed on as log text.

use crate::model::{Driver, DriverState, Fetched, Tested};
use serde_json::Value;
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};

#[derive(Clone, Debug)]
pub struct CoreCmd {
    pub program: PathBuf,
    pub assets: Option<PathBuf>,
    pub env: Vec<(String, String)>,
    /// extra flags for `build` that only this platform knows it needs
    pub build_flags: Vec<String>,
}

#[derive(Clone, Debug)]
pub enum CoreEvent {
    /// `timed`: the event says when it happened, as the cores do that also report each step's end
    Step { id: String, title: String, timed: bool },
    /// a step is over (newer cores say so; `skipped`: it was already done by an earlier run)
    StepEnd { id: String, secs: f64, skipped: bool },
    /// `step` names the stage the numbers belong to when the core says so (overlapped stages); otherwise they
    /// belong to the last step that started.
    Progress { step: Option<String>, done: u64, total: u64, unit: String },
    Log { level: String, text: String },
    Error { code: String, text: String, hint: String },
    License { sha256: String, text: String },
    Check { item: String, name: String, status: String, detail: String },
    Limitation { text: String },
    /// one part of the PC (`drivers list`)
    Driver(Driver),
    /// the list is complete
    DriversEnd,
    DriversFetched { ids: Vec<String>, drivers: Vec<Fetched> },
    /// `build` goes on without these
    DriversSkipped { ids: Vec<String>, reason: String },
    /// which backend the build translates with
    Translator { backend: String, glue: String },
    /// an event this installer has no use for (yet); kept for the debug port
    Other(Value),
    /// a line that was not JSON
    Text(String),
}

fn tested(word: &str) -> Option<Tested> {
    match word {
        "pc" => Some(Tested::Pc),
        "vm" => Some(Tested::Vm),
        _ => None,
    }
}

fn fetched(v: &Value) -> Fetched {
    let s = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or_default();
    Fetched { id: s("id").into(), name: s("name").into(), tested: tested(s("tested")) }
}

pub fn parse(line: &str) -> CoreEvent {
    let Ok(v) = serde_json::from_str::<Value>(line) else { return CoreEvent::Text(line.to_string()) };
    let s = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or_default().to_string();
    let strings = |k: &str| -> Vec<String> { v.get(k).and_then(Value::as_array).map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect()).unwrap_or_default() };
    let n = |k: &str| v.get(k).and_then(Value::as_u64).unwrap_or(0);
    match v.get("event").and_then(Value::as_str) {
        Some("step") => CoreEvent::Step { id: s("id"), title: s("title"), timed: v.get("t").is_some() },
        Some("step_end") => CoreEvent::StepEnd { id: s("id"), secs: v.get("secs").and_then(Value::as_f64).unwrap_or(0.0), skipped: v.get("skipped").and_then(Value::as_bool).unwrap_or(false) },
        Some("progress") => CoreEvent::Progress { step: v.get("step").and_then(Value::as_str).map(str::to_string), done: n("done"), total: n("total"), unit: s("unit") },
        Some("log") => CoreEvent::Log { level: s("level"), text: s("text") },
        Some("warn") => CoreEvent::Log { level: "warn".into(), text: s("text") },
        Some("error") => CoreEvent::Error { code: s("code"), text: s("text"), hint: s("hint") },
        Some("license") => CoreEvent::License { sha256: s("sha256"), text: s("text") },
        Some("check") => CoreEvent::Check { item: s("item"), name: s("name"), status: s("status"), detail: s("detail") },
        Some("limitation") => CoreEvent::Limitation { text: s("text") },
        Some("driver") => CoreEvent::Driver(Driver {
            id: v.get("id").and_then(Value::as_str).map(str::to_string),
            name: s("name"),
            device: s("device"),
            state: match s("state").as_str() {
                "add" => DriverState::Add,
                "included" => DriverState::Included,
                _ => DriverState::None,
            },
            tested: tested(&s("tested")),
            bytes: n("bytes"),
            description: s("description"),
        }),
        Some("drivers") => CoreEvent::DriversEnd,
        Some("drivers-fetched") => CoreEvent::DriversFetched { ids: strings("ids"), drivers: v.get("drivers").and_then(Value::as_array).map(|a| a.iter().map(fetched).collect()).unwrap_or_default() },
        Some("drivers-skipped") => CoreEvent::DriversSkipped { ids: strings("ids"), reason: s("reason") },
        Some("translator") => CoreEvent::Translator { backend: s("backend"), glue: s("glue") },
        Some(_) => CoreEvent::Other(v),
        None => CoreEvent::Text(line.to_string()),
    }
}

/// A handle to stop the core from another thread.
#[derive(Clone, Default)]
pub struct Running(Arc<Mutex<Option<u32>>>);

impl Running {
    pub fn stop(&self) {
        if let Some(pid) = *self.0.lock().unwrap() {
            // the core and what it started (m27aot) share its process group
            unsafe { libc::kill(-(pid as i32), libc::SIGTERM) };
        }
    }
    /// Holds the core and everything it started still (to let a hot PC cool), or lets them run again. A stopped
    /// process keeps its memory and its place; nothing is lost.
    pub fn pause(&self, on: bool) {
        if let Some(pid) = *self.0.lock().unwrap() {
            unsafe { libc::kill(-(pid as i32), if on { libc::SIGSTOP } else { libc::SIGCONT }) };
        }
    }
}

/// Runs one core command to its end. `stdin` is written and closed first (the account password: never an
/// argument). Every stdout line goes to `on_line` raw, then parsed to `on_event`; stderr lines arrive as Text.
pub fn run(cmd: &CoreCmd, args: &[String], stdin: Option<&str>, running: &Running, on_line: &(dyn Fn(&str) + Sync), on_event: &mut dyn FnMut(CoreEvent)) -> Result<i32, String> {
    let mut c = Command::new(&cmd.program);
    c.args(args).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    for (k, v) in &cmd.env {
        c.env(k, v);
    }
    {
        use std::os::unix::process::CommandExt;
        c.process_group(0);
    }
    let mut child: Child = c.spawn().map_err(|e| format!("could not start {}: {e}", cmd.program.display()))?;
    *running.0.lock().unwrap() = Some(child.id());
    if let Some(mut si) = child.stdin.take() {
        if let Some(text) = stdin {
            let _ = si.write_all(text.as_bytes());
            let _ = si.write_all(b"\n");
        }
    }
    let err = child.stderr.take().unwrap();
    let (tx, rx) = std::sync::mpsc::channel::<String>();
    let t = std::thread::spawn(move || {
        for line in BufReader::new(err).lines().map_while(Result::ok) {
            if tx.send(line).is_err() {
                break;
            }
        }
    });
    let out = BufReader::new(child.stdout.take().unwrap());
    for line in out.lines().map_while(Result::ok) {
        while let Ok(e) = rx.try_recv() {
            on_event(CoreEvent::Text(e));
        }
        if line.trim().is_empty() {
            continue;
        }
        on_line(&line);
        on_event(parse(&line));
    }
    let _ = t.join();
    while let Ok(e) = rx.try_recv() {
        on_event(CoreEvent::Text(e));
    }
    let status = child.wait().map_err(|e| e.to_string())?;
    *running.0.lock().unwrap() = None;
    Ok(status.code().unwrap_or(-1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_core_events() {
        assert!(matches!(parse(r#"{"event":"step","id":"aot","title":"Recompiling"}"#), CoreEvent::Step { id, timed: false, .. } if id == "aot"));
        assert!(matches!(parse(r#"{"event":"step","id":"kernel","t":1797675513.3,"title":"Preparing the kernel"}"#), CoreEvent::Step { id, timed: true, .. } if id == "kernel"));
        assert!(matches!(parse(r#"{"done":5,"event":"progress","total":7,"unit":"binaries"}"#), CoreEvent::Progress { done: 5, total: 7, step: None, .. }));
        assert!(matches!(parse(r#"{"event":"progress","step":"download","done":1,"total":2,"unit":"bytes"}"#), CoreEvent::Progress { step: Some(s), .. } if s == "download"));
        assert!(matches!(parse(r#"{"event":"step_end","id":"aot","secs":312.5,"skipped":false,"t":1797650000}"#), CoreEvent::StepEnd { id, secs, skipped: false } if id == "aot" && secs == 312.5));
        assert!(matches!(parse(r#"{"event":"progress","step":"aot/code","done":1,"total":2,"unit":"bytes","rate":3.5,"eta_s":0.3,"total_exact":false}"#), CoreEvent::Progress { step: Some(s), .. } if s == "aot/code"));
        assert!(matches!(parse(r#"{"event":"driver","id":null,"name":"n","device":"d","state":"none","tested":null,"bytes":0,"description":""}"#), CoreEvent::Driver(Driver { id: None, state: DriverState::None, tested: None, .. })));
        assert!(matches!(parse(r#"{"event":"driver","id":"a.b","name":"n","device":"d","state":"add","tested":"vm","bytes":7,"description":"x"}"#), CoreEvent::Driver(Driver { state: DriverState::Add, tested: Some(Tested::Vm), bytes: 7, .. })));
        assert!(matches!(parse(r#"{"event":"drivers","count":2}"#), CoreEvent::DriversEnd));
        let fetched = r#"{"event":"drivers-fetched","ids":["a","b"],"drivers":[{"id":"a","name":"A","tested":"pc"},{"id":"b","name":"B","tested":"vm"}]}"#;
        assert!(matches!(parse(fetched), CoreEvent::DriversFetched { ids, drivers } if ids == ["a", "b"] && drivers[1].name == "B" && drivers[1].tested == Some(Tested::Vm)));
        assert!(matches!(parse(r#"{"event":"drivers-skipped","ids":["a"],"reason":"r"}"#), CoreEvent::DriversSkipped { ids, reason } if ids == ["a"] && reason == "r"));
        assert!(matches!(parse("== inst.sh: stock dyld caches"), CoreEvent::Text(_)));
        assert!(matches!(parse(r#"{"event":"built","out":"/x"}"#), CoreEvent::Other(_)));
    }
}
