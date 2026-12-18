//! Raw /dev/disk devices only accept sector-aligned I/O, fatfs reads and writes at any offset.
//! `Aligned` bridges the two with read-modify-write on a one-sector cache.

use std::io::{self, Read, Seek, SeekFrom, Write};

pub const SECTOR: usize = 512;

/// Anything fatfs can sit on.
pub trait Dev: Read + Write + Seek {}
impl<T: Read + Write + Seek> Dev for T {}

pub struct Aligned<F: Read + Write + Seek> {
    inner: F,
    len: u64,
    pos: u64,
    cache: Box<[u8; SECTOR]>,
    cached: Option<u64>,
    dirty: bool,
    /// A failed write leaves the disk in an unknown state and fatfs drops some errors, so once one
    /// happens every later call fails too (the updater then reopens and restores).
    broken: Option<(io::ErrorKind, String)>,
}

impl<F: Read + Write + Seek> Aligned<F> {
    /// `len` is the device size in bytes (pass None to ask the device by seeking to its end).
    pub fn new(mut inner: F, len: Option<u64>) -> io::Result<Self> {
        let len = match len {
            Some(l) => l,
            None => inner.seek(SeekFrom::End(0))?,
        };
        Ok(Aligned { inner, len, pos: 0, cache: Box::new([0; SECTOR]), cached: None, dirty: false, broken: None })
    }

    fn check(&self) -> io::Result<()> {
        match &self.broken {
            Some((k, m)) => Err(io::Error::new(*k, format!("earlier write failed: {m}"))),
            None => Ok(()),
        }
    }

    fn raw_write(&mut self, at: u64, data: &[u8]) -> io::Result<()> {
        let r = self.inner.seek(SeekFrom::Start(at)).and_then(|_| self.inner.write_all(data));
        if let Err(e) = &r {
            self.broken = Some((e.kind(), e.to_string()));
        }
        r
    }

    fn flush_cache(&mut self) -> io::Result<()> {
        self.check()?;
        if self.dirty {
            if let Some(s) = self.cached {
                let sector = *self.cache;
                self.raw_write(s * SECTOR as u64, &sector)?;
            }
            self.dirty = false;
        }
        Ok(())
    }

    fn load(&mut self, sector: u64) -> io::Result<()> {
        if self.cached == Some(sector) {
            return Ok(());
        }
        self.flush_cache()?;
        self.cached = None;
        self.inner.seek(SeekFrom::Start(sector * SECTOR as u64))?;
        self.inner.read_exact(&mut self.cache[..])?;
        self.cached = Some(sector);
        Ok(())
    }
}

impl<F: Read + Write + Seek> Read for Aligned<F> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.check()?;
        if self.pos >= self.len || buf.is_empty() {
            return Ok(0);
        }
        let want = buf.len().min((self.len - self.pos) as usize);
        let off = (self.pos % SECTOR as u64) as usize;
        if off == 0 && want >= SECTOR {
            // bulk aligned read straight from the device
            self.flush_cache()?;
            let n = want / SECTOR * SECTOR;
            self.inner.seek(SeekFrom::Start(self.pos))?;
            self.inner.read_exact(&mut buf[..n])?;
            self.pos += n as u64;
            return Ok(n);
        }
        self.load(self.pos / SECTOR as u64)?;
        let n = want.min(SECTOR - off);
        buf[..n].copy_from_slice(&self.cache[off..off + n]);
        self.pos += n as u64;
        Ok(n)
    }
}

impl<F: Read + Write + Seek> Write for Aligned<F> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.check()?;
        if buf.is_empty() {
            return Ok(0);
        }
        if self.pos >= self.len {
            return Err(io::Error::new(io::ErrorKind::WriteZero, "write past the end of the device"));
        }
        let want = buf.len().min((self.len - self.pos) as usize);
        let off = (self.pos % SECTOR as u64) as usize;
        if off == 0 && want >= SECTOR {
            self.flush_cache()?;
            self.cached = None;
            let n = want / SECTOR * SECTOR;
            self.raw_write(self.pos, &buf[..n])?;
            self.pos += n as u64;
            return Ok(n);
        }
        let sector = self.pos / SECTOR as u64;
        let n = want.min(SECTOR - off);
        self.load(sector)?;
        self.cache[off..off + n].copy_from_slice(&buf[..n]);
        self.dirty = true;
        self.pos += n as u64;
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.flush_cache()?;
        self.inner.flush()
    }
}

impl<F: Read + Write + Seek> Seek for Aligned<F> {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let new = match to {
            SeekFrom::Start(p) => Some(p),
            SeekFrom::Current(d) => self.pos.checked_add_signed(d),
            SeekFrom::End(d) => self.len.checked_add_signed(d),
        };
        match new {
            Some(p) => {
                self.pos = p;
                Ok(p)
            }
            None => Err(io::Error::new(io::ErrorKind::InvalidInput, "seek before the start")),
        }
    }
}

impl<F: Read + Write + Seek> Drop for Aligned<F> {
    fn drop(&mut self) {
        let _ = self.flush_cache();
    }
}
