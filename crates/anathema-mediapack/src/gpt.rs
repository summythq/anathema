//! Adds the pack's partition to the partition table of the installer's drive.
//!
//! The installer image has a table for its own size: one partition, and the second copy of the table right behind it.
//! With the pack, the table has to cover the whole drive and name a second partition. The caller writes the pack first
//! and the table last, so a drive pulled out in between is still a good installer, only without the copy.

/// The partition's type: ours alone, so no system gives it a drive letter or offers to format it.
/// 5A9C1E70-3B1D-4C0B-9E57-A7A74E3A0001
pub const TYPE: [u8; 16] = [0x70, 0x1E, 0x9C, 0x5A, 0x1D, 0x3B, 0x0B, 0x4C, 0x9E, 0x57, 0xA7, 0xA7, 0x4E, 0x3A, 0x00, 0x01];
pub const NAME: &str = "ANATHEMA-MACOS";

pub const SECTOR: u64 = 512;
/// Protective MBR, header and entries: what [`with_pack`] takes and gives back for the start of the drive.
pub const FRONT: usize = 34 * 512;
/// Entries and header at the end of the drive.
pub const BACK: usize = 33 * 512;
const ENTRIES: usize = 128 * 128;

pub fn crc32(data: &[u8]) -> u32 {
    let mut c = !0u32;
    for b in data {
        c ^= *b as u32;
        for _ in 0..8 {
            c = (c >> 1) ^ (0xEDB8_8320 & (c & 1).wrapping_neg());
        }
    }
    !c
}

fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(b[at..at + 4].try_into().unwrap())
}

fn u64_at(b: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(b[at..at + 8].try_into().unwrap())
}

/// Where the pack goes on a drive that got an image of `image_len` bytes: the next whole MiB.
pub fn pack_start(image_len: u64) -> u64 {
    image_len.next_multiple_of(1 << 20)
}

/// The smallest drive for an image and a pack of these lengths.
pub fn drive_len(image_len: u64, pack_len: u64) -> u64 {
    (pack_start(image_len) + pack_len + BACK as u64).next_multiple_of(1 << 20)
}

/// The start and the end of the drive with the pack's partition added. `front` is the first [`FRONT`] bytes as the image
/// left them, `drive` the size of the whole drive, `start` and `len` the pack's place in bytes, `unique` its random id.
pub fn with_pack(front: &[u8], drive: u64, start: u64, len: u64, unique: [u8; 16]) -> Result<(Vec<u8>, Vec<u8>), String> {
    if front.len() != FRONT {
        return Err("the start of the drive is not complete".into());
    }
    let mut mbr = front[..512].to_vec();
    let mut head = front[512..1024].to_vec();
    let mut entries = front[1024..].to_vec();
    let size = u32_at(&head, 12) as usize;
    if &head[..8] != b"EFI PART" || size != 92 || u64_at(&head, 24) != 1 || u64_at(&head, 72) != 2 || (u32_at(&head, 80), u32_at(&head, 84)) != (128, 128) {
        return Err("the drive has no partition table this program knows".into());
    }
    let mut check = head[..size].to_vec();
    check[16..20].fill(0);
    if crc32(&check) != u32_at(&head, 16) || crc32(&entries) != u32_at(&head, 88) {
        return Err("the drive's partition table is damaged".into());
    }
    let sectors = drive / SECTOR;
    if start % SECTOR != 0 || len == 0 || len % SECTOR != 0 {
        return Err("the copy's place is not on whole sectors".into());
    }
    let (first, last) = (start / SECTOR, (start + len) / SECTOR - 1);
    let usable = sectors.checked_sub(34).filter(|u| last <= *u).ok_or("the drive is too small for the copy")?;
    let used: Vec<usize> = (0..128).filter(|i| entries[i * 128..i * 128 + 16] != [0; 16]).collect();
    if used != [0] || u64_at(&entries, 40) >= first {
        return Err("the drive holds something else than the installer".into());
    }
    let e = &mut entries[128..256];
    e.fill(0);
    e[..16].copy_from_slice(&TYPE);
    e[16..32].copy_from_slice(&unique);
    e[32..40].copy_from_slice(&first.to_le_bytes());
    e[40..48].copy_from_slice(&last.to_le_bytes());
    for (i, c) in NAME.encode_utf16().enumerate() {
        e[56 + 2 * i..58 + 2 * i].copy_from_slice(&c.to_le_bytes());
    }
    debug_assert_eq!(entries.len(), ENTRIES);

    head[32..40].copy_from_slice(&(sectors - 1).to_le_bytes());
    head[48..56].copy_from_slice(&usable.to_le_bytes());
    let sums = crc32(&entries);
    head[88..92].copy_from_slice(&sums.to_le_bytes());
    let sealed = |mut h: Vec<u8>| {
        h[16..20].fill(0);
        let c = crc32(&h[..92]);
        h[16..20].copy_from_slice(&c.to_le_bytes());
        h
    };
    let mut other = head.clone();
    other[24..32].copy_from_slice(&(sectors - 1).to_le_bytes());
    other[32..40].copy_from_slice(&1u64.to_le_bytes());
    other[72..80].copy_from_slice(&(sectors - 33).to_le_bytes());
    mbr[446 + 12..446 + 16].copy_from_slice(&(sectors - 1).min(u32::MAX as u64).to_le_bytes()[..4]);

    let front = [mbr, sealed(head), entries.clone()].concat();
    let back = [entries, sealed(other)].concat();
    Ok((front, back))
}

