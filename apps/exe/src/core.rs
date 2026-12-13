use crate::events::Event;
use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};

pub struct Outcome {
    pub events: Vec<Event>,
    pub exit_code: i32,
}

impl Outcome {
    pub fn last_error(&self) -> Option<(&str, &str, &str)> {
        self.events.iter().rev().find_map(|e| match e {
            Event::Error { code, text, hint } => Some((code.as_str(), text.as_str(), hint.as_str())),
            _ => None,
        })
    }
    pub fn succeeded(&self) -> bool {
        self.exit_code == 0
    }
}

/// Spawn the core binary, stream parsed events to `on_event`, and collect them.
/// This subprocess path is the only place that knows the core is an external process;
/// swapping to an in-process `anathema_core` lib later means replacing this function body,
/// not the event model or any UI code.
pub fn run<F: FnMut(&Event)>(
    core: &str,
    args: &[&str],
    password: Option<&str>,
    mut on_event: F,
) -> std::io::Result<Outcome> {
    // The real core is a native executable. A dev mock may be a .cmd/.bat, which on Windows
    // must be run through cmd.exe (CreateProcess won't launch a batch file directly).
    let mut cmd = if cfg!(windows) && (core.ends_with(".cmd") || core.ends_with(".bat")) {
        let mut c = Command::new("cmd.exe");
        c.arg("/c").arg(core).args(args);
        c
    } else {
        let mut c = Command::new(core);
        c.args(args);
        c
    };
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
    cmd.stdin(if password.is_some() { Stdio::piped() } else { Stdio::null() });
    let mut child = cmd.spawn()?;

    if let Some(pw) = password {
        if let Some(mut si) = child.stdin.take() {
            let _ = writeln!(si, "{pw}");
        }
    }

    let stdout = child.stdout.take().expect("piped stdout");
    let mut events = Vec::new();
    for line in BufReader::new(stdout).lines() {
        let line = match line {
            Ok(l) => l,
            Err(_) => break,
        };
        if let Some(ev) = Event::parse_line(&line) {
            on_event(&ev);
            events.push(ev);
        }
    }
    let status = child.wait()?;
    Ok(Outcome { events, exit_code: status.code().unwrap_or(-1) })
}
