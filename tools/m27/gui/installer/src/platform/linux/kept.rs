//! The kept download on a real drive (what it is: `crate::kept`): finding it after a restart, going on with it, and
//! writing its note. What is read here may have been written by anybody.

use super::target::*;
use crate::gpt::{Entry, Table};
use crate::kept::{self, Kept, Ours};
use crate::model::*;
use crate::platform::{DriveError, Note, Target};
use std::fs::{File, OpenOptions};
use std::os::unix::fs::FileExt;
use std::path::PathBuf;

pub const DM_KEPT: &str = "anathema-download";

/// The downloads that wait on these drives. Only looks, changes nothing.
pub fn list(disks: &[Disk]) -> Vec<(DriveKey, Kept)> {
    disks.iter().filter(|d| d.refusal.is_none()).filter_map(|d| Some((d.key(), find(&open_drive(&ThisPc, d, OpenOptions::new().read(true)).ok()?, d)?))).collect()
}

/// The kept download of the interrupted installation on this open drive.
pub(super) fn find(dev: &File, disk: &Disk) -> Option<Kept> {
    let whole = disk.is_unfinished();
    let triple = disk.unfinished_parts()?;
    let [esp, mac, build] = triple[..] else { return None };
    let numbers = [disk.parts[esp].number, disk.parts[mac].number, disk.parts[build].number];
    let ours = ours_in(&read_table(dev, disk.size / SECTOR).ok()?, numbers)?;
    let len = |i: usize| (ours[i].3 + 1 - ours[i].2) * SECTOR;
    let (e, m, scratch) = (len(0), len(1), len(2));
    // only a layout this installer makes: the three next to each other, each as big as it would be
    if e != ESP_SIZE || !(MACOS_MIN..=MACOS_MAX).contains(&m) || ours[0].3 + 1 != ours[1].2 || ours[1].3 + 1 != ours[2].2 || ours.iter().any(|o| o.2 % (MIB / SECTOR) != 0) || kept::encrypted(scratch).is_none() {
        return None;
    }
    let mut area = vec![0; 2 * kept::COPY];
    dev.read_exact_at(&mut area, note_at(&ours)).ok()?;
    let (count, bytes, total) = kept::read_note(&area, &disk.serial, disk.size, &ours)?;
    let place = if whole { Place::Whole } else { Place::Beside(Region { start: ours[0].2 * SECTOR, size: e + m + scratch, partition: None }) };
    Some(Kept { bytes, total, place, esp: e, macos: m, scratch, numbers, unique: [ours[0].1, ours[1].1, ours[2].1], count })
}

fn ours_in(table: &Table, numbers: [u32; 3]) -> Option<Ours> {
    let used = table.used();
    let get = |n: u32| used.iter().find(|e| e.number == n).map(|e: &Entry| (e.number, e.unique, e.first, e.last));
    Some([get(numbers[0])?, get(numbers[1])?, get(numbers[2])?])
}

/// Where the note is, in bytes from the start of the drive.
fn note_at(ours: &Ours) -> u64 {
    (ours[2].3 + 1) * SECTOR - kept::NOTE_SIZE
}

/// Goes on with an interrupted installation, after the person agreed to the erasing once more: the table and the
/// download stay, everything else on our three partitions is made anew.
pub fn prepare(disk: &Disk, kept: &Kept, note: Note) -> Result<Target, DriveError> {
    let dev = reopen(&ThisPc, disk, kept, note)?;
    drop(dev);
    open_areas(&ThisPc, disk, kept.layout(), &kept.place, kept.numbers, kept.unique, true, note)
}

/// The last look, and what was on the two other partitions is wiped.
pub(super) fn reopen(drives: &dyn Drives, disk: &Disk, kept: &Kept, note: Note) -> Result<File, DriveError> {
    let (cur, dev) = open_unfinished(drives, disk).map_err(DriveError::nothing_written)?;
    // looked for again on the drive that is open now; it has to be the very same
    if find(&dev, &cur).as_ref() != Some(kept) {
        return Err(DriveError::nothing_written("the download on the drive is not the one that was there a moment ago. Nothing was changed"));
    }
    note("going on with the interrupted installation: the download stays, everything else is erased");
    let table = read_table(&dev, disk.size / SECTOR).map_err(DriveError::nothing_written)?;
    let ours = ours_in(&table, kept.numbers).ok_or_else(|| DriveError::nothing_written("our partitions are not in the table any more"))?;
    for (_, _, first, last) in &ours[..2] {
        let (start, len) = (first * SECTOR, (last + 1 - first) * SECTOR);
        zero(&dev, start, len.min(4 * MIB))?;
        zero(&dev, start + len - MIB, MIB)?;
    }
    zero(&dev, ours[2].2 * SECTOR, 4 * MIB)?;
    dev.sync_all().map_err(|e| format!("flushing: {e}"))?;
    Ok(dev)
}

/// The stretch for the blocks as a device of its own, so that nothing that writes to it can reach what is beside it.
/// None when it cannot be had: the installation goes on without it.
pub(super) fn open_stretch(build: &File, scratch: u64, again: bool, note: Note) -> Option<PathBuf> {
    let at = kept::encrypted(scratch)?;
    let r = if again { Ok(()) } else { zero_note(build, scratch) }.and_then(|_| dm_open(DM_KEPT, kept::KEPT_SIZE / SECTOR, "linear", &format!("{} {}", number_of(build)?, at / SECTOR)));
    match r {
        Ok(p) => Some(p),
        Err(e) => {
            note(&format!("the download will not be kept over a restart: {e}"));
            None
        }
    }
}

/// Written through to the drive here and now. The note itself goes through the whole drive's cache, not this partition's: zeros
/// that still waited in this one went to the drive half a minute later, over a note that was there by then, and a power
/// cut before the next note took the offer to go on with it (seen in QEMU, 2026-12-24).
fn zero_note(build: &File, scratch: u64) -> Result<(), String> {
    zero(build, scratch - kept::NOTE_SIZE, kept::NOTE_SIZE)?;
    build.sync_data().map_err(|e| format!("flushing the note's place: {e}"))
}

/// Writes down how much of the download is there. `count` goes up by one each time.
pub fn write_note(target: &Target, count: u64, bytes: u64, total: u64) -> Result<(), String> {
    write_note_on(&ThisPc, target, count, bytes, total)
}

pub(super) fn write_note_on(drives: &dyn Drives, target: &Target, count: u64, bytes: u64, total: u64) -> Result<(), String> {
    let dev = open_drive(drives, &target.disk, OpenOptions::new().read(true).write(true))?;
    let ours = ours_in(&read_table(&dev, target.disk.size / SECTOR)?, target.numbers).filter(|o| o.iter().map(|e| e.1).eq(target.unique)).ok_or("our partitions are not in the table any more")?;
    let v = kept::write_note(count, &target.disk.serial, target.disk.size, &ours, bytes, total);
    dev.write_all_at(&v, note_at(&ours) + (count % 2) * kept::COPY as u64).and_then(|_| dev.sync_data()).map_err(|e| format!("writing the note: {e}"))
}

/// The device number of an open partition, as a device mapper table wants it.
fn number_of(f: &File) -> Result<String, String> {
    use std::os::unix::fs::MetadataExt;
    let n = f.metadata().map_err(|e| e.to_string())?.rdev();
    Ok(format!("{}:{}", libc::major(n), libc::minor(n)))
}
