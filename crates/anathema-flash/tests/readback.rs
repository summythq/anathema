//! The read back against drives that are bad, and against what Windows does to a new partition table. The drive is
//! memory; the image is the small installer of the device tests, with a real table.

#[allow(dead_code)]
mod device;

use anathema_flash::event::{Collect, Event, Failure};
use anathema_flash::identity::Identity;
use anathema_flash::write::{self, Dest, Target};
use anathema_mediapack::gpt;
use device::Files;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::sync::{Arc, Mutex};

const MIB: usize = 1 << 20;
const SIZE: usize = 32 << 20;

/// What the drive, or something else on the computer, does that it should not.
#[derive(Clone, Default)]
struct Faults {
    /// these bytes are stored wrong, every time they are written
    bad: Vec<usize>,
    /// writes that start in here are called done and lost, the first one excepted when `late` is set
    lost: Option<std::ops::Range<usize>>,
    late: bool,
    /// what happens to the drive when it is synced and has a partition table
    windows: Option<fn(&mut [u8])>,
}

struct Memory {
    data: Vec<u8>,
    at: usize,
    faults: Faults,
    writes_at_zero: u32,
}

#[derive(Clone)]
struct Stick(Arc<Mutex<Memory>>);

impl Read for Stick {
    fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
        let mut m = self.0.lock().unwrap();
        assert!(m.at % 512 == 0 && b.len() % 512 == 0, "not whole sectors");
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
        assert!(at % 512 == 0 && b.len() % 512 == 0, "not whole sectors");
        if at == 0 {
            m.writes_at_zero += 1;
        }
        let lost = m.faults.lost.as_ref().is_some_and(|r| r.contains(&at)) && !(m.faults.late && at == 0 && m.writes_at_zero == 1);
        if !lost {
            let mut c = b.to_vec();
            for i in m.faults.bad.iter().filter_map(|x| x.checked_sub(at)).filter(|i| *i < b.len()) {
                c[i] ^= 4;
            }
            m.data[at..at + b.len()].copy_from_slice(&c);
        }
        m.at += b.len();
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
        Err("memory".into())
    }
    fn geometry(&self) -> io::Result<(u64, u64)> {
        Ok((SIZE as u64, 512))
    }
    fn sync(&mut self) -> io::Result<()> {
        let mut m = self.0.lock().unwrap();
        if let Some(f) = m.faults.windows.filter(|_| &m.data[512..520] == b"EFI PART") {
            f(&mut m.data);
        }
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
    drive: Vec<u8>,
    img: Vec<u8>,
}

fn run(faults: Faults) -> Ran {
    let dir = tempfile::tempdir().unwrap();
    let files = Files::in_dir(dir.path());
    // whatever was on the stick before, with a table of its own
    let mut data = vec![0xA5u8; SIZE];
    data[512..520].copy_from_slice(b"EFI PART");
    let stick = Stick(Arc::new(Mutex::new(Memory { data, at: 0, faults, writes_at_zero: 0 })));
    let mut sink = Collect::default();
    let result = write::write_verified(&files.image, &files.sha, &stick, &mut sink);
    let log = sink.0.lock().unwrap().iter().filter_map(|e| if let Event::Log(t) = e { Some(t.clone() + "\n") } else { None }).collect();
    let drive = stick.0.lock().unwrap().data.clone();
    Ran { result, log, drive, img: files.img }
}

#[test]
fn a_good_drive_gets_the_whole_image() {
    let r = run(Faults::default());
    r.result.unwrap();
    assert!(r.drive[..r.img.len()] == r.img[..]);
}

#[test]
fn a_bad_byte_anywhere_fails_and_the_log_says_where() {
    let len = (9 << 20) + 512;
    // the protective MBR, the header, the entries, the end of the first part, the partition, behind it, the last byte
    for at in [10, 512 + 40, 1024 + 33, MIB - 1, MIB, 5 * MIB + 3, 8 * MIB + 100, len - 1] {
        let r = run(Faults { bad: vec![at], ..Faults::default() });
        let f = r.result.unwrap_err();
        assert_eq!(f.code, "readback", "byte {at}");
        assert!(!f.text.contains("failing") && !f.hint.contains("failing"));
        assert!(r.log.contains(&format!("first difference at byte {at} (0x{at:x}), 1 blocks of 1 MiB differ")), "byte {at}: {}", r.log);
        assert!(r.log.contains("written from byte") && r.log.contains("read    from byte"), "{}", r.log);
        if at >= MIB {
            assert!(r.drive[..MIB].iter().all(|b| *b == 0), "byte {at}: a partition table was written over a bad drive");
        }
    }
    let r = run(Faults { bad: vec![2 * MIB, 3 * MIB + 1, 3 * MIB + 9, 7 * MIB], ..Faults::default() });
    assert!(r.log.contains(&format!("first difference at byte {} (0x{:x}), 3 blocks", 2 * MIB, 2 * MIB)), "{}", r.log);
}

#[test]
fn a_drive_that_loses_writes_fails() {
    // the middle, the end, everything, and only the first part when it is written at last
    for (lost, late) in [(4 * MIB..5 * MIB, false), (8 * MIB..SIZE, false), (0..SIZE, false), (0..1, true)] {
        let r = run(Faults { lost: Some(lost.clone()), late, ..Faults::default() });
        assert_eq!(r.result.unwrap_err().code, "readback", "{lost:?}, {late}");
    }
}

/// What Windows does on a drive larger than the image: the first header names the drive's end.
fn move_table(d: &mut [u8]) {
    let last = SIZE as u64 / 512 - 1;
    d[512 + 32..512 + 40].copy_from_slice(&last.to_le_bytes());
    d[512 + 48..512 + 56].copy_from_slice(&(last - 33).to_le_bytes());
    seal(d);
}

fn seal(d: &mut [u8]) {
    d[512 + 16..512 + 20].fill(0);
    let c = gpt::crc32(&d[512..512 + 92]);
    d[512 + 16..512 + 20].copy_from_slice(&c.to_le_bytes());
}

#[test]
fn a_table_windows_moved_to_the_end_of_the_drive_passes() {
    let r = run(Faults { windows: Some(move_table), ..Faults::default() });
    r.result.unwrap();
    assert!(r.log.contains("moved the second partition table"), "{}", r.log);
    assert!(r.drive[1024..r.img.len()] == r.img[1024..] && r.drive[..512] == r.img[..512]);
}

#[test]
fn any_other_change_to_the_first_part_fails() {
    let changes: [(&str, fn(&mut [u8])); 8] = [
        ("the MBR", |d| {
            move_table(d);
            d[446] ^= 1;
        }),
        ("an entry", |d| {
            move_table(d);
            d[1024 + 56] ^= 1;
        }),
        ("the partition's start", |d| {
            move_table(d);
            d[MIB - 1] ^= 1;
        }),
        ("another field of the header", |d| {
            move_table(d);
            d[512 + 56] ^= 1;
            seal(d);
        }),
        ("the header past its fields", |d| {
            move_table(d);
            d[512 + 200] ^= 1;
        }),
        ("a wrong checksum", |d| {
            move_table(d);
            d[512 + 16] ^= 1;
        }),
        ("not the last sector", |d| {
            move_table(d);
            d[512 + 32] ^= 1;
            seal(d);
        }),
        ("another last usable sector", |d| {
            move_table(d);
            d[512 + 48] ^= 1;
            seal(d);
        }),
    ];
    for (what, change) in changes {
        let r = run(Faults { windows: Some(change), ..Faults::default() });
        assert_eq!(r.result.unwrap_err().code, "readback", "{what}");
    }
}
