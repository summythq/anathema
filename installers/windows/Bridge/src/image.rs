//! The core emits two GPT copies sized for the image file. A larger USB needs its
//! backup at the device's last LBA. Keep every partition's contents and LBAs intact.
use crate::emit;
use anyhow::{ensure, Context, Result};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;

pub const SECTOR: u64 = 512;
const TABLE: u64 = 32;
const PREFIX: u64 = TABLE + 2;
const SUFFIX: u64 = TABLE + 1;
const CHUNK: usize = 8 << 20;
const ESP: [u8; 16] = [
    0x28, 0x73, 0x2a, 0xc1, 0x1f, 0xf8, 0xd2, 0x11, 0xba, 0x4b, 0x00, 0xa0, 0xc9, 0x3e, 0xc9, 0x3b,
];
const APFS: [u8; 16] = [
    0xef, 0x57, 0x34, 0x7c, 0x00, 0x00, 0xaa, 0x11, 0xaa, 0x11, 0x00, 0x30, 0x65, 0x43, 0xec, 0xac,
];

fn u32_at(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap())
}
fn u64_at(bytes: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(bytes[at..at + 8].try_into().unwrap())
}
fn set32(bytes: &mut [u8], at: usize, x: u32) {
    bytes[at..at + 4].copy_from_slice(&x.to_le_bytes());
}
fn set64(bytes: &mut [u8], at: usize, x: u64) {
    bytes[at..at + 8].copy_from_slice(&x.to_le_bytes());
}
fn read_at(file: &mut (impl Read + Seek), at: u64, len: u64) -> Result<Vec<u8>> {
    let mut data = vec![0; len as usize];
    file.seek(SeekFrom::Start(at))?;
    file.read_exact(&mut data)?;
    Ok(data)
}
fn header_crc(h: &[u8]) -> u32 {
    let mut copy = h[..92].to_vec();
    set32(&mut copy, 16, 0);
    crc32fast::hash(&copy)
}

fn validate_header(h: &[u8], table: &[u8], last: u64, backup: bool) -> Result<()> {
    ensure!(
        &h[..8] == b"EFI PART" && u32_at(h, 8) == 0x10000 && u32_at(h, 12) == 92,
        "Invalid installer GPT header"
    );
    ensure!(
        u32_at(h, 16) == header_crc(h),
        "Damaged GPT header checksum"
    );
    let (current, other, entries) = if backup {
        (last, 1, last - TABLE)
    } else {
        (1, last, 2)
    };
    ensure!(
        u64_at(h, 24) == current
            && u64_at(h, 32) == other
            && u64_at(h, 40) == PREFIX
            && u64_at(h, 48) == last - SUFFIX
            && u64_at(h, 72) == entries
            && u32_at(h, 80) == 128
            && u32_at(h, 84) == 128,
        "The GPT does not match the installer size"
    );
    ensure!(
        u32_at(h, 88) == crc32fast::hash(table),
        "Damaged GPT partition entries"
    );
    Ok(())
}

fn validate_entries(table: &[u8], last: u64) -> Result<()> {
    let mut spans = Vec::new();
    let (mut esp, mut apfs) = (false, false);
    for e in table.as_chunks::<128>().0 {
        if e[..16] == [0; 16] {
            continue;
        }
        let (start, end) = (u64_at(e, 32), u64_at(e, 40));
        ensure!(
            start >= PREFIX && start <= end && end <= last - SUFFIX,
            "Partition outside image"
        );
        ensure!(
            spans.iter().all(|&(s, t)| end < s || start > t),
            "Overlapping partitions"
        );
        spans.push((start, end));
        esp |= e[..16] == ESP;
        apfs |= e[..16] == APFS;
    }
    ensure!(
        esp && apfs,
        "The installer needs both EFI and APFS partitions"
    );
    Ok(())
}

pub struct Layout {
    bytes: u64,
    target: u64,
    front: Vec<u8>,
    back: Vec<u8>,
}

