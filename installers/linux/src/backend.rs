//! Jobs run off the UI thread. Every job reports JSON-lines events (docs/installer-spec.md, apps/shared/CONTRACT.md) and
//! one `Finished` at the end. The quick read-only jobs (check, disks, license) call `anathema-core` as a library. The
//! rest runs the shipped `anathema-core` binary as a child: `fetch` and `build` so that Cancel can kill them with
//! everything they started, `report` because the core runs its own program again for it, and `write-stick` through
//! pkexec, because polkit elevates a process and not a thread.

use async_channel::Sender;
use serde_json::Value;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, ExitStatus, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub enum Msg {
    Event(Value),
    Finished(Outcome),
}

#[derive(Debug, Clone)]
pub struct Outcome {
    /// 0 on success, 3 when the license was not accepted yet (expected in the license step)
    pub code: i32,
    /// what to show when it failed and no `error` event said why
    pub detail: String,
}

#[derive(Debug, Clone)]
pub enum Job {
    Check,
    Disks,
    /// without `accept` the core prints the license and stops with code 3; with it, `reviewed` is the digest of the
    /// text the person agreed to, checked again before the download
    Fetch { accept: bool, reviewed: Option<String> },
    Build { user: String, password: String },
    WriteStick { disk: String, allow_fixed: bool },
    Report { zip: PathBuf },
}

#[derive(Debug, Clone)]
pub struct Dirs {
    pub cache: PathBuf,
    pub out: PathBuf,
}

impl Dirs {
    /// Contract paths for Linux: `${XDG_CACHE_HOME:-~/.cache}/anathema`, `${XDG_DATA_HOME:-~/.local/share}/anathema/out`.
    pub fn linux() -> Dirs {
        let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."));
        let base = |var: &str, fallback: &str| std::env::var_os(var).filter(|v| !v.is_empty()).map(PathBuf::from).unwrap_or_else(|| home.join(fallback));
        Dirs { cache: base("XDG_CACHE_HOME", ".cache").join("anathema"), out: base("XDG_DATA_HOME", ".local/share").join("anathema").join("out") }
    }
}

/// Stops a job: the child and every process it started. The pid is the leader of the child's own process group.
#[derive(Clone, Default)]
pub struct Cancel(Arc<Mutex<(bool, Option<u32>)>>);

impl Cancel {
    pub fn is_cancelled(&self) -> bool {
        self.0.lock().unwrap().0
    }

    pub fn cancel(&self) {
        let pid = {
            let mut s = self.0.lock().unwrap();
            s.0 = true;
            s.1.take()
        };
        if let Some(pid) = pid {
            kill_group(pid);
        }
    }

    /// Records the running child. A cancel that came first kills it at once.
    fn started(&self, pid: u32) {
        let mut s = self.0.lock().unwrap();
        if s.0 {
            kill_group(pid);
        } else {
            s.1 = Some(pid);
        }
    }

    fn ended(&self) {
        self.0.lock().unwrap().1 = None;
    }
}