/// The pack's partition as (start, length) in bytes, from the first [`FRONT`] bytes of a drive.
pub fn find_pack(front: &[u8]) -> Option<(u64, u64)> {
    if front.len() < FRONT || &front[512..520] != b"EFI PART" {
        return None;
    }
    let entries = &front[1024..FRONT];
    (0..128).map(|i| &entries[i * 128..(i + 1) * 128]).find(|e| e[..16] == TYPE).and_then(|e| {
        let (first, last) = (u64_at(e, 32), u64_at(e, 40));
        Some((first.checked_mul(SECTOR)?, last.checked_sub(first)?.checked_add(1)?.checked_mul(SECTOR)?))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What tools/m27/gui/image/mkimage.py writes.
    fn image_front(image: u64) -> Vec<u8> {
        let sectors = image / 512;
        let mut entries = vec![0u8; ENTRIES];
        entries[..16].copy_from_slice(&[0x28, 0x73, 0x2A, 0xC1, 0x1F, 0xF8, 0xD2, 0x11, 0xBA, 0x4B, 0, 0xA0, 0xC9, 0x3E, 0xC9, 0x3B]);
        entries[16..32].fill(7);
        entries[32..40].copy_from_slice(&2048u64.to_le_bytes());
        entries[40..48].copy_from_slice(&(sectors - 2049).to_le_bytes());
        let mut h = vec![0u8; 512];
        h[..8].copy_from_slice(b"EFI PART");
        h[8..12].copy_from_slice(&0x10000u32.to_le_bytes());
        h[12..16].copy_from_slice(&92u32.to_le_bytes());
        for (at, v) in [(24, 1), (32, sectors - 1), (40, 34), (48, sectors - 34), (72, 2)] {
            h[at..at + 8].copy_from_slice(&u64::to_le_bytes(v));
        }
        h[80..84].copy_from_slice(&128u32.to_le_bytes());
        h[84..88].copy_from_slice(&128u32.to_le_bytes());
        h[88..92].copy_from_slice(&crc32(&entries).to_le_bytes());
        let c = crc32(&h[..92]);
        h[16..20].copy_from_slice(&c.to_le_bytes());
        let mut mbr = vec![0u8; 512];
        mbr[450] = 0xEE;
        mbr[510..].copy_from_slice(&[0x55, 0xAA]);
        [mbr, h, entries].concat()
    }

    #[test]
    fn crc_is_the_usual_one() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
    }

    #[test]
    fn the_table_covers_the_drive_and_names_both_partitions() {
        let image = 145_752_064;
        let (start, len, drive) = (pack_start(image), 8 << 20, 200 << 20);
        let old = image_front(image);
        let (front, back) = with_pack(&old, drive, start, len, [9; 16]).unwrap();
        assert_eq!((front.len(), back.len()), (FRONT, BACK));
        assert_eq!(front[1024..1152], old[1024..1152], "the installer's own partition is as it was");
        assert_eq!(find_pack(&front), Some((start, len)));
        assert_eq!(find_pack(&old), None);
        let sectors = drive / 512;
        assert_eq!((u64_at(&front, 512 + 32), u64_at(&front, 512 + 48)), (sectors - 1, sectors - 34));
        let last = &back[ENTRIES..];
        assert_eq!((u64_at(last, 24), u64_at(last, 32), u64_at(last, 72)), (sectors - 1, 1, sectors - 33));
        for h in [&front[512..1024], last] {
            let mut c = h[..92].to_vec();
            c[16..20].fill(0);
            assert_eq!(crc32(&c), u32_at(h, 16));
            assert_eq!(u32_at(h, 88), crc32(&back[..ENTRIES]));
        }
        assert!(with_pack(&front, drive, start, len, [9; 16]).is_err(), "not twice");
    }

    #[test]
    fn it_refuses_what_it_does_not_know() {
        let image = 145_752_064;
        let (start, len) = (pack_start(image), 8 << 20);
        let good = image_front(image);
        assert!(with_pack(&good, drive_len(image, len), start, len, [9; 16]).is_ok());
        assert!(with_pack(&good, start + len, start, len, [9; 16]).is_err(), "no room for the second table");
        assert!(with_pack(&good, 100, start, len, [9; 16]).is_err());
        assert!(with_pack(&good, 200 << 20, 1 << 20, len, [9; 16]).is_err(), "over the installer");
        let mut damaged = good.clone();
        damaged[1100] ^= 1;
        assert!(with_pack(&damaged, 200 << 20, start, len, [9; 16]).is_err());
        assert!(with_pack(&vec![0; FRONT], 200 << 20, start, len, [9; 16]).is_err());
    }
}