impl Layout {
    pub fn inspect(source: &mut (impl Read + Seek), target: u64) -> Result<Self> {
        let bytes = source.seek(SeekFrom::End(0))?;
        ensure!(
            bytes >= (PREFIX + SUFFIX + 2) * SECTOR && bytes % SECTOR == 0,
            "Empty, incomplete or unaligned image"
        );
        ensure!(
            target >= bytes && target.is_multiple_of(SECTOR),
            "The image does not fit this USB drive"
        );
        let mut front = read_at(source, 0, PREFIX * SECTOR)?;
        let mut back = read_at(source, bytes - SUFFIX * SECTOR, SUFFIX * SECTOR)?;
        ensure!(
            front[510..512] == [0x55, 0xaa] && front[450] == 0xee && u32_at(&front, 454) == 1,
            "Missing protective MBR"
        );
        let last = bytes / SECTOR - 1;
        let (primary, entries) = front[512..].split_at_mut(512);
        let (other, backup) = back.split_at_mut((TABLE * SECTOR) as usize);
        validate_header(primary, entries, last, false)?;
        validate_header(backup, other, last, true)?;
        ensure!(
            entries == other && primary[56..72] == backup[56..72],
            "GPT copies disagree"
        );
        validate_entries(entries, last)?;
        let end = target / SECTOR - 1;
        set64(primary, 32, end);
        set64(backup, 24, end);
        set64(backup, 72, end - TABLE);
        for h in [primary, backup] {
            set64(h, 48, end - SUFFIX);
            let sum = header_crc(h);
            set32(h, 16, sum);
        }
        set32(&mut front, 458, end.min(u32::MAX as u64) as u32);
        Ok(Layout {
            bytes,
            target,
            front,
            back,
        })
    }

    // After the first byte the worker must see the write through, even if the UI exits.
    pub fn install(
        &self,
        source: &mut File,
        dest: &mut File,
        mut progress: impl FnMut(&str, u64, u64),
    ) -> Result<()> {
        let start = PREFIX * SECTOR;
        let end = self.bytes - SUFFIX * SECTOR;
        let tail = self.target - SUFFIX * SECTOR;
        let total = end - start;
        let mut buf = vec![0; CHUNK];
        let mut actual = vec![0; CHUNK];
        let put = |dst: &mut File, at: u64, data: &[u8]| -> Result<()> {
            dst.seek(SeekFrom::Start(at))?;
            dst.write_all(data)
                .with_context(|| format!("Write failed at byte {at}"))
        };
        progress("write", 0, total);
        put(dest, 0, &buf[..self.front.len()])?;
        put(dest, tail, &buf[..self.back.len()])?;
        if end != tail {
            put(dest, end, &buf[..self.back.len()])?;
        }
        dest.sync_all()?;
        source.seek(SeekFrom::Start(start))?;
        dest.seek(SeekFrom::Start(start))?;
        let mut done = 0;
        while done < total {
            let n = (total - done).min(CHUNK as u64) as usize;
            source.read_exact(&mut buf[..n])?;
            dest.write_all(&buf[..n])
                .with_context(|| format!("Write failed at byte {}", start + done))?;
            done += n as u64;
            progress("write", done, total);
        }
        dest.sync_all()?;
        // Keep the primary header invalid until both the payload and backup are durable.
        put(dest, tail, &self.back)?;
        put(dest, 1024, &self.front[1024..])?;
        put(dest, 0, &self.front[..512])?;
        put(dest, 512, &self.front[512..1024])?;
        dest.sync_all()?;
        progress("verify", 0, total);
        ensure!(
            read_at(dest, 0, self.front.len() as u64)? == self.front,
            "Primary GPT readback failed"
        );
        ensure!(
            read_at(dest, tail, self.back.len() as u64)? == self.back,
            "Backup GPT readback failed"
        );
        source.seek(SeekFrom::Start(start))?;
        dest.seek(SeekFrom::Start(start))?;
        let mut done = 0;
        while done < total {
            let n = (total - done).min(CHUNK as u64) as usize;
            source.read_exact(&mut buf[..n])?;
            dest.read_exact(&mut actual[..n])?;
            if let Some(i) = buf[..n].iter().zip(&actual[..n]).position(|(a, b)| a != b) {
                anyhow::bail!(
                    "USB verification failed at byte {}",
                    start + done + i as u64
                );
            }
            done += n as u64;
            progress("verify", done, total);
        }
        Ok(())
    }
}

pub fn hash_file(file: &mut File, mut progress: impl FnMut(u64, u64)) -> Result<String> {
    let len = file.metadata()?.len();
    file.rewind()?;
    let mut hash = Sha256::new();
    let mut buf = vec![0; CHUNK];
    let mut done = 0;
    while done < len {
        let n = (len - done).min(CHUNK as u64) as usize;
        file.read_exact(&mut buf[..n])?;
        hash.update(&buf[..n]);
        done += n as u64;
        progress(done, len);
    }
    Ok(format!("{:x}", hash.finalize()))
}

