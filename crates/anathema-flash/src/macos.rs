//! The optional copy of macOS on the drive (`anathema-mediapack`): the parts of Apple's downloads the installer reads,
//! first gathered into a file in the cache, then put behind the image on the drive.
//!
//! Nothing counts before its SHA-256 matched the manifest built into this program: a block is checked before it goes
//! into the cache file, the whole file before the drive is touched, each block again before it is written and after it
//! is read back. The pack's head, without which the installer ignores it, and the partition table, without which it does
//! not find it, are written last: the table once, and until then the drive has none.

use crate::event::{Event, Failure, Sink};
use crate::platform;
use crate::texts;
use crate::write::{write_first, Target, Throttle, CHUNK};
use anathema_mediapack::{gpt, At, Block, Manifest, Pack, HEAD};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{channel, Sender};
use std::time::Duration;

/// The image size the advertised smallest drive leaves room for. The real image is smaller; the gate uses its length.
pub const IMAGE_ROOM: u64 = 512 << 20;
/// Bytes asked for in one request at most.
const REQUEST: u64 = 64 << 20;
const CONNECTIONS: usize = 4;
/// Attempts in a row that bring no good block before the download gives up.
const ATTEMPTS: u32 = 3;
/// Raw devices are read and written in whole units of this.
const UNIT: u64 = 4096;

/// The manifest this program was built with, when it was built with one.
pub fn manifest() -> Option<Manifest> {
    // debug builds only: the tests use small manifests of their own
    #[cfg(debug_assertions)]
    if let Some(p) = std::env::var_os("ANATHEMA_FLASH_TEST_MANIFEST").filter(|v| !v.is_empty()) {
        let text = fs::read_to_string(p).expect("ANATHEMA_FLASH_TEST_MANIFEST cannot be read");
        return Some(Manifest::parse(&text).expect("ANATHEMA_FLASH_TEST_MANIFEST is not a manifest"));
    }
    Manifest::embedded()
}

/// The smallest drive the copy is offered for.
pub fn smallest_drive(m: &Manifest) -> u64 {
    gpt::drive_len(IMAGE_ROOM, m.pack_len).max(crate::MIN_DRIVE_BYTES)
}

/// The `macos` event.
pub fn info(m: Option<&Manifest>) -> Event {
    match m {
        Some(m) => Event::Macos { available: true, build: m.build.clone(), download: m.download_len(), drive: smallest_drive(m) },
        None => Event::Macos { available: false, build: String::new(), download: 0, drive: 0 },
    }
}

pub fn unavailable() -> Failure {
    Failure::new("macos-unavailable", "This version cannot add a copy of macOS to the drive.", "Nothing was written. Leave the copy out.")
}

/// Another copy than the installer on the drive looks for would be downloaded and written for nothing.
pub fn check_fit(needs: &crate::download::Needs, m: &Manifest) -> Result<(), Failure> {
    if needs.takes_copy(&m.id) {
        return Ok(());
    }
    Err(texts::macos_other_copy())
}

pub fn pack_path(cache: &Path, m: &Manifest) -> PathBuf {
    cache.join(format!("macos-{}.pack", m.build))
}

// ---- the cache file ----

fn write_file_at(f: &File, data: &[u8], off: u64) -> io::Result<()> {
    #[cfg(unix)]
    return std::os::unix::fs::FileExt::write_all_at(f, data, off);
    #[cfg(windows)]
    {
        let mut done = 0;
        while done < data.len() {
            let n = std::os::windows::fs::FileExt::seek_write(f, &data[done..], off + done as u64)?;
            if n == 0 {
                return Err(io::ErrorKind::WriteZero.into());
            }
            done += n;
        }
        Ok(())
    }
}

fn holds(f: &File, b: &Block) -> io::Result<bool> {
    let mut data = vec![0u8; b.len as usize];
    match At::read_at(f, b.at, &mut data) {
        Ok(()) => Ok(b.is_right(&data)),
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => Ok(false),
        Err(e) => Err(e),
    }
}

/// Bytes of the file system the pack file does not take yet.
fn still_to_take(f: &File, pack_len: u64) -> io::Result<u64> {
    let m = f.metadata()?;
    // a file with holes takes less than its length
    #[cfg(unix)]
    let taken = std::os::unix::fs::MetadataExt::blocks(&m).saturating_mul(512);
    #[cfg(not(unix))]
    let taken = m.len();
    Ok(pack_len.saturating_sub(taken))
}

