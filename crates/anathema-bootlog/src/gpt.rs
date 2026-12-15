//! Read-only export from make_stick's 512-byte-sector GPT, including Windows PhysicalDrive handles.
use anathema_bootlog::{latest, Snapshot, PARTITION_SIZE};
use std::io::{self, Cursor, Read, Seek, SeekFrom};

// GPT stores the first three UUID fields little-endian.
const TYPE: &[u8; 16] = b"olvn-gnaathema01";
const ESP: [u8; 16] = [
    0x28, 0x73, 0x2a, 0xc1, 0x1f, 0xf8, 0xd2, 0x11, 0xba, 0x4b, 0, 0xa0, 0xc9, 0x3e, 0xc9, 0x3b,
];

#[derive(Clone, Copy)]
pub struct Region {
    pub offset: u64,
    pub bytes: u64,
}

pub struct Layout {
    pub esp: Option<Region>,
    pub log: Option<Region>,
}

fn invalid() -> io::Error {
    io::Error::other("invalid or ambiguous boot disk partition table")
}

pub fn layout(disk: &mut (impl Read + Seek)) -> io::Result<Layout> {
    read_layout(disk, true)
}

fn read_layout(disk: &mut (impl Read + Seek), include_esp: bool) -> io::Result<Layout> {
    let mut header = [0; 512];
    disk.seek(SeekFrom::Start(512))?;
    disk.read_exact(&mut header)?;
    let u32_at = |b: &[u8], i| u32::from_le_bytes(b[i..i + 4].try_into().unwrap());
    let u64_at = |b: &[u8], i| u64::from_le_bytes(b[i..i + 8].try_into().unwrap());
    let crc = u32_at(&header, 16);
    header[16..20].fill(0);
    let size = u32_at(&header, 12) as usize;
    if &header[..8] != b"EFI PART"
        || !(92..=512).contains(&size)
        || crc32fast::hash(&header[..size]) != crc
        || u64_at(&header, 24) != 1
        || u64_at(&header, 72) != 2
        || u32_at(&header, 84) != 128
    {
        return Err(invalid());
    }
    let count = u32_at(&header, 80) as usize;
    if !(1..=4096).contains(&count) {
        return Err(invalid());
    }
    let mut entries = vec![0; (count * 128).next_multiple_of(512)];
    disk.read_exact(&mut entries)?;
    entries.truncate(count * 128);
    if crc32fast::hash(&entries) != u32_at(&header, 88) {
        return Err(invalid());
    }
    let first = u64_at(&header, 40);
    let last = u64_at(&header, 48);
    if first < 2 + (count as u64).div_ceil(4) || first > last || last >= u64::MAX / 512 {
        return Err(invalid());
    }
    let mut result = Layout {
        esp: None,
        log: None,
    };
    let mut ranges = Vec::new();
    for entry in entries.chunks_exact(128).filter(|e| e[..16] != [0; 16]) {
        let start = u64_at(entry, 32);
        let end = u64_at(entry, 40);
        if start < first || end > last || end < start {
            return Err(invalid());
        }
        ranges.push((start, end));
        let region = Region {
            offset: start * 512,
            bytes: (end - start + 1) * 512,
        };
        if &entry[..16] == TYPE {
            if region.bytes != PARTITION_SIZE || result.log.replace(region).is_some() {
                return Err(invalid());
            }
        } else if include_esp && entry[..16] == ESP && result.esp.replace(region).is_some() {
            return Err(invalid());
        }
    }
    ranges.sort_unstable();
    if ranges.windows(2).any(|pair| pair[0].1 >= pair[1].0) {
        return Err(invalid());
    }
    Ok(result)
}

pub fn recover(disk: &mut (impl Read + Seek)) -> io::Result<Option<Snapshot>> {
    // Snapshot-only recovery does not need to choose between EFI partitions.
    let region = read_layout(disk, false)?
        .log
        .ok_or_else(|| io::Error::other("no bootlog partition"))?;
    snapshot(disk, region)
}

pub fn snapshot(disk: &mut (impl Read + Seek), region: Region) -> io::Result<Option<Snapshot>> {
    disk.seek(SeekFrom::Start(region.offset))?;
    let mut partition = vec![0; PARTITION_SIZE as usize];
    disk.read_exact(&mut partition)?;
    latest(&mut Cursor::new(partition))
}
