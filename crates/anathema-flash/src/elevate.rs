//! Runs `anathema-flash write …` as administrator and follows its events. Only the write is elevated.
//!
//! * Linux: `pkexec` keeps the pipe, so events arrive live. Already root: run directly.
//! * macOS: `osascript … with administrator privileges` returns its output only at the end, so the child writes its
//!   events to a file in a private folder and this follows the file.
//! * Windows: `ShellExecute runas` cannot redirect, so `cmd /c` runs it with the output sent to a file, followed the
//!   same way.
//!
//! The apps do this themselves (UAC, the macOS prompt, polkit); this is for the TUI.

use crate::event::{Event, Sink};
use crate::platform;
use serde_json::Value;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

/// The arguments of `anathema-flash write`. Nothing secret goes in them.
pub fn write_args(image: &Path, sha256: &str, disk: &str, confirm: &str, model: &str, size: u64, identity: &str) -> Vec<String> {
    vec![
        "write".into(),
        "--json".into(),
        "--image".into(),
        image.display().to_string(),
        "--sha256".into(),
        sha256.into(),
        "--disk".into(),
        disk.into(),
        "--model".into(),
        model.into(),
        "--size".into(),
        size.to_string(),
        "--identity".into(),
        identity.into(),
        "--confirm".into(),
        confirm.into(),
    ]
}

/// Parses lines of events; anything that is not a known JSON event is ignored.
pub fn feed(line: &str, out: &mut dyn Sink) -> Option<Event> {
    let v: Value = serde_json::from_str(line.trim()).ok()?;
    let e = Event::from_json(&v)?;
    out.emit(e.clone());
    Some(e)
}

#[derive(Debug)]
pub enum Outcome {
    Done,
    Failed(String),
    /// the prompt was declined or closed
    Declined,
}

pub fn run_elevated(exe: &Path, args: &[String], out: &mut dyn Sink) -> Outcome {
    if !platform::needs_elevation() {
        return run_piped(Command::new(exe).args(args), out);
    }
    #[cfg(target_os = "linux")]
    {
        let mut c = Command::new("pkexec");
        c.arg(exe).args(args);
        return run_piped(&mut c, out);
    }
    #[cfg(target_os = "macos")]
    {
        return run_file_macos(exe, args, out);
    }
    #[cfg(windows)]
    {
        return run_file_windows(exe, args, out);
    }
    #[allow(unreachable_code)]
    Outcome::Failed("this system cannot ask for administrator access".into())
}

/// An error as the terminal app shows it: the words first, what to send to whoever is asked for help under them.
pub fn failed(code: &str, text: &str, hint: &str, details: &str) -> String {
    let details = if details.is_empty() { String::new() } else { format!("\n\nDetails (code {code}):\n{details}") };
    format!("{text}\n{hint}{details}")
}

const STOPPED: &str = "Anathema stopped before it finished.\nIf it was writing, the drive is incomplete and will not start a PC. Your other drives were not touched. Try again. If it keeps happening, copy the details and ask in the Anathema Discord.";

fn run_piped(c: &mut Command, out: &mut dyn Sink) -> Outcome {
    let mut child = match c.stdout(Stdio::piped()).stderr(Stdio::piped()).stdin(Stdio::null()).spawn() {
        Ok(c) => c,
        Err(e) => return Outcome::Failed(format!("could not start the writer: {e}")),
    };
    let stdout = child.stdout.take().expect("piped");
    let mut last_error = None;
    let mut done = false;
    for line in BufReader::new(stdout).lines().map_while(Result::ok) {
        match feed(&line, out) {
            Some(Event::Error { code, text, hint, details, .. }) => last_error = Some(failed(&code, &text, &hint, &details)),
            Some(Event::Done) => done = true,
            _ => {}
        }
    }
    let mut err = String::new();
    if let Some(mut s) = child.stderr.take() {
        let _ = s.read_to_string(&mut err);
    }
    match child.wait() {
        Ok(s) if s.success() && done => Outcome::Done,
        // pkexec: 126 = the prompt was closed, 127 = not authorized, or nothing on this desktop can ask
        Ok(s) if s.code() == Some(126) && last_error.is_none() => Outcome::Declined,
        Ok(s) if s.code() == Some(127) && last_error.is_none() => Outcome::Failed(failed("admin", "Administrator access didn't work.", "Nothing was written. Try again. If no password window appears, open a terminal in this folder and run: sudo ./anathema-flash", err.trim())),
        Ok(s) => Outcome::Failed(last_error.unwrap_or_else(|| format!("{STOPPED}\n\nDetails: the writer stopped with {s}: {}", err.trim()))),
        Err(e) => Outcome::Failed(e.to_string()),
    }
}