fn client() -> Result<reqwest::blocking::Client, String> {
    reqwest::blocking::Client::builder()
        .user_agent("anathema-flash")
        .connect_timeout(Duration::from_secs(20))
        // for each wait, not for the whole body: a connection that goes quiet is given up and asked again
        .timeout(Duration::from_secs(60))
        .build()
        .map_err(|e| format!("starting the download: {e}"))
}

/// Neighbouring blocks of one file, joined into requests of at most `REQUEST` bytes.
fn requests<'a>(blocks: &[&'a Block]) -> Vec<Vec<&'a Block>> {
    let mut out: Vec<Vec<&Block>> = Vec::new();
    let mut size = 0;
    for &b in blocks {
        match out.last_mut() {
            Some(run) if run.last().is_some_and(|p| p.file == b.file && p.offset + p.len as u64 == b.offset) && size + b.len as u64 <= REQUEST => run.push(b),
            _ => {
                out.push(vec![b]);
                size = 0;
            }
        }
        size += b.len as u64;
    }
    out
}

/// One request for the blocks of `run` from `*next` on. Every block that arrives right goes into the file and moves
/// `*next`; the first that does not ends the attempt.
fn attempt(c: &reqwest::blocking::Client, m: &Manifest, run: &[&Block], next: &mut usize, f: &File, stop: &AtomicBool, got: &Sender<u64>) -> Result<(), String> {
    let (from, last) = (run[*next], run[run.len() - 1]);
    let source = &m.files[from.file];
    let (start, end) = (from.offset, last.offset + last.len as u64 - 1);
    let mut r = c.get(&source.url).header("Range", format!("bytes={start}-{end}")).send().map_err(|e| format!("downloading {}: {e}", source.name))?;
    let status = r.status().as_u16();
    let range = r.headers().get("content-range").and_then(|v| v.to_str().ok()).unwrap_or_default().to_string();
    let ours = (status == 206 && range.starts_with(&format!("bytes {start}-"))) || (status == 200 && start == 0);
    if !ours {
        return Err(format!("downloading {}: the server answered {status} and not with the part asked for", source.name));
    }
    while *next < run.len() && !stop.load(Ordering::Relaxed) {
        let b = run[*next];
        let mut data = vec![0u8; b.len as usize];
        r.read_exact(&mut data).map_err(|e| format!("downloading {}: {e}", source.name))?;
        if !b.is_right(&data) {
            return Err(format!("downloading {}: what arrived is not what Apple published", source.name));
        }
        write_file_at(f, &data, b.at).map_err(|e| format!("saving the copy of macOS: {e}"))?;
        *next += 1;
        let _ = got.send(b.len as u64);
    }
    Ok(())
}

fn download(m: &Manifest, missing: &[&Block], f: &File, mut on_bytes: impl FnMut(u64)) -> Result<(), String> {
    let c = client()?;
    let runs = requests(missing);
    let (next_run, stop) = (AtomicUsize::new(0), AtomicBool::new(false));
    let (got, arrived) = channel();
    std::thread::scope(|s| {
        let workers: Vec<_> = (0..CONNECTIONS.min(runs.len()))
            .map(|_| {
                let (c, runs, next_run, stop, got) = (&c, &runs, &next_run, &stop, got.clone());
                s.spawn(move || -> Result<(), String> {
                    while !stop.load(Ordering::Relaxed) {
                        let Some(run) = runs.get(next_run.fetch_add(1, Ordering::Relaxed)) else { break };
                        let (mut next, mut failed) = (0, 0);
                        while next < run.len() && !stop.load(Ordering::Relaxed) {
                            let before = next;
                            if let Err(e) = attempt(c, m, run, &mut next, f, stop, &got) {
                                failed = if next > before { 1 } else { failed + 1 };
                                if failed >= ATTEMPTS {
                                    stop.store(true, Ordering::Relaxed);
                                    return Err(e);
                                }
                                std::thread::sleep(Duration::from_millis(300 * failed as u64));
                            }
                        }
                    }
                    Ok(())
                })
            })
            .collect();
        drop(got);
        // ends when every worker has
        for n in arrived {
            on_bytes(n);
        }
        let mut result = Ok(());
        for w in workers {
            result = result.and(w.join().unwrap_or_else(|_| Err("the download stopped unexpectedly".into())));
        }
        result
    })
}

