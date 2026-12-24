// The kept download on a drive: found only where this installer left it, and nothing of another drive is written to.

use super::super::super::kept::*;
use super::*;
use crate::kept::{self as area, Kept};

const GB: u64 = 1_000_000_000;

/// A drive with our three partitions as an interrupted installation leaves them, and what the list says about it.
fn interrupted(b: &Bench) -> (Disk, Target) {
    let layout = layout_with(SIZE, None).unwrap();
    let parts = layout_parts(SIZE / SECTOR, &layout, UNIQUE, false);
    let (front, back) = gpt(SIZE / SECTOR, [9; 16], &parts);
    let f = OpenOptions::new().write(true).open(b.dir.join("sdx")).unwrap();
    f.write_all_at(&front, 0).unwrap();
    f.write_all_at(&back, SIZE - 33 * SECTOR).unwrap();
    let mut disk = chosen();
    let kinds = ["Linux filesystem", "Linux filesystem", "Encrypted Linux"];
    disk.parts = parts.iter().zip(kinds).enumerate().map(|(i, (p, kind))| Part { number: i as u32 + 1, start: p.first * SECTOR, size: (p.last + 1 - p.first) * SECTOR, kind: kind.into(), name: p.name.into(), fs: String::new(), label: String::new(), reserved: false, blank: false, pending: false }).collect();
    assert!(disk.is_unfinished());
    let layout = Layout { esp: disk.parts[0].size, macos: disk.parts[1].size, scratch: disk.parts[2].size };
    let target = Target { disk: disk.clone(), layout, work: "/nonexistent".into(), esp_dev: "/nonexistent/1".into(), macos_dev: "/nonexistent/2".into(), place: Place::Whole, numbers: [1, 2, 3], unique: UNIQUE, kept: Some("/nonexistent/3".into()) };
    (disk, target)
}

fn bench(name: &str) -> (Bench, Disk, Target) {
    let mut b = Bench::new(&format!("kept-{name}"), &chosen(), ("6", SIZE, "S1"));
    let (disk, target) = interrupted(&b);
    b.listed = vec![disk.clone()];
    (b, disk, target)
}

fn look(b: &Bench, disk: &Disk) -> Option<Kept> {
    find(&File::open(b.dir.join("sdx")).unwrap(), disk)
}

fn put(b: &Bench, at: u64, bytes: &[u8]) {
    OpenOptions::new().write(true).open(b.dir.join("sdx")).unwrap().write_all_at(bytes, at).unwrap();
}

fn at(b: &Bench, at: u64, len: usize) -> Vec<u8> {
    let mut v = vec![0; len];
    File::open(b.dir.join("sdx")).unwrap().read_exact_at(&mut v, at).unwrap();
    v
}

#[test]
fn the_download_is_found_with_the_last_number_that_was_written() {
    let (b, disk, target) = bench("found");
    assert_eq!(look(&b, &disk), None, "a drive without a note, as older installers left it");
    for (count, gb) in [(1, 1), (2, 3), (3, 6)] {
        write_note_on(&b, &target, count, gb * GB, 10 * GB).unwrap();
        let k = look(&b, &disk).unwrap();
        assert_eq!((k.count, k.bytes, k.total, &k.place, k.unique), (count, gb * GB, 10 * GB, &Place::Whole, UNIQUE));
        assert_eq!((k.esp, k.macos, k.scratch), (target.layout.esp, target.layout.macos, target.layout.scratch));
    }
    // cut while the newest was written: the one before
    put(&b, disk.parts[2].start + disk.parts[2].size - MIB + area::COPY as u64 + 60, &[0xaa; 9]);
    assert_eq!(look(&b, &disk).unwrap().bytes, 3 * GB);
}

#[test]
fn a_note_is_only_good_for_its_own_drive_and_partitions() {
    let (b, disk, target) = bench("own");
    write_note_on(&b, &target, 1, GB, 10 * GB).unwrap();
    assert!(look(&b, &disk).is_some());
    let mut copy = disk.clone();
    copy.serial = "S2".into();
    assert_eq!(look(&b, &copy), None, "the same bytes on another drive");
    // a table with other partitions than the list says, or in a layout this installer does not make
    for (i, change) in [(1usize, -(64 * GIB as i64)), (2, -(GIB as i64))] {
        let layout = layout_with(SIZE, None).unwrap();
        let mut parts = layout_parts(SIZE / SECTOR, &layout, UNIQUE, false);
        parts[i].last = (parts[i].last as i64 + change / SECTOR as i64) as u64;
        let (front, back) = gpt(SIZE / SECTOR, [9; 16], &parts);
        put(&b, 0, &front);
        put(&b, SIZE - 33 * SECTOR, &back);
        assert_eq!(look(&b, &disk), None, "partition {i}");
    }
}

