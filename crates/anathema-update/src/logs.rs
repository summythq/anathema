//! `export-logs`: hands the start log and the install log, which live on the boot partition, to the account that
//! asked. Only the helper can read that partition. Personal values are cut out (`clean.rs`) before anything is written
//! where another account than root can read it. The copies belong to the asking account and the app removes them.

use crate::clean::{known, Cleaner};
use crate::updater::{open_fs, Outcome, Updater};
use serde_json::json;
use std::fs;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;

/// Where each log is on the boot partition, and the name it gets.
const LOGS: [(&str, &str); 2] = [("anathema/boot.log", "boot.log"), ("anathema-install-log/installer.log", "installer.log")];
/// Only the end of a longer log is kept: that is where the trouble is.
const MAX: u64 = 2 << 20;
/// Written last: the app waits for it.
pub const INDEX: &str = "index.json";

impl Updater<'_> {
    /// Does not write status.json, so what the last update said stays readable.
    pub fn export_logs(&self, request: &str, uid: u32) -> Outcome {
        self.log("export-logs requested");
        match self.export_logs_inner(request, uid) {
            Ok(n) => {
                self.log(&format!("export-logs done: {n} files"));
                Outcome::Done
            }
            Err(e) => {
                self.log(&format!("export-logs failed: {e}"));
                Outcome::Failed
            }
        }
    }

    fn export_logs_inner(&self, request: &str, uid: u32) -> Result<usize, String> {
        let dir = self.paths.logs();
        let io = |e: std::io::Error| e.to_string();
        // The folder above is root's, so nobody else can swap this name. It is made new each time.
        match fs::symlink_metadata(&dir) {
            Ok(m) if m.is_dir() => fs::remove_dir_all(&dir).map_err(io)?,
            Ok(_) => fs::remove_file(&dir).map_err(io)?,
            Err(_) => {}
        }
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        builder.recursive(true).create(&dir).map_err(io)?;

        let mut files = Vec::new();
        let read = self.read_logs();
        if let Ok(found) = &read {
            for (name, data) in found {
                write_for(&dir.join(name), data, uid).map_err(io)?;
                files.push(*name);
            }
        }
        let index = json!({"request": request, "files": files, "read": read.is_ok()});
        write_for(&dir.join(INDEX), index.to_string().as_bytes(), uid).map_err(io)?;
        // last: until now the account could not look inside
        give(&dir, uid).map_err(io)?;
        read.map(|f| f.len())
    }

    fn read_logs(&self) -> Result<Vec<(&'static str, Vec<u8>)>, String> {
        let fs = open_fs(self.esp)?;
        let root = fs.root_dir();
        let mut who = known(self.paths.root());
        who.serials = (self.serials)();
        let cleaner = Cleaner::new(&who)?;
        let mut out = Vec::new();
        for (from, name) in LOGS {
            let mut file = match root.open_file(from) {
                Ok(f) => f,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(e) => return Err(format!("{from}: {e}")),
            };
            let size = file.seek(SeekFrom::End(0)).map_err(|e| format!("{from}: {e}"))?;
            let start = size.saturating_sub(MAX);
            file.seek(SeekFrom::Start(start)).map_err(|e| format!("{from}: {e}"))?;
            let mut data = Vec::new();
            (&mut file).take(MAX).read_to_end(&mut data).map_err(|e| format!("{from}: {e}"))?;
            // a cut can fall between a label and its value, which the rules would then miss: start at a whole line
            if start > 0 {
                let whole = data.iter().position(|&b| b == b'\n').map_or(data.len(), |i| i + 1);
                data.drain(..whole);
            }
            let text = cleaner.clean(&String::from_utf8_lossy(&data));
            out.push((name, text.into_bytes()));
        }
        Ok(out)
    }
}

/// A new file only `uid` can read.
fn write_for(path: &Path, data: &[u8], uid: u32) -> std::io::Result<()> {
    let mut o = fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    o.open(path)?.write_all(data)?;
    give(path, uid)
}

#[cfg(unix)]
fn give(path: &Path, uid: u32) -> std::io::Result<()> {
    std::os::unix::fs::chown(path, Some(uid), None)
}
#[cfg(not(unix))]
fn give(_: &Path, _: u32) -> std::io::Result<()> {
    Ok(())
}
