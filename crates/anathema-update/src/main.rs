//! anathema-update-helper: runs as root under launchd (QueueDirectories on the request spool).
//! The only inputs are --root and --esp for tests, and --self-check; the signing key is always the embedded one.
//! `icons ...` is a job of its own (crates/anathema-icons): it is in here because this program is all that an app update
//! puts into root's folder.

use anathema_update::blockdev::{Aligned, Dev};
use anathema_update::esp::EspOpener;
use anathema_update::updater::{Outcome, Updater};
use std::path::PathBuf;

struct FileEsp(PathBuf);

impl EspOpener for FileEsp {
    fn settle(&self) -> Result<(), String> {
        std::fs::File::open(&self.0).and_then(|f| f.sync_all()).map_err(|e| e.to_string())
    }
    fn open(&self) -> Result<Box<dyn Dev>, String> {
        let f = std::fs::OpenOptions::new().read(true).write(true).open(&self.0).map_err(|e| e.to_string())?;
        Ok(Box::new(Aligned::new(f, None).map_err(|e| e.to_string())?))
    }
}

#[cfg(target_os = "macos")]
fn discovered() -> Box<dyn EspOpener> {
    match anathema_update::mac::chosen_boot_uuid() {
        Ok(u) => Box::new(anathema_update::esp::Discovering::new(anathema_update::mac::MacDisks, u)),
        Err(e) => Box::new(NoEsp(e)),
    }
}

#[cfg(not(target_os = "macos"))]
fn discovered() -> Box<dyn EspOpener> {
    Box::new(NoEsp("Finding the boot partition only works on the Mac itself.".into()))
}

struct NoEsp(String);

impl EspOpener for NoEsp {
    fn open(&self) -> Result<Box<dyn Dev>, String> {
        Err(self.0.clone())
    }
}

fn main() {
    let mut root = PathBuf::from("/");
    let mut esp: Option<PathBuf> = None;
    let given: Vec<String> = std::env::args().skip(1).collect();
    if given.first().is_some_and(|a| a == "icons") {
        let rest: Vec<&str> = given[1..].iter().map(String::as_str).collect();
        if let Err(e) = anathema_icons::command(&rest) {
            eprintln!("anathema-icons: {e}");
            std::process::exit(1);
        }
        return;
    }
    let mut args = given.into_iter();
    while let Some(a) = args.next() {
        match a.as_str() {
            // the updater runs this on a new copy before trusting it: exit before touching anything
            "--self-check" => std::process::exit(0),
            "--root" => root = args.next().map(PathBuf::from).unwrap_or_else(|| usage()),
            "--esp" => esp = Some(args.next().map(PathBuf::from).unwrap_or_else(|| usage())),
            _ => usage(),
        }
    }
    // a test root has no accounts of its own
    #[cfg(unix)]
    if root == std::path::Path::new("/") {
        use anathema_update::{home, state::Paths};
        home::repair_all(&Paths::new(&root), home::FIRST_UID, &home::home_of);
        #[cfg(target_os = "macos")]
        anathema_update::mac::start_icons(&Paths::new(&root));
    }
    let opener: Box<dyn EspOpener> = match esp {
        Some(p) => Box::new(FileEsp(p)),
        None => discovered(),
    };
    let u = Updater::new(root, anathema_update::embedded_key(), &*opener);
    let outcomes = u.process_queue();
    if outcomes.contains(&Outcome::Failed) {
        std::process::exit(1);
    }
}

fn usage() -> ! {
    eprintln!("usage: anathema-update-helper [--root DIR] [--esp IMAGE] [--self-check] | icons ...");
    std::process::exit(2);
}
