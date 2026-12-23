//! Image to drive, then drive back to image. The image is hashed before the first byte is written (the caller names
//! the digest it must have), hashed again while it is written, and then read back from the drive and compared. Only if
//! all three agree is the drive reported as written.
//!
//! The image's first part, up to its first partition and so with its partition table, goes last: zeros until everything
//! behind it was read back, and with the copy of macOS until that is on the drive and read back too. Windows sees a new
//! table while a drive is being written and changes the drive under the writer (it moves the second table to the drive's
//! end and says so in the first header).

use crate::disks::Disk;
use crate::event::{Event, Failure, Sink};
use crate::identity::Identity;
use crate::macos;
use crate::platform;
use crate::safety::Refusal;
use crate::texts;
use anathema_mediapack::gpt;
use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Bytes per write. A multiple of every sector size in use, which raw devices on Windows and macOS require.
pub const CHUNK: usize = 4 << 20;
/// Block devices take whole sectors; the last chunk of an image is padded to this.
pub const SECTOR: usize = 4096;
/// The read back compares, and reports, in blocks of this many bytes.
const BLOCK: u64 = 1 << 20;
/// How long a drive that says it is not ready is waited for.
const READY_WITHIN: Duration = Duration::from_secs(15);
/// How often the very first write is made again after "not ready".
const FIRST_WRITES: u32 = 3;

/// Windows' ERROR_NOT_READY, and ERROR_MEDIA_CHANGED, which a drive says once when it is back. No drive on another
/// system answers with these numbers.
pub(crate) fn not_ready(e: &io::Error) -> bool {
    matches!(e.raw_os_error(), Some(21 | 1110))
}

/// Is the open drive still the one to write? Asked again before a write is repeated.
pub type Check<'a> = dyn FnMut(&mut dyn Target, &mut dyn Sink) -> Result<(), Failure> + 'a;

/// A check that only waits for the drive: for a file, which is nobody else.
pub fn wait_only(w: &mut dyn Target, out: &mut dyn Sink) -> Result<(), Failure> {
    w.ready().map_err(|e| drive_failure(out, "waiting for the drive", "waiting before the write", 0, false, e))
}

/// An error of the drive at byte `at`, while `step`. Where it happened goes into the log and into Details.
pub(crate) fn drive_failure(out: &mut dyn Sink, what: &str, step: &str, at: u64, wrote: bool, e: io::Error) -> Failure {
    let busy = e.raw_os_error() == Some(16);
    let f = texts::drive(wrote, e.kind() == io::ErrorKind::PermissionDenied, busy, not_ready(&e));
    let details = format!("step: {step}\nbyte: {at} (0x{at:x})\n{what}: {e}");
    out.emit(Event::Log(format!("failed while {step}, at byte {at} (0x{at:x}): {e}")));
    f.details(details)
}

/// Where the image goes. Real drives and files implement it; tests add ones that damage what they are given.
pub trait Dest {
    fn is_device(&self) -> bool;
    fn name(&self) -> String;
    /// positioned at the start, big enough for `len` bytes
    fn open(&self, len: u64) -> io::Result<Box<dyn Target>>;
    /// `open` for a write with the copy of macOS, whose partition table goes to the very end: a file is made `len` bytes
    /// long and empty; a drive has the size it has.
    fn open_sized(&self, len: u64) -> io::Result<Box<dyn Target>> {
        self.open(len)
    }
}

