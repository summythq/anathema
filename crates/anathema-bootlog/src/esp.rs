//! Read only the loader's known reports. Keep I/O sector-aligned for Windows
//! PhysicalDrive handles and never use a directory entry as an output path.
use crate::gpt::Region;
use std::collections::{HashMap, HashSet};
use std::io::{self, Read, Seek, SeekFrom};

const REPORTS: &[&str] = &[
    "boot.log",
    "boot-try.log",
    "report.txt",
    "kernel-prev.log",
    "early0.log",
    "early1.log",
    "early2.log",
];
const LIMIT: usize = 4 << 20;

fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "invalid FAT32 geometry or cluster chain",
    )
}

fn word(b: &[u8], i: usize) -> u16 {
    u16::from_le_bytes(b[i..i + 2].try_into().unwrap())
}

fn dword(b: &[u8], i: usize) -> u32 {
    u32::from_le_bytes(b[i..i + 4].try_into().unwrap())
}

struct Volume {
    fat: u64,
    data: u64,
    cluster_bytes: usize,
    clusters: u64,
    root: u32,
}

impl Volume {
    fn open(disk: &mut (impl Read + Seek), esp: Region) -> io::Result<Self> {
        disk.seek(SeekFrom::Start(esp.offset))?;
        let mut boot = [0; 512];
        disk.read_exact(&mut boot)?;
        let spc = u64::from(boot[13]);
        let reserved = u64::from(word(&boot, 14));
        let copies = u64::from(boot[16]);
        let sectors = u64::from(dword(&boot, 32));
        let fat_size = u64::from(dword(&boot, 36));
        let flags = word(&boot, 40);
        let active = if flags & 0x80 == 0 {
            0
        } else {
            u64::from(flags & 15)
        };
        let data = reserved + copies * fat_size;
        if boot[510..] != [0x55, 0xaa]
            || word(&boot, 11) != 512
            || !spc.is_power_of_two()
            || reserved == 0
            || !(1..=2).contains(&copies)
            || active >= copies
            || word(&boot, 17) != 0
            || word(&boot, 22) != 0
            || sectors * 512 > esp.bytes
            || data >= sectors
        {
            return Err(invalid());
        }
        let clusters = (sectors - data) / spc;
        if !(65525..=0x0fff_ffee).contains(&clusters) || clusters + 2 > fat_size * 128 {
            return Err(invalid());
        }
        Ok(Self {
            fat: esp.offset + (reserved + active * fat_size) * 512,
            data: esp.offset + data * 512,
            cluster_bytes: spc as usize * 512,
            clusters,
            root: dword(&boot, 44),
        })
    }

    // A directory ends at EOC. Files must have enough clusters for exactly
    // their recorded size, and must never expose the slack after the last byte.
    fn chain(
        &self,
        disk: &mut (impl Read + Seek),
        mut c: u32,
        size: Option<usize>,
    ) -> io::Result<Vec<u8>> {
        let limit = size.unwrap_or(LIMIT);
        if limit == 0 || limit > LIMIT {
            return Err(invalid());
        }
        let mut seen = HashSet::new();
        let mut buf = Vec::new();
        loop {
            if c < 2 || u64::from(c - 2) >= self.clusters || buf.len() >= limit || !seen.insert(c) {
                return Err(invalid());
            }
            let pos = self.data + u64::from(c - 2) * self.cluster_bytes as u64;
            disk.seek(SeekFrom::Start(pos))?;
            let start = buf.len();
            buf.resize(start + self.cluster_bytes, 0);
            disk.read_exact(&mut buf[start..])?;
            let mut sector = [0; 512];
            disk.seek(SeekFrom::Start(self.fat + u64::from(c / 128) * 512))?;
            disk.read_exact(&mut sector)?;
            c = dword(&sector, (c % 128) as usize * 4) & 0x0fff_ffff;
            if c >= 0x0fff_fff8 {
                if let Some(n) = size {
                    if buf.len() < n {
                        return Err(invalid());
                    }
                    buf.truncate(n);
                }
                return Ok(buf);
            }
        }
    }
}

