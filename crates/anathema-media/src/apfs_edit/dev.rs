//! Block device under the editor: an image file (or a byte range of one). Metadata blocks of a transaction are staged
//! in memory and reach the disk only in the commit order that keeps the previous checkpoint valid until the new
//! superblock is complete. File data is not staged: it goes straight to blocks that are free in the latest checkpoint
//! (nothing there points to them), and the commit flushes it before anything can name it.

use anyhow::{bail, ensure, Context, Result};
use std::collections::BTreeMap;
use std::fs::{File, OpenOptions};
use std::path::Path;

/// Test hook: make the commit stop as if the machine lost power.
#[derive(Clone, Copy, Debug, Default)]
pub struct Fault {
    /// Stop after this many block writes of the commit (counting from 0).
    pub after_writes: Option<usize>,
    /// The write that hits the limit is torn: only this byte range of the block (start, end) reaches the disk.
    pub torn: Option<(usize, usize)>,
}

pub struct Dev {
    file: File,
    pub base: u64,
    pub len: u64,
    pub bs: usize,
    writable: bool,
    staged: BTreeMap<u64, Vec<u8>>,
    pub fault: Fault,
    writes: usize,
}

#[cfg(unix)]
fn pread(f: &File, buf: &mut [u8], off: u64) -> std::io::Result<()> {
    std::os::unix::fs::FileExt::read_exact_at(f, buf, off)
}
#[cfg(unix)]
fn pwrite(f: &File, buf: &[u8], off: u64) -> std::io::Result<()> {
    std::os::unix::fs::FileExt::write_all_at(f, buf, off)
}
impl Dev {
    /// `len` = 0: up to the end of the file.
    pub fn open(path: &Path, base: u64, len: u64, writable: bool) -> Result<Self> {
        let file = OpenOptions::new().read(true).write(writable).open(path).with_context(|| format!("opening {}", path.display()))?;
        let flen = file.metadata()?.len();
        // block devices report 0 as their length; trust the caller's range then
        let len = if len != 0 { len } else { flen.checked_sub(base).context("offset is past the end of the image")? };
        Ok(Dev { file, base, len, bs: 4096, writable, staged: BTreeMap::new(), fault: Fault::default(), writes: 0 })
    }

    /// Whether writes reach the image (false for dry runs and rehearsals).
    pub fn writable(&self) -> bool {
        self.writable
    }

    /// Block writes so far (data and metadata).
    pub fn writes(&self) -> usize {
        self.writes
    }

    pub fn blocks(&self) -> u64 {
        self.len / self.bs as u64
    }

    pub fn read(&self, b: u64) -> Result<Vec<u8>> {
        if let Some(s) = self.staged.get(&b) {
            return Ok(s.clone());
        }
        let mut v = vec![0u8; self.bs];
        ensure!(b < self.blocks(), "block {b} is outside the container ({} blocks)", self.blocks());
        pread(&self.file, &mut v, self.base + b * self.bs as u64).with_context(|| format!("reading block {b}"))?;
        Ok(v)
    }

    pub fn read_n(&self, b: u64, n: usize) -> Result<Vec<u8>> {
        let mut v = Vec::with_capacity(n * self.bs);
        for i in 0..n as u64 {
            v.extend(self.read(b + i)?);
        }
        Ok(v)
    }

    /// Bytes of a file extent, straight from the disk (data blocks are never staged before they are read back).
    pub fn read_bytes(&self, b: u64, out: &mut [u8]) -> Result<()> {
        pread(&self.file, out, self.base + b * self.bs as u64).with_context(|| format!("reading at block {b}"))?;
        Ok(())
    }

    /// Buffer a block of the new transaction; nothing is written before `flush_staged`.
    pub fn stage(&mut self, b: u64, data: Vec<u8>) -> Result<()> {
        ensure!(data.len() % self.bs == 0, "internal: staged data is not whole blocks");
        ensure!(b + (data.len() / self.bs) as u64 <= self.blocks(), "internal: staged block {b} is outside the container");
        for (i, c) in data.chunks(self.bs).enumerate() {
            self.staged.insert(b + i as u64, c.to_vec());
        }
        Ok(())
    }

    pub fn staged_count(&self) -> usize {
        self.staged.len()
    }

    fn put(&mut self, b: u64, data: &[u8]) -> Result<()> {
        if !self.writable {
            bail!("internal: write to a read-only image");
        }
        if let Some(limit) = self.fault.after_writes {
            if self.writes >= limit {
                if let Some((from, to)) = self.fault.torn.filter(|_| self.writes == limit) {
                    let to = to.min(data.len());
                    pwrite(&self.file, &data[from.min(to)..to], self.base + b * self.bs as u64 + from as u64)?;
                }
                bail!("injected failure after {} block writes", self.writes);
            }
        }
        self.writes += 1;
        pwrite(&self.file, data, self.base + b * self.bs as u64).with_context(|| format!("writing block {b}"))?;
        Ok(())
    }

