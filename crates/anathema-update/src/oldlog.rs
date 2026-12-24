//! The installers up to 0.1.2 left a log on the boot partition with the account's names, the Wi-Fi network's name, serial
//! numbers and addresses in it, and that partition can be read by anyone who has the drive. Its text is overwritten where it
//! lies, once. No file is made, removed or changes its size, so a power cut can only leave part of the old text, and the
//! next start goes on. A log without names, which newer installers write, stays as it is.

use crate::esp::EspOpener;
use crate::state::{log_line, write_atomic, Paths};
use crate::updater::open_fs;
use std::io::{ErrorKind, Read, Seek, SeekFrom, Write};

pub const FILES: &[&str] = &["anathema-install-log/installer.log", "anathema-install-log/kernel.log"];
/// How a log without names begins: tools/m27/gui/installer/src/private.rs has the same words.
pub const MARK: &str = "# Without names: ";
const NOTE: &str = "# Without names: this log of the installation was emptied, because it had names in it.\n";

/// Nothing left to hide: it has the mark, or it is empty lines only (too short for the mark, or a cut came before it).
fn is_clean(f: &mut (impl Read + Seek)) -> std::io::Result<bool> {
    f.seek(SeekFrom::Start(0))?;
    let mut head = [0u8; MARK.len()];
    let mut n = 0;
    while n < head.len() {
        match f.read(&mut head[n..])? {
            0 => break,
            k => n += k,
        }
    }
    if head[..n] == *MARK.as_bytes() {
        return Ok(true);
    }
    let mut buf = vec![0u8; 64 << 10];
    let mut blank = head[..n].iter().all(|b| *b == b'\n');
    while blank {
        match f.read(&mut buf)? {
            0 => return Ok(true),
            k => blank = buf[..k].iter().all(|b| *b == b'\n'),
        }
    }
    Ok(false)
}

fn write_over(f: &mut (impl Write + Seek), at: u64, mut len: u64, with: &[u8]) -> std::io::Result<()> {
    f.seek(SeekFrom::Start(at))?;
    while len > 0 {
        let n = len.min(with.len() as u64) as usize;
        f.write_all(&with[..n])?;
        len -= n as u64;
    }
    f.flush()
}

/// Empties the logs that have no mark. How many it emptied.
fn clear(esp: &dyn EspOpener) -> Result<usize, String> {
    let mut emptied = 0;
    for path in FILES {
        let text = |e: std::io::Error| format!("{path}: {e}");
        let len = {
            let fs = open_fs(esp)?;
            let mut f = match fs.root_dir().open_file(path) {
                Ok(f) => f,
                Err(e) if e.kind() == ErrorKind::NotFound => continue,
                Err(e) => return Err(text(e)),
            };
            if is_clean(&mut f).map_err(text)? {
                continue;
            }
            // what can really be read of it, not what the folder says: writing past the end of a cut chain takes new space
            f.seek(SeekFrom::Start(0)).map_err(text)?;
            let mut old = Vec::new();
            f.read_to_end(&mut old).map_err(text)?;
            // no log of ours has a zero byte; a damaged partition can give the same space to the kernel
            if old.contains(&0) {
                return Err(format!("{path} is not the text it should be, left alone"));
            }
            let len = old.len() as u64;
            write_over(&mut f, 0, len, &[b'\n'; 64 << 10]).map_err(text)?;
            len
        };
        esp.settle()?;
        // the mark only over text that is gone from the drive for certain: with it, nobody looks here again
        let fs = open_fs(esp)?;
        let mut f = fs.root_dir().open_file(path).map_err(text)?;
        if !is_clean(&mut f).map_err(text)? {
            return Err(format!("{path}: the drive kept the old text"));
        }
        if len >= NOTE.len() as u64 {
            write_over(&mut f, 0, NOTE.len() as u64, NOTE.as_bytes()).map_err(text)?;
        }
        emptied += 1;
    }
    esp.settle()?;
    Ok(emptied)
}

/// Runs [`clear`] unless it has been done. What goes wrong is tried again at the next start.
pub fn clear_once(paths: &Paths, esp: &dyn EspOpener) {
    let marker = paths.install_log_cleared();
    if marker.exists() {
        return;
    }
    match clear(esp) {
        Ok(n) => {
            if n > 0 {
                log_line(paths, &format!("the installer's log on the boot partition had names in it: emptied ({n} files)"));
            }
            if let Err(e) = write_atomic(&marker, b"1\n", 0o644) {
                log_line(paths, &format!("could not write {}: {e}", marker.display()));
            }
        }
        Err(e) => log_line(paths, &format!("the installer's log on the boot partition was not emptied: {e}")),
    }
}