// kernel-prev.log spans two VFAT name slots. Check their order and checksum
// against the following alias, including when a slot crosses a cluster boundary.
fn name(slots: &[[u8; 32]], short: &[u8]) -> Option<String> {
    if slots.is_empty() {
        let part = |s: &[u8]| String::from_utf8_lossy(s).trim_end_matches(' ').to_owned();
        let mut base = part(&short[..8]);
        let ext = part(&short[8..]);
        if !ext.is_empty() {
            base.push('.');
            base.push_str(&ext);
        }
        return Some(base);
    }
    let sum = short
        .iter()
        .fold(0u8, |v, b| v.rotate_right(1).wrapping_add(*b));
    let mut chars = Vec::new();
    for (i, slot) in slots.iter().rev().enumerate() {
        let last = i + 1 == slots.len();
        let order = (i + 1) as u8 | if last { 0x40 } else { 0 };
        if slot[0] != order || slot[13] != sum || slot[12] != 0 || word(slot, 26) != 0 {
            return None;
        }
        for at in [1, 3, 5, 7, 9, 14, 16, 18, 20, 22, 24, 28, 30] {
            chars.push(word(slot, at));
        }
    }
    if let Some(n) = chars.iter().position(|&c| c == 0) {
        if chars[n + 1..].iter().any(|&c| c != 0xffff) {
            return None;
        }
        chars.truncate(n);
    }
    String::from_utf16(&chars).ok()
}

struct Entry {
    cluster: u32,
    size: usize,
}

fn entries(
    bytes: &[u8],
    directories: bool,
    names: &[&'static str],
) -> io::Result<HashMap<&'static str, Entry>> {
    let mut found = HashMap::new();
    let mut slots = Vec::new();
    for e in bytes.as_chunks::<32>().0 {
        if e[0] == 0 {
            break;
        }
        if e[0] == 0xe5 {
            slots.clear();
            continue;
        }
        if e[11] == 0x0f {
            if e[0] & 0x40 != 0 {
                slots.clear();
            }
            // A valid VFAT name occupies at most 20 slots.
            if slots.len() < 21 {
                slots.push(*e);
            }
            continue;
        }
        let filename = name(&slots, &e[..11]);
        slots.clear();
        if e[11] & 8 != 0 || (e[11] & 16 != 0) != directories {
            continue;
        }
        let Some(filename) = filename else { continue };
        let Some(&key) = names.iter().find(|n| n.eq_ignore_ascii_case(&filename)) else {
            continue;
        };
        let entry = Entry {
            cluster: u32::from(word(e, 20)) << 16 | u32::from(word(e, 26)),
            size: dword(e, 28) as usize,
        };
        if found.insert(key, entry).is_some() {
            return Err(io::Error::other("duplicate FAT32 diagnostic entry"));
        }
    }
    Ok(found)
}

pub fn reports(
    disk: &mut (impl Read + Seek),
    esp: Region,
) -> io::Result<Vec<(&'static str, Vec<u8>)>> {
    let volume = Volume::open(disk, esp)?;
    let root = volume.chain(disk, volume.root, None)?;
    let dirs = entries(&root, true, &["anathema"])?;
    let dir = dirs
        .get("anathema")
        .ok_or_else(|| io::Error::other("no anathema directory"))?;
    let files = entries(&volume.chain(disk, dir.cluster, None)?, false, REPORTS)?;
    let mut output = Vec::new();
    for &key in REPORTS {
        let Some(file) = files.get(key) else { continue };
        match volume.chain(disk, file.cluster, Some(file.size)) {
            Ok(bytes) => output.push((key, bytes)),
            Err(e) => eprintln!("Skipping {key}: {e}"),
        }
    }
    Ok(output)
}
