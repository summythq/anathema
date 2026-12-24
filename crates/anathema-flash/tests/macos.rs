//! The copy of macOS on the drive: downloaded from a local server, put behind a small installer image, on files and on a
//! drive kept in memory that can fail at any operation or be pulled out after any write.

use anathema_flash::disks::Disk;
use anathema_flash::event::{Collect, Event, Failure, Sink};
use anathema_flash::flow::{self, Env, Held, WriteRequest};
use anathema_flash::identity::{self, Identity};
use anathema_flash::macos;
use anathema_flash::safety::{self, Picked, Policy};
use anathema_flash::write::{Dest, Target};
use anathema_mediapack::{gpt, At, Manifest, Pack};
use sha2::{Digest, Sha256};
use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn noise(seed: u64, len: usize) -> Vec<u8> {
    let mut x = seed.wrapping_mul(0x9E3779B97F4A7C15) | 1;
    (0..len)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x >> 24) as u8
        })
        .collect()
}

// ---- the server ----

#[derive(Clone, Copy, PartialEq)]
enum Serve {
    Right,
    /// every answer has one byte changed
    Wrong,
    /// only the next answer has one byte changed
    WrongOnce,
    /// after this many body bytes in all, every connection is closed
    Cut(usize),
    /// after this many body bytes in all, every connection goes quiet
    Stall(usize),
}

struct Web {
    files: Vec<Vec<u8>>,
    mode: Serve,
    sent: usize,
    /// counts `mode` calls: a connection from before the last one no longer counts
    epoch: u32,
    /// (file, first byte, last byte) of every request
    asked: Vec<(usize, usize, usize)>,
}

struct Server {
    base: String,
    web: Arc<Mutex<Web>>,
}

impl Server {
    fn start(files: Vec<Vec<u8>>) -> Server {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", l.local_addr().unwrap());
        let web = Arc::new(Mutex::new(Web { files, mode: Serve::Right, sent: 0, epoch: 0, asked: Vec::new() }));
        let w = web.clone();
        std::thread::spawn(move || {
            for s in l.incoming().flatten() {
                let w = w.clone();
                let epoch = w.lock().unwrap().epoch;
                std::thread::spawn(move || answer(s, w, epoch));
            }
        });
        Server { base, web }
    }
    fn mode(&self, m: Serve) {
        let mut w = self.web.lock().unwrap();
        w.mode = m;
        w.epoch += 1;
        w.sent = 0;
        w.asked.clear();
    }
    fn asked(&self) -> Vec<(usize, usize, usize)> {
        let mut a = self.web.lock().unwrap().asked.clone();
        a.sort();
        a
    }
    fn sent(&self) -> usize {
        self.web.lock().unwrap().sent
    }
}

fn answer(mut s: TcpStream, web: Arc<Mutex<Web>>, epoch: u32) {
    let mut lines = BufReader::new(s.try_clone().unwrap()).lines();
    let Some(Ok(first)) = lines.next() else { return };
    let file: usize = first.split_whitespace().nth(1).and_then(|p| p.trim_start_matches("/f").parse().ok()).unwrap();
    let mut range = None;
    for l in lines.map_while(Result::ok) {
        if l.is_empty() {
            break;
        }
        if let Some(r) = l.to_ascii_lowercase().strip_prefix("range: bytes=") {
            let (a, b) = r.split_once('-').unwrap();
            range = Some((a.parse::<usize>().unwrap(), b.parse::<usize>().unwrap()));
        }
    }
    let (mut body, total, from, to, mode) = {
        let mut w = web.lock().unwrap();
        if w.epoch != epoch {
            return;
        }
        let total = w.files[file].len();
        let (from, to) = range.unwrap_or((0, total - 1));
        w.asked.push((file, from, to));
        let body = w.files[file][from..=to].to_vec();
        let mode = w.mode;
        if mode == Serve::WrongOnce {
            w.mode = Serve::Right;
        }
        (body, total, from, to, mode)
    };
    if matches!(mode, Serve::Wrong | Serve::WrongOnce) {
        let at = body.len() / 2;
        body[at] ^= 1;
    }
    let head = format!("HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes {from}-{to}/{total}\r\nConnection: close\r\n\r\n", body.len());
    if s.write_all(head.as_bytes()).is_err() {
        return;
    }
    for chunk in body.chunks(1000) {
        let n = {
            let mut w = web.lock().unwrap();
            if w.epoch != epoch {
                return;
            }
            let n = match mode {
                Serve::Cut(at) | Serve::Stall(at) => chunk.len().min(at.saturating_sub(w.sent)),
                _ => chunk.len(),
            };
            w.sent += n;
            n
        };
        if s.write_all(&chunk[..n]).is_err() {
            return;
        }
        if n < chunk.len() {
            if matches!(mode, Serve::Stall(_)) {
                let _ = s.flush();
                std::thread::sleep(std::time::Duration::from_secs(120));
            }
            return;
        }
    }
}

// ---- a manifest and an installer image ----

/// two files; blocks that touch, a gap, and lengths that are not whole units
const BLOCKS: [&[(usize, usize)]; 2] = [&[(0, 70_000), (70_000, 4096), (74_096, 90_001), (200_000, 4097)], &[(0, 1), (1, 130_000), (131_072, 65_536)]];

struct Fixture {
    server: Server,
    manifest: Manifest,
    text: String,
    files: Vec<Vec<u8>>,
}

fn fixture() -> Fixture {
    let files = vec![noise(1, 250_000), noise(2, 200_000)];
    let server = Server::start(files.clone());
    let mut text = "build 26C62\nproduct 001-1\n".to_string();
    for (i, (data, blocks)) in files.iter().zip(BLOCKS).enumerate() {
        text += &format!("file {} plain 4096 f{i} {}/f{i}\n", data.len(), server.base);
        for &(at, len) in blocks {
            text += &format!("block {at} {len} {}\n", hex(&Sha256::digest(&data[at..at + len])));
        }
    }
    let manifest = Manifest::parse(&text).unwrap();
    Fixture { server, manifest, text, files }
}

