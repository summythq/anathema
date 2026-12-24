use super::{Mem, Opener};
use anathema_update::{blockdev::Dev, esp::EspOpener};
use anathema_xboot::update::{check, mend, take_back, Esp, Outcome};
use std::io::{Read, Seek, SeekFrom, Write};

/// As main.rs writes: the same length goes over what is there, all else is removed and created.
fn put<D: Read + Write + Seek>(fs: &fatfs::FileSystem<D>, p: &str, data: &[u8]) -> bool {
    let root = fs.root_dir();
    let len = root.open_file(p).ok().and_then(|mut f| f.seek(SeekFrom::End(0)).ok());
    if len.is_some_and(|l| l != data.len() as u64 || l == 0) && root.remove(p).is_err() {
        return false;
    }
    root.create_file(p).is_ok_and(|mut f| f.write_all(data).is_ok())
}

/// The loader's view of the test image.
pub struct Image(pub Mem);

impl Image {
    fn fs(&self) -> fatfs::FileSystem<Mem> {
        fatfs::FileSystem::new(self.0.clone(), fatfs::FsOptions::new()).unwrap()
    }
}

impl Esp for Image {
    fn read(&mut self, p: &str) -> Option<Vec<u8>> {
        let fs = self.fs();
        let mut f = fs.root_dir().open_file(p).ok()?;
        let mut out = Vec::new();
        f.read_to_end(&mut out).ok()?;
        Some(out)
    }
    fn exists(&mut self, p: &str) -> Option<bool> {
        Some(self.fs().root_dir().open_file(p).is_ok())
    }
    fn write(&mut self, p: &str, data: &[u8]) -> bool {
        let fs = self.fs();
        put(&fs, p, data)
    }
    fn remove(&mut self, p: &str) -> bool {
        self.fs().root_dir().remove(p).is_ok()
    }
    fn rename(&mut self, from: &str, to: &str) -> bool {
        let fs = self.fs();
        let root = fs.root_dir();
        root.rename(from, &root, to).is_ok()
    }
    fn disk(&mut self) -> Option<Box<dyn anathema_fat::Disk + '_>> {
        Some(Box::new(self.0.clone()))
    }
}

/// Written at a start, whatever happens to an update: `snapshot` leaves them out.
pub const LOGS: [&str; 2] = ["anathema/kernel-prev.log", "anathema/update.log"];

/// One start of the loader as far as the update goes, with what it does before a reset.
pub fn start(esp: &mut impl Esp) -> Outcome {
    let (mut log, mut again) = (String::new(), String::new());
    if mend(esp, &mut log) {
        assert!(!mend(esp, &mut again), "a reset at every start: {log}{again}");
    }
    let (mut note, mut log) = (String::new(), String::new());
    let o = check(esp, &mut note);
    // main.rs writes its logs between the two, by removing and creating them
    let mut rewrite = |p: &str, text: &str| assert!((esp.exists(p) == Some(false) || esp.remove(p)) && esp.write(p, text.as_bytes()), "{p}");
    rewrite(LOGS[0], "no kernel log from a previous run found in RAM\n");
    if !note.is_empty() {
        rewrite(LOGS[1], &note);
    }
    if o == Outcome::RolledBack {
        assert!(take_back(esp, &mut log), "{log}");
    }
    o
}

/// The same view with every write in the log of `Opener`. A call is on the drive when it returns, not before.
pub struct Firmware<'a>(pub &'a Opener);

impl Firmware<'_> {
    fn fs(&self) -> fatfs::FileSystem<Box<dyn Dev>> {
        fatfs::FileSystem::new(self.0.open().unwrap(), fatfs::FsOptions::new()).unwrap()
    }
    fn on_the_drive(&self, ok: bool) -> bool {
        self.0.settle().unwrap();
        ok
    }
}

impl Esp for Firmware<'_> {
    fn read(&mut self, p: &str) -> Option<Vec<u8>> {
        Image(self.0.mem.clone()).read(p)
    }
    fn exists(&mut self, p: &str) -> Option<bool> {
        Image(self.0.mem.clone()).exists(p)
    }
    fn write(&mut self, p: &str, data: &[u8]) -> bool {
        let fs = self.fs();
        let ok = put(&fs, p, data);
        fs.unmount().unwrap();
        self.on_the_drive(ok)
    }
    fn remove(&mut self, p: &str) -> bool {
        let fs = self.fs();
        let ok = fs.root_dir().remove(p).is_ok();
        fs.unmount().unwrap();
        self.on_the_drive(ok)
    }
    fn rename(&mut self, from: &str, to: &str) -> bool {
        let fs = self.fs();
        let ok = fs.root_dir().rename(from, &fs.root_dir(), to).is_ok();
        fs.unmount().unwrap();
        self.on_the_drive(ok)
    }
    fn disk(&mut self) -> Option<Box<dyn anathema_fat::Disk + '_>> {
        Some(Box::new(Settled(self.0)))
    }
}

struct Settled<'a>(&'a Opener);

impl anathema_fat::Disk for Settled<'_> {
    fn read(&mut self, at: u64, into: &mut [u8]) -> Result<(), String> {
        anathema_fat::Disk::read(&mut self.0.open()?, at, into)
    }
    fn write(&mut self, at: u64, from: &[u8]) -> Result<(), String> {
        anathema_fat::Disk::write(&mut self.0.open()?, at, from)?;
        self.0.settle()
    }
}