/// An open drive. The check which drive it is, the write, the read back and the copy of macOS with its partition table
/// all go through this one handle: opening by name again could reach another drive.
pub trait Target: Read + Write + Seek {
    fn identity(&self) -> Result<Identity, String>;
    /// size and logical sector size, in bytes, as this handle says it
    fn geometry(&self) -> io::Result<(u64, u64)>;
    /// Removes what keeps the drive from being overwritten. Destroys data, so only after `identity` was compared.
    fn clear(&mut self) -> io::Result<()> {
        Ok(())
    }
    /// Waits until the open drive answers. Windows can call removable media "not ready" while it takes in that the
    /// partition table is gone.
    fn ready(&mut self) -> io::Result<()> {
        // from the heap: a drive refuses memory that is not aligned
        let mut sector = vec![0u8; SECTOR];
        let until = Instant::now() + READY_WITHIN;
        loop {
            match self.seek(SeekFrom::Start(0)).and_then(|_| self.read(&mut sector)) {
                Err(e) if not_ready(&e) && Instant::now() < until => std::thread::sleep(Duration::from_millis(500)),
                got => return got.and_then(|_| self.seek(SeekFrom::Start(0))).map(|_| ()),
            }
        }
    }
    /// forces what was written to the media
    fn sync(&mut self) -> io::Result<()>;
    /// back to the start, so that what is read next comes from the media and not from memory
    fn to_start(&mut self) -> io::Result<()>;
    /// once the image was written and read back, and after that whatever goes behind it
    fn finish(&mut self) {}
}

/// A drive of this computer.
pub struct Device {
    pub disk: Disk,
    /// on a Mac: the program that opens the drive with the person's password (`platform::AUTHOPEN`), for a writer that
    /// is not root. None: this process opens it itself.
    pub authopen: Option<PathBuf>,
}

impl Dest for Device {
    fn is_device(&self) -> bool {
        true
    }
    fn name(&self) -> String {
        self.disk.display_name()
    }
    fn open(&self, _len: u64) -> io::Result<Box<dyn Target>> {
        #[cfg(target_os = "macos")]
        let path = crate::identity::path_of(&self.disk.attachment).map_err(|e| io::Error::new(io::ErrorKind::NotFound, e))?;
        #[cfg(not(target_os = "macos"))]
        let path = &self.disk.path;
        #[cfg(target_os = "macos")]
        let f = match &self.authopen {
            Some(program) => platform::open_authorized(program, Path::new(&path))?,
            None => platform::open_for_write(Path::new(&path), true)?,
        };
        #[cfg(not(target_os = "macos"))]
        let f = platform::open_for_write(Path::new(&path), true)?;
        Ok(Box::new(OpenDevice {
            f,
            #[cfg(windows)]
            volumes: self.disk.volumes.clone(),
            #[cfg(windows)]
            held: Vec::new(),
        }))
    }
}

struct OpenDevice {
    f: File,
    #[cfg(windows)]
    volumes: Vec<String>,
    /// locked volumes, let go when the drive is closed
    #[cfg(windows)]
    held: Vec<File>,
}

impl Read for OpenDevice {
    fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
        self.f.read(b)
    }
}

impl Seek for OpenDevice {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        self.f.seek(to)
    }
}

impl Write for OpenDevice {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        self.f.write(b)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.f.flush()
    }
}

impl Target for OpenDevice {
    fn identity(&self) -> Result<Identity, String> {
        #[cfg(any(target_os = "linux", target_os = "macos", windows))]
        return crate::identity::of_handle(&self.f);
        #[allow(unreachable_code)]
        Err("this system does not say which drive it is".into())
    }
    fn geometry(&self) -> io::Result<(u64, u64)> {
        platform::geometry(&self.f)
    }
    #[cfg(windows)]
    fn clear(&mut self) -> io::Result<()> {
        self.held = platform::clear(&self.f, &self.volumes)?;
        Ok(())
    }
    fn sync(&mut self) -> io::Result<()> {
        platform::flush_to_media(&self.f)
    }
    fn to_start(&mut self) -> io::Result<()> {
        platform::drop_cache(&self.f, true);
        self.f.seek(SeekFrom::Start(0)).map(|_| ())
    }
    fn finish(&mut self) {
        platform::reread_table(&self.f);
    }
}

/// A plain file: making a copy of the image, and tests. It is not a drive, so `flow::write_disk` refuses it.
pub struct FileDest {
    pub path: PathBuf,
}