fn kill_group(pid: u32) {
    let group = -(pid as i32);
    unsafe { libc::kill(group, libc::SIGTERM) };
    for _ in 0..10 {
        if unsafe { libc::kill(group, 0) } != 0 {
            return;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    unsafe { libc::kill(group, libc::SIGKILL) };
}

pub fn spawn(job: Job, dirs: Dirs, mock: bool, tx: Sender<Msg>) -> Cancel {
    let cancel = Cancel::default();
    let c = cancel.clone();
    std::thread::spawn(move || {
        let outcome = if mock { crate::mock::run(&job, &dirs, &tx) } else { real(&job, &dirs, &tx, &c) };
        let _ = tx.send_blocking(Msg::Finished(outcome));
    });
    cancel
}

fn send(tx: &Sender<Msg>, v: Value) {
    let _ = tx.send_blocking(Msg::Event(v));
}

fn real(job: &Job, dirs: &Dirs, tx: &Sender<Msg>, cancel: &Cancel) -> Outcome {
    let out = dirs.out.display().to_string();
    let cache = dirs.cache.display().to_string();
    match job {
        Job::WriteStick { disk, allow_fixed } => return write_stick(disk, *allow_fixed, dirs, tx),
        Job::Fetch { accept: true, reviewed } => {
            if let Some(o) = license_changed(&cache, reviewed.as_deref(), tx, cancel) {
                return o;
            }
            return core_job(&["fetch", "--accept-license", "--cache", &cache], None, tx, cancel);
        }
        Job::Build { user, password } => {
            let assets = assets_dir().display().to_string();
            let args = ["build", "--cache", &cache, "--out", &out, "--assets", &assets, "--user", user, "--password-stdin"];
            return core_job(&args, Some(password), tx, cancel);
        }
        Job::Report { zip } => return core_job(&["report", "--out", &out, "--zip", &zip.display().to_string()], None, tx, cancel),
        _ => {}
    }
    let sink_tx = tx.clone();
    anathema_core::set_event_sink(move |v| {
        let _ = sink_tx.send_blocking(Msg::Event(v.clone()));
    });
    let r: Result<i32, String> = match job {
        Job::Check => anathema_core::check().map(|_| 0).map_err(|e| e.to_string()),
        Job::Disks => anathema_core::disks().map(|_| 0).map_err(|e| e.to_string()),
        Job::Fetch { .. } => anathema_core::fetch(&anathema_core::FetchOptions { cache: Some(dirs.cache.clone()), accept_license: false }).map_err(|e| e.to_string()),
        _ => unreachable!(),
    };
    anathema_core::clear_event_sink();
    if matches!(job, Job::Disks) {
        if let Some(image) = test_image() {
            send(tx, serde_json::json!({"event": "disk", "id": format!("image:{}", image.display()), "model": "Test image", "size": 32_000_000_000u64, "bus": "file", "removable": true, "system": false, "partitions": [], "volumes": []}));
        }
    }
    match r {
        Ok(code) => Outcome { code, detail: String::new() },
        Err(e) => Outcome { code: 1, detail: e },
    }
}

/// Debug builds only: ANATHEMA_TEST_IMAGE=/path/stick.img adds a "drive" that is a plain file, written by the core's
/// `image:` target without administrator rights. Release builds have no such drive.
fn test_image() -> Option<PathBuf> {
    if !cfg!(debug_assertions) {
        return None;
    }
    std::env::var_os("ANATHEMA_TEST_IMAGE").map(PathBuf::from)
}

/// Runs the shipped core and streams its events. `password` goes to its standard input and nowhere else.
fn core_job(args: &[&str], password: Option<&str>, tx: &Sender<Msg>, cancel: &Cancel) -> Outcome {
    let mut cmd = Command::new(core_binary());
    cmd.args(args);
    if let Ok((cc, _)) = crate::preflight::compiler(&assets_dir()) {
        cmd.env("M27AOT_CC", cc);
    }
    let (status, tail) = run_child(cmd, password, cancel, &mut |v| send(tx, v));
    outcome(status, tail)
}

/// The terms are fetched once more before the download: the core accepts whatever Apple serves at that moment.
fn license_changed(cache: &str, reviewed: Option<&str>, tx: &Sender<Msg>, cancel: &Cancel) -> Option<Outcome> {
    let reviewed = reviewed?;
    let mut cmd = Command::new(core_binary());
    cmd.args(["fetch", "--cache", cache]);
    let (mut digest, mut error) = (None, None);
    let (status, tail) = run_child(cmd, None, cancel, &mut |v| match v.get("event").and_then(|e| e.as_str()) {
        Some("license") => digest = v.get("sha256").and_then(|x| x.as_str()).map(String::from),
        Some("error") => error = Some(v),
        _ => {}
    });
    match digest {
        Some(d) if d == reviewed => None,
        Some(_) => {
            send(tx, serde_json::json!({"event": "error", "code": "license", "text": "The license has changed. Review the new terms first.", "hint": ""}));
            Some(Outcome { code: 1, detail: String::new() })
        }
        None => {
            if let Some(e) = error {
                send(tx, e);
            }
            Some(outcome(status, tail))
        }
    }
}

fn run_child(mut cmd: Command, input: Option<&str>, cancel: &Cancel, on_event: &mut dyn FnMut(Value)) -> (Result<ExitStatus, String>, String) {
    let program = cmd.get_program().to_string_lossy().into_owned();
    cmd.process_group(0).stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() }).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => return (Err(format!("cannot run {program}: {e}")), String::new()),
    };
    cancel.started(child.id());
    if let (Some(text), Some(mut pipe)) = (input, child.stdin.take()) {
        // dropped right after, which closes the pipe
        let _ = writeln!(pipe, "{text}");
    }
    let err = child.stderr.take().map(|s| std::thread::spawn(move || BufReader::new(s).lines().map_while(Result::ok).collect::<Vec<_>>()));
    if let Some(out) = child.stdout.take() {
        for line in BufReader::new(out).lines().map_while(Result::ok) {
            if let Ok(v) = serde_json::from_str::<Value>(&line) {
                on_event(v);
            }
        }
    }
    let status = child.wait().map_err(|e| e.to_string());
    cancel.ended();
    let lines = err.and_then(|h| h.join().ok()).unwrap_or_default();
    (status, lines[lines.len().saturating_sub(6)..].join("\n"))
}