/// Checks the finished partial image, hashes it with progress and renames it to `target`.
/// Shared by the WSL and native bridges so both report the same events.
pub fn seal(partial: &Path, target: &Path) -> Result<()> {
    let mut file = File::open(partial).context("The core did not produce an image")?;
    let size = file.metadata()?.len();
    Layout::inspect(&mut file, size)?;
    emit(json!({"event":"step","id":"seal","title":"Checking the completed disk image"}));
    let digest = hash_file(&mut file, |n, t| {
        if n % (128 << 20) == 0 || n == t {
            emit(json!({"event":"progress","done":n,"total":t,"unit":"bytes"}));
        }
    })?;
    drop(file);
    std::fs::rename(partial, target).context("Cannot save the completed image")?;
    emit(json!({"event":"image","size":size,"digest":digest}));
    emit(json!({"event":"done"}));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn fixture() -> Vec<u8> {
        let mut data = vec![0; 512 * 256];
        data[510..512].copy_from_slice(&[0x55, 0xaa]);
        data[450] = 0xee;
        set32(&mut data, 454, 1);
        set32(&mut data, 458, 255);
        let mut table = vec![0; 32 * 512];
        for (i, kind) in [ESP, APFS].iter().enumerate() {
            let e = &mut table[i * 128..][..128];
            e[..16].copy_from_slice(kind);
            set64(e, 32, 40 + i as u64 * 40);
            set64(e, 40, 79 + i as u64 * 40);
        }
        for (me, other, lba) in [(1, 255, 2), (255, 1, 223)] {
            data[lba * 512..(lba + 32) * 512].copy_from_slice(&table);
            let h = &mut data[me * 512..][..512];
            h[..8].copy_from_slice(b"EFI PART");
            for (offset, value) in [
                (8, 65536),
                (12, 92),
                (80, 128),
                (84, 128),
                (88, crc32fast::hash(&table)),
            ] {
                set32(h, offset, value);
            }
            for (offset, value) in [(24, me), (32, other), (40, 34), (48, 222), (72, lba)] {
                set64(h, offset, value as u64);
            }
            let crc = header_crc(h);
            set32(h, 16, crc);
        }
        data[40 * 512..120 * 512].fill(0x6c);
        data
    }

    #[test]
    fn rejects_broken_checksums_and_size_mismatches() {
        let data = fixture();
        for index in [450, 512, 528, 1025, 255 * 512 + 30, 224 * 512] {
            let mut bad = data.clone();
            bad[index] ^= 1;
            assert!(Layout::inspect(&mut Cursor::new(bad), 256 * 512).is_err());
        }
        for n in [0, 255 * 512, 256 * 512 + 1] {
            assert!(Layout::inspect(&mut Cursor::new(&data), n).is_err());
        }
        assert!(Layout::inspect(&mut Cursor::new(vec![0; 512]), 256 * 512).is_err());
    }

    #[test]
    fn same_size_is_identical_and_larger_moves_only_the_gpt() {
        let data = fixture();
        for sectors in [256, 257, 320, 2048] {
            let target = sectors * 512;
            let dir =
                std::env::temp_dir().join(format!("anathema-gpt-{}-{sectors}", std::process::id()));
            std::fs::create_dir(&dir).unwrap();
            let src = dir.join("source");
            let dst = dir.join("dest");
            std::fs::write(&src, &data).unwrap();
            let mut file = File::options()
                .create_new(true)
                .read(true)
                .write(true)
                .open(&dst)
                .unwrap();
            file.set_len(target).unwrap();
            let mut source = File::open(&src).unwrap();
            let layout = Layout::inspect(&mut source, target).unwrap();
            let mut phases = Vec::new();
            layout
                .install(&mut source, &mut file, |phase, d, t| {
                    if d == t {
                        phases.push(phase.to_string())
                    }
                })
                .unwrap();
            assert_eq!(phases, ["write", "verify"]);
            Layout::inspect(&mut file, target).unwrap();
            let got = std::fs::read(&dst).unwrap();
            assert_eq!(&got[1024..223 * 512], &data[1024..223 * 512]);
            assert_eq!(u64_at(&got, 512 + 32), sectors - 1);
            assert_eq!(u32_at(&got, 458), sectors as u32 - 1);
            if sectors == 256 {
                assert_eq!(got, data);
            }
            drop((file, source));
            std::fs::remove_dir_all(dir).unwrap();
        }
    }

    #[test]
    fn overlapping_or_unbounded_partitions_are_refused() {
        let data = fixture();
        let table = &data[1024..34 * 512];
        for (start, end) in [(1, 35), (79, 88), (89, 88), (120, 223)] {
            let mut entries = table.to_vec();
            set64(&mut entries, 128 + 32, start);
            set64(&mut entries, 128 + 40, end);
            assert!(validate_entries(&entries, 255).is_err());
        }
    }
}