impl Dest for FileDest {
    fn is_device(&self) -> bool {
        false
    }
    fn name(&self) -> String {
        self.path.display().to_string()
    }
    fn open(&self, len: u64) -> io::Result<Box<dyn Target>> {
        let f = std::fs::OpenOptions::new().read(true).write(true).create(true).truncate(false).open(&self.path)?;
        if f.metadata()?.len() < len {
            f.set_len(len)?;
        }
        Ok(Box::new(f))
    }
    fn open_sized(&self, len: u64) -> io::Result<Box<dyn Target>> {
        // a plain file only: this empties it first
        if std::fs::metadata(&self.path).is_ok_and(|m| !m.is_file()) {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "it is not a plain file"));
        }
        let f = std::fs::OpenOptions::new().read(true).write(true).create(true).truncate(true).open(&self.path)?;
        f.set_len(len)?;
        Ok(Box::new(f))
    }
}

impl Target for File {
    fn identity(&self) -> Result<Identity, String> {
        Err("it is a file, not a drive".into())
    }
    fn geometry(&self) -> io::Result<(u64, u64)> {
        platform::geometry(self)
    }
    fn sync(&mut self) -> io::Result<()> {
        platform::flush_to_media(self)
    }
    fn to_start(&mut self) -> io::Result<()> {
        platform::drop_cache(self, false);
        self.seek(SeekFrom::Start(0)).map(|_| ())
    }
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

pub(crate) struct Throttle(Instant);

impl Throttle {
    pub(crate) fn new() -> Throttle {
        Throttle(Instant::now() - Duration::from_secs(1))
    }
    pub(crate) fn due(&mut self) -> bool {
        if self.0.elapsed() >= Duration::from_millis(200) {
            self.0 = Instant::now();
            true
        } else {
            false
        }
    }
}

/// An error reading the downloaded installer.
fn image_failure(what: &str, wrote: bool, e: io::Error) -> Failure {
    texts::installer_unreadable(wrote).details(format!("{what}: {e}"))
}

/// The SHA-256 of each [`BLOCK`] of the bytes from `at` on, cut at whole multiples of it.
struct Blocks {
    at: u64,
    h: Sha256,
    open: bool,
    sums: Vec<[u8; 32]>,
}

impl Blocks {
    fn from(at: u64) -> Blocks {
        Blocks { at, h: Sha256::new(), open: false, sums: Vec::new() }
    }

    fn add(&mut self, mut data: &[u8]) {
        while !data.is_empty() {
            let n = (BLOCK - self.at % BLOCK).min(data.len() as u64) as usize;
            self.h.update(&data[..n]);
            self.open = true;
            self.at += n as u64;
            data = &data[n..];
            if self.at % BLOCK == 0 {
                self.close();
            }
        }
    }

    fn close(&mut self) {
        if std::mem::take(&mut self.open) {
            self.sums.push(self.h.finalize_reset().into());
        }
    }

    fn finish(mut self) -> Vec<[u8; 32]> {
        self.close();
        self.sums
    }
}

/// How much of the image is written last: up to its first partition, from the table in `first`, the image's start. In
/// whole sectors, and 1 MiB for an image without a table.
fn head_len(first: &[u8]) -> usize {
    let number = |at: usize, n: usize| first.get(at..at.checked_add(n)?).map(|b| b.iter().rev().fold(0u64, |v, x| v << 8 | *x as u64));
    let partition = || {
        if first.get(512..520)? != b"EFI PART" {
            return None;
        }
        let entries = number(512 + 72, 8)?.checked_mul(512)?;
        let (count, size) = (number(512 + 80, 4)?.min(128), number(512 + 84, 4)?);
        (0..count)
            .filter_map(|i| {
                let e = usize::try_from(entries.checked_add(i.checked_mul(size)?)?).ok()?;
                first.get(e..e.checked_add(16)?)?.iter().any(|b| *b != 0).then(|| number(e + 32, 8))?
            })
            .min()?
            .checked_mul(512)
    };
    partition().unwrap_or(BLOCK).min(CHUNK as u64).max(gpt::FRONT as u64).next_multiple_of(SECTOR as u64) as usize
}

/// What `write_image` put on the drive, to compare with.
struct Written {
    /// the image's first part, held in memory: zeros on the drive until `verify` writes it
    head: Vec<u8>,
    /// the sums of everything behind it
    sums: Vec<[u8; 32]>,
}

/// A reader that hashes and counts what passes through it.
struct Tee<R> {
    inner: R,
    h: Sha256,
    n: u64,
}

impl<R: Read> Read for Tee<R> {
    fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
        let k = self.inner.read(b)?;
        self.h.update(&b[..k]);
        self.n += k as u64;
        Ok(k)
    }
}