fn outcome(status: Result<ExitStatus, String>, tail: String) -> Outcome {
    match status {
        Ok(s) if s.success() => Outcome { code: 0, detail: String::new() },
        Ok(s) => Outcome { code: s.code().unwrap_or(1), detail: tail },
        Err(e) => Outcome { code: 1, detail: e },
    }
}

/// Where the shipped `anathema-core` binary is: next to this program. Debug builds also honour ANATHEMA_CORE.
fn core_binary() -> PathBuf {
    if cfg!(debug_assertions) {
        if let Some(p) = std::env::var_os("ANATHEMA_CORE") {
            return PathBuf::from(p);
        }
    }
    std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.join("anathema-core"))).unwrap_or_else(|| PathBuf::from("anathema-core"))
}

/// Whether the shipped `anathema-core` (the writer) is in the app. A mock run always has it, except the `core-missing` scenario.
pub fn core_present(mock: bool) -> bool {
    if mock {
        return crate::mock::scenario() != "core-missing";
    }
    core_binary().is_file()
}

/// The prebuilt files `build` needs (loader, kexts, m27aot and its runtime) travel next to the core.
pub fn assets_dir() -> PathBuf {
    core_binary().parent().map(|d| d.join("assets")).unwrap_or_else(|| PathBuf::from("assets"))
}

/// The core and its files are all there. A debug run against the mock core needs no assets.
pub fn app_complete(mock: bool) -> bool {
    core_present(mock) && (mock || (cfg!(debug_assertions) && std::env::var_os("ANATHEMA_CORE").is_some()) || crate::preflight::missing_asset(&assets_dir()).is_none())
}

fn is_root() -> bool {
    Command::new("id").arg("-u").output().map(|o| String::from_utf8_lossy(&o.stdout).trim() == "0").unwrap_or(false)
}

/// `pkexec anathema-core write-stick ...` keeps the pipe, so the events stream back (CONTRACT.md, Elevation).
fn write_stick(disk: &str, allow_fixed: bool, dirs: &Dirs, tx: &Sender<Msg>) -> Outcome {
    let core = core_binary();
    let mut args: Vec<String> = vec!["write-stick".into(), "--disk".into(), disk.into(), "--confirm".into(), disk.into(), "--out".into(), dirs.out.display().to_string()];
    if allow_fixed {
        args.push("--allow-fixed".into());
    }
    let test_file = test_image().is_some_and(|i| disk == format!("image:{}", i.display()));
    let mut cmd = if test_file || is_root() || (cfg!(debug_assertions) && std::env::var_os("ANATHEMA_CORE").is_some()) {
        let mut c = Command::new(&core);
        c.args(&args);
        c
    } else {
        let mut c = Command::new("pkexec");
        c.arg(&core).args(&args);
        c
    };
    let mut child = match cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn() {
        Ok(c) => c,
        Err(e) => return Outcome { code: 1, detail: format!("cannot run {}: {e}", core.display()) },
    };
    let err = child.stderr.take().map(|s| std::thread::spawn(move || BufReader::new(s).lines().map_while(Result::ok).collect::<Vec<_>>().join("\n")));
    if let Some(out) = child.stdout.take() {
        for line in BufReader::new(out).lines().map_while(Result::ok) {
            if let Ok(v) = serde_json::from_str::<Value>(&line) {
                send(tx, v);
            }
        }
    }
    let status = child.wait();
    let tail = err.and_then(|h| h.join().ok()).unwrap_or_default();
    match status {
        Ok(s) if s.success() => Outcome { code: 0, detail: String::new() },
        // pkexec: 126 = the user dismissed the prompt, 127 = not authorized
        Ok(s) if matches!(s.code(), Some(126) | Some(127)) => {
            send(tx, serde_json::json!({"event": "error", "code": "admin", "text": "Administrator access is needed to write the USB drive", "hint": "approve the prompt and retry"}));
            Outcome { code: s.code().unwrap_or(1), detail: String::new() }
        }
        Ok(s) => Outcome { code: s.code().unwrap_or(1), detail: tail.lines().rev().take(6).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join("\n") },
        Err(e) => Outcome { code: 1, detail: e.to_string() },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cancel_kills_the_child_and_what_it_started() {
        let cancel = Cancel::default();
        let (c, mark) = (cancel.clone(), std::env::temp_dir().join(format!("anathema-cancel-{}", std::process::id())));
        let mut cmd = Command::new("sh");
        // the grandchild would leave the mark if it outlived the cancel
        cmd.args(["-c", "(sleep 2; touch \"$0\") & echo '{}'; wait"]).arg(&mark);
        let (status, _) = run_child(cmd, None, &cancel, &mut |_| {
            let c = c.clone();
            std::thread::spawn(move || c.cancel());
        });
        assert!(!status.unwrap().success() && cancel.is_cancelled());
        std::thread::sleep(Duration::from_millis(2500));
        assert!(!mark.exists());
    }
}