/// where the test image's one partition lies
const PARTITION: std::ops::Range<usize> = 64 << 10..192 << 10;

/// What tools/m27/gui/image/mkimage.py writes: one partition and both copies of the table.
fn installer_image() -> Vec<u8> {
    let len: usize = 256 << 10;
    let sectors = len as u64 / 512;
    let mut img = vec![0u8; len];
    img[PARTITION].copy_from_slice(&noise(3, PARTITION.len()));
    let mut entries = vec![0u8; 128 * 128];
    entries[..16].copy_from_slice(&[0x28, 0x73, 0x2A, 0xC1, 0x1F, 0xF8, 0xD2, 0x11, 0xBA, 0x4B, 0, 0xA0, 0xC9, 0x3E, 0xC9, 0x3B]);
    entries[16..32].fill(7);
    entries[32..40].copy_from_slice(&(PARTITION.start as u64 / 512).to_le_bytes());
    entries[40..48].copy_from_slice(&(PARTITION.end as u64 / 512 - 1).to_le_bytes());
    assert!(sectors > PARTITION.end as u64 / 512 + 33);
    let header = |at: u64, other: u64, first_entry: u64| {
        let mut h = vec![0u8; 512];
        h[..8].copy_from_slice(b"EFI PART");
        h[8..12].copy_from_slice(&0x10000u32.to_le_bytes());
        h[12..16].copy_from_slice(&92u32.to_le_bytes());
        for (o, v) in [(24, at), (32, other), (40, 34), (48, sectors - 34), (72, first_entry)] {
            h[o..o + 8].copy_from_slice(&u64::to_le_bytes(v));
        }
        h[80..84].copy_from_slice(&128u32.to_le_bytes());
        h[84..88].copy_from_slice(&128u32.to_le_bytes());
        h[88..92].copy_from_slice(&gpt::crc32(&entries).to_le_bytes());
        let c = gpt::crc32(&h[..92]);
        h[16..20].copy_from_slice(&c.to_le_bytes());
        h
    };
    img[450] = 0xEE;
    img[454..458].copy_from_slice(&1u32.to_le_bytes());
    img[458..462].copy_from_slice(&((sectors - 1) as u32).to_le_bytes());
    img[510..512].copy_from_slice(&[0x55, 0xAA]);
    img[512..1024].copy_from_slice(&header(1, sectors - 1, 2));
    img[1024..gpt::FRONT].copy_from_slice(&entries);
    img[len - gpt::BACK..len - 512].copy_from_slice(&entries);
    img[len - 512..].copy_from_slice(&header(sectors - 1, 1, sectors - 33));
    img
}

fn image_file(dir: &Path) -> (PathBuf, String, Vec<u8>) {
    let img = installer_image();
    let p = dir.join("image.img");
    fs::write(&p, &img).unwrap();
    (p, hex(&Sha256::digest(&img)), img)
}

/// What no write has touched: old data.
const OLD: u8 = 0xAA;

/// The contents of a drive (or of a file), keeping only the units something was written to.
#[derive(Clone)]
struct Sparse {
    size: u64,
    units: BTreeMap<u64, Box<[u8; 4096]>>,
}

impl Sparse {
    fn new(size: u64) -> Sparse {
        Sparse { size, units: BTreeMap::new() }
    }
    fn of(bytes: &[u8]) -> Sparse {
        let mut s = Sparse::new(bytes.len() as u64);
        s.put(0, bytes);
        s
    }
    fn get(&self, off: u64, len: usize) -> Vec<u8> {
        assert!(off + len as u64 <= self.size);
        let mut out = vec![OLD; len];
        let mut done = 0;
        while done < len {
            let at = off + done as u64;
            let skip = (at % 4096) as usize;
            let n = (4096 - skip).min(len - done);
            if let Some(u) = self.units.get(&(at / 4096)) {
                out[done..done + n].copy_from_slice(&u[skip..skip + n]);
            }
            done += n;
        }
        out
    }
    fn put(&mut self, off: u64, data: &[u8]) {
        assert!(off + data.len() as u64 <= self.size, "written past the end");
        let mut done = 0;
        while done < data.len() {
            let at = off + done as u64;
            let skip = (at % 4096) as usize;
            let n = (4096 - skip).min(data.len() - done);
            self.units.entry(at / 4096).or_insert_with(|| Box::new([OLD; 4096]))[skip..skip + n].copy_from_slice(&data[done..done + n]);
            done += n;
        }
    }
}

/// A header and its entries that add up, at sector `at`: the entries, or None.
fn table_at(d: &Sparse, at: u64) -> Option<Vec<u8>> {
    let h = d.get(at * 512, 512);
    let mut c = h[..92].to_vec();
    c[16..20].fill(0);
    if &h[..8] != b"EFI PART" || gpt::crc32(&c) != u32::from_le_bytes(h[16..20].try_into().unwrap()) || u64::from_le_bytes(h[24..32].try_into().unwrap()) != at {
        return None;
    }
    let e = d.get(u64::from_le_bytes(h[72..80].try_into().unwrap()) * 512, 128 * 128);
    (gpt::crc32(&e) == u32::from_le_bytes(h[88..92].try_into().unwrap())).then_some(e)
}

struct Part(Vec<u8>);

impl At for Part {
    fn read_at(&self, off: u64, buf: &mut [u8]) -> io::Result<()> {
        let s = self.0.get(off as usize..off as usize + buf.len()).ok_or(io::ErrorKind::UnexpectedEof)?;
        buf.copy_from_slice(s);
        Ok(())
    }
}

/// The pack on drive `d`, found and read the way the installer does it.
fn check_pack_on(d: &Sparse, f: &Fixture) {
    let (start, len) = gpt::find_pack(&d.get(0, gpt::FRONT)).expect("no pack partition");
    assert_eq!(len, f.manifest.pack_len);
    let pack = Pack::open(Part(d.get(start, len as usize)), f.manifest.clone()).unwrap();
    for b in &f.manifest.blocks {
        assert_eq!(pack.read(b).unwrap(), &f.files[b.file][b.offset as usize..][..b.len as usize]);
    }
}