pub fn is_zstd(path: &Path) -> bool {
    path.extension().is_some_and(|e| e == "zst")
}

/// The image as it goes on the drive: the file itself, or its zstd stream unpacked.
pub fn open_image(path: &Path) -> io::Result<Box<dyn Read>> {
    let f = File::open(path)?;
    if is_zstd(path) {
        let d = ruzstd::StreamingDecoder::new(io::BufReader::with_capacity(1 << 20, f)).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, format!("the image is not valid zstd: {e}")))?;
        Ok(Box::new(d))
    } else {
        Ok(Box::new(f))
    }
}

/// What a pass over the image file found.
#[derive(Debug, Clone, PartialEq)]
pub struct Scan {
    /// SHA-256 of the file (what the signed sums list)
    pub file_sha: String,
    /// length and SHA-256 of what goes on the drive (the same, for a raw image)
    pub raw_len: u64,
    pub raw_sha: String,
}

/// Reads the whole file once: hashes it, and when it is zstd also unpacks it to learn the length and hash of the
/// image inside. Nothing is written anywhere.
pub fn scan(image: &Path, mut on_progress: impl FnMut(u64, u64)) -> io::Result<Scan> {
    let file_len = image.metadata()?.len();
    let mut tee = Tee { inner: io::BufReader::with_capacity(1 << 20, File::open(image)?), h: Sha256::new(), n: 0 };
    let (raw_len, raw_sha) = if is_zstd(image) {
        let mut d = ruzstd::StreamingDecoder::new(&mut tee).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, format!("the image is not valid zstd: {e}")))?;
        let (mut h, mut n, mut buf) = (Sha256::new(), 0u64, vec![0u8; CHUNK]);
        let mut t = Throttle::new();
        loop {
            let k = d.read(&mut buf).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, format!("unpacking the image: {e}")))?;
            if k == 0 {
                break;
            }
            h.update(&buf[..k]);
            n += k as u64;
            if t.due() {
                on_progress(d.get_ref().n, file_len);
            }
        }
        drop(d);
        // whatever follows the frame still belongs to the file
        io::copy(&mut tee, &mut io::sink())?;
        (n, hex(&h.finalize()))
    } else {
        let mut t = Throttle::new();
        let mut buf = vec![0u8; CHUNK];
        loop {
            let k = tee.read(&mut buf)?;
            if k == 0 {
                break;
            }
            if t.due() {
                on_progress(tee.n, file_len);
            }
        }
        (tee.n, String::new())
    };
    let file_sha = hex(&tee.h.finalize());
    let raw_sha = if raw_sha.is_empty() { file_sha.clone() } else { raw_sha };
    on_progress(file_len, file_len);
    Ok(Scan { file_sha, raw_len, raw_sha })
}

/// Is the image file the one that was signed, and what is in it? `want_sha` is its SHA-256, the digest the signed sums
/// list. Takes minutes, so it comes before any drive is looked up.
pub fn check_image(image: &Path, want_sha: &str, out: &mut dyn Sink) -> Result<Scan, Failure> {
    out.emit(Event::Step { id: "verify-image", title: "Checking the installer".into() });
    let sc = {
        let out2 = &mut *out;
        scan(image, |done, total| out2.emit(Event::Progress { done, total, unit: "bytes" })).map_err(|e| image_failure("reading the image", false, e))?
    };
    if sc.file_sha != want_sha.to_ascii_lowercase() {
        return Err(texts::bad_installer("image-hash").details(format!("sha256 {}, expected {want_sha}", sc.file_sha)));
    }
    if sc.raw_len == 0 {
        return Err(texts::bad_installer("image").details("the image is empty"));
    }
    Ok(sc)
}

/// Opens `dest` with room for the image. Nothing is written yet.
pub fn open(sc: &Scan, dest: &dyn Dest) -> Result<Box<dyn Target>, Failure> {
    let room = if dest.is_device() { sc.raw_len.div_ceil(SECTOR as u64) * SECTOR as u64 } else { sc.raw_len };
    dest.open(room).map_err(|e| open_failure(dest, e))
}

