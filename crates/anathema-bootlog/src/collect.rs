use std::io::{self, Read};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

// One failed utility must not prevent a checkpoint with the other sources.
fn capture(program: &str, args: &[&str]) -> io::Result<Vec<u8>> {
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let stdout = child.stdout.take().unwrap();
    let reader = thread::spawn(move || {
        let mut bytes = Vec::new();
        stdout.take(128 * 1024).read_to_end(&mut bytes)?;
        Ok::<_, io::Error>(bytes)
    });
    let deadline = Instant::now() + Duration::from_secs(3);
    while child.try_wait()?.is_none() {
        if Instant::now() >= deadline || reader.is_finished() {
            let _ = child.kill();
            child.wait()?;
            break;
        }
        thread::sleep(Duration::from_millis(50));
    }
    reader
        .join()
        .map_err(|_| io::Error::other("reader failed"))?
}

fn sample(mut read: impl FnMut(&str, &[&str]) -> io::Result<Vec<u8>>) -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let mut out = format!("\n--- unix {now} ---\n");
    for (program, args) in [
        ("/sbin/dmesg", &[][..]),
        ("/usr/bin/uptime", &[]),
        ("/bin/ps", &["-A", "-r", "-c", "-o", "pid,pcpu,comm"]),
        ("/bin/launchctl", &["list"]),
        ("/usr/bin/log", &["show", "--last", "20s", "--style", "compact", "--predicate",
            "process IN {'kernel','launchd','WindowServer','loginwindow','Dock'} OR eventMessage CONTAINS 'm27aot-crash['"]),
    ] {
        out.push_str(program);
        out.push('\n');
        let bytes = read(program, args).unwrap_or_default();
        if bytes.is_empty() {
            out.push_str("(unavailable or empty)\n");
            continue;
        }
        let text = String::from_utf8_lossy(&bytes);
        let limit = if program == "/bin/ps" { 11 } else { usize::MAX };
        for line in text.lines().take(limit) {
            if program == "/bin/launchctl" && line.split_whitespace().nth(1) == Some("0") {
                continue;
            }
            out.push_str(line);
            out.push('\n');
        }
    }
    out
}

#[cfg(target_os = "macos")]
pub fn run(file: &mut std::fs::File) -> io::Result<()> {
    let mut history = String::new();
    loop {
        let start = Instant::now();
        history.push_str(&sample(capture));
        // Bound write amplification on flash even during a log storm.
        let mut trim = history.len().saturating_sub(512 * 1024);
        while !history.is_char_boundary(trim) {
            trim += 1;
        }
        history.drain(..trim);
        anathema_bootlog::save(file, history.as_bytes(), |f| f.sync_all())?;
        thread::sleep(Duration::from_secs(15).saturating_sub(start.elapsed()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_sources_do_not_hide_failures() {
        let sample = sample(|path, _| match path {
            "/bin/launchctl" => Ok(b"123 0 healthy\n- 1 crashed\n".to_vec()),
            "/usr/bin/log" => Ok(b"m27aot-crash[1]\n".to_vec()),
            _ => Err(io::Error::other("missing")),
        });
        assert!(sample.contains("crashed") && sample.contains("m27aot-crash[1]"));
        assert!(!sample.contains("healthy"));
        assert!(capture("missing-anathema-test-program", &[]).is_err());
    }
}
