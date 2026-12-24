//! The download that outlives a restart: where on the drive it lies, and the note that says so.
//!
//! The third partition of an installation under way is [encrypted build area][Apple's package, bare blocks][the note, the
//! last megabyte]. Only the package's blocks lie there unencrypted: files anyone can fetch from Apple. The engine
//! checks each against Apple's list before it uses one (`fetch --kept`), so nothing here has to be believed: the note only
//! says that it is worth looking, and how many gigabytes to put on the screen. It is made of numbers alone.

use crate::model::*;
use serde::Serialize;
use sha2::{Digest, Sha256};

/// Room for the blocks of the package the build reads (10.14 GB in 968 blocks for 26C62) and 5 % more.
pub const KEPT_SIZE: u64 = 11 * GIB;
pub const NOTE_SIZE: u64 = MIB;
/// What the encrypted part must have left. The build area's peak is 39.3 GiB, at the end of the unpacking and with the
/// download in it (complete installations of 2026-12-23, b28d1e2b2 among them).
pub const BUILD_MIN: u64 = 50 * GIB;

/// Bytes at the front of a build partition of `scratch` bytes that are encrypted. None: it is all needed, and the download
/// is not kept. Never a reason to refuse a drive.
pub fn encrypted(scratch: u64) -> Option<u64> {
    scratch.checked_sub(KEPT_SIZE + NOTE_SIZE).filter(|n| *n >= BUILD_MIN).map(|n| n / MIB * MIB)
}

/// A download that was found on a drive.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Kept {
    pub bytes: u64,
    pub total: u64,
    /// where the interrupted installation was going, which is where it goes on
    pub place: Place,
    pub esp: u64,
    pub macos: u64,
    pub scratch: u64,
    pub numbers: [u32; 3],
    pub unique: [[u8; 16]; 3],
    /// how often the note was written: the next one has to be newer
    pub count: u64,
}

impl Kept {
    pub fn layout(&self) -> Layout {
        Layout { esp: self.esp, macos: self.macos, scratch: self.scratch }
    }
    /// "6.2 of 10.1 GB", and "all 10.1 GB" at its end.
    pub fn amount(&self) -> String {
        let gb = |b: u64| format!("{:.1}", (b as f64 / 1e8).floor() / 10.0);
        if self.bytes >= self.total { format!("all {} GB", gb(self.total)) } else { format!("{} of {} GB", gb(self.bytes), gb(self.total)) }
    }
}

/// The download that an interrupted installation left on this drive.
pub fn on<'a>(all: &'a [(DriveKey, Kept)], d: &Disk) -> Option<&'a Kept> {
    all.iter().find(|(key, _)| *key == d.key()).map(|(_, k)| k)
}

/// One of our three partitions as the table has it: number, unique id, first and last sector.
pub type Ours = [(u32, [u8; 16], u64, u64); 3];

const MAGIC: &[u8; 16] = b"ANATHEMA-KEPT-1\0";
/// One copy, in a sector of its own: a cut while one is written leaves the other.
pub const COPY: usize = 4096;
const BODY: usize = 16 + 8 + 16 + 8 + 32 + 3 * 36 + 16;

/// The note, `count` higher each time it is written.
pub fn write_note(count: u64, serial: &str, size: u64, ours: &Ours, bytes: u64, total: u64) -> Vec<u8> {
    let mut v = MAGIC.to_vec();
    v.extend(count.to_le_bytes());
    let mut build = [0u8; 16];
    build[..BUILD.len()].copy_from_slice(BUILD.as_bytes());
    v.extend(build);
    v.extend(size.to_le_bytes());
    v.extend(Sha256::digest(serial.as_bytes()));
    for (number, unique, first, last) in ours {
        v.extend(number.to_le_bytes());
        v.extend(unique);
        v.extend(first.to_le_bytes());
        v.extend(last.to_le_bytes());
    }
    v.extend(bytes.to_le_bytes());
    v.extend(total.to_le_bytes());
    debug_assert_eq!(v.len(), BODY);
    v.extend(Sha256::digest(&v));
    v.resize(COPY, 0);
    v
}

/// What the note in `area` (two copies) says for exactly this drive and these partitions: (count, bytes, total) of the
/// newer copy that is whole. Everything but the numbers of bytes has to be what this installer would write itself.
pub fn read_note(area: &[u8], serial: &str, size: u64, ours: &Ours) -> Option<(u64, u64, u64)> {
    area.chunks_exact(COPY).take(2).filter_map(|c| {
        let word = |at: usize| u64::from_le_bytes(c[at..at + 8].try_into().unwrap());
        let (count, bytes, total) = (word(16), word(BODY - 16), word(BODY - 8));
        // the whole copy again as it would be written: one comparison, and no field that is only half looked at
        (c == write_note(count, serial, size, ours, bytes, total) && bytes > 0 && bytes <= total && total <= KEPT_SIZE).then_some((count, bytes, total))
    }).max()
}

