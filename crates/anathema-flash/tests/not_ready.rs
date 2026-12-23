//! A drive that is not ready for a while after its table was removed, as removable media can be on Windows. The drive is
//! memory, and the errors are the numbers Windows uses.

#[allow(dead_code)]
mod device;

use anathema_flash::disks::Disk;
use anathema_flash::event::{Event, Failure};
use anathema_flash::flow::{self, Env};
use anathema_flash::identity::Identity;
use anathema_flash::write::{Dest, Target};
use device::Files;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::sync::{Arc, Mutex};

const SIZE: u64 = 2 << 30;
/// what the drive holds here: the image is far smaller than the drive it says it is
const HELD: usize = 16 << 20;

#[derive(Default)]
struct Memory {
    data: Vec<u8>,
    at: usize,
    cleared: bool,
    /// reads, and writes, that answer "not ready" from the clearing on
    reads_refused: u32,
    writes_refused: u32,
    /// writes at this place and behind it answer "not ready", once
    refused_at: Option<usize>,
    /// once something was refused, the handle says another medium is in the drive
    changes: bool,
    refused: bool,
    /// writes that were taken
    writes: Vec<usize>,
}

#[derive(Clone)]
struct Stick(Arc<Mutex<Memory>>, Identity);

fn refusal(m: &mut Memory) -> io::Error {
    m.refused = true;
    io::Error::from_raw_os_error(21)
}

impl Read for Stick {
    fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
        let mut m = self.0.lock().unwrap();
        if m.cleared && m.reads_refused > 0 {
            m.reads_refused -= 1;
            return Err(refusal(&mut m));
        }
        let n = b.len().min(m.data.len() - m.at);
        b[..n].copy_from_slice(&m.data[m.at..m.at + n]);
        m.at += n;
        Ok(n)
    }
}

impl Write for Stick {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        let mut m = self.0.lock().unwrap();
        let at = m.at;
        if m.writes_refused > 0 {
            m.writes_refused -= 1;
            return Err(refusal(&mut m));
        }
        if m.refused_at.is_some_and(|x| at + b.len() > x) {
            m.refused_at = None;
            return Err(refusal(&mut m));
        }
        m.data[at..at + b.len()].copy_from_slice(b);
        m.at += b.len();
        m.writes.push(at);
        Ok(b.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Seek for Stick {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let SeekFrom::Start(at) = to else { panic!("only from the start") };
        self.0.lock().unwrap().at = at as usize;
        Ok(at)
    }
}

impl Target for Stick {
    fn identity(&self) -> Result<Identity, String> {
        let m = self.0.lock().unwrap();
        let mut is = self.1.clone();
        if m.changes && m.refused {
            is.attachment.push_str(".1");
        }
        Ok(is)
    }
    fn geometry(&self) -> io::Result<(u64, u64)> {
        Ok((SIZE, 512))
    }
    fn clear(&mut self) -> io::Result<()> {
        self.0.lock().unwrap().cleared = true;
        Ok(())
    }
    fn sync(&mut self) -> io::Result<()> {
        Ok(())
    }
    fn to_start(&mut self) -> io::Result<()> {
        self.0.lock().unwrap().at = 0;
        Ok(())
    }
}

impl Dest for Stick {
    fn is_device(&self) -> bool {
        true
    }
    fn name(&self) -> String {
        "stick".into()
    }
    fn open(&self, _len: u64) -> io::Result<Box<dyn Target>> {
        Ok(Box::new(self.clone()))
    }
}

struct Ran {
    result: Result<(), Failure>,
    log: String,
    writes: Vec<usize>,
    /// nothing was put on the drive
    untouched: bool,
}

fn run(memory: Memory) -> Ran {
    let dir = tempfile::tempdir().unwrap();
    let files = Files::in_dir(dir.path());
    let shared = Arc::new(Mutex::new(Memory { data: vec![0xA5; HELD], ..memory }));
    let disk = Disk { id: "sdb".into(), path: "/dev/sdb".into(), model: "Stick".into(), size: SIZE, sector: 512, bus: "usb".into(), removable: true, serial: "AAA1".into(), attachment: "1".into(), ..Default::default() };
    let list = || Ok(vec![disk.clone()]);
    let dest = |d: &Disk| -> Box<dyn Dest> { Box::new(Stick(shared.clone(), d.identity())) };
    let env = Env { list: &list, release: &|_| Ok(()), dest: &dest, hold: &flow::hold_nothing };
    let (result, events) = files.write(&env, &disk, false, &mut |_| {});
    let log = events.iter().filter_map(|e| if let Event::Log(t) = e { Some(t.clone() + "\n") } else { None }).collect();
    let m = shared.lock().unwrap();
    Ran { result, log, writes: m.writes.clone(), untouched: m.data.iter().all(|b| *b == 0xA5) }
}

#[test]
fn a_drive_that_is_soon_ready_is_written() {
    // at the sector read after the clearing, and at the first write, also twice
    for (reads_refused, writes_refused) in [(2, 0), (0, 1), (1, 2)] {
        let r = run(Memory { reads_refused, writes_refused, ..Default::default() });
        assert_eq!(r.result, Ok(()), "{reads_refused} {writes_refused}: {}", r.log);
    }
}

#[test]
fn a_drive_that_stays_not_ready_is_told_without_calling_it_broken() {
    let r = run(Memory { writes_refused: u32::MAX, ..Default::default() });
    let f = r.result.unwrap_err();
    assert_eq!(f.code, "io");
    assert_eq!((f.text.as_str(), f.wrote), ("Your USB drive wasn't ready.", false));
    assert!(f.hint.starts_with("Nothing was written yet.") && f.hint.contains("another port of the PC (not through a hub)"), "{}", f.hint);
    assert!(f.details.contains("step: writing the image\nbyte: 0 (0x0)") && f.details.contains("os error 21"), "{}", f.details);
    assert!(r.log.contains("failed while writing the image, at byte 0 (0x0)"), "{}", r.log);
    assert!(r.untouched);
}

#[test]
fn another_medium_after_not_ready_is_refused() {
    for (reads_refused, writes_refused) in [(1, 0), (0, 1)] {
        let r = run(Memory { reads_refused, writes_refused, changes: true, ..Default::default() });
        assert_eq!(r.result.unwrap_err().code, "disk-changed", "{reads_refused} {writes_refused}");
        assert!(r.untouched, "{reads_refused} {writes_refused}");
    }
}

#[test]
fn a_dropout_later_on_is_not_written_over() {
    let r = run(Memory { refused_at: Some(5 << 20), ..Default::default() });
    let f = r.result.unwrap_err();
    assert_eq!((f.text.as_str(), f.wrote), ("Writing stopped before it finished.", true));
    assert!(f.hint.contains("will not start a PC") && f.details.contains("step: writing the image"), "{} {}", f.hint, f.details);
    assert!(r.log.contains(&format!("at byte {} (0x{:x})", 4 << 20, 4 << 20)), "{}", r.log);
    assert_eq!(r.writes, [0], "written on after the dropout");
}
