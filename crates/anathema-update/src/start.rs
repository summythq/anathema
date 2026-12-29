//! Which system starts, for the app. macOS can't reach the firmware's variables, so a choice is written into the start
//! menu's settings, and the menu follows it at the next start. What the PC does is published in a file every account
//! can read, and only where the installed menu and loader do their part.
use crate::state::{now_rfc3339, write_atomic};
use crate::updater::{exists, fe, open_fs, remove_if, whole, write_checked, Fs, Outcome, Updater, PENDING, ROLLED_BACK};
use anathema_startcfg::{self as startcfg, Cfg, Choice, LEN, LOADER_KNOWS, MENU_KNOWS};
use anathema_xboot::update::OWN_LOADER;
use serde_json::{json, Value};
use std::io::{Seek, SeekFrom, Write};

pub(crate) const SETTINGS: &str = "anathema/start.cfg";
/// the file of one sector on its way there
const NEW: &str = "anathema/start.new";
const MENU: &str = "EFI/Anathema/menu.efi";
/// written by the loader at each start: "ok" when the next one goes through the menu
const NEXT: &str = "anathema/next.txt";

pub(crate) const BUSY: &str = "An update is being installed. Try again when it has finished.";

/// What a person asks for.
pub(crate) enum Ask {
    /// what the PC starts from now on
    Always(Choice),
    /// the other system, for the next start only
    Once,
}

fn has(data: Option<Vec<u8>>, text: &str) -> bool {
    data.is_some_and(|d| d.windows(text.len()).any(|w| w == text.as_bytes()))
}