/// Gathers the pack of `m` into `<cache>/macos-<build>.pack`, keeping what is already there and right.
pub fn fetch(m: &Manifest, cache: &Path, out: &mut dyn Sink) -> Result<PathBuf, Failure> {
    let path = pack_path(cache, m);
    let failed = |e: String| texts::macos_download().details(e);
    let disk = |e: io::Error| texts::macos_download().details(format!("saving the copy of macOS to {}: {e}", path.display()));
    fs::create_dir_all(cache).map_err(disk)?;
    let f = OpenOptions::new().read(true).write(true).create(true).truncate(false).open(&path).map_err(disk)?;
    let had = f.metadata().map_err(disk)?.len();
    let total = m.download_len();

    let mut missing: Vec<&Block> = Vec::new();
    let mut done = 0u64;
    if had == 0 {
        missing.extend(m.blocks.iter());
    } else {
        out.emit(Event::Step { id: "macos", title: "Checking the copy of macOS you already have".into() });
        let (mut checked, mut t) = (0u64, Throttle::new());
        for b in &m.blocks {
            if holds(&f, b).map_err(disk)? {
                done += b.len as u64;
            } else {
                missing.push(b);
            }
            checked += b.len as u64;
            if t.due() || checked == total {
                out.emit(Event::Progress { done: checked, total, unit: "bytes" });
            }
        }
    }
    let mut head = vec![0u8; HEAD];
    let finished = At::read_at(&f, 0, &mut head).is_ok() && head == m.head();
    if finished && missing.is_empty() && had == m.pack_len {
        return Ok(path);
    }

    let need = if missing.is_empty() { 0 } else { still_to_take(&f, m.pack_len).map_err(disk)? };
    let free = platform::free_space(cache).map_err(disk)?;
    if need > free {
        return Err(Failure::new(
            "macos-space",
            "There isn't enough free space to download macOS.",
            format!("Nothing was written to the USB drive. Free {:.1} GB on this computer and try again. What was downloaded is kept.", (need - free) as f64 / 1e9),
        )
        .details(format!("needs {:.1} GB more in {}, {:.1} GB is free", need as f64 / 1e9, cache.display(), free as f64 / 1e9)));
    }
    // from here until every block is there it is unfinished, and says so
    write_file_at(&f, &[0u8; HEAD], 0).map_err(disk)?;
    if had > m.pack_len {
        f.set_len(m.pack_len).map_err(disk)?;
    }
    platform::flush_to_media(&f).map_err(disk)?;

    if !missing.is_empty() {
        out.emit(Event::Step { id: "macos", title: format!("Downloading macOS {} from Apple", m.build) });
        out.emit(Event::Progress { done, total, unit: "bytes" });
        let mut t = Throttle::new();
        download(m, &missing, &f, |n| {
            done += n;
            if t.due() || done == total {
                out.emit(Event::Progress { done, total, unit: "bytes" });
            }
        })
        .map_err(failed)?;
    }
    f.set_len(m.pack_len).map_err(disk)?;
    platform::flush_to_media(&f).map_err(disk)?;
    write_file_at(&f, &m.head(), 0).map_err(disk)?;
    platform::flush_to_media(&f).map_err(disk)?;
    Ok(path)
}

// ---- the drive ----

/// The whole units around `len` bytes at `off`, cut at the end of the drive.
fn span(size: u64, off: u64, len: usize) -> io::Result<(u64, usize)> {
    let end = off.checked_add(len as u64).filter(|e| *e <= size).ok_or_else(|| io::Error::new(io::ErrorKind::UnexpectedEof, "past the end of the drive"))?;
    let start = off / UNIT * UNIT;
    Ok((start, (end.next_multiple_of(UNIT).min(size) - start) as usize))
}

fn read_units(d: &mut dyn Target, at: u64, buf: &mut [u8]) -> io::Result<()> {
    d.seek(SeekFrom::Start(at))?;
    buf.chunks_mut(CHUNK).try_for_each(|c| d.read_exact(c))
}

