//! `set-identity` and `clear-identity`: the optional Mac identity the person entered in the app, as a file on the boot
//! partition for the loader (anathema-xboot identity.rs). Only root can read that partition. The app gets back what
//! happened, never a value, and no value is logged. The check is about form only.

use crate::state::{now_rfc3339, write_atomic};
use crate::updater::{fe, open_fs, remove_if, Fs, Outcome, Updater};
use anathema_xboot::identity::{Identity, FILE};
use serde_json::{json, Value};
use std::io::{Read, Seek, SeekFrom, Write};

const NEW: &str = "anathema/xidentity.new";

impl Updater<'_> {
    /// Leaves status.json alone, so what the last update said stays readable.
    pub fn identity_request(&self, request: &str, v: &Value) -> Outcome {
        let set = v["action"] == "set-identity";
        let what = if set { "set-identity" } else { "clear-identity" };
        let r = if set { self.set_identity(&v["identity"]) } else { self.clear_identity() };
        self.log(&match &r {
            Ok(()) => format!("{what} done"),
            Err(e) => format!("{what} failed: {e}"),
        });
        let ok = r.is_ok();
        // the state on the boot partition: after a failure it is the one from before
        let on = if ok { Some(set) } else { self.has_identity().ok() };
        // what was written while this start was running counts from the next start on; a failure changes nothing
        let session = if ok {
            json!(self.session)
        } else {
            let old = std::fs::read(self.paths.identity()).ok().and_then(|d| serde_json::from_slice::<Value>(&d).ok());
            old.map_or(json!(""), |o| o["session"].clone())
        };
        let result = json!({"request": request, "ok": ok, "on": on, "session": session, "at": now_rfc3339()});
        if let Err(e) = write_atomic(&self.paths.identity(), result.to_string().as_bytes(), 0o644) {
            self.log(&format!("could not write identity.json: {e}"));
            return Outcome::Failed;
        }
        if ok {
            Outcome::Done
        } else {
            Outcome::Failed
        }
    }

    fn set_identity(&self, v: &Value) -> Result<(), String> {
        let field = |k: &str| v[k].as_str().unwrap_or("");
        let id = Identity::new(field("model"), field("serial"), field("board_serial"), field("uuid"), field("rom"))
            .map_err(|f| format!("{} does not have its form", f.key()))?;
        let fs = open_fs(self.esp)?;
        {
            let root = fs.root_dir();
            wipe(&fs, NEW)?;
            let mut f = root.create_file(NEW).map_err(fe)?;
            f.write_all(id.render().as_bytes()).map_err(fe)?;
            f.flush().map_err(fe)?;
            f.seek(SeekFrom::Start(0)).map_err(fe)?;
            let mut back = Vec::new();
            f.read_to_end(&mut back).map_err(fe)?;
            if Identity::parse(&back).as_ref() != Some(&id) {
                return Err("the file did not read back as written".into());
            }
            drop(f);
            wipe(&fs, FILE)?;
            root.rename(NEW, &root, FILE).map_err(fe)?;
        }
        fs.unmount().map_err(fe)
    }

    fn clear_identity(&self) -> Result<(), String> {
        let fs = open_fs(self.esp)?;
        wipe(&fs, NEW)?;
        wipe(&fs, FILE)?;
        fs.unmount().map_err(fe)
    }

    fn has_identity(&self) -> Result<bool, String> {
        crate::updater::exists(&open_fs(self.esp)?.root_dir(), FILE)
    }
}

/// Zeros the contents before the name goes: deleting on FAT leaves them on the disk.
fn wipe(fs: &Fs, path: &str) -> Result<(), String> {
    let root = fs.root_dir();
    if crate::updater::exists(&root, path)? {
        let mut f = root.open_file(path).map_err(fe)?;
        let len = f.seek(SeekFrom::End(0)).map_err(fe)?;
        f.seek(SeekFrom::Start(0)).map_err(fe)?;
        f.write_all(&vec![0; len.min(1 << 20) as usize]).map_err(fe)?;
        f.flush().map_err(fe)?;
    }
    remove_if(&root, path)
}
