//! Jobs run off the UI thread. Every job reports JSON-lines events (docs/installer-spec.md, apps/shared/CONTRACT.md) and
//! one `Finished` at the end. The real backend calls `anathema-core` as a library; only `write-stick` runs as a child,
//! through pkexec, because polkit elevates a process and not a thread.

use async_channel::Sender;
use serde_json::Value;
use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Command, Stdio};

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
    /// without `accept` the core prints the license and stops with code 3
    Fetch { accept: bool },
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

pub fn spawn(job: Job, dirs: Dirs, mock: bool, tx: Sender<Msg>) {
    std::thread::spawn(move || {
        let outcome = if mock { crate::mock::run(&job, &dirs, &tx) } else { real(&job, &dirs, &tx) };
        let _ = tx.send_blocking(Msg::Finished(outcome));
    });
}

fn send(tx: &Sender<Msg>, v: Value) {
    let _ = tx.send_blocking(Msg::Event(v));
}

fn real(job: &Job, dirs: &Dirs, tx: &Sender<Msg>) -> Outcome {
    if let Job::WriteStick { disk, allow_fixed } = job {
        return write_stick(disk, *allow_fixed, dirs, tx);
    }
    let sink_tx = tx.clone();
    anathema_core::set_event_sink(move |v| {
        let _ = sink_tx.send_blocking(Msg::Event(v.clone()));
    });
    let r: Result<i32, String> = match job {
        Job::Check => anathema_core::check().map(|_| 0).map_err(|e| e.to_string()),
        Job::Disks => anathema_core::disks().map(|_| 0).map_err(|e| e.to_string()),
        Job::Fetch { accept } => anathema_core::fetch(&anathema_core::FetchOptions { cache: Some(dirs.cache.clone()), accept_license: *accept }).map_err(|e| e.to_string()),
        Job::Build { user, password } => {
            let mut o = anathema_core::BuildOptions::new(&dirs.cache, &dirs.out, password.clone());
            o.user = Some(user.clone());
            anathema_core::build(&o).map(|_| 0).map_err(|e| e.to_string())
        }
        Job::Report { zip } => anathema_core::report(&anathema_core::ReportOptions { out: Some(dirs.out.clone()), esp: None, zip: Some(zip.clone()) }).map(|_| 0).map_err(|e| e.to_string()),
        Job::WriteStick { .. } => unreachable!(),
    };
    anathema_core::clear_event_sink();
    match r {
        Ok(code) => Outcome { code, detail: String::new() },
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
    let mut cmd = if is_root() || (cfg!(debug_assertions) && std::env::var_os("ANATHEMA_CORE").is_some()) {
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
