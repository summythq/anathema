//! Finding the boot ESP: read the GPT of every whole disk, open each EFI System partition as FAT
//! and pick the one whose `anathema/xargs.txt` has the `boot-uuid` the running system booted with.
//! Device access sits behind `DiskSource` so this is tested on images.

use crate::blockdev::{Dev, SECTOR};
use std::io::{Read, SeekFrom};

/// Hands out the ESP device for the updater. Called again when the first handle must be reopened.
pub trait EspOpener {
    fn open(&self) -> Result<Box<dyn Dev>, String>;
    /// What was written is on the disk when this returns, not only on its way there.
    fn settle(&self) -> Result<(), String> {
        Ok(())
    }
}

pub trait DiskSource {
    fn settle(&self, _path: &str) -> std::io::Result<()> {
        Ok(())
    }
    /// Whole-disk device paths worth looking at.
    fn whole_disks(&self) -> Vec<String>;
    /// Path of the device node of partition `number` (1-based) of a whole disk.
    fn partition_path(&self, disk: &str, number: usize) -> String;
    /// `len` is the size in bytes when known (partitions), None for whole disks.
    fn open(&self, path: &str, write: bool, len: Option<u64>) -> std::io::Result<Box<dyn Dev>>;
}

const ESP_GUID: [u8; 16] = [0x28, 0x73, 0x2A, 0xC1, 0x1F, 0xF8, 0xD2, 0x11, 0xBA, 0x4B, 0x00, 0xA0, 0xC9, 0x3E, 0xC9, 0x3B];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EspPart {
    /// 1-based, as in /dev/disk<N>s<index>
    pub number: usize,
    pub len: u64,
}

/// EFI System partitions of a GPT disk with 512-byte sectors. A disk without GPT gives none.
pub fn gpt_esps(dev: &mut dyn Dev) -> Result<Vec<EspPart>, String> {
    let mut hdr = [0u8; SECTOR];
    let io = |e: std::io::Error| e.to_string();
    dev.seek(SeekFrom::Start(SECTOR as u64)).map_err(io)?;
    if dev.read_exact(&mut hdr).is_err() || &hdr[..8] != b"EFI PART" {
        return Ok(vec![]);
    }
    let u32at = |b: &[u8], o: usize| u32::from_le_bytes(b[o..o + 4].try_into().unwrap());
    let u64at = |b: &[u8], o: usize| u64::from_le_bytes(b[o..o + 8].try_into().unwrap());
    let (lba, count, size) = (u64at(&hdr, 72), u32at(&hdr, 80) as usize, u32at(&hdr, 84) as usize);
    if count == 0 || count > 1024 || !(128..=512).contains(&size) {
        return Err("the partition table looks damaged".into());
    }
    let mut table = vec![0u8; count * size];
    let start = lba.checked_mul(SECTOR as u64).ok_or("the partition table looks damaged")?;
    dev.seek(SeekFrom::Start(start)).map_err(io)?;
    dev.read_exact(&mut table).map_err(io)?;
    let mut out = Vec::new();
    for i in 0..count {
        let e = &table[i * size..(i + 1) * size];
        if e[..16] == ESP_GUID {
            let (first, last) = (u64at(e, 32), u64at(e, 40));
            // an entry past what a disk can hold is a damaged one, not a partition with a wrapped length
            if let Some(len) = last.checked_sub(first).and_then(|n| n.checked_add(1)).and_then(|n| n.checked_mul(SECTOR as u64)) {
                out.push(EspPart { number: i + 1, len });
            }
        }
    }
    Ok(out)
}

/// A FAT32 boot sector at LBA 0 of a whole disk.
fn bare_fat32(dev: &mut dyn Dev) -> bool {
    let mut bs = [0u8; SECTOR];
    dev.seek(SeekFrom::Start(0)).is_ok() && dev.read_exact(&mut bs).is_ok() && bs[510..] == [0x55, 0xAA] && &bs[82..90] == b"FAT32   "
}

/// `boot-uuid=` value from a boot-args file, lowercased.
pub fn boot_uuid_of(xargs: &str) -> Option<String> {
    xargs
        .split_whitespace()
        .find_map(|t| t.strip_prefix("boot-uuid="))
        .map(|v| v.trim_matches('"').to_ascii_lowercase())
}