/// Exactly the installer image at the start and no second partition: what a write without the copy leaves.
fn is_plain_installer(d: &Sparse, img: &[u8]) -> bool {
    d.get(0, img.len()) == img
}

fn fetch(f: &Fixture, cache: &Path) -> Result<PathBuf, Failure> {
    macos::fetch(&f.manifest, cache, &mut Collect::default())
}

fn finished(f: &Fixture, pack: &Path) -> bool {
    Pack::open(fs::File::open(pack).unwrap(), f.manifest.clone()).is_ok_and(|p| f.manifest.blocks.iter().all(|b| p.read(b).is_ok()))
}

fn steps(events: &[Event]) -> Vec<&str> {
    events.iter().filter_map(|e| if let Event::Step { id, .. } = e { Some(*id) } else { None }).collect()
}

// ---- downloading ----

#[test]
fn the_pack_is_downloaded_in_joined_ranges() {
    let f = fixture();
    let dir = tempfile::tempdir().unwrap();
    let mut sink = Collect::default();
    let p = macos::fetch(&f.manifest, dir.path(), &mut sink).unwrap();
    assert_eq!(p, dir.path().join("macos-26C62.pack"));
    assert!(finished(&f, &p));
    assert_eq!(fs::metadata(&p).unwrap().len(), f.manifest.pack_len);
    assert_eq!(f.server.asked(), [(0, 0, 164_096), (0, 200_000, 204_096), (1, 0, 130_000), (1, 131_072, 196_607)]);
    let ev = sink.0.lock().unwrap();
    assert_eq!(steps(&ev), ["macos"]);
    let total = f.manifest.download_len();
    assert!(ev.iter().any(|e| matches!(e, Event::Progress { done, total: t, .. } if *done == total && *t == total)));
    // a finished pack is checked again and nothing is asked for
    f.server.mode(Serve::Right);
    assert_eq!(fetch(&f, dir.path()).unwrap(), p);
    assert!(f.server.asked().is_empty());
}

#[test]
fn a_cut_download_resumes_with_what_is_missing() {
    for cut in [0, 500, 69_999, 70_000, 165_000, 363_730] {
        let f = fixture();
        let dir = tempfile::tempdir().unwrap();
        f.server.mode(Serve::Cut(cut));
        let e = fetch(&f, dir.path()).unwrap_err();
        assert_eq!(e.code, "macos-fetch", "cut at {cut}");
        let p = macos::pack_path(dir.path(), &f.manifest);
        assert!(!finished(&f, &p), "cut at {cut}");
        assert!(fs::read(&p).unwrap().iter().take(anathema_mediapack::HEAD).all(|b| *b == 0), "an unfinished pack has a head");
        // what is there and right
        let data = fs::read(&p).unwrap();
        let have: u64 = f.manifest.blocks.iter().filter(|b| data.get(b.at as usize..(b.at + b.len as u64) as usize).is_some_and(|d| b.is_right(d))).map(|b| b.len as u64).sum();
        f.server.mode(Serve::Right);
        fetch(&f, dir.path()).unwrap();
        assert!(finished(&f, &p));
        assert_eq!(f.server.sent() as u64, f.manifest.download_len() - have, "cut at {cut}: a good block was fetched again");
    }
}

#[test]
fn only_a_damaged_block_is_fetched_again() {
    let f = fixture();
    let dir = tempfile::tempdir().unwrap();
    let p = fetch(&f, dir.path()).unwrap();
    for (i, b) in f.manifest.blocks.iter().enumerate() {
        let mut data = fs::read(&p).unwrap();
        data[b.at as usize + b.len as usize / 2] ^= 0x10;
        fs::write(&p, data).unwrap();
        f.server.mode(Serve::Right);
        fetch(&f, dir.path()).unwrap();
        assert_eq!(f.server.asked(), [(b.file, b.offset as usize, b.offset as usize + b.len as usize - 1)], "block {i}");
        assert!(finished(&f, &p));
    }
    // a damaged head, a pack cut short and a longer file are all put right
    let good = fs::read(&p).unwrap();
    for bad in [[&[1u8; 4096][..], &good[4096..]].concat(), good[..good.len() - 100_000].to_vec(), [&good[..], &[5u8; 9000]].concat()] {
        fs::write(&p, bad).unwrap();
        fetch(&f, dir.path()).unwrap();
        assert_eq!(fs::read(&p).unwrap().len(), good.len());
        assert!(finished(&f, &p));
    }
}

#[test]
fn wrong_bytes_from_the_server_never_reach_the_file() {
    let f = fixture();
    let dir = tempfile::tempdir().unwrap();
    f.server.mode(Serve::Wrong);
    let e = fetch(&f, dir.path()).unwrap_err();
    assert!(e.details.contains("not what Apple published"), "{}", e.details);
    let p = macos::pack_path(dir.path(), &f.manifest);
    let data = fs::read(&p).unwrap();
    for b in &f.manifest.blocks {
        let there = data.get(b.at as usize..(b.at + b.len as u64) as usize);
        assert!(there.is_none_or(|d| b.is_right(d) || d.iter().all(|x| *x == 0)), "an unchecked block was saved");
    }
    assert!(data.iter().take(4096).all(|x| *x == 0));
    // one bad answer is asked again
    f.server.mode(Serve::WrongOnce);
    fetch(&f, dir.path()).unwrap();
    assert!(finished(&f, &p));
}

#[test]
fn too_little_room_is_said_before_anything_is_fetched() {
    let mut text = "build 26C62\nproduct 001-1\nfile 1000000000000000 plain 4096 f https://invalid.invalid/f\n".to_string();
    for i in 0..200_000u64 {
        text += &format!("block {} {} {}\n", i << 26, 1 << 26, "0".repeat(64));
    }
    let m = Manifest::parse(&text).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let e = macos::fetch(&m, dir.path(), &mut Collect::default()).unwrap_err();
    assert_eq!(e.code, "macos-space");
    assert!(e.details.contains("needs 13421.8 GB more"), "{}", e.details);
}

