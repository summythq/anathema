//! Runs `anathema-core` and reads its event stream (docs/installer-spec.md): JSON lines on stdout, one object per
//! event. Anything else it prints (its helpers write plain text) is passed on as log text.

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
    /// somebody's driver for a part of this PC (`driver-list`)
    Driver { hardware: String, name: String, level: String },
    /// which backend the build translates with
    Translator { backend: String, glue: String },
    /// an event this installer has no use for (yet); kept for the debug port
    Other(Value),
    /// a line that was not JSON
    Text(String),
}

pub fn parse(line: &str) -> CoreEvent {
    let Ok(v) = serde_json::from_str::<Value>(line) else { return CoreEvent::Text(line.to_string()) };
    let s = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or_default().to_string();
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
        Some("driver") => CoreEvent::Driver { hardware: s("hardware"), name: s("name"), level: s("level") },
        Some("translator") => CoreEvent::Translator { backend: s("backend"), glue: s("glue") },
        Some(_) => CoreEvent::Other(v),
        None => CoreEvent::Text(line.to_string()),
    }
}

/// A handle to stop the core from another thread.
#[derive(Clone, Default)]
pub struct Running(Arc<Mutex<Now>>);

#[derive(Default)]
struct Now {
    pid: Option<u32>,
    /// it was asked to stop: also what is only being started right now, and has no number here yet
    stopping: bool,
}

/// Ends the core and what it started (m27aot): they share its process group. One that is held still doesn't hear the
/// signal until it runs again.
fn end(pid: u32) {
    unsafe {
        libc::kill(-(pid as i32), libc::SIGTERM);
        libc::kill(-(pid as i32), libc::SIGCONT);
    }
}

impl Running {
    pub fn stop(&self) {
        let mut now = self.0.lock().unwrap();
        now.stopping = true;
        if let Some(pid) = now.pid {
            end(pid);
        }
    }
    /// A new installation begins, or one goes on: what was asked to stop before is over.
    pub fn begin(&self) {
        self.0.lock().unwrap().stopping = false;
    }
    /// Holds the core and everything it started still (to let a hot PC cool), or lets them run again. A stopped
    /// process keeps its memory and its place; nothing is lost.
    pub fn pause(&self, on: bool) {
        let now = self.0.lock().unwrap();
        if let Some(pid) = now.pid.filter(|_| !(on && now.stopping)) {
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
    {
        let mut now = running.0.lock().unwrap();
        now.pid = Some(child.id());
        // Stop was pressed between the last look and here: nobody else will tell it
        if now.stopping {
            end(child.id());
        }
    }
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
    running.0.lock().unwrap().pid = None;
    Ok(status.code().unwrap_or(-1))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sleeper() -> CoreCmd {
        CoreCmd { program: "/bin/sleep".into(), assets: None, env: vec![], build_flags: vec![] }
    }
    fn secs(running: &Running) -> f64 {
        let t = std::time::Instant::now();
        let _ = run(&sleeper(), &["20".into()], None, running, &|_| {}, &mut |_| {});
        t.elapsed().as_secs_f64()
    }

    /// Stop between two programs, or while one is being started, has to reach the one that starts after it.
    #[test]
    fn a_stop_reaches_a_program_that_is_only_being_started() {
        let r = Running::default();
        r.stop();
        assert!(secs(&r) < 5.0);
    }

    #[test]
    fn a_stop_reaches_a_program_that_is_held_still() {
        let r = Running::default();
        let other = r.clone();
        let t = std::thread::spawn(move || {
            while other.0.lock().unwrap().pid.is_none() {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            other.pause(true);
            // both signals at once would end it before it is held at all
            std::thread::sleep(std::time::Duration::from_millis(500));
            other.stop();
            other.pause(true); // the watch over the temperature doesn't hold it again
        });
        assert!(secs(&r) < 5.0);
        t.join().unwrap();
    }

    #[test]
    fn parses_the_core_events() {
        assert!(matches!(parse(r#"{"event":"step","id":"aot","title":"Recompiling"}"#), CoreEvent::Step { id, timed: false, .. } if id == "aot"));
        assert!(matches!(parse(r#"{"event":"step","id":"kernel","t":1797675513.3,"title":"Preparing the kernel"}"#), CoreEvent::Step { id, timed: true, .. } if id == "kernel"));
        assert!(matches!(parse(r#"{"done":5,"event":"progress","total":7,"unit":"binaries"}"#), CoreEvent::Progress { done: 5, total: 7, step: None, .. }));
        assert!(matches!(parse(r#"{"event":"progress","step":"download","done":1,"total":2,"unit":"bytes"}"#), CoreEvent::Progress { step: Some(s), .. } if s == "download"));
        assert!(matches!(parse(r#"{"event":"step_end","id":"aot","secs":312.5,"skipped":false,"t":1797650000}"#), CoreEvent::StepEnd { id, secs, skipped: false } if id == "aot" && secs == 312.5));
        assert!(matches!(parse(r#"{"event":"progress","step":"aot/code","done":1,"total":2,"unit":"bytes","rate":3.5,"eta_s":0.3,"total_exact":false}"#), CoreEvent::Progress { step: Some(s), .. } if s == "aot/code"));
        assert!(matches!(parse("== inst.sh: stock dyld caches"), CoreEvent::Text(_)));
        assert!(matches!(parse(r#"{"event":"built","out":"/x"}"#), CoreEvent::Other(_)));
    }
}