fn read_xargs(dev: Box<dyn Dev>) -> Option<String> {
    let fs = fatfs::FileSystem::new(dev, fatfs::FsOptions::new()).ok()?;
    let mut f = fs.root_dir().open_file("anathema/xargs.txt").ok()?;
    let mut s = String::new();
    f.read_to_string(&mut s).ok()?;
    Some(s)
}

/// Path and size of the one ESP whose xargs.txt carries `boot_uuid`.
pub fn discover(src: &dyn DiskSource, boot_uuid: &str) -> Result<(String, u64), String> {
    let want = boot_uuid.trim().trim_matches('"').to_ascii_lowercase();
    let mut found: Vec<(String, u64)> = Vec::new();
    for disk in src.whole_disks() {
        let Ok(mut d) = src.open(&disk, false, None) else { continue };
        let Ok(parts) = gpt_esps(&mut *d) else { continue };
        // a stick written as one bare FAT32 volume (no partition table, as QEMU test sticks are)
        let bare = parts.is_empty() && bare_fat32(&mut *d);
        drop(d);
        let mut cands: Vec<(String, Option<u64>)> =
            parts.iter().map(|p| (src.partition_path(&disk, p.number), Some(p.len))).collect();
        if bare {
            cands.push((disk.clone(), None));
        }
        for (path, len) in cands {
            // read-only: these are the EFI partitions of every drive, other systems' included
            let Ok(dev) = src.open(&path, false, len) else { continue };
            if let Some(x) = read_xargs(dev) {
                if boot_uuid_of(&x).as_deref() == Some(want.as_str()) {
                    found.push((path, len.unwrap_or(0)));
                }
            }
        }
    }
    match found.len() {
        1 => Ok(found.remove(0)),
        0 => Err("Could not find the boot partition of this Anathema install.".into()),
        _ => Err("More than one boot partition claims to belong to this install.".into()),
    }
}

/// Opener that discovers once and then reuses the partition it found.
pub struct Discovering<S: DiskSource> {
    pub source: S,
    pub boot_uuid: String,
    found: std::sync::Mutex<Option<(String, u64)>>,
}

impl<S: DiskSource> Discovering<S> {
    pub fn new(source: S, boot_uuid: String) -> Self {
        Discovering { source, boot_uuid, found: std::sync::Mutex::new(None) }
    }
}

impl<S: DiskSource> EspOpener for Discovering<S> {
    fn settle(&self) -> Result<(), String> {
        match &*self.found.lock().unwrap() {
            Some((path, _)) => self.source.settle(path).map_err(|e| format!("The boot partition did not take the changes: {e}")),
            None => Ok(()),
        }
    }
    fn open(&self) -> Result<Box<dyn Dev>, String> {
        let mut slot = self.found.lock().unwrap();
        if slot.is_none() {
            *slot = Some(discover(&self.source, &self.boot_uuid)?);
        }
        let (path, len) = slot.clone().unwrap();
        self.source.open(&path, true, (len > 0).then_some(len)).map_err(|e| format!("Could not open the boot partition: {e}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn disk(table_lba: u64, first: u64, last: u64) -> std::io::Cursor<Vec<u8>> {
        let mut d = vec![0u8; 4 * SECTOR];
        d[SECTOR..SECTOR + 8].copy_from_slice(b"EFI PART");
        d[SECTOR + 72..SECTOR + 80].copy_from_slice(&table_lba.to_le_bytes());
        d[SECTOR + 80..SECTOR + 84].copy_from_slice(&4u32.to_le_bytes());
        d[SECTOR + 84..SECTOR + 88].copy_from_slice(&128u32.to_le_bytes());
        let e = &mut d[2 * SECTOR..];
        e[..16].copy_from_slice(&ESP_GUID);
        e[32..40].copy_from_slice(&first.to_le_bytes());
        e[40..48].copy_from_slice(&last.to_le_bytes());
        std::io::Cursor::new(d)
    }

    #[test]
    fn damaged_partition_tables_give_no_wrapped_numbers() {
        assert_eq!(gpt_esps(&mut disk(2, 40, 2087)).unwrap(), [EspPart { number: 1, len: 2048 * SECTOR as u64 }]);
        assert_eq!(gpt_esps(&mut disk(2, 0, u64::MAX)).unwrap(), []);
        assert_eq!(gpt_esps(&mut disk(2, 0, 1 << 60)).unwrap(), []);
        assert!(gpt_esps(&mut disk(1 << 60, 0, 0)).is_err());
        assert!(gpt_esps(&mut disk(u64::MAX, 0, 0)).is_err());
    }
}