// ---- writing to a file ----

#[test]
fn a_file_gets_the_image_the_pack_and_the_table() {
    let f = fixture();
    let dir = tempfile::tempdir().unwrap();
    let pack = fetch(&f, &dir.path().join("cache")).unwrap();
    let (img_path, sha, img) = image_file(dir.path());
    let to = dir.path().join("drive.img");
    // whatever was in the file before goes
    fs::write(&to, vec![9u8; 30 << 20]).unwrap();
    let mut sink = Collect::default();
    flow::write_file_macos(&img_path, &sha, &to, f.manifest.clone(), &pack, &mut sink).unwrap();
    let d = fs::read(&to).unwrap();
    assert_eq!(d.len() as u64, gpt::drive_len(img.len() as u64, f.manifest.pack_len));
    let drive = Sparse::of(&d);
    check_pack_on(&drive, &f);
    assert_eq!(&d[gpt::FRONT..img.len()], &img[gpt::FRONT..], "the installer's partition is as it was");
    let sectors = d.len() as u64 / 512;
    let (front, back) = (table_at(&drive, 1).unwrap(), table_at(&drive, sectors - 1).unwrap());
    assert_eq!(front, back);
    assert_eq!(front[..128], img[1024..1152]);
    assert_eq!(gpt::find_pack(&d).unwrap().0, gpt::pack_start(img.len() as u64));
    let ev = sink.0.lock().unwrap();
    assert_eq!(steps(&ev), ["verify-image", "verify-image", "write", "readback", "write-macos", "readback-macos", "table"]);
    assert_eq!(ev.last(), Some(&Event::Done));
}

#[test]
fn a_damaged_pack_or_the_wrong_target_is_refused_before_the_file_is_touched() {
    let f = fixture();
    let dir = tempfile::tempdir().unwrap();
    let pack = fetch(&f, &dir.path().join("cache")).unwrap();
    let (img_path, sha, img) = image_file(dir.path());
    let to = dir.path().join("drive.img");
    let good = fs::read(&pack).unwrap();
    let mut flipped = good.clone();
    flipped[f.manifest.blocks[3].at as usize] ^= 1;
    for bad in [flipped, good[..5000].to_vec(), vec![0; good.len()]] {
        fs::write(&pack, bad).unwrap();
        let e = flow::write_file_macos(&img_path, &sha, &to, f.manifest.clone(), &pack, &mut Collect::default()).unwrap_err();
        assert_eq!(e.code, "macos-pack");
        assert!(!to.exists());
    }
    fs::write(&pack, &good).unwrap();
    for to in [&pack, &img_path] {
        assert!(flow::write_file_macos(&img_path, &sha, to, f.manifest.clone(), &pack, &mut Collect::default()).is_err());
    }
    assert_eq!((fs::read(&pack).unwrap(), fs::read(&img_path).unwrap()), (good, img));
}

// ---- a drive ----

#[derive(Clone, Copy, PartialEq, Debug)]
enum Fault {
    /// the operation fails and does nothing
    Fail,
    /// a write does its first half and fails
    Torn,
    /// a write or read succeeds with one bit wrong
    Flip,
}

struct Memory {
    data: Sparse,
    sector: u64,
    /// reads, writes and syncs so far
    ops: usize,
    /// this operation goes wrong
    fault: Option<(usize, Fault)>,
    /// and so does every one after it: the drive was pulled
    gone: bool,
    /// the drive as it could be found when pulled during each write, and after it
    pulled: Option<Vec<Sparse>>,
    /// how often it was cleared, and how many reads, writes and syncs there were when it was called done
    cleared: u32,
    finished_at: Option<usize>,
}

type Shared = Arc<Mutex<Memory>>;

/// (the drive, where in it, which drive it says it is)
struct Handle(Shared, u64, Identity);

impl Handle {
    /// What a raw device asks: whole units, the last one cut at the end of the drive.
    fn aligned(&self, m: &Memory, len: usize) {
        assert!(self.1.is_multiple_of(4096) && (len.is_multiple_of(4096) || self.1 + len as u64 == m.data.size), "not whole units: {len} bytes at {}", self.1);
    }
    fn fault(&self, m: &mut Memory) -> io::Result<Option<Fault>> {
        let n = m.ops;
        m.ops += 1;
        match m.fault {
            Some((at, what)) if at == n => Ok(Some(what)),
            Some((at, _)) if m.gone && n > at => Err(io::Error::other("the drive is gone")),
            _ => Ok(None),
        }
    }
}

impl Read for Handle {
    fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
        let mut m = self.0.lock().unwrap();
        self.aligned(&m, b.len());
        let fault = self.fault(&mut m)?;
        if fault.is_some_and(|f| f != Fault::Flip) {
            return Err(io::Error::other("read failed"));
        }
        let n = (b.len() as u64).min(m.data.size - self.1) as usize;
        b[..n].copy_from_slice(&m.data.get(self.1, n));
        if fault == Some(Fault::Flip) {
            b[n / 2] ^= 4;
        }
        self.1 += n as u64;
        Ok(n)
    }
}