#[test]
fn going_on_keeps_the_table_and_the_download_and_wipes_the_rest() {
    let (b, disk, target) = bench("again");
    write_note_on(&b, &target, 1, GB, 10 * GB).unwrap();
    let front = at(&b, 0, 34 * 512);
    let stretch = disk.parts[2].start + area::encrypted(disk.parts[2].size).unwrap();
    for (place, what) in [(disk.parts[0].start, "old boot files"), (disk.parts[1].start + 32, "NXSB"), (disk.parts[2].start, "old encrypted"), (stretch, "Apple's first block"), (stretch + 9 * GIB, "Apple's last block")] {
        put(&b, place, what.as_bytes());
    }
    let k = look(&b, &disk).unwrap();
    reopen(&b, &disk, &k, &|_| {}).unwrap();
    assert_eq!(at(&b, 0, 34 * 512), front);
    assert_eq!(look(&b, &disk), Some(k));
    assert_eq!((at(&b, stretch, 5), at(&b, stretch + 9 * GIB, 5)), (b"Apple".to_vec(), b"Apple".to_vec()));
    for p in &disk.parts {
        assert_eq!(at(&b, p.start, 64), [0; 64]);
    }
}

#[test]
fn a_drive_that_is_not_the_one_on_the_screen_is_not_written_to() {
    let (mut b, disk, target) = bench("swap");
    write_note_on(&b, &target, 1, GB, 10 * GB).unwrap();
    let k = look(&b, &disk).unwrap();
    // the note is another one by now
    write_note_on(&b, &target, 2, 2 * GB, 10 * GB).unwrap();
    let mine = b.state("sdx");
    let e = reopen(&b, &disk, &k, &|_| {}).unwrap_err();
    assert!(!e.written && e.text.contains("not the one that was there"), "{e:?}");
    assert_eq!(b.state("sdx"), mine);
    // another drive has the name when it is opened
    let k = look(&b, &disk).unwrap();
    let theirs = b.state("other");
    b.swap_at_open = true;
    let e = reopen(&b, &disk, &k, &|_| {}).unwrap_err();
    assert!(!e.written && e.text.contains("not the drive that was chosen"), "{e:?}");
    assert!(b.state("gone") == mine && b.state("sdx") == theirs);
    b.swap_at_open = false;
    assert!(write_note_on(&b, &target, 3, 3 * GB, 10 * GB).is_err());
    assert!(b.state("sdx") == theirs, "no note on it either");
}

#[test]
fn a_stop_leaves_the_download_and_the_end_and_start_over_do_not() {
    let (b, disk, target) = bench("stop");
    write_note_on(&b, &target, 1, GB, 10 * GB).unwrap();
    let len = disk.parts[2].size;
    assert_eq!(given_back(len, false, &target), area::encrypted(len).unwrap());
    assert_eq!(given_back(len, true, &target), len);
    assert_eq!(given_back(len, false, &Target { kept: None, ..target.clone() }), len, "one that keeps nothing gives all of it back");
    finish_on(&b, &target, false, &|_| {}).unwrap();
    assert!(look(&b, &disk).is_some());
    erase_unfinished_on(&b, &disk, &|_| {}).unwrap();
    let note = disk.parts[2].start + len - MIB;
    assert_eq!(at(&b, note, 2 * area::COPY), vec![0; 2 * area::COPY], "Start over");

    // beside another system it is the same, and that system's partition stays
    let (mut b, mut disk, target) = bench("over-beside");
    let theirs = Part { number: 4, start: disk.parts[0].start, size: 0, ..disk.parts[0].clone() };
    let mut parts = layout_parts(SIZE / SECTOR, &layout_with(SIZE, None).unwrap(), UNIQUE, false);
    parts[2].last -= 4 * GIB / SECTOR;
    disk.parts[2].size -= 4 * GIB;
    let (first, last) = (parts[2].last + 1, parts[2].last + GIB / SECTOR);
    parts.push(GptPart { kind: LINUX_GUID, unique: [7; 16], first, last, name: "somebody's" });
    disk.parts.push(Part { start: first * SECTOR, size: GIB, name: "somebody's".into(), kind: "Linux filesystem".into(), ..theirs });
    let (front, back) = gpt(SIZE / SECTOR, [9; 16], &parts);
    put(&b, 0, &front);
    put(&b, SIZE - 33 * SECTOR, &back);
    put(&b, first * SECTOR, b"their files");
    b.listed = vec![disk.clone()];
    assert!(disk.stopped_beside());
    write_note_on(&b, &target, 1, GB, 10 * GB).unwrap();
    assert!(matches!(look(&b, &disk).unwrap().place, Place::Beside(_)));
    erase_unfinished_on(&b, &disk, &|_| {}).unwrap();
    assert_eq!(at(&b, first * SECTOR - MIB, 2 * area::COPY), vec![0; 2 * area::COPY], "Start over beside another system");
    assert_eq!(at(&b, first * SECTOR, 11), b"their files");

    let (b, _, target) = bench("end");
    write_note_on(&b, &target, 1, GB, 10 * GB).unwrap();
    // (the loader cannot get its name here, there is no boot partition: the table and the note come before that)
    let _ = finish_on(&b, &target, true, &|_| {});
    assert_eq!(at(&b, note, 2 * area::COPY), vec![0; 2 * area::COPY], "the end");
}
