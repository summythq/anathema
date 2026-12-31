//! What the driver manager changes on the boot partition: the two places for a collection with added drivers and their two
//! records (anathema-xboot's `added`). xkc.bin is only read. Every step leaves a partition the PC starts from: the
//! collection is written and read back before the record names it, and a record is one sector written over in place.

use anathema_media::hash::sha256;
use anathema_update::blockdev::Dev;
use anathema_update::esp::EspOpener;
use anathema_update::updater::{open_fs, remove_if, whole};
use anathema_xboot::added::{self, Record, KEPT, PLACES, RECORD_LEN, TRIAL};
use std::io::{Seek, SeekFrom, Write};

pub const USUAL: &str = "anathema/xkc.bin";
/// Left free for the loader's own notes.
const SPARE: u64 = 2 << 20;

#[derive(Debug, PartialEq, Eq)]
pub enum Fault {
    NoRoom { needed: u64, free: u64 },
    Other(String),
}

impl From<String> for Fault {
    fn from(s: String) -> Self {
        Fault::Other(s)
    }
}

/// Reading the free space makes the FAT library write it down: not on a partition nobody allowed us to change yet.
struct Untouched<'a>(&'a dyn EspOpener);
struct Unwritten(Box<dyn Dev>);
impl EspOpener for Untouched<'_> {
    fn open(&self) -> Result<Box<dyn Dev>, String> {
        Ok(Box::new(Unwritten(self.0.open()?)))
    }
}
impl std::io::Read for Unwritten {
    fn read(&mut self, b: &mut [u8]) -> std::io::Result<usize> {
        self.0.read(b)
    }
}
impl Seek for Unwritten {
    fn seek(&mut self, to: SeekFrom) -> std::io::Result<u64> {
        self.0.seek(to)
    }
}
impl Write for Unwritten {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.0.seek(SeekFrom::Current(b.len() as i64))?;
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

pub struct Boot<'a>(pub &'a dyn EspOpener);

fn text<E: std::fmt::Display>(e: E) -> String {
    e.to_string()
}

impl Boot<'_> {
    pub fn read(&self, path: &str) -> Result<Option<Vec<u8>>, String> {
        let fs = open_fs(self.0)?;
        let data = whole(&fs.root_dir(), path);
        Ok(data)
    }

    pub fn record(&self, path: &str) -> Result<Option<Record>, String> {
        Ok(self.read(path)?.and_then(|r| Record::parse(&r)))
    }

    /// Writes over the record in place. A new file starts switched off, so that its first use is one sector too.
    fn set_record(&self, path: &str, want: &str) -> Result<(), String> {
        debug_assert_eq!(want.len(), RECORD_LEN);
        if self.read(path)?.map(|r| r.len()) != Some(RECORD_LEN) {
            let fs = open_fs(self.0)?;
            {
                let root = fs.root_dir();
                remove_if(&root, path)?;
                let mut f = root.create_file(path).map_err(text)?;
                f.write_all(added::off().as_bytes()).map_err(text)?;
                f.flush().map_err(text)?;
            }
            fs.unmount().map_err(text)?;
            self.0.settle()?;
        }
        let fs = open_fs(self.0)?;
        {
            let root = fs.root_dir();
            let mut f = root.open_file(path).map_err(text)?;
            f.seek(SeekFrom::Start(0)).map_err(text)?;
            f.write_all(want.as_bytes()).map_err(text)?;
            f.flush().map_err(text)?;
        }
        fs.unmount().map_err(text)?;
        self.0.settle()?;
        if self.read(path)?.as_deref() != Some(want.as_bytes()) {
            return Err(format!("{path} did not read back correctly"));
        }
        Ok(())
    }

    pub fn off(&self, path: &str) -> Result<(), String> {
        match self.read(path)? {
            None => Ok(()),
            Some(r) if added::is_off(&r) => Ok(()),
            Some(_) => self.set_record(path, &added::off()),
        }
    }

    fn free_place(&self) -> Result<&'static str, String> {
        let kept = self.record(KEPT)?.map(|r| r.file);
        Ok(if kept.as_deref() == Some(PLACES[0]) { PLACES[1] } else { PLACES[0] })
    }

    /// Whether a collection of this size will find room in the free place, before anybody is asked for a password.
    pub fn room_for(&self, len: u64) -> Result<(), Fault> {
        let old = self.read(self.free_place()?)?.map_or(0, |d| d.len() as u64);
        let fs = open_fs(&Untouched(self.0))?;
        let s = fs.stats().map_err(text)?;
        let free = s.free_clusters() as u64 * s.cluster_size() as u64 + old;
        if free < len + SPARE { Err(Fault::NoRoom { needed: len + SPARE, free }) } else { Ok(()) }
    }

    /// Puts `xkc` into the free place and names it in `path`, with no start counted yet.
    pub fn put(&self, path: &str, xkc: &[u8], base: &str, names: &str) -> Result<(), Fault> {
        // what a power cut left half removed would share its space with the new file
        if let Err(e) = self.0.open().and_then(anathema_fat::Fat::open).and_then(|mut f| f.mend()) {
            return Err(Fault::Other(e));
        }
        // a waiting trial may point at the place that is written now
        self.off(TRIAL)?;
        let place = self.free_place()?;
        let fs = open_fs(self.0)?;
        let wrote = (|| {
            let root = fs.root_dir();
            remove_if(&root, place)?;
            let s = fs.stats().map_err(text)?;
            let free = s.free_clusters() as u64 * s.cluster_size() as u64;
            let needed = xkc.len() as u64 + SPARE;
            if free < needed {
                return Err(Fault::NoRoom { needed, free });
            }
            let mut f = root.create_file(place).map_err(text)?;
            f.write_all(xkc).map_err(text)?;
            f.flush().map_err(text)?;
            Ok(())
        })();
        fs.unmount().map_err(text)?;
        wrote?;
        self.0.settle()?;
        if self.read(place)?.as_deref() != Some(xkc) {
            return Err(Fault::Other(format!("{place} did not read back correctly")));
        }
        let r = Record { base: base.into(), file: place.into(), sha256: sha256(xkc), names: names.into(), tries: 0 };
        self.set_record(path, &r.text())?;
        Ok(())
    }

    /// The trial's collection becomes the kept one.
    pub fn keep_trial(&self) -> Result<Record, String> {
        let t = self.record(TRIAL)?.ok_or("the record of the trial is gone")?;
        let r = Record { tries: 0, ..t };
        self.set_record(KEPT, &r.text())?;
        self.off(TRIAL)?;
        self.tidy()?;
        Ok(r)
    }

    /// This start got to macOS: the next ones may fail again before the drivers are left out.
    pub fn good_start(&self) -> Result<(), String> {
        match self.record(KEPT)? {
            Some(r) if r.tries > 0 => self.set_record(KEPT, &Record { tries: 0, ..r }.text()),
            _ => Ok(()),
        }
    }

    /// Takes away collections no record names.
    pub fn tidy(&self) -> Result<(), String> {
        // a record that can't be read may name one of them: then nothing is taken away
        let used = [self.record(TRIAL)?, self.record(KEPT)?].map(|r| r.map(|r| r.file));
        let fs = open_fs(self.0)?;
        let r = PLACES.iter().filter(|p| !used.iter().any(|u| u.as_deref() == Some(**p))).try_for_each(|p| remove_if(&fs.root_dir(), p));
        fs.unmount().map_err(text)?;
        r?;
        self.0.settle()
    }
}