#[cfg(test)]
mod tests {
    use super::*;

    const OURS: Ours = [(1, [1; 16], 2048, 1_050_623), (2, [2; 16], 1_050_624, 200_000_511), (3, [3; 16], 200_000_512, 400_000_511)];
    fn area(a: &[u8], b: &[u8]) -> Vec<u8> {
        [a, b].concat()
    }

    #[test]
    fn the_newer_whole_copy_counts() {
        let n = |c, b| write_note(c, "S1", 500, &OURS, b, 1000);
        let read = |a: &[u8]| read_note(a, "S1", 500, &OURS);
        assert_eq!(read(&area(&n(4, 10), &n(5, 20))), Some((5, 20, 1000)));
        assert_eq!(read(&area(&n(6, 30), &n(5, 20))), Some((6, 30, 1000)));
        // cut while it was written: the other one
        let mut torn = n(6, 30);
        torn[100] ^= 1;
        assert_eq!(read(&area(&torn, &n(5, 20))), Some((5, 20, 1000)));
        assert_eq!(read(&area(&torn, &torn)), None);
        assert_eq!(read(&vec![0; 2 * COPY]), None);
        assert_eq!(read(&[]), None);
    }

    #[test]
    fn a_note_for_anything_else_is_none() {
        let a = area(&write_note(1, "S1", 500, &OURS, 10, 1000), &vec![0; COPY]);
        assert!(read_note(&a, "S1", 500, &OURS).is_some());
        assert!(read_note(&a, "S2", 500, &OURS).is_none(), "a copy of the drive");
        assert!(read_note(&a, "S1", 501, &OURS).is_none());
        for i in 0..3 {
            let mut o = OURS;
            o[i].1[0] ^= 1;
            assert!(read_note(&a, "S1", 500, &o).is_none(), "another installation's partition");
            let mut o = OURS;
            o[i].3 -= 1;
            assert!(read_note(&a, "S1", 500, &o).is_none());
        }
        // one bit anywhere
        for at in (0..COPY).step_by(7) {
            let mut b = a.clone();
            b[at] ^= 0x10;
            assert!(read_note(&b, "S1", 500, &OURS).is_none(), "byte {at}");
        }
    }

    #[test]
    fn numbers_that_cannot_be_are_not_shown() {
        for (bytes, total) in [(0, 1000), (1001, 1000), (5, KEPT_SIZE + 1), (u64::MAX, u64::MAX)] {
            let a = area(&write_note(1, "S1", 500, &OURS, bytes, total), &vec![0; COPY]);
            assert_eq!(read_note(&a, "S1", 500, &OURS), None, "{bytes} of {total}");
        }
    }

    #[test]
    fn no_drive_becomes_too_small_and_the_build_area_keeps_its_margin() {
        // every drive the installer takes has this much, and all of them can keep the download
        assert!(encrypted(SCRATCH_SIZE).is_some_and(|n| n >= BUILD_MIN));
        // less than that would only mean that it is not kept
        assert_eq!(encrypted(BUILD_MIN + KEPT_SIZE), None);
        assert_eq!(encrypted(0), None);
        assert!(BUILD_MIN * 85 / 100 >= 393 * GIB / 10, "15 % above the measured peak");
        let package = 10_140_000_000u64;
        assert!(KEPT_SIZE >= package / 100 * 105);
    }

    /// The build area's file system fills all of its part and gives room back: it must end before the download begins.
    #[test]
    fn the_build_area_the_download_and_the_note_do_not_touch() {
        for scratch in [SCRATCH_SIZE, SCRATCH_SIZE + 512, SCRATCH_SIZE + GIB + 3 * MIB + 4096, 1900 * GIB] {
            let n = encrypted(scratch).unwrap();
            assert!(n % MIB == 0 && n + KEPT_SIZE <= scratch - NOTE_SIZE, "{scratch}");
        }
    }

    #[test]
    fn the_amount_never_claims_more_than_there_is() {
        let k = |bytes, total| Kept { bytes, total, place: Place::Whole, esp: 0, macos: 0, scratch: 0, numbers: [1, 2, 3], unique: [[0; 16]; 3], count: 1 }.amount();
        assert_eq!(k(6_290_000_000, 10_140_000_000), "6.2 of 10.1 GB");
        assert_eq!(k(10_140_000_000, 10_140_000_000), "all 10.1 GB");
        assert_eq!(k(10_139_999_999, 10_140_000_000), "10.1 of 10.1 GB");
    }
}