fn read_drive(d: &mut dyn Target, size: u64, off: u64, len: usize) -> io::Result<Vec<u8>> {
    let (start, n) = span(size, off, len)?;
    let mut buf = vec![0u8; n];
    read_units(d, start, &mut buf)?;
    buf.drain(..(off - start) as usize);
    buf.truncate(len);
    Ok(buf)
}

/// Writes `data` at `off` in whole units: what else is in the first and the last one is read and written back.
fn write_drive(d: &mut dyn Target, size: u64, off: u64, data: &[u8]) -> io::Result<()> {
    let (start, n) = span(size, off, data.len())?;
    let mut buf = vec![0u8; n];
    let skip = (off - start) as usize;
    let last = (n - 1) / UNIT as usize * UNIT as usize;
    let cut_front = skip != 0;
    let cut_back = skip + data.len() != n;
    if cut_front || (cut_back && last == 0) {
        read_units(d, start, &mut buf[..n.min(UNIT as usize)])?;
    }
    if cut_back && last != 0 {
        read_units(d, start + last as u64, &mut buf[last..])?;
    }
    buf[skip..skip + data.len()].copy_from_slice(data);
    d.seek(SeekFrom::Start(start))?;
    buf.chunks(CHUNK).try_for_each(|c| d.write_all(c))
}

/// Writes, forces it to the media and reads it back.
fn write_checked(d: &mut dyn Target, size: u64, off: u64, data: &[u8], what: &str) -> Result<(), String> {
    let say = |e: io::Error| format!("writing {what}: {e}");
    write_drive(d, size, off, data).map_err(say)?;
    d.flush().map_err(say)?;
    d.sync().map_err(say)?;
    d.to_start().map_err(say)?;
    if read_drive(d, size, off, data.len()).map_err(say)? != data {
        return Err(format!("{what} did not read back as written"));
    }
    Ok(())
}

/// A checked pack, ready to go on a drive.
pub struct PackCopy {
    pack: Pack<File>,
    /// the id of the new partition
    unique: [u8; 16],
}

impl PackCopy {
    /// Opens the pack at `path` and checks every block of it. Comes before the drive is touched.
    pub fn check(m: Manifest, path: &Path, out: &mut dyn Sink) -> Result<PackCopy, Failure> {
        let bad = |e: io::Error| texts::macos_copy_unusable().details(format!("{}: {e}", path.display()));
        out.emit(Event::Step { id: "verify-image", title: "Checking the copy of macOS".into() });
        let pack = Pack::open(File::open(path).map_err(bad)?, m).map_err(bad)?;
        let total = pack.manifest().download_len();
        let (mut done, mut t) = (0u64, Throttle::new());
        for b in &pack.manifest().blocks {
            pack.read(b).map_err(bad)?;
            done += b.len as u64;
            if t.due() || done == total {
                out.emit(Event::Progress { done, total, unit: "bytes" });
            }
        }
        let unique = platform::random_guid().map_err(|e| texts::macos_copy_unusable().details(format!("the system gave no random numbers: {e}")))?;
        Ok(PackCopy { pack, unique })
    }

    /// The smallest drive for an image of `image_len` bytes and this pack.
    pub fn drive_len(&self, image_len: u64) -> u64 {
        gpt::drive_len(image_len, self.pack.manifest().pack_len)
    }

    /// Puts the pack behind the image of `image_len` bytes that is on `d`, and then writes the partition table that
    /// names both. `installer` is the image's first part (its own table), taken from the image file and not from the
    /// drive; its place on the drive is still zeros, so nothing on this computer sees a table during the copy. Whatever
    /// fails, `installer` is written there, and the failure says whether that worked.
    pub(crate) fn add_to(&mut self, d: &mut dyn Target, device: bool, size: u64, image_len: u64, installer: &[u8], out: &mut dyn Sink) -> Result<(), Failure> {
        let Err(why) = self.copy_to(d, device, size, image_len, installer, out) else {
            out.emit(Event::Log("the drive carries a copy of macOS".into()));
            return Ok(());
        };
        Err(match write_first(d, device, installer, out) {
            Ok(()) => texts::macos_not_added().details(why),
            Err(again) => texts::macos_no_table().details(format!("{why}\nand the installer's partition table could not be written after it:\n{}", again.details)),
        })
    }