    pub fn write_now(&mut self, b: u64, data: &[u8]) -> Result<()> {
        for (i, c) in data.chunks(self.bs).enumerate() {
            self.put(b + i as u64, c)?;
        }
        Ok(())
    }

    /// Write file data (whole blocks) to its new place at once. Only for blocks the latest checkpoint has free.
    pub fn write_data(&mut self, b: u64, data: &[u8]) -> Result<()> {
        ensure!(data.len() % self.bs == 0, "internal: data is not whole blocks");
        ensure!(b + (data.len() / self.bs) as u64 <= self.blocks(), "internal: data block {b} is outside the container");
        if self.fault.after_writes.is_some() {
            return self.write_now(b, data);
        }
        ensure!(self.writable, "internal: write to a read-only image");
        pwrite(&self.file, data, self.base + b * self.bs as u64).with_context(|| format!("writing block {b}"))?;
        self.writes += data.len() / self.bs;
        Ok(())
    }

    pub fn flush_staged(&mut self) -> Result<()> {
        let staged = std::mem::take(&mut self.staged);
        for (b, d) in &staged {
            self.put(*b, d)?;
        }
        Ok(())
    }

    pub fn sync(&mut self) -> Result<()> {
        if self.writable {
            self.file.sync_data().context("syncing the image")?;
        }
        Ok(())
    }
}

/// Where the container starts inside an image: `IMAGE`, `IMAGE@BYTES` or `IMAGE@pN` (GPT partition N, 1-based).
/// Without a suffix: the container itself, or the only APFS partition of a GPT disk.
pub fn locate(spec: &str) -> Result<(std::path::PathBuf, u64, u64)> {
    let (path, sel) = match spec.rsplit_once('@') {
        Some((p, s)) if !s.is_empty() && (s.chars().all(|c| c.is_ascii_digit()) || (s.starts_with('p') && s[1..].chars().all(|c| c.is_ascii_digit()) && s.len() > 1)) => (p, Some(s)),
        _ => (spec, None),
    };
    let path = std::path::PathBuf::from(path);
    let f = File::open(&path).with_context(|| format!("opening {}", path.display()))?;
    let mut head = vec![0u8; 4096];
    let rd = |buf: &mut [u8], off: u64| pread(&f, buf, off);
    if let Some(s) = sel {
        if let Some(n) = s.strip_prefix('p') {
            let parts = gpt(&rd)?;
            let n: usize = n.parse()?;
            let (start, len, _) = *parts.iter().find(|p| p.2 & !APFS_FLAG == n).with_context(|| format!("no GPT partition {n}"))?;
            return Ok((path, start, len));
        }
        return Ok((path, s.parse()?, 0));
    }
    rd(&mut head, 0).context("reading the first block")?;
    if &head[32..36] == b"NXSB" {
        return Ok((path, 0, 0));
    }
    let apfs: Vec<_> = gpt(&rd)?.into_iter().filter(|p| p.2 & APFS_FLAG != 0).collect();
    match apfs.as_slice() {
        [(s, l, _)] => Ok((path, *s, *l)),
        [] => bail!("no APFS container at offset 0 and no APFS partition in a GPT"),
        _ => bail!("{} APFS partitions; pick one with IMAGE@pN", apfs.len()),
    }
}

const APFS_FLAG: usize = 1 << 40;
/// APFS partition type 7C3457EF-0000-11AA-AA11-00306543ECAC as stored on disk (mixed endian).
const APFS_GUID: [u8; 16] = [0xEF, 0x57, 0x34, 0x7C, 0x00, 0x00, 0xAA, 0x11, 0xAA, 0x11, 0x00, 0x30, 0x65, 0x43, 0xEC, 0xAC];

/// GPT partitions as (byte offset, byte length, number | APFS_FLAG); 512-byte sectors.
fn gpt(rd: &dyn Fn(&mut [u8], u64) -> std::io::Result<()>) -> Result<Vec<(u64, u64, usize)>> {
    let mut h = vec![0u8; 512];
    rd(&mut h, 512)?;
    ensure!(&h[..8] == b"EFI PART", "no GPT header at sector 1");
    let lba = u64::from_le_bytes(h[72..80].try_into()?);
    let n = u32::from_le_bytes(h[80..84].try_into()?) as usize;
    let esz = u32::from_le_bytes(h[84..88].try_into()?) as usize;
    ensure!(esz >= 128 && n <= 1024, "odd GPT entry table");
    let mut t = vec![0u8; n * esz];
    rd(&mut t, lba * 512)?;
    let mut out = vec![];
    for i in 0..n {
        let e = &t[i * esz..(i + 1) * esz];
        if e[..16].iter().all(|&b| b == 0) {
            continue;
        }
        let first = u64::from_le_bytes(e[32..40].try_into()?);
        let last = u64::from_le_bytes(e[40..48].try_into()?);
        let flag = if e[..16] == APFS_GUID { APFS_FLAG } else { 0 };
        out.push((first * 512, (last + 1 - first) * 512, (i + 1) | flag));
    }
    Ok(out)
}