/// `open` with room for the image and the copy of macOS.
pub fn open_for_copy(sc: &Scan, copy: &macos::PackCopy, dest: &dyn Dest) -> Result<Box<dyn Target>, Failure> {
    dest.open_sized(copy.drive_len(sc.raw_len)).map_err(|e| open_failure(dest, e))
}

fn open_failure(dest: &dyn Dest, e: io::Error) -> Failure {
    #[cfg(target_os = "macos")]
    if dest.is_device() {
        if let Some(why) = e.get_ref().and_then(|x| x.downcast_ref::<platform::NotAuthorized>()) {
            return Failure::new("admin", "The drive was not opened.", "Nothing was written. Try again and give your password when macOS asks.").details(why);
        }
        // EPERM, not EACCES: not missing rights but macOS's privacy control, which root does not get past either
        if e.raw_os_error() == Some(libc::EPERM) {
            return Failure::new(
                "privacy",
                "macOS did not let Anathema open the USB drive.",
                "Nothing was written. Open System Settings > Privacy & Security > Files and Folders and turn on Removable Volumes for Anathema, or turn on Anathema under Full Disk Access. Then quit Anathema and open it again. Or write the drive with the terminal app.",
            )
            .details(format!("opening {}: {e}", dest.name()));
        }
    }
    match e.kind() {
        // its own path is gone with it
        io::ErrorKind::NotFound if dest.is_device() => crate::flow::refuse(Refusal::Gone),
        _ => drive_failure(&mut |_| {}, &format!("opening {}", dest.name()), "opening the drive", 0, false, e),
    }
}

/// Can the open drive `w` take the copy of macOS? Asked of the handle, before anything on the drive is changed: the
/// table at the end of the drive needs its real size. `listed` is the size the drive was picked with. Returns the size.
pub fn room_for_copy(w: &dyn Target, sc: &Scan, copy: &macos::PackCopy, dest: &dyn Dest, listed: Option<u64>) -> Result<u64, Failure> {
    let need = copy.drive_len(sc.raw_len);
    let (size, sector) = w.geometry().map_err(|e| Failure::new("io", "Anathema couldn't tell how large the drive is.", "Nothing was written. Write it without the copy of macOS.").details(format!("asking {} for its size: {e}", dest.name())))?;
    if sector != 512 {
        return Err(crate::flow::refuse(Refusal::Sector(sector)));
    }
    if listed.is_some_and(|l| l != size) {
        return Err(crate::flow::refuse(Refusal::Changed));
    }
    if size < need {
        return Err(crate::flow::refuse(Refusal::TooSmall { need }));
    }
    Ok(size)
}

/// Checks `image` (raw, or `.zst`), writes it to `dest` and verifies it from there.
pub fn write_verified(image: &Path, want_sha: &str, dest: &dyn Dest, out: &mut dyn Sink) -> Result<(), Failure> {
    let sc = check_image(image, want_sha, out)?;
    let w = open(&sc, dest)?;
    write_open(image, &sc, dest, w, &mut wait_only, out)
}

/// Writes the checked image through the open handle `w` of `dest` and reads it back through the same one.
pub fn write_open(image: &Path, sc: &Scan, dest: &dyn Dest, mut w: Box<dyn Target>, check: &mut Check, out: &mut dyn Sink) -> Result<(), Failure> {
    let len = sc.raw_len;
    let written = write_image(image, sc, dest, w.as_mut(), check, out)?;
    out.emit(Event::Progress { done: len, total: len, unit: "bytes" });

    out.emit(Event::Step { id: "readback", title: "Checking what was written".into() });
    verify(image, w.as_mut(), sc, dest, &written, out)?;
    write_first(w.as_mut(), dest.is_device(), &written.head, out)?;
    out.emit(Event::Progress { done: len, total: len, unit: "bytes" });
    w.finish();
    out.emit(Event::Log(format!("{len} bytes written to {} and read back identical", dest.name())));
    Ok(())
}