impl Updater<'_> {
    /// The settings and what they say, where all that is needed is there.
    fn start_settings(&self, fs: &Fs) -> Option<(String, Cfg)> {
        let root = fs.root_dir();
        let text = String::from_utf8(whole(&root, SETTINGS)?).ok()?;
        let cfg = startcfg::read(&text).filter(|c| !c.off)?;
        let works = has(whole(&root, MENU), MENU_KNOWS)
            && has(whole(&root, self.started_from.unwrap_or(OWN_LOADER)), LOADER_KNOWS)
            && whole(&root, NEXT).as_deref() == Some(b"ok\n");
        works.then_some((text, cfg))
    }

    /// Whether an update or its undo still has a restart or a confirmation to come.
    fn update_under_way(&self, fs: &Fs) -> Result<bool, String> {
        let root = fs.root_dir();
        #[cfg(unix)]
        let moving = !self.system().at_rest();
        #[cfg(not(unix))]
        let moving = false;
        Ok(moving || self.paths.other_first().exists() || exists(&root, PENDING)? || exists(&root, ROLLED_BACK)?)
    }

    /// Writes over settings of one sector with another of the same size: a power cut leaves the one or the other.
    pub(crate) fn write_sector(&self, fs: &Fs, new: &str) -> Result<(), String> {
        let root = fs.root_dir();
        if new.len() != LEN || whole(&root, SETTINGS).map(|t| t.len()) != Some(LEN) {
            return Err("the start menu's settings are not one sector".into());
        }
        (self.before_write)();
        let mut f = root.open_file(SETTINGS).map_err(fe)?;
        f.seek(SeekFrom::Start(0)).map_err(fe)?;
        f.write_all(new.as_bytes()).map_err(fe)?;
        f.flush().map_err(fe)?;
        drop(f);
        self.esp.settle()?;
        let there = whole(&open_fs(self.esp)?.root_dir(), SETTINGS);
        (there.as_deref() == Some(new.as_bytes())).then_some(()).ok_or_else(|| "it did not read back correctly".into())
    }

    /// The installer's file is shorter than a sector. It trades places with one that is a sector long, by the entry.
    fn make_one_sector(&self) -> Result<(), String> {
        let fs = open_fs(self.esp)?;
        if self.update_under_way(&fs)? {
            return Ok(());
        }
        let Some((text, _)) = self.start_settings(&fs) else { return Ok(()) };
        if text.len() == LEN {
            return Ok(());
        }
        let new = startcfg::changed(&text, &[]).ok_or("the settings are too long for one sector")?;
        (self.before_write)();
        write_checked(&fs.root_dir(), new.as_bytes(), NEW)?;
        fs.unmount().map_err(fe)?;
        self.esp.settle()?;
        (self.before_write)();
        anathema_fat::Fat::open(self.esp.open()?)?.take_over(SETTINGS, NEW, &mut || self.esp.settle())?;
        let fs = open_fs(self.esp)?;
        (self.before_write)();
        remove_if(&fs.root_dir(), NEW)?;
        fs.unmount().map_err(fe)
    }

    fn set_request(&self, ask: Ask) -> Result<(), String> {
        const NOT_HERE: &str = "This PC can't change which system starts from macOS.";
        const NOT_SAVED: &str = "The choice could not be saved. Nothing was changed.";
        let said = |e: String| {
            self.log(&format!("start menu: {e}"));
            NOT_SAVED.to_string()
        };
        let fs = open_fs(self.esp).map_err(said)?;
        if self.update_under_way(&fs).map_err(said)? {
            return Err(BUSY.into());
        }
        drop(fs);
        self.make_one_sector().map_err(said)?;
        let fs = open_fs(self.esp).map_err(said)?;
        let (text, cfg) = self.start_settings(&fs).ok_or(NOT_HERE)?;
        let lines = match ask {
            // what the PC does already is nothing to ask for, and takes back what was asked before
            Ask::Always(c) => [("once", None), ("refused", None), ("want", (cfg.starts != Some(c)).then_some(c.word()))],
            Ask::Once => [("once", Some("other")), ("refused", None), ("want", cfg.want.map(Choice::word))],
        };
        let new = startcfg::changed(&text, &lines).ok_or(NOT_HERE)?;
        self.write_sector(&fs, &new).map_err(said)?;
        fs.unmount().map_err(|e| said(fe(e)))
    }

    /// A request of the app. It is answered in the published file.
    pub(crate) fn ask_start(&self, id: &str, ask: Option<Ask>) -> Outcome {
        let done = ask.ok_or_else(|| "That request was not understood.".to_string()).and_then(|a| self.set_request(a));
        self.log(&format!("start menu request: {}", done.as_ref().err().map_or("done", |e| e)));
        let message = done.as_ref().err().cloned().unwrap_or_default();
        self.publish_start(Some(json!({"id": id, "ok": done.is_ok(), "message": message})));
        Outcome::Done
    }

    /// `/Library/Anathema/Updates/start.json`. `answer`: to a request; without one the last stays.
    pub(crate) fn publish_start(&self, answer: Option<Value>) {
        if let Err(e) = self.make_one_sector() {
            self.log(&format!("start menu: {e}"));
        }
        let at = self.paths.start();
        let answer = answer.or_else(|| std::fs::read(&at).ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok()).map(|v| v["answer"].clone()));
        let found = open_fs(self.esp).ok().and_then(|fs| self.start_settings(&fs)).filter(|(t, _)| t.len() == LEN);
        let word = |c: Option<Choice>| c.map(Choice::word);
        let mut said = match &found {
            Some((_, c)) => json!({"available": true, "other": c.name, "starts": word(c.starts), "want": word(c.want), "once": c.once.is_some(), "refused": c.refused}),
            None => json!({"available": false}),
        };
        said["answer"] = answer.unwrap_or_default();
        said["at"] = json!(now_rfc3339());
        // a PC with nothing to say and nothing asked keeps no file
        if found.is_none() && said["answer"].is_null() && !at.exists() {
            return;
        }
        let written = serde_json::to_vec_pretty(&said).map_err(fe).and_then(|d| write_atomic(&at, &d, 0o644).map_err(fe));
        if let Err(e) = written {
            self.log(&format!("could not write start.json: {e}"));
        }
    }
}