impl Write for Handle {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        let mut m = self.0.lock().unwrap();
        self.aligned(&m, b.len());
        let at = self.1;
        match self.fault(&mut m)? {
            Some(Fault::Fail) => return Err(io::Error::other("write failed")),
            Some(Fault::Torn) => {
                m.data.put(at, &b[..b.len() / 2]);
                return Err(io::Error::other("write failed half way"));
            }
            Some(Fault::Flip) => {
                let mut bad = b.to_vec();
                bad[b.len() / 2] ^= 4;
                m.data.put(at, &bad);
            }
            None => {
                if m.pulled.is_some() {
                    // only some of its sectors arrived: the first ones, or the last ones. Every such split of a small
                    // write (the tables are), the middle of a large one
                    let sectors = b.len() / 512;
                    let splits: Vec<usize> = if sectors <= 48 { (1..sectors).collect() } else { vec![sectors / 2] };
                    for n in splits.into_iter().map(|n| n * 512) {
                        let (mut first, mut last) = (m.data.clone(), m.data.clone());
                        first.put(at, &b[..n]);
                        last.put(at + n as u64, &b[n..]);
                        m.pulled.as_mut().unwrap().extend([first, last]);
                    }
                }
                m.data.put(at, b);
                if m.pulled.is_some() {
                    let whole = m.data.clone();
                    m.pulled.as_mut().unwrap().push(whole);
                }
            }
        }
        self.1 += b.len() as u64;
        Ok(b.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Seek for Handle {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let SeekFrom::Start(at) = to else { panic!("only from the start") };
        self.1 = at;
        Ok(at)
    }
}

impl Target for Handle {
    fn identity(&self) -> Result<Identity, String> {
        Ok(self.2.clone())
    }
    fn geometry(&self) -> io::Result<(u64, u64)> {
        let m = self.0.lock().unwrap();
        Ok((m.data.size, m.sector))
    }
    fn clear(&mut self) -> io::Result<()> {
        self.0.lock().unwrap().cleared += 1;
        Ok(())
    }
    fn to_start(&mut self) -> io::Result<()> {
        self.1 = 0;
        Ok(())
    }
    fn finish(&mut self) {
        let mut m = self.0.lock().unwrap();
        m.finished_at = Some(m.ops);
    }
    fn sync(&mut self) -> io::Result<()> {
        let mut m = self.0.lock().unwrap();
        if self.fault(&mut m)?.is_some_and(|f| f != Fault::Flip) {
            return Err(io::Error::other("sync failed"));
        }
        Ok(())
    }
}

/// A drive of the computer. The one handle does everything: `opened` counts, and a second open fails the test.
struct Stick(Shared, Arc<Mutex<u32>>, Identity);

impl Dest for Stick {
    fn is_device(&self) -> bool {
        true
    }
    fn name(&self) -> String {
        "stick".into()
    }
    fn open(&self, _len: u64) -> io::Result<Box<dyn Target>> {
        let mut opened = self.1.lock().unwrap();
        *opened += 1;
        assert_eq!(*opened, 1, "opened a second time");
        Ok(Box::new(Handle(self.0.clone(), 0, self.2.clone())))
    }
}

/// 2 GB, and not a whole number of 4096-byte units.
const SIZE: u64 = 2_000_000_000 + 3 * 512;

fn drive() -> Shared {
    let mut data = Sparse::new(SIZE);
    data.put(512, b"EFI PART");
    Arc::new(Mutex::new(Memory { data, sector: 512, ops: 0, fault: None, gone: false, pulled: None, cleared: 0, finished_at: None }))
}

struct Rig {
    f: Fixture,
    dir: tempfile::TempDir,
    img: Vec<u8>,
    sha: String,
    pack: PathBuf,
}

fn rig() -> Rig {
    let f = fixture();
    let dir = tempfile::tempdir().unwrap();
    let pack = fetch(&f, &dir.path().join("cache")).unwrap();
    let (_, sha, img) = image_file(dir.path());
    Rig { f, dir, img, sha, pack }
}

struct Ran {
    result: Result<(), Failure>,
    /// reads, writes and syncs, and how many of them and of the snapshots came before the copy began
    ops: usize,
    image_ops: usize,
    image_snapshots: usize,
    opened: u32,
    released: u32,
    events: Vec<Event>,
}

struct Watch(Shared, Arc<Mutex<(Vec<Event>, usize, usize)>>);

impl Sink for Watch {
    fn emit(&mut self, e: Event) {
        let mut log = self.1.lock().unwrap();
        if matches!(&e, Event::Step { id: "write-macos", .. }) {
            let m = self.0.lock().unwrap();
            log.1 = m.ops;
            log.2 = m.pulled.as_ref().map_or(0, Vec::len);
        }
        log.0.push(e);
    }
}

/// The drive as the listing shows it.
fn stick(size: u64, sector: u64) -> Disk {
    Disk { id: "sdb".into(), path: "/dev/sdb".into(), model: "Stick".into(), size, sector, bus: "usb".into(), removable: true, serial: "AAA1".into(), attachment: "1".into(), ..Default::default() }
}

/// `write_disk_macos` to `mem`, which the listing shows with this size and sector size.
fn run(r: &Rig, mem: &Shared, size: u64, sector: u64) -> Ran {
    let disk = stick(size, sector);
    let released = Cell::new(0);
    let opened = Arc::new(Mutex::new(0));
    let list = || Ok(vec![disk.clone()]);
    let release = |_: &Disk| {
        released.set(released.get() + 1);
        Ok(())
    };
    let dest = |d: &Disk| -> Box<dyn Dest> { Box::new(Stick(mem.clone(), opened.clone(), d.identity())) };
    let log = Arc::new(Mutex::new((Vec::new(), usize::MAX, 0)));
    let mut sink = Watch(mem.clone(), log.clone());
    let req = WriteRequest { image: &r.dir.path().join("image.img"), sha256: &r.sha, picked: Picked::of(&disk), confirm: "Stick AAA1", policy: Policy::default() };
    let result = flow::write_disk_macos(&Env { list: &list, release: &release, dest: &dest, hold: &flow::hold_nothing }, &req, r.f.manifest.clone(), &r.pack, &mut sink);
    let (events, image_ops, image_snapshots) = log.lock().unwrap().clone();
    let opened = *opened.lock().unwrap();
    Ran { result, ops: mem.lock().unwrap().ops, image_ops, image_snapshots, opened, released: released.get(), events }
}

#[test]
fn a_drive_gets_everything_through_one_handle() {
    let r = rig();
    let mem = drive();
    let ran = run(&r, &mem, SIZE, 512);
    ran.result.unwrap();
    assert_eq!((ran.opened, ran.released), (1, 1));
    // cleared once, and the handle is called done (what it holds on Windows is let go with it) after the table
    let (cleared, finished_at) = mem.lock().map(|m| (m.cleared, m.finished_at)).unwrap();
    assert_eq!((cleared, finished_at), (1, Some(ran.ops)));
    assert_eq!(steps(&ran.events), ["verify-image", "verify-image", "disks", "unmount", "write", "readback", "write-macos", "readback-macos", "table"]);
    assert_eq!(ran.events.last(), Some(&Event::Done));
    let d = &mem.lock().unwrap().data;
    check_pack_on(d, &r.f);
    assert_eq!(d.get(gpt::FRONT as u64, r.img.len() - gpt::FRONT), &r.img[gpt::FRONT..]);
    let front = table_at(d, 1).unwrap();
    assert_eq!(table_at(d, SIZE / 512 - 1), Some(front));
}

#[test]
fn a_failure_after_the_image_leaves_a_plain_installer() {
    let r = rig();
    let clean = run(&r, &drive(), SIZE, 512);
    clean.result.unwrap();
    assert!(clean.image_ops < clean.ops && clean.ops - clean.image_ops > 30, "{} {}", clean.image_ops, clean.ops);
    let mut failed_at = BTreeSet::new();
    for gone in [false, true] {
        for fault in [Fault::Fail, Fault::Torn, Fault::Flip] {
            for at in clean.image_ops..clean.ops {
                let mem = drive();
                {
                    let mut m = mem.lock().unwrap();
                    (m.fault, m.gone) = (Some((at, fault)), gone);
                }
                let ran = run(&r, &mem, SIZE, 512);
                let d = &mem.lock().unwrap().data;
                let what = format!("{fault:?} at {at}, gone {gone}");
                match ran.result {
                    // harmless: a bit in a byte nobody needs, or a sync that was not one
                    Ok(()) => check_pack_on(d, &r.f),
                    // pulled: the installer's table cannot be written after the copy, and the program says so
                    Err(e) if gone => {
                        assert_eq!(e.code, "macos-table", "{what}: {}", e.text);
                        assert!(!e.text.contains("good installer") && e.text.contains("does not start"), "{what}: {}", e.text);
                    }
                    Err(e) => {
                        assert_eq!(e.code, "macos", "{what}: {}", e.text);
                        assert!(e.text.contains("still a good installer"), "{what}: {}", e.text);
                        assert!(is_plain_installer(d, &r.img), "{what}: {}", e.text);
                        assert!(!ran.events.iter().any(|e| matches!(e, Event::Done | Event::Next(_))), "{what}");
                        failed_at.insert(steps(&ran.events).last().unwrap().to_string());
                    }
                }
            }
        }
    }
    // the failures reached every step of the copy
    assert_eq!(failed_at.into_iter().collect::<Vec<_>>(), ["readback-macos", "table", "write-macos"]);
}

#[test]
fn a_bit_flipped_while_the_image_goes_on_stops_before_the_copy() {
    let r = rig();
    let clean = run(&r, &drive(), SIZE, 512);
    let mut caught = 0;
    for at in 0..clean.image_ops {
        let mem = drive();
        mem.lock().unwrap().fault = Some((at, Fault::Flip));
        let ran = run(&r, &mem, SIZE, 512);
        // harmless where the zeros that hold the first part's place were hit: it is written again
        let Err(e) = ran.result else { continue };
        assert_eq!(e.code, "readback", "at {at}: {}", e.text);
        assert_eq!(steps(&ran.events).last(), Some(&"readback"), "at {at}");
        assert_eq!(mem.lock().unwrap().data.get(gpt::pack_start(r.img.len() as u64), 4096), drive().lock().unwrap().data.get(gpt::pack_start(r.img.len() as u64), 4096), "at {at}");
        caught += 1;
    }
    assert!(caught >= 2, "{caught}");
}

#[test]
fn a_table_that_cannot_be_put_back_is_not_called_good() {
    let r = rig();
    let clean = run(&r, &drive(), SIZE, 512);
    let mut seen = 0;
    for at in clean.image_ops..clean.ops {
        let mem = drive();
        {
            let mut m = mem.lock().unwrap();
            (m.fault, m.gone) = (Some((at, Fault::Torn)), true);
        }
        let ran = run(&r, &mem, SIZE, 512);
        let Err(e) = ran.result else { continue };
        let d = &mem.lock().unwrap().data;
        // the start was half written and nothing can be written any more
        if d.get(0, gpt::FRONT) != r.img[..gpt::FRONT] {
            assert_eq!(e.code, "macos-table", "{}", e.text);
            assert!(!e.text.contains("good installer"), "{}", e.text);
            seen += 1;
        }
    }
    assert!(seen > 0);
}

/// Not an error that is reported, but power lost or the drive pulled. Until the copy is whole the drive has no table (it
/// does not start, and nothing on the computer that writes it sees one); a table found on it is always the final one.
#[test]
fn a_drive_pulled_out_during_the_copy_has_no_table_or_a_whole_one() {
    let r = rig();
    let mem = drive();
    mem.lock().unwrap().pulled = Some(Vec::new());
    let ran = run(&r, &mem, SIZE, 512);
    ran.result.unwrap();
    let snapshots = mem.lock().unwrap().pulled.take().unwrap();
    let start = gpt::pack_start(r.img.len() as u64);
    let (mut without, mut with) = (0, 0);
    for (i, d) in snapshots.iter().enumerate().skip(ran.image_snapshots) {
        let front = table_at(d, 1);
        match &front {
            None => without += 1,
            Some(_) => with += 1,
        }
        for entries in front.into_iter().chain(table_at(d, SIZE / 512 - 1)) {
            assert_eq!(entries[..128], r.img[1024..1152], "write {i}");
            assert_eq!(d.get(PARTITION.start as u64, PARTITION.len()), &r.img[PARTITION], "write {i}");
            assert!(entries[128..256].starts_with(&gpt::TYPE), "write {i}: the installer's own table during the copy");
            let pack = Pack::open(Part(d.get(start, r.f.manifest.pack_len as usize)), r.f.manifest.clone()).unwrap();
            assert!(r.f.manifest.blocks.iter().all(|b| pack.read(b).is_ok()), "write {i}");
        }
    }
    assert!(without > 10 && with > 0, "{without} {with}");
}

#[test]
fn a_drive_that_cannot_take_the_copy_is_refused_before_it_is_touched() {
    let r = rig();
    // another logical sector size, or none said
    for sector in [4096, 0] {
        let mem = drive();
        let ran = run(&r, &mem, SIZE, sector);
        let e = ran.result.unwrap_err();
        assert_eq!(e.code, "sector-size", "{}", e.text);
        assert_eq!((ran.released, ran.opened, ran.ops), (0, 0, 0));
    }
    // the handle says otherwise than the listing: nothing is written
    let mem = drive();
    mem.lock().unwrap().sector = 4096;
    let ran = run(&r, &mem, SIZE, 512);
    assert_eq!((ran.result.unwrap_err().code.as_str(), ran.ops, mem.lock().unwrap().cleared), ("sector-size", 0, 0));
    let mem = drive();
    let ran = run(&r, &mem, SIZE + 512, 512);
    assert_eq!((ran.result.unwrap_err().code.as_str(), ran.ops, mem.lock().unwrap().cleared), ("disk-changed", 0, 0));
    // a changed pack is found before anything is done with the drive
    let mut data = fs::read(&r.pack).unwrap();
    data[r.f.manifest.blocks[0].at as usize] ^= 1;
    fs::write(&r.pack, data).unwrap();
    let ran = run(&r, &drive(), SIZE, 512);
    assert_eq!((ran.result.unwrap_err().code.as_str(), ran.released, ran.opened, ran.ops), ("macos-pack", 0, 0, 0));
    assert_eq!(steps(&ran.events), ["verify-image", "verify-image"]);
}

/// A handle held on a drive: it answers only while nothing was pulled or plugged in.
struct Hold(Arc<Mutex<u32>>, u32);

impl Held for Hold {
    fn still_there(&self, _: &Disk) -> Result<(), String> {
        if *self.0.lock().unwrap() != self.1 {
            return Err("unplugged".into());
        }
        Ok(())
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Swap {
    Never,
    /// while the pack is checked, after the image was
    PackCheck,
    /// after the listing that the gate looked at, right before the drive is opened
    BeforeOpen,
}

struct OnCheck<F: FnMut()>(u32, F);

impl<F: FnMut() + Send> Sink for OnCheck<F> {
    fn emit(&mut self, e: Event) {
        // the second check is the pack's
        if matches!(e, Event::Step { id: "verify-image", .. }) {
            self.0 += 1;
            if self.0 == 2 {
                (self.1)();
            }
        }
    }
}

/// Windows can give a drive the same attachment as the one before it, so these all list as the drive that was picked:
/// only the handle held since before the image check tells. Another stick with the same serial number, another without
/// one, and the same stick plugged in again.
#[test]
fn a_swap_during_the_pack_check_or_before_the_open_writes_nothing() {
    let r = rig();
    for (serial, replugged) in [("SAME1", false), ("", false), ("AAA1", true)] {
        for when in [Swap::Never, Swap::PackCheck, Swap::BeforeOpen] {
            let first = drive();
            let other = if replugged { first.clone() } else { drive() };
            let disk = Disk { serial: serial.into(), ..stick(SIZE, 512) };
            let (plugged, plugs) = (Mutex::new(first.clone()), Arc::new(Mutex::new(0)));
            let swap = || {
                *plugged.lock().unwrap() = other.clone();
                *plugs.lock().unwrap() += 1;
            };
            let list = || Ok(vec![disk.clone()]);
            let hold = |_: &Disk| -> Result<Box<dyn Held>, String> { Ok(Box::new(Hold(plugs.clone(), *plugs.lock().unwrap()))) };
            let release = |_: &Disk| {
                if when == Swap::BeforeOpen {
                    swap();
                }
                Ok(())
            };
            let dest = |d: &Disk| -> Box<dyn Dest> { Box::new(Stick(plugged.lock().unwrap().clone(), Arc::new(Mutex::new(0)), d.identity())) };
            let mut sink = OnCheck(0, || {
                if when == Swap::PackCheck {
                    swap();
                }
            });
            let text = safety::confirm_text(std::slice::from_ref(&disk), &disk);
            let req = WriteRequest { image: &r.dir.path().join("image.img"), sha256: &r.sha, picked: Picked::of(&disk), confirm: &text, policy: Policy::default() };
            let result = flow::write_disk_macos(&Env { list: &list, release: &release, dest: &dest, hold: &hold }, &req, r.f.manifest.clone(), &r.pack, &mut sink);
            let what = format!("serial {serial:?}, replugged {replugged}, {when:?}");
            if when == Swap::Never {
                result.unwrap_or_else(|e| panic!("{what}: {}", e.text));
                check_pack_on(&first.lock().unwrap().data, &r.f);
                continue;
            }
            assert_eq!(result.unwrap_err().code, "disk-changed", "{what}");
            for m in [&first, &other] {
                let m = m.lock().unwrap();
                assert_eq!((m.ops, m.cleared), (0, 0), "{what}");
            }
        }
    }
}

// ---- the program ----

fn cli(envs: &[(&str, &Path)], args: &[&str]) -> (Option<i32>, Vec<serde_json::Value>) {
    let mut c = Command::new(env!("CARGO_BIN_EXE_anathema-flash"));
    c.args(args).envs(envs.iter().copied());
    let o = c.output().unwrap();
    let events = String::from_utf8(o.stdout).unwrap().lines().map(|l| serde_json::from_str(l).unwrap()).collect();
    (o.status.code(), events)
}

#[test]
fn a_build_without_a_manifest_offers_nothing() {
    if anathema_mediapack::Manifest::embedded().is_some() {
        return;
    }
    let (code, ev) = cli(&[], &["macos-info", "--json"]);
    assert_eq!((code, ev), (Some(0), vec![serde_json::json!({"event": "macos", "available": false, "build": "", "download": 0, "drive": 0})]));
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("cache");
    for args in [vec!["fetch", "--json", "--macos", "--cache", cache.to_str().unwrap()], vec!["write", "--json", "--image", "x", "--sha256", "0", "--to-file", "y", "--macos", "z"]] {
        let (code, ev) = cli(&[], &args);
        assert_eq!((code, ev.len(), ev[0]["code"].as_str()), (Some(1), 1, Some("macos-unavailable")));
    }
    assert!(!cache.exists());
}

/// info, a download killed in the middle, the download again, a file, and the test drive of the apps.
#[test]
fn the_program_downloads_and_writes() {
    let f = fixture();
    let dir = tempfile::tempdir().unwrap();
    let manifest = dir.path().join("macos.txt");
    fs::write(&manifest, &f.text).unwrap();
    let (rel, cache) = (dir.path().join("rel"), dir.path().join("cache"));
    let o = Command::new(env!("CARGO_BIN_EXE_anathema-flash")).args(["test-release", "--mb", "2", "--version", "0.0.1", "--out"]).arg(&rel).output().unwrap();
    let release: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    let key = PathBuf::from(release["test_key"].as_str().unwrap());
    let env: [(&str, &Path); 2] = [("ANATHEMA_FLASH_TEST_MANIFEST", &manifest), ("ANATHEMA_FLASH_TEST_KEY", &key)];

    let (code, ev) = cli(&env, &["macos-info", "--json"]);
    assert_eq!(code, Some(0));
    assert_eq!(ev, [serde_json::json!({"event": "macos", "available": true, "build": "26C62", "download": f.manifest.download_len(), "drive": 2_000_000_000u64})]);

    let fetch_args = ["fetch", "--json", "--macos", "--version", "0.0.1", "--base", rel.to_str().unwrap(), "--cache", cache.to_str().unwrap()];
    // killed while the server is quiet, with some blocks already saved
    f.server.mode(Serve::Stall(200_000));
    let mut child = Command::new(env!("CARGO_BIN_EXE_anathema-flash")).args(fetch_args).envs(env).stdout(Stdio::null()).spawn().unwrap();
    let began = Instant::now();
    while f.server.sent() < 200_000 {
        assert!(began.elapsed() < Duration::from_secs(30), "the download did not start");
        std::thread::sleep(Duration::from_millis(20));
    }
    std::thread::sleep(Duration::from_millis(500));
    child.kill().unwrap();
    child.wait().unwrap();
    let pack = cache.join("macos-26C62.pack");
    assert!(!finished(&f, &pack));

    f.server.mode(Serve::Right);
    let (code, ev) = cli(&env, &fetch_args);
    assert_eq!(code, Some(0), "{ev:?}");
    assert!(finished(&f, &pack));
    assert!((f.server.sent() as u64) < f.manifest.download_len(), "nothing was kept from the first try");
    let at = |name: &str| ev.iter().position(|e| e["event"] == name).unwrap();
    assert!(at("fetched") < at("macos-fetched"), "the image comes first");
    assert_eq!(ev.last().unwrap(), &serde_json::json!({"event": "macos-fetched", "path": pack.to_str().unwrap(), "bytes": f.manifest.pack_len}));

    let fetched = &ev[at("fetched")];
    let (image, sha) = (fetched["path"].as_str().unwrap(), fetched["sha256"].as_str().unwrap());
    let raw = release["raw_bytes"].as_u64().unwrap();
    let need = gpt::drive_len(raw, f.manifest.pack_len);
    // the test release's image has no partition table: the image is written, the copy is refused, the drive is plain
    let to = dir.path().join("drive.img");
    let (code, ev) = cli(&env, &["write", "--json", "--image", image, "--sha256", sha, "--to-file", to.to_str().unwrap(), "--macos", pack.to_str().unwrap()]);
    let last = ev.last().unwrap();
    assert_eq!((code, last["code"].as_str()), (Some(1), Some("macos")), "{last}");
    assert!(last["text"].as_str().unwrap().contains("still a good installer"));
    assert_eq!(fs::metadata(&to).unwrap().len(), need);

    // and one that has a table, to a file and to the test drive of the apps
    let (img, sha, bytes) = image_file(dir.path());
    let need = gpt::drive_len(bytes.len() as u64, f.manifest.pack_len);
    let fake = dir.path().join("fake-drive");
    let to_fake: [(&str, &Path); 2] = [env[0], ("ANATHEMA_FLASH_FAKE_DISK", &fake)];
    let common = ["write", "--json", "--image", img.to_str().unwrap(), "--sha256", &sha, "--macos", pack.to_str().unwrap()];
    let id = identity::token("TEST-FILE", "1");
    let disk = ["--disk", "testfile", "--model", "Test drive (file)", "--size", "16000000000", "--identity", &id, "--confirm", "Test drive (file) FILE"];
    for (envs, target, args) in [(&env, &to, vec!["--to-file", to.to_str().unwrap()]), (&to_fake, &fake, disk.to_vec())] {
        let (code, ev) = cli(envs, &[&common[..], &args[..]].concat());
        assert_eq!((code, ev.last().unwrap()["event"].as_str()), (Some(0), Some("done")), "{ev:?}");
        let ids: Vec<&str> = ev.iter().filter(|e| e["event"] == "step").map(|e| e["id"].as_str().unwrap()).collect();
        assert!(ids.ends_with(&["write", "readback", "write-macos", "readback-macos", "table"]), "{ids:?}");
        let data = fs::read(target).unwrap();
        assert_eq!(data.len() as u64, need);
        check_pack_on(&Sparse::of(&data), &f);
    }
}