/// `write_open` followed by the copy of macOS. One handle does everything: the image, its read back, the pack and last
/// the partition table. `size` is what `room_for_copy` said of that handle.
#[allow(clippy::too_many_arguments)]
pub fn write_open_with_copy(image: &Path, sc: &Scan, copy: &mut macos::PackCopy, dest: &dyn Dest, mut w: Box<dyn Target>, size: u64, check: &mut Check, out: &mut dyn Sink) -> Result<(), Failure> {
    let len = sc.raw_len;
    let written = write_image(image, sc, dest, w.as_mut(), check, out)?;
    out.emit(Event::Progress { done: len, total: len, unit: "bytes" });

    out.emit(Event::Step { id: "readback", title: "Checking what was written".into() });
    verify(image, w.as_mut(), sc, dest, &written, out)?;

    // the image's first part stays zeros through the copy: the table is written once, with the copy in it
    let added = copy.add_to(w.as_mut(), dest.is_device(), size, len, &written.head, out);
    if added.is_ok() {
        out.emit(Event::Log(format!("{len} bytes written to {} and read back identical", dest.name())));
    }
    // also after a failure: the installer may be on the drive. What `clear` holds is let go with `w`, after the table.
    w.finish();
    added
}

/// The image through `w`, up to the sync, with zeros where its first part goes.
fn write_image(image: &Path, sc: &Scan, dest: &dyn Dest, w: &mut dyn Target, check: &mut Check, out: &mut dyn Sink) -> Result<Written, Failure> {
    let len = sc.raw_len;
    out.emit(Event::Step { id: "write", title: format!("Writing to {}", dest.name()) });
    let mut src = open_image(image).map_err(|e| image_failure("opening the image", false, e))?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; CHUNK];
    let (mut written, mut t) = (0u64, Throttle::new());
    out.emit(Event::Progress { done: 0, total: len, unit: "bytes" });
    let (mut head, mut blocks) = (Vec::new(), Blocks::from(0));
    while written < len {
        let n = read_full(&mut src, &mut buf[..(len - written).min(CHUNK as u64) as usize]).map_err(|e| image_failure("reading the image", written > 0, e))?;
        if n == 0 {
            return Err(texts::installer_changed("image").details("the image got shorter"));
        }
        h.update(&buf[..n]);
        // the first chunk is whole unless the image ends in it
        let held = if written == 0 {
            head = buf[..head_len(&buf[..n]).min(n)].to_vec();
            blocks = Blocks::from(head.len() as u64);
            head.len()
        } else {
            0
        };
        blocks.add(&buf[held..n]);
        buf[..held].fill(0);
        let mut upto = n;
        if dest.is_device() && n % SECTOR != 0 {
            upto = n.div_ceil(SECTOR) * SECTOR;
            buf[n..upto].fill(0);
        }
        let mut tries = 1;
        while let Err(e) = w.write_all(&buf[..upto]) {
            // Only the first write is made again, from the start: nothing is on the drive yet that counts. Later a drive
            // that dropped out may have lost what it had taken, so the person starts over.
            if written != 0 || !not_ready(&e) || tries == FIRST_WRITES {
                // a drive that is not ready, or write protected, took nothing of the first write
                let wrote = written > 0 || !(not_ready(&e) || e.raw_os_error() == Some(19));
                return Err(drive_failure(out, &format!("writing to {}", dest.name()), "writing the image", written, wrote, e));
            }
            tries += 1;
            out.emit(Event::Log(format!("the drive was not ready for the first write ({e}); waiting, then writing it again")));
            check(w, out)?;
            w.seek(SeekFrom::Start(0)).map_err(|e| drive_failure(out, "going back to the start", "writing the image", 0, false, e))?;
        }
        written += n as u64;
        if t.due() {
            out.emit(Event::Progress { done: written, total: len, unit: "bytes" });
        }
    }
    if hex(&h.finalize()) != sc.raw_sha {
        return Err(texts::installer_changed("image-changed"));
    }
    w.flush().map_err(|e| drive_failure(out, "finishing the write", "finishing the write", len, true, e))?;
    w.sync().map_err(|e| drive_failure(out, "flushing the drive", "flushing the image", len, true, e))?;
    Ok(Written { head, sums: blocks.finish() })
}