/// Follows a file another process is appending to, until `finished` says that process has ended.
fn follow(path: &Path, finished: &mut dyn FnMut() -> bool, out: &mut dyn Sink) -> (Option<String>, bool) {
    let mut at = 0u64;
    let (mut last_error, mut done) = (None, false);
    let mut partial = String::new();
    loop {
        let end = finished();
        if let Ok(mut f) = std::fs::File::open(path) {
            if f.seek(SeekFrom::Start(at)).is_ok() {
                let mut chunk = String::new();
                if let Ok(n) = f.read_to_string(&mut chunk) {
                    at += n as u64;
                    partial.push_str(&chunk);
                }
            }
        }
        while let Some(i) = partial.find('\n') {
            let line: String = partial.drain(..=i).collect();
            match feed(&line, out) {
                Some(Event::Error { code, text, hint, details, .. }) => last_error = Some(failed(&code, &text, &hint, &details)),
                Some(Event::Done) => done = true,
                _ => {}
            }
        }
        if end {
            return (last_error, done);
        }
        std::thread::sleep(Duration::from_millis(150));
    }
}

fn private_dir() -> std::io::Result<PathBuf> {
    let base = std::env::temp_dir().join(format!("anathema-flash-{}", std::process::id()));
    std::fs::create_dir_all(&base)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&base, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(base)
}

#[cfg(target_os = "macos")]
fn run_file_macos(exe: &Path, args: &[String], out: &mut dyn Sink) -> Outcome {
    let dir = match private_dir() {
        Ok(d) => d,
        Err(e) => return Outcome::Failed(e.to_string()),
    };
    let log = dir.join("events.jsonl");
    let _ = std::fs::write(&log, b"");
    let sh = |s: &str| format!("'{}'", s.replace('\'', "'\\''"));
    let cmd = format!("{} {} > {} 2>&1", sh(&exe.display().to_string()), args.iter().map(|a| sh(a)).collect::<Vec<_>>().join(" "), sh(&log.display().to_string()));
    let script = format!("do shell script \"{}\" with administrator privileges", cmd.replace('\\', "\\\\").replace('"', "\\\""));
    let mut child = match Command::new("/usr/bin/osascript").arg("-e").arg(&script).stdout(Stdio::null()).stderr(Stdio::piped()).spawn() {
        Ok(c) => c,
        Err(e) => return Outcome::Failed(format!("could not ask for administrator access: {e}")),
    };
    let mut status = None;
    let (err, done) = follow(&log, &mut || match child.try_wait() {
        Ok(Some(s)) => {
            status = Some(s);
            true
        }
        _ => false,
    }, out);
    let mut stderr = String::new();
    if let Some(mut s) = child.stderr.take() {
        let _ = s.read_to_string(&mut stderr);
    }
    let _ = std::fs::remove_dir_all(&dir);
    match status {
        Some(s) if s.success() && done => Outcome::Done,
        _ if stderr.contains("User canceled") || stderr.contains("-128") => Outcome::Declined,
        _ => Outcome::Failed(err.unwrap_or_else(|| format!("{STOPPED}\n\nDetails: {}", stderr.trim()))),
    }
}

/// What `cmd.exe` is started with. `/d`: without the commands the registry may hold for every start of cmd.
#[cfg(any(windows, test))]
fn cmd_params(exe: &Path, args: &[String], log: &Path) -> String {
    let q = |s: &str| format!("\"{}\"", s.replace('"', ""));
    format!("/d /c \"{} {} > {} 2>&1\"", q(&exe.display().to_string()), args.iter().map(|a| q(a)).collect::<Vec<_>>().join(" "), q(&log.display().to_string()))
}

/// `exe`, or its copy in `dir` when the two are on different drives.
#[cfg(any(windows, test))]
fn local_copy(exe: &Path, dir: &Path) -> std::io::Result<std::path::PathBuf> {
    let drive = |p: &Path| p.components().next().map(|c| c.as_os_str().to_ascii_lowercase());
    if drive(exe) == drive(dir) {
        return Ok(exe.to_path_buf());
    }
    let to = dir.join("anathema-flash.exe");
    std::fs::copy(exe, &to)?;
    Ok(to)
}

