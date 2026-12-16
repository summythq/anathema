//! anathema-translated: watches app folders and translates arm64-only apps.
//!
//! usage: anathema-translated [--state DIR] [--translator PATH] [--socket PATH] [--watch DIR]... [--once] [--install]
//!        anathema-translated [--state DIR] --undo APP
//!   --once     translate what the watched folders hold now, then exit
//!   --install  put translated apps in place of the originals (off by default)
//!   --undo     put an app's original back, and leave that version alone from then on

#[cfg(not(unix))]
fn main() {
    eprintln!("anathema-translated only runs on macOS");
}

#[cfg(unix)]
fn main() -> anyhow::Result<()> {
    unix::main()
}

#[cfg(unix)]
#[path = "../watch.rs"]
mod watch;

#[cfg(unix)]
mod unix {
    use super::watch;
    use anathema_translate::daemon::Daemon;
    use std::collections::HashMap;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::net::UnixListener;
    use std::path::{Path, PathBuf};
    use std::sync::mpsc;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    /// an app still being copied keeps producing events; wait until it has been quiet this long
    const SETTLE: Duration = Duration::from_secs(3);

    fn default_watch() -> Vec<PathBuf> {
        let mut v = vec![PathBuf::from("/Applications")];
        if let Ok(users) = std::fs::read_dir("/Users") {
            for u in users.flatten() {
                v.push(u.path().join("Applications"));
                v.push(u.path().join("Downloads"));
            }
        }
        v
    }

    /// The outermost `.app` a changed path belongs to (helpers are translated with their parent).
    fn enclosing_app(p: &Path) -> Option<PathBuf> {
        let mut out = PathBuf::new();
        for c in p.components() {
            out.push(c);
            if Path::new(c.as_os_str()).extension().is_some_and(|e| e == "app") {
                return Some(out);
            }
        }
        None
    }

    /// Apps directly in `dir` or one folder down (such as /Applications/Utilities).
    fn apps_in(dir: &Path, depth: u32, out: &mut Vec<PathBuf>) {
        let Ok(entries) = std::fs::read_dir(dir) else { return };
        for e in entries.flatten() {
            if !e.file_type().is_ok_and(|t| t.is_dir()) {
                continue;
            }
            if e.path().extension().is_some_and(|x| x == "app") {
                out.push(e.path());
            } else if depth > 0 {
                apps_in(&e.path(), depth - 1, out);
            }
        }
    }

    fn process(d: &Daemon, app: &Path) {
        // a link, here or above, could point us at an app outside the watched folders
        if app.is_dir() && app.canonicalize().is_ok_and(|c| c == app) {
            if let Err(e) = d.process(app) {
                eprintln!("{}: {e:#}", app.display());
            }
        }
    }

    /// Read-only: any user may ask about an app, nobody can make the daemon do anything.
    fn serve(d: Arc<Daemon>, socket: &Path) -> std::io::Result<()> {
        let _ = std::fs::remove_file(socket);
        let l = UnixListener::bind(socket)?;
        std::fs::set_permissions(socket, std::fs::Permissions::from_mode(0o666))?;
        std::thread::spawn(move || {
            for c in l.incoming().flatten() {
                let d = d.clone();
                std::thread::spawn(move || {
                    let _ = c.set_read_timeout(Some(Duration::from_secs(5)));
                    let mut line = String::new();
                    if BufReader::new((&c).take(4096)).read_line(&mut line).is_ok() {
                        if let Some(path) = line.trim_end_matches('\n').strip_prefix("status ") {
                            let _ = writeln!(&c, "{}", d.status(Path::new(path)));
                        }
                    }
                });
            }
        });
        Ok(())
    }

    pub fn main() -> anyhow::Result<()> {
        let mut state = PathBuf::from("/Library/Anathema/Translation");
        let mut translator = None;
        let mut socket = PathBuf::from("/var/run/anathema-translated.sock");
        let mut roots = vec![];
        let mut once = false;
        let mut install = false;
        let mut undo = None;
        let mut args = std::env::args().skip(1);
        while let Some(a) = args.next() {
            let mut value = || args.next().map(PathBuf::from).ok_or_else(|| anyhow::anyhow!("{a} needs a value"));
            match a.as_str() {
                "--state" => state = value()?,
                "--translator" => translator = Some(value()?),
                "--socket" => socket = value()?,
                "--watch" => roots.push(value()?),
                "--once" => once = true,
                "--install" => install = true,
                "--undo" => undo = Some(value()?),
                _ => anyhow::bail!("unknown argument {a}"),
            }
        }
        let translator = translator.unwrap_or_else(|| state.join("bin/m27aot"));
        if let Some(app) = undo {
            return Daemon::new(state, translator)?.undo(&app);
        }
        if roots.is_empty() {
            roots = default_watch();
        }
        roots.retain(|r| r.is_dir());
        for r in &mut roots {
            *r = r.canonicalize()?;
        }
        anyhow::ensure!(!roots.is_empty(), "nothing to watch");
        let d = Arc::new(Daemon::new(state, translator)?.installing(install));
        let mut existing = vec![];
        for r in &roots {
            apps_in(r, 1, &mut existing);
        }
        if once {
            existing.iter().for_each(|a| process(&d, a));
            return Ok(());
        }
        serve(d.clone(), &socket)?;
        let (jobs, todo) = mpsc::channel::<PathBuf>();
        std::thread::spawn({
            let d = d.clone();
            move || todo.iter().for_each(|a| process(&d, &a))
        });
        // watch before the first pass so nothing installed during it is missed
        let changes = watch::watch(&roots)?;
        existing.into_iter().try_for_each(|a| jobs.send(a))?;
        let mut pending: HashMap<PathBuf, Instant> = HashMap::new();
        loop {
            match changes.recv_timeout(Duration::from_millis(500)) {
                Ok(p) => {
                    if let Some(app) = enclosing_app(&p) {
                        pending.insert(app, Instant::now() + SETTLE);
                    }
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => anyhow::bail!("file watcher stopped"),
            }
            let now = Instant::now();
            let due: Vec<PathBuf> = pending.iter().filter(|(_, t)| **t <= now).map(|(a, _)| a.clone()).collect();
            for a in due {
                pending.remove(&a);
                jobs.send(a)?;
            }
        }
    }
}