/// `len` bytes at `at`, a multiple of [`SECTOR`], into the start of `buf`. A drive is read in whole sectors.
fn read_at(w: &mut dyn Target, device: bool, at: u64, len: usize, buf: &mut [u8]) -> io::Result<()> {
    w.seek(SeekFrom::Start(at))?;
    let whole = if device { len.next_multiple_of(SECTOR) } else { len };
    w.read_exact(&mut buf[..whole]).map_err(|e| match e.kind() {
        io::ErrorKind::UnexpectedEof => io::Error::new(e.kind(), "the drive ended before the image did"),
        _ => e,
    })
}

/// The image read from the drive again, through the same handle, and compared: everything behind the first part.
fn verify(image: &Path, w: &mut dyn Target, sc: &Scan, dest: &dyn Dest, written: &Written, out: &mut dyn Sink) -> Result<(), Failure> {
    let (len, device) = (sc.raw_len, dest.is_device());
    let head = written.head.as_slice();
    w.to_start().map_err(|e| drive_failure(out, &format!("going back to the start of {}", dest.name()), "reading back the image", 0, true, e))?;

    let mut buf = vec![0u8; CHUNK];
    let start = head.len() as u64;
    let (mut done, mut blocks, mut t) = (start, Blocks::from(start), Throttle::new());
    while done < len {
        // ends on a chunk of the drive, so every read starts on a whole sector
        let n = (CHUNK as u64 - done % CHUNK as u64).min(len - done) as usize;
        read_at(w, device, done, n, &mut buf).map_err(|e| drive_failure(out, &format!("reading back {}", dest.name()), "reading back the image", done, true, e))?;
        blocks.add(&buf[..n]);
        done += n as u64;
        if t.due() {
            out.emit(Event::Progress { done, total: len, unit: "bytes" });
        }
    }
    let back = blocks.finish();
    let wrong: Vec<usize> = (0..written.sums.len()).filter(|i| back.get(*i) != Some(&written.sums[*i])).collect();
    if let Some(&first) = wrong.first() {
        // the first of them again, next to the same part of the image
        let from = if first == 0 { start } else { (start / BLOCK + first as u64) * BLOCK };
        let n = ((from / BLOCK + 1) * BLOCK).min(len) - from;
        let mut want = vec![0u8; n as usize];
        let again = open_image(image).and_then(|mut src| {
            io::copy(&mut src.by_ref().take(from), &mut io::sink())?;
            src.read_exact(&mut want)
        });
        match again.and_then(|()| read_at(w, device, from, n as usize, &mut buf)) {
            Ok(()) => report(out, from, &want, &buf[..n as usize], wrong.len()),
            Err(e) => out.emit(Event::Log(format!("read back differs: {} blocks of 1 MiB, the first from byte {from}; it could not be looked at again: {e}", wrong.len()))),
        }
        return Err(differs());
    }
    Ok(())
}

/// Writes the first part of the drive, which holds its partition table, and reads it back: the last thing written.
pub(crate) fn write_first(w: &mut dyn Target, device: bool, head: &[u8], out: &mut dyn Sink) -> Result<(), Failure> {
    let padded = if device { head.len().next_multiple_of(SECTOR) } else { head.len() };
    let mut first = head.to_vec();
    first.resize(padded, 0);
    w.seek(SeekFrom::Start(0)).and_then(|_| w.write_all(&first)).map_err(|e| drive_failure(out, "writing the partition table", "writing the partition table", 0, true, e))?;
    w.flush().map_err(|e| drive_failure(out, "finishing the write", "writing the partition table", 0, true, e))?;
    w.sync().map_err(|e| drive_failure(out, "flushing the drive", "flushing the partition table", 0, true, e))?;
    w.to_start().map_err(|e| drive_failure(out, "going back to the start of the drive", "reading back the partition table", 0, true, e))?;
    let mut buf = vec![0u8; padded];
    read_at(w, device, 0, head.len(), &mut buf).map_err(|e| drive_failure(out, "reading back the partition table", "reading back the partition table", 0, true, e))?;
    let now = &buf[..head.len()];
    if now != head {
        if !w.geometry().is_ok_and(|(size, _)| only_table_moved(head, now, size)) {
            let wrong = head.chunks(BLOCK as usize).zip(now.chunks(BLOCK as usize)).filter(|(a, b)| a != b).count();
            report(out, 0, head, now, wrong);
            return Err(differs());
        }
        out.emit(Event::Log("the system moved the second partition table to the end of the drive; every other byte is as written".into()));
    }
    Ok(())
}