    fn copy_to(&mut self, d: &mut dyn Target, device: bool, size: u64, image_len: u64, installer: &[u8], out: &mut dyn Sink) -> Result<(), String> {
        let start = gpt::pack_start(image_len);
        self.blocks_to(d, size, start, out)?;

        out.emit(Event::Step { id: "table", title: "Adding the copy to the partition table".into() });
        let table = installer.len().min(gpt::FRONT);
        let (mut front, back) = gpt::with_pack(&installer[..table], size, start, self.pack.manifest().pack_len, self.unique)?;
        front.extend_from_slice(&installer[table..]);
        // the second copy first: the start is what makes the drive one with a table
        write_checked(d, size, size - gpt::BACK as u64, &back, "the partition table at the end of the drive")?;
        write_first(d, device, &front, out).map_err(|f| if f.details.is_empty() { f.text } else { f.details })
    }

    fn blocks_to(&mut self, d: &mut dyn Target, size: u64, start: u64, out: &mut dyn Sink) -> Result<(), String> {
        let m = self.pack.manifest();
        let total = m.download_len();
        let name = |b: &Block| format!("the block at {} of {}", b.offset, m.files[b.file].name);

        out.emit(Event::Step { id: "write-macos", title: format!("Adding macOS {} to the drive", m.build) });
        out.emit(Event::Progress { done: 0, total, unit: "bytes" });
        // a head left here by an earlier write must not outlive the blocks it spoke for
        write_drive(d, size, start, &[0u8; HEAD]).map_err(|e| format!("writing the copy: {e}"))?;
        let (mut done, mut t) = (0u64, Throttle::new());
        for b in &m.blocks {
            let data = self.pack.read(b).map_err(|e| format!("reading the copy: {e}"))?;
            write_drive(d, size, start + b.at, &data).map_err(|e| format!("writing {}: {e}", name(b)))?;
            done += b.len as u64;
            if t.due() || done == total {
                out.emit(Event::Progress { done, total, unit: "bytes" });
            }
        }
        d.flush().and_then(|()| d.sync()).map_err(|e| format!("flushing the drive: {e}"))?;

        out.emit(Event::Step { id: "readback-macos", title: "Checking the copy of macOS".into() });
        d.to_start().map_err(|e| format!("going back to the start of the drive: {e}"))?;
        let (mut done, mut t) = (0u64, Throttle::new());
        for b in &m.blocks {
            let data = read_drive(d, size, start + b.at, b.len as usize).map_err(|e| format!("reading back {}: {e}", name(b)))?;
            if !b.is_right(&data) {
                return Err(format!("{} did not read back as written; it can be the stick, the USB port, or another program or Windows changing the drive", name(b)));
            }
            done += b.len as u64;
            if t.due() || done == total {
                out.emit(Event::Progress { done, total, unit: "bytes" });
            }
        }
        write_checked(d, size, start, &m.head(), "the head of the copy")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn block(file: usize, offset: u64, len: u32) -> Block {
        Block { file, offset, len, sha256: [0; 32], at: 0 }
    }

    #[test]
    fn neighbouring_blocks_share_a_request_of_at_most_64_mib() {
        const M: u32 = 1 << 20;
        let b = [
            block(0, 0, 30 * M),
            block(0, 30 << 20, 30 * M),
            // would make 70 MiB
            block(0, 60 << 20, 10 * M),
            // a gap before it
            block(0, 90 << 20, M),
            // another file, although the offset follows on
            block(1, 91 << 20, 64 * M),
            block(1, 155 << 20, 1),
        ];
        let runs = requests(&b.iter().collect::<Vec<_>>());
        let lens: Vec<(usize, u64)> = runs.iter().map(|r| (r.len(), r.iter().map(|b| b.len as u64).sum())).collect();
        assert_eq!(lens, [(2, 60 << 20), (1, 10 << 20), (1, 1 << 20), (1, 64 << 20), (1, 1)]);
    }

    #[test]
    fn units_are_cut_at_the_end_of_the_drive() {
        assert_eq!(span(10_000, 4097, 1).unwrap(), (4096, 4096));
        assert_eq!(span(10_752, 10_000, 752).unwrap(), (8192, 2560));
        assert!(span(10_752, 10_000, 753).is_err());
    }
}
