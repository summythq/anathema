//! Confirming the drivers the installer added (anathema-xboot drivers.rs). The loader counts starts until this says
//! they work. A driver can take the machine down well after launchd is up, or leave it without a keyboard, so this
//! waits until somebody has logged in and stayed logged in, much later than an update is confirmed.

use crate::updater::{exists, fe, open_fs, remove_if, Outcome, Updater};
use anathema_xboot::drivers::{Phase, State, BOOT_ARG, STATE};
use std::io::{Read, Write};
use std::time::Duration;

/// How long somebody has to be logged in.
pub const SETTLE: Duration = Duration::from_secs(120);
pub const POLL: Duration = Duration::from_secs(5);
/// Writes of the record that may fail before this boot gives up.
const ATTEMPTS: u32 = 12;

/// The user at the screen, None at the login window: loginwindow gives /dev/console to whoever logs in.
pub fn console_user() -> Option<u32> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        std::fs::metadata("/dev/console").ok().map(|m| m.uid()).filter(|&u| u >= 500)
    }
    #[cfg(not(unix))]
    None
}

impl Updater<'_> {
    fn drivers_state(&self) -> Result<Option<State>, String> {
        let fs = open_fs(self.esp)?;
        let root = fs.root_dir();
        if !exists(&root, STATE)? {
            return Ok(None);
        }
        let mut bytes = Vec::new();
        root.open_file(STATE).map_err(fe)?.take(64 * 1024).read_to_end(&mut bytes).map_err(fe)?;
        Ok(State::parse(&bytes))
    }

    /// A torn write leaves no whole record, and the loader then starts without the drivers.
    fn set_confirmed(&self) -> Result<Option<State>, String> {
        let Some(s) = self.drivers_state()?.filter(|s| s.phase == Phase::Trying) else { return Ok(None) };
        let s = State { phase: Phase::Confirmed, ..s };
        let fs = open_fs(self.esp)?;
        let root = fs.root_dir();
        let tmp = format!("{STATE}.new");
        remove_if(&root, &tmp)?;
        let mut out = root.create_file(&tmp).map_err(fe)?;
        out.write_all(s.text().as_bytes()).map_err(fe)?;
        out.flush().map_err(fe)?;
        drop(out);
        remove_if(&root, STATE)?;
        root.rename(&tmp, &root, STATE).map_err(fe)?;
        drop(root);
        fs.unmount().map_err(fe)?;
        Ok(Some(s))
    }

    fn requests_waiting(&self) -> bool {
        std::fs::read_dir(self.paths.requests()).is_ok_and(|d| d.flatten().any(|e| !e.file_name().to_string_lossy().starts_with('.')))
    }

    /// Nothing unless the added drivers are running and unconfirmed. Waits for the login, and gives up the wait when
    /// there is a request: launchd starts the helper again for it, and the wait starts over.
    pub fn confirm_drivers(&self) -> Outcome {
        let running = self.boot_args.split_whitespace().any(|a| a == BOOT_ARG);
        match self.drivers_state() {
            Ok(Some(s)) if s.phase == Phase::BackedOut => {
                self.log(&format!("the added drivers were backed out: {}", s.ids.join(", ")));
                return Outcome::Nothing;
            }
            Ok(Some(s)) if s.phase == Phase::Trying && running => {}
            // the partition may not be there this early
            Err(_) if running => {}
            _ => return Outcome::Nothing,
        }
        let needed = self.settle.as_millis().div_ceil(self.poll.as_millis().max(1)).max(1);
        let (mut seen, mut failed) = (0, 0);
        loop {
            if self.requests_waiting() {
                return Outcome::Nothing;
            }
            seen = if (self.console_user)().is_some() { seen + 1 } else { 0 };
            if seen >= needed {
                match self.set_confirmed() {
                    Ok(Some(s)) => {
                        self.log(&format!("confirmed the added drivers: {}", s.ids.join(", ")));
                        return Outcome::Done;
                    }
                    Ok(None) => return Outcome::Nothing,
                    Err(e) => {
                        failed += 1;
                        self.log(&format!("could not confirm the added drivers: {e}"));
                        if failed >= ATTEMPTS {
                            return Outcome::Failed;
                        }
                    }
                }
            }
            std::thread::sleep(self.poll);
        }
    }
}