/// Is `now` the first part of the image as `wrote` has it, but for what Windows does to a partition table on a drive
/// larger than its image: the first header names the drive's last sector as the place of the second table, and what is
/// usable up to it. Both headers must carry their right checksum.
fn only_table_moved(wrote: &[u8], now: &[u8], size: u64) -> bool {
    if wrote.len() < 1024 || now.len() != wrote.len() || size % 512 != 0 {
        return false;
    }
    let (was, is) = (&wrote[512..1024], &now[512..1024]);
    let number = |h: &[u8], at: usize| u64::from_le_bytes(h[at..at + 8].try_into().unwrap());
    let sealed = |h: &[u8]| {
        let mut c = h[..92].to_vec();
        c[16..20].fill(0);
        &h[..8] == b"EFI PART" && h[12..16] == 92u32.to_le_bytes() && h[16..20] == gpt::crc32(&c).to_le_bytes()
    };
    // all but the header's checksum, the place of the second table and the last usable sector
    let others = |h: &[u8]| [&h[..16], &h[20..32], &h[40..48], &h[56..]].concat();
    let last = (size / 512).saturating_sub(1);
    wrote[..512] == now[..512]
        && wrote[1024..] == now[1024..]
        && others(was) == others(is)
        && sealed(was)
        && sealed(is)
        && number(is, 32) == last
        && number(is, 48) == last.saturating_sub(33)
}

/// Says in the log where `read` is not `wrote`, both from byte `base` of the drive, for a person to send on.
fn report(out: &mut dyn Sink, base: u64, wrote: &[u8], read: &[u8], blocks: usize) {
    let Some(i) = wrote.iter().zip(read).position(|(a, b)| a != b) else {
        out.emit(Event::Log(format!("read back differs: {blocks} blocks of 1 MiB; a second read of the first one, from byte {base}, is right")));
        return;
    };
    let at = base + i as u64;
    out.emit(Event::Log(format!("read back differs: first difference at byte {at} (0x{at:x}), {blocks} blocks of 1 MiB differ")));
    let from = (i & !15).saturating_sub(16);
    let show = |b: &[u8]| b[from..(from + 48).min(b.len())].iter().map(|x| format!("{x:02x}")).collect::<Vec<_>>().join(" ");
    out.emit(Event::Log(format!("written from byte {}: {}", base + from as u64, show(wrote))));
    out.emit(Event::Log(format!("read    from byte {}: {}", base + from as u64, show(read))));
}

fn differs() -> Failure {
    texts::check_failed()
}

fn read_full(r: &mut dyn Read, buf: &mut [u8]) -> io::Result<usize> {
    let mut n = 0;
    while n < buf.len() {
        let k = r.read(&mut buf[n..])?;
        if k == 0 {
            break;
        }
        n += k;
    }
    Ok(n)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_part_ends_where_the_first_partition_starts() {
        let mut d = vec![0u8; CHUNK];
        assert_eq!(head_len(&d), 1 << 20, "no table");
        assert_eq!(head_len(&[]), 1 << 20);
        d[512..520].copy_from_slice(b"EFI PART");
        for (at, v) in [(512 + 72, 2u64), (512 + 80, 128), (512 + 84, 128)] {
            d[at..at + 4].copy_from_slice(&(v as u32).to_le_bytes());
        }
        assert_eq!(head_len(&d), 1 << 20, "no partition");
        for (i, lba, want) in [(1, 4096u64, 2 << 20), (0, 2048, 1 << 20), (2, 34, 20480), (3, 1 << 40, 20480)] {
            let e = 1024 + i * 128;
            d[e] = 1;
            d[e + 32..e + 40].copy_from_slice(&lba.to_le_bytes());
            assert_eq!(head_len(&d), want, "entry {i} at {lba}");
        }
    }
}
