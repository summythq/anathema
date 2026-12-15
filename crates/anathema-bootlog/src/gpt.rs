//! Read-only export from make_stick's 512-byte-sector GPT, including Windows PhysicalDrive handles.
use anathema_bootlog::{recover_at, Snapshot, PARTITION_SIZE};
use std::io::{self, Read, Seek, SeekFrom};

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

fn u32_at(bytes: &[u8], i: usize) -> u32 {
    u32::from_le_bytes(bytes[i..i + 4].try_into().unwrap())
}

fn u64_at(bytes: &[u8], i: usize) -> u64 {
    u64::from_le_bytes(bytes[i..i + 8].try_into().unwrap())
}

fn read_header(disk: &mut (impl Read + Seek), sector: u64) -> io::Result<[u8; 512]> {
    let mut header = [0; 512];
    disk.seek(SeekFrom::Start(sector * 512))?;
    disk.read_exact(&mut header)?;
    let crc = u32_at(&header, 16);
    header[16..20].fill(0);
    let size = u32_at(&header, 12) as usize;
    if &header[..8] != b"EFI PART"
        || !(92..=512).contains(&size)
        || crc32fast::hash(&header[..size]) != crc
    {
        return Err(invalid());
    }
    Ok(header)
}

fn geometry(header: &[u8; 512], sector: u64) -> io::Result<()> {
    let count = u32_at(header, 80);
    let blocks = u64::from(count).div_ceil(4);
    let other = u64_at(header, 32);
    let end = if sector == 1 { other } else { sector };
    let backup_table = end.checked_sub(blocks).ok_or_else(invalid)?;
    let expected_table = if sector == 1 { 2 } else { backup_table };
    let first = u64_at(header, 40);
    let last = u64_at(header, 48);
    if !(1..=4096).contains(&count)
        || u32_at(header, 84) != 128
        || u64_at(header, 24) != sector
        || (sector != 1 && other != 1)
        || end >= u64::MAX / 512
        || first < 2 + blocks
        || first > last
        || last >= backup_table
        || u64_at(header, 72) != expected_table
    {
        return Err(invalid());
    }
    Ok(())
}

fn read_entries(disk: &mut (impl Read + Seek), header: &[u8; 512]) -> io::Result<Vec<u8>> {
    let count = u32_at(header, 80) as usize;
    let mut entries = vec![0; (count * 128).next_multiple_of(512)];
    disk.seek(SeekFrom::Start(u64_at(header, 72) * 512))?;
    disk.read_exact(&mut entries)?;
    entries.truncate(count * 128);
    if crc32fast::hash(&entries) != u32_at(header, 88) {
        return Err(invalid());
    }
    Ok(entries)
}

fn read_layout(disk: &mut (impl Read + Seek), include_esp: bool) -> io::Result<Layout> {
    // Only a failed read or checksum can trigger fallback. Never use a stale
    // backup to overrule a readable table with overlapping or ambiguous entries.
    let primary = read_header(disk, 1).ok();
    if let Some(h) = &primary {
        geometry(h, 1)?;
        if let Ok(entries) = read_entries(disk, h) {
            return decode(h, &entries, include_esp);
        }
    }
    // Do not scan a larger stick for old headers or follow an unchecked pointer.
    let bytes = disk.seek(SeekFrom::End(0))?;
    if bytes % 512 != 0 || bytes < 3 * 512 {
        return Err(invalid());
    }
    let end = bytes / 512 - 1;
    let backup = read_header(disk, end)?;
    geometry(&backup, end)?;
    if let Some(h) = primary {
        // Match disk GUID, usable range, table dimensions and table checksum.
        if u64_at(&h, 32) != end || h[40..72] != backup[40..72] || h[80..92] != backup[80..92] {
            return Err(invalid());
        }
    }
    let entries = read_entries(disk, &backup)?;
    let layout = decode(&backup, &entries, include_esp)?;
    eprintln!(
        "Primary GPT unreadable or corrupt. Using the verified backup GPT at the end of the disk."
    );
    Ok(layout)
}

fn decode(header: &[u8; 512], entries: &[u8], include_esp: bool) -> io::Result<Layout> {
    let first = u64_at(header, 40);
    let last = u64_at(header, 48);
    let mut result = Layout {
        esp: None,
        log: None,
    };
    let mut ranges = Vec::new();
    for entry in entries
        .as_chunks::<128>()
        .0
        .iter()
        .filter(|e| e[..16] != [0; 16])
    {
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
    snapshot(disk, region.offset)
}

pub fn snapshot(disk: &mut (impl Read + Seek), offset: u64) -> io::Result<Option<Snapshot>> {
    recover_at(disk, offset, |slot, e| {
        eprintln!("Skipping bootlog slot {slot}: {e}")
    })
}
