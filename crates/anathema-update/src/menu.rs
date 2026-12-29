//! The start menu while an update goes in. Where another system is first there, each of an update's restarts would end in
//! that one: the PC comes up in Windows, and the update stands half done until somebody picks macOS. macOS can't set the
//! firmware's variable the installer uses for its one start of macOS, so the menu's settings say macOS until the update is
//! confirmed or taken back.
use crate::start::SETTINGS;
use crate::state::write_atomic;
use crate::updater::{open_fs, sha_hex, whole, Fs, Updater, PENDING, ROLLED_BACK};
use anathema_startcfg::{self as startcfg, Cfg, LEN};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::io::{Seek, SeekFrom, Write};

const OTHER: &str = "default=other";
const MACOS: &str = "default=macos";
/// what an update changed, as the note names it
const DEFAULT: &str = "default";
const ASK: &str = "ask";

/// The note keeps the form an older helper reads (the session, and the hash of the file), as an undo can bring that
/// helper back. What only this one needs is beside it.
struct Note {
    session: String,
    sha: String,
    /// the hash without the menu's own lines
    settled: String,
    what: BTreeSet<String>,
}

impl Note {
    fn fits(&self, text: &[u8]) -> bool {
        sha_hex(text) == self.sha || settled(text) == self.settled
    }
}

fn beside(note: &Path) -> PathBuf {
    note.with_extension("more")
}

/// Settings that are one sector long and wholly understood.
fn one_sector(text: &[u8]) -> Option<(String, Cfg)> {
    let text = std::str::from_utf8(text).ok().filter(|t| t.len() == LEN)?;
    Some((text.into(), startcfg::read(text)?))
}

/// What an update's note knows the settings by. The lines the start menu writes of its own accord don't count.
fn settled(text: &[u8]) -> String {
    let menus = |l: &[u8]| [&b"starts="[..], b"refused=", b"next="].iter().any(|k| l.starts_with(k));
    let kept: Vec<u8> = text.split_inclusive(|c| *c == b'\n').filter(|l| *l != b"\n" && !menus(l)).flatten().copied().collect();
    sha_hex(&kept)
}

/// `text` with the other choice, and where that word begins. Both are as long, so the file keeps its place and its size.
fn changed(text: &[u8], from: &str, to: &str) -> Option<(usize, Vec<u8>)> {
    let text = std::str::from_utf8(text).ok()?;
    let at = text.split_inclusive('\n').scan(0, |at, l| { let here = *at; *at += l.len(); Some((here, l)) }).find(|(_, l)| l.trim_end() == from)?.0;
    let word = at + "default=".len();
    // one write to one sector: a power cut leaves the one or the other
    (word / 512 == (at + from.len() - 1) / 512).then(|| (word, [&text[..at], to, &text[at + from.len()..]].concat().into_bytes()))
}