#[cfg(windows)]
fn run_file_windows(exe: &Path, args: &[String], out: &mut dyn Sink) -> Outcome {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_HIDE};
    let dir = match private_dir() {
        Ok(d) => d,
        Err(e) => return Outcome::Failed(e.to_string()),
    };
    let log = dir.join("events.jsonl");
    let _ = std::fs::write(&log, b"");
    // the administrator does not see this person's network drives: from there it runs as a copy
    let exe = match local_copy(exe, &dir) {
        Ok(e) => e,
        Err(e) => {
            let _ = std::fs::remove_dir_all(&dir);
            return Outcome::Failed(format!("The writer could not be started. Nothing was written. Move this program's folder to this PC and try again.\n\nDetails: {e}"));
        }
    };
    let params = cmd_params(&exe, args, &log);
    let w = |s: &str| -> Vec<u16> { std::ffi::OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect() };
    let cmd = w(&crate::platform::system_exe("cmd.exe"));
    let h = unsafe { ShellExecuteW(std::ptr::null_mut(), w("runas").as_ptr(), cmd.as_ptr(), w(&params).as_ptr(), std::ptr::null(), SW_HIDE) } as isize;
    if h <= 32 {
        let _ = std::fs::remove_dir_all(&dir);
        return Outcome::Declined;
    }
    // ShellExecute gives no handle to wait on: the writer is over when it has said `done` or `error`
    let mut seen = false;
    let (err, done) = follow(&log, &mut || {
        let t = std::fs::read_to_string(&log).unwrap_or_default();
        seen = t.contains("\"event\":\"done\"") || t.contains("\"event\":\"error\"");
        seen
    }, out);
    let _ = std::fs::remove_dir_all(&dir);
    if done {
        Outcome::Done
    } else {
        Outcome::Failed(err.unwrap_or_else(|| STOPPED.into()))
    }
}

/// Unix, for a terminal program: run `sudo -v` first with the terminal handed back to it, then this, which uses the
/// credential it cached and never asks on the terminal the TUI is drawing on.
pub fn run_sudo_cached(exe: &Path, args: &[String], out: &mut dyn Sink) -> Outcome {
    let mut c = Command::new("sudo");
    c.arg("-n").arg(exe).args(args);
    run_piped(&mut c, out)
}

/// Run directly, as the current user (already elevated).
pub fn run_direct(exe: &Path, args: &[String], out: &mut dyn Sink) -> Outcome {
    run_piped(Command::new(exe).args(args), out)
}

#[cfg(all(test, unix))]
mod admin_tests {
    use super::*;

    fn ended_with(code: i32, said: &str) -> Outcome {
        run_piped(Command::new("/bin/sh").args(["-c", &format!("echo '{said}' >&2; exit {code}")]), &mut crate::event::Collect::default())
    }

    #[test]
    fn only_a_closed_prompt_counts_as_declined() {
        assert!(matches!(ended_with(126, "Error executing command as another user: Request dismissed"), Outcome::Declined));
        let Outcome::Failed(t) = ended_with(127, "Error executing command as another user: No authentication agent found.") else { panic!() };
        assert!(t.contains("Nothing was written") && t.contains("sudo ./anathema-flash") && t.contains("No authentication agent found"), "{t}");
    }

    #[test]
    fn cmd_starts_without_its_start_up_commands() {
        let params = cmd_params(Path::new("a b.exe"), &["write".into()], Path::new("e.jsonl"));
        assert_eq!(params, "/d /c \"\"a b.exe\" \"write\" > \"e.jsonl\" 2>&1\"");
    }

    #[test]
    fn a_program_on_the_same_drive_is_not_copied() {
        // on Unix everything hangs under one root
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(local_copy(Path::new("/bin/sh"), dir.path()).unwrap(), Path::new("/bin/sh"));
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
        // a relative path starts differently, as another drive letter does
        let from = std::env::current_dir().unwrap();
        let there = Path::new("Cargo.toml");
        assert!(from.join(there).is_file());
        let copy = local_copy(there, dir.path()).unwrap();
        assert_eq!(copy, dir.path().join("anathema-flash.exe"));
        assert_eq!(std::fs::read(copy).unwrap(), std::fs::read(there).unwrap());
    }
}