impl Updater<'_> {
    /// Before the first restart of an undo. Never a reason not to go back: without it somebody has to pick macOS.
    pub(crate) fn macos_goes_first(&self) {
        let done = open_fs(self.esp).and_then(|fs| self.macos_first(&fs).and_then(|_| fs.unmount().map_err(|e| e.to_string())));
        if let Err(e) = done {
            self.log(&format!("the start menu keeps its first system: {e}"));
        }
    }

    /// An error means that the boot partition takes no writes; settings that are missing or say something else are none.
    pub(crate) fn macos_first(&self, fs: &Fs) -> Result<(), String> {
        let note = self.paths.other_first();
        let Some(text) = whole(&fs.root_dir(), SETTINGS) else { return Ok(()) };
        let sector = one_sector(&text);
        // an earlier change of the update that still stands
        let earlier = self.noted().filter(|n| n.fits(&text));
        let noted = earlier.is_some();
        let mut set = earlier.map(|n| n.what).unwrap_or_default();
        let (new, write) = match &sector {
            // what the app asked for would undo this, and asking at every start would hold the update up: both go
            Some((t, cfg)) => {
                let mut lines = vec![("once", None), ("want", None)];
                if !cfg.macos_first {
                    lines.push(("default", Some("macos")));
                    set.insert(DEFAULT.into());
                }
                if cfg.ask {
                    lines.push(("ask", Some("0")));
                    set.insert(ASK.into());
                }
                let new = startcfg::changed(t, &lines).ok_or("the settings are too long for one sector")?.into_bytes();
                let write = new != text;
                (new, write)
            }
            None => match changed(&text, OTHER, MACOS) {
                Some((_, new)) => {
                    set.insert(DEFAULT.into());
                    (new, true)
                }
                None => (text.clone(), false),
            },
        };
        // nothing of the update's to take back: only the app's requests to drop. An undo while the update is still on
        // trial: from now on this session is the one to be restarted
        if set.is_empty() || !write && !noted {
            return match (write, &sector) {
                (true, Some(_)) => self.write_sector(fs, std::str::from_utf8(&new).map_err(|e| e.to_string())?),
                _ => Ok(()),
            };
        }
        // the note first: cut short in between, it fits no settings and is dropped
        (self.before_write)();
        let what: String = set.iter().map(|w| format!("{w}\n")).collect();
        write_atomic(&beside(&note), format!("{}\n{what}", settled(&new)).as_bytes(), 0o600).map_err(|e| e.to_string())?;
        write_atomic(&note, format!("{}\n{}\n", self.session, sha_hex(&new)).as_bytes(), 0o600).map_err(|e| e.to_string())?;
        if write {
            match &sector {
                Some(_) => self.write_sector(fs, std::str::from_utf8(&new).map_err(|e| e.to_string())?)?,
                None => {
                    self.choose(fs, OTHER, MACOS)?;
                }
            }
            self.log("the start menu starts macOS until the update is done");
        }
        Ok(())
    }

    /// The session that changed the settings, what they were changed to and what of them was changed.
    fn noted(&self) -> Option<Note> {
        let note = self.paths.other_first();
        let t = fs::read_to_string(&note).ok()?;
        let (session, sha) = t.split_once('\n')?;
        let more = fs::read_to_string(beside(&note)).unwrap_or_default();
        let mut lines = more.lines();
        let settled = lines.next().unwrap_or_default().into();
        let mut what: BTreeSet<String> = lines.map(String::from).collect();
        // a note of an older helper: the choice alone
        if what.is_empty() {
            what.insert(DEFAULT.into());
        }
        Some(Note { session: session.into(), sha: sha.trim_end().into(), settled, what })
    }

    /// The other system first again, once no restart of an update is left. `now`: nothing was installed after all.
    pub(crate) fn menu_as_before(&self, now: bool) {
        if let Err(e) = self.other_first_again(now) {
            self.log(&format!("the start menu still starts macOS first: {e}"));
        }
    }

    fn other_first_again(&self, now: bool) -> Result<(), String> {
        let note = self.paths.other_first();
        if !note.exists() {
            return Ok(());
        }
        let noted = self.noted();
        if !now && !self.session.is_empty() && noted.as_ref().is_some_and(|n| n.session == self.session) {
            return Ok(()); // the restart is still to come
        }
        let fs = open_fs(self.esp)?;
        let root = fs.root_dir();
        let waits = [PENDING, ROLLED_BACK].iter().any(|p| root.open_file(p).is_ok());
        let text = whole(&root, SETTINGS);
        drop(root);
        if waits && !now {
            return Ok(());
        }
        // settings somebody wrote since then stay
        if let Some((t, n)) = text.zip(noted).filter(|(t, n)| n.fits(t)) {
            let done = match one_sector(&t) {
                Some((t, _)) => {
                    let mut lines = vec![];
                    if n.what.contains(DEFAULT) {
                        lines.push(("default", Some("other")));
                    }
                    if n.what.contains(ASK) {
                        lines.push(("ask", Some("1")));
                    }
                    let new = startcfg::changed(&t, &lines).ok_or("the settings are too long for one sector")?;
                    self.write_sector(&fs, &new)?;
                    true
                }
                None => self.choose(&fs, MACOS, OTHER)?,
            };
            if done {
                self.log("the start menu starts the other system first again");
            }
        }
        fs.unmount().map_err(|e| e.to_string())?;
        (self.before_write)();
        let _ = fs::remove_file(beside(&note));
        fs::remove_file(note).map_err(|e| e.to_string())
    }

    fn choose(&self, fs: &Fs, from: &str, to: &str) -> Result<bool, String> {
        let fe = |e: std::io::Error| e.to_string();
        let root = fs.root_dir();
        let Some((at, new)) = whole(&root, SETTINGS).and_then(|t| changed(&t, from, to)) else { return Ok(false) };
        (self.before_write)();
        let mut f = root.open_file(SETTINGS).map_err(fe)?;
        f.seek(SeekFrom::Start(at as u64)).map_err(fe)?;
        f.write_all(&to.as_bytes()["default=".len()..]).map_err(fe)?;
        f.flush().map_err(fe)?;
        drop(f);
        self.esp.settle()?;
        let there = whole(&open_fs(self.esp)?.root_dir(), SETTINGS);
        (there.as_deref() == Some(&new[..])).then_some(true).ok_or_else(|| "it did not read back correctly".into())
    }
}
