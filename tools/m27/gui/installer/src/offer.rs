//! Which places of a drive an installation may go in, and for every other place the reason it may not. All of it is
//! decided here and only here: the screens put it in words (`say.rs`), the platform code acts on it. The rules are
//! written down in `tools/m27/gui/docs/partition-rules.md`, which other installers of Anathema follow too; a change here
//! is a change there.

use crate::model::*;
use serde::Serialize;

/// The room an installation needs next to other things, in one piece.
pub fn need_beside() -> u64 {
    REGION_MIN
}

/// The size a drive needs to be erased and used whole.
pub fn need_whole() -> u64 {
    DISK_MIN
}

/// Why nothing can go next to what is on a drive.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub enum DriveWhy {
    /// the drive itself is refused (too small does not count: its free space is judged instead)
    Refused(Refusal),
    /// only NVMe and SATA drives inside the PC
    NotInternal,
    /// another attached drive has the same serial number
    Twin,
    /// an installation of ours was started here and never finished: "Start over" comes first. Its build area may read as
    /// empty, and a second one beside it would leave two that nobody can tell apart
    Unfinished,
    /// an installation was cut off while it was erasing the whole drive
    Erasing,
    /// the old kind of partition table (MBR)
    OldTable,
    /// a GPT whose two copies do not add up, or of a shape the installer does not change
    OddTable,
    /// no partition table: there is nothing to go next to
    NoTable,
}

/// Why a section or a free stretch is not offered.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum Why {
    /// a PC or a system needs it to start or to recover (EFI system, Microsoft reserved, recovery, BIOS boot)
    Needed,
    /// a kind of section that isn't on the list of those that may be replaced (`gpt::may_replace`)
    OtherKind,
    /// a file system or volume that was recognised
    HasData,
    /// locked by BitLocker or LUKS: what is in it cannot be seen
    Locked,
    /// something is there, or could be, that is not recognised
    Unknown,
    /// free or empty, but this many bytes short
    TooSmall { missing: u64 },
}

/// A section of a drive, or the free space between two of them, in the order they are on the drive.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Stretch {
    pub start: u64,
    pub size: u64,
    /// the section's number; None for free space
    pub number: Option<u32>,
    /// None: it is offered
    pub why: Option<Why>,
}

/// The first and last byte the table itself leaves usable on this drive (GPT, 128 entries): what its header says, and
/// never more than a table on a drive of this size can.
fn usable_bytes(d: &Disk) -> (u64, u64) {
    let (first, last) = (34 * 512, d.size.saturating_sub(34 * 512));
    d.usable.map_or((first, last), |(a, b)| (a.max(first), b.min(last)))
}

pub fn drive(d: &Disk) -> Option<DriveWhy> {
    match &d.refusal {
        Some(Refusal::TooSmall { .. }) | None => {}
        Some(r) => return Some(DriveWhy::Refused(r.clone())),
    }
    if !matches!(d.bus, Bus::Nvme | Bus::Sata) {
        return Some(DriveWhy::NotInternal);
    }
    if d.twin {
        return Some(DriveWhy::Twin);
    }
    if d.erasing {
        return Some(DriveWhy::Erasing);
    }
    match d.table.as_str() {
        "GPT" if d.is_unfinished() || d.unfinished_parts().is_some() => Some(DriveWhy::Unfinished),
        "GPT" => None,
        "MBR" => Some(DriveWhy::OldTable),
        "" => Some(DriveWhy::NoTable),
        _ => Some(DriveWhy::OddTable),
    }
}

/// Why this section is not offered; None when it is. `drive` has to allow the drive first.
pub fn section(p: &Part) -> Option<Why> {
    if p.reserved || p.number == 0 {
        Some(Why::Needed)
    } else if !p.replaceable {
        Some(Why::OtherKind)
    } else if is_locked(p) {
        Some(Why::Locked)
    } else if !p.fs.is_empty() {
        Some(Why::HasData)
    } else if whole_mib(p).1 < need_beside() {
        // whether a small one is empty is not looked at: it could not be used anyway
        Some(Why::TooSmall { missing: need_beside() - whole_mib(p).1 })
    } else if !p.blank || left_over(p) {
        Some(Why::Unknown)
    } else {
        None
    }
}

/// One of ours that was never finished, on its own: not empty space, whatever it reads as.
fn left_over(p: &Part) -> bool {
    use crate::gpt::{NAME_BUILD, NAME_ESP, NAME_MACOS, OLD_NAMES};
    matches!(p.kind.as_str(), "Linux filesystem" | "Encrypted Linux") && ([NAME_ESP, NAME_MACOS, NAME_BUILD].contains(&p.name.as_str()) || OLD_NAMES.contains(&p.name.as_str()))
}

/// Start and size of what is left of a section when it is cut to whole MiB on both sides.
fn whole_mib(p: &Part) -> (u64, u64) {
    let (lo, hi) = (p.start.div_ceil(MIB) * MIB, (p.start + p.size) / MIB * MIB);
    (lo, hi.saturating_sub(lo))
}

pub fn is_locked(p: &Part) -> bool {
    matches!(p.fs.as_str(), "BitLocker" | "encrypted (LUKS)")
}

/// Everything on the drive in the order it lies there, each piece with the reason it is not offered. Free space is cut
/// to whole MiB, and what is less than one is left out.
pub fn stretches(d: &Disk) -> Vec<Stretch> {
    let (first, last) = usable_bytes(d);
    let mut parts: Vec<&Part> = d.parts.iter().collect();
    parts.sort_by_key(|p| p.start);
    let mut out = vec![];
    let free = |from: u64, to: u64, out: &mut Vec<Stretch>| {
        let (lo, hi) = (from.div_ceil(MIB) * MIB, to.min(last) / MIB * MIB);
        if hi > lo {
            let size = hi - lo;
            out.push(Stretch { start: lo, size, number: None, why: (size < need_beside()).then(|| Why::TooSmall { missing: need_beside() - size }) });
        }
    };
    let mut cur = first;
    for p in parts {
        free(cur, p.start, &mut out);
        let (why, whole) = (section(p), whole_mib(p));
        // one that is offered is offered as far as it can be used
        let (start, size) = if why.is_none() { whole } else { (p.start, p.size) };
        out.push(Stretch { start, size, number: Some(p.number), why });
        cur = cur.max(p.start + p.size);
    }
    free(cur, last, &mut out);
    out
}

/// The table holds 128 entries, and an installation needs three while it runs.
fn entries_fit(d: &Disk, going: usize) -> bool {
    d.parts.len().saturating_sub(going) + 3 <= 128
}

/// The places an installation can go in without touching anything: free space first, then empty sections. None unless
/// the drive itself allows it.
pub fn regions(d: &Disk) -> Vec<Region> {
    if drive(d).is_some() || !entries_fit(d, 0) {
        return vec![];
    }
    let (empty, free): (Vec<Stretch>, Vec<Stretch>) = stretches(d).into_iter().filter(|s| s.why.is_none()).partition(|s| s.number.is_some());
    free.into_iter().chain(empty).map(|s| Region { start: s.start, size: s.size, gone: s.number.into_iter().collect() }).collect()
}

// ---- deleting sections ----------------------------------------------------------------------------------------

/// What deleting a section needs said about it besides its name.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum Risk {
    /// a file system that was recognised, or nothing in it, or what an interrupted installation already deleted
    Known,
    /// BitLocker or LUKS: nobody can see what is lost
    Locked,
    /// something is there that isn't recognised
    Unknown,
    /// one piece of a volume that may have others, on this drive or another
    Piece,
}

/// Whether this section may be marked for deletion, and what has to be said about it then.
pub fn may_delete(p: &Part) -> Result<Risk, Why> {
    if p.reserved || p.number == 0 {
        Err(Why::Needed)
    } else if !p.replaceable {
        Err(Why::OtherKind)
    } else if is_locked(p) {
        Ok(Risk::Locked)
    } else if p.fs == "LVM" || p.kind == "Linux LVM" {
        Ok(Risk::Piece)
    } else if p.fs.is_empty() && !p.blank && !p.given_up {
        Ok(Risk::Unknown)
    } else {
        Ok(Risk::Known)
    }
}

/// What a Windows may have open: every kind of file system it can use, and what it locks itself. One that was being deleted
/// when an installation stopped had one of these, and that Windows doesn't know that it is gone.
fn windows_uses(p: &Part) -> bool {
    matches!(p.fs.as_str(), "NTFS" | "ReFS" | "exFAT" | "FAT32" | "FAT" | "BitLocker") || p.kind == "Microsoft basic data" && p.given_up
}

/// A Windows that stays when these sections go is only sleeping, and may have had one of them open. When it wakes it writes to
/// what it remembers, which can be macOS by then. A Windows that goes itself never wakes.
pub fn held(d: &Disk, gone: &[u32]) -> bool {
    let goes = |p: &&Part| gone.contains(&p.number);
    let sleeps = d.asleep_elsewhere || d.parts.iter().any(|p| p.asleep && !goes(&p));
    sleeps && d.parts.iter().filter(goes).any(windows_uses)
}

/// The same for erasing the whole drive.
pub fn whole_held(d: &Disk) -> bool {
    held(d, &d.parts.iter().map(|p| p.number).collect::<Vec<_>>())
}

/// Why the marked sections give no place for an installation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub enum NoPlan {
    Nothing,
    /// the drive isn't one that anything can go next to, or a marked section isn't there or may not be deleted
    Refused,
    /// a Windows that stays is only sleeping, and may still have one of them open
    Asleep,
    /// something that stays lies between them
    Apart,
    /// one piece, but too small: its size and what is missing
    TooSmall { size: u64, missing: u64 },
}

/// The place that deleting exactly these sections makes: they and the free space they touch, in one piece, cut to whole
/// MiB. All of them have to be part of it, so that nothing is deleted that isn't needed.
pub fn plan(d: &Disk, marked: &[u32]) -> Result<Region, NoPlan> {
    if marked.is_empty() {
        return Err(NoPlan::Nothing);
    }
    if drive(d).is_some() || !marked.iter().all(|n| d.parts.iter().any(|p| p.number == *n && may_delete(p).is_ok())) {
        return Err(NoPlan::Refused);
    }
    if held(d, marked) {
        return Err(NoPlan::Asleep);
    }
    if !entries_fit(d, marked.len()) {
        return Err(NoPlan::Refused);
    }
    let is_marked = |p: &&Part| marked.contains(&p.number);
    let from = d.parts.iter().filter(is_marked).map(|p| p.start).min().ok_or(NoPlan::Nothing)?;
    let to = d.parts.iter().filter(is_marked).map(|p| p.start + p.size).max().ok_or(NoPlan::Nothing)?;
    let stays = || d.parts.iter().filter(|p| !marked.contains(&p.number));
    if stays().any(|p| p.start < to && from < p.start + p.size) {
        return Err(NoPlan::Apart);
    }
    // out to the neighbours that stay, or to what the table leaves usable
    let (first, last) = usable_bytes(d);
    let lo = stays().map(|p| p.start + p.size).filter(|&end| end <= from).max().unwrap_or(first).max(first).div_ceil(MIB) * MIB;
    let hi = stays().map(|p| p.start).filter(|&start| start >= to).min().unwrap_or(last).min(last) / MIB * MIB;
    let size = hi.saturating_sub(lo);
    if size < need_beside() {
        return Err(NoPlan::TooSmall { size, missing: need_beside() - size });
    }
    let mut gone = marked.to_vec();
    gone.sort_unstable();
    gone.dedup();
    Ok(Region { start: lo, size, gone })
}

/// Whether `place` is one that this drive, as it is now, has to offer. Looked at when it is chosen, when the installation
/// starts and once more before the first write.
pub fn offered(d: &Disk, place: &Place) -> bool {
    match place {
        Place::Whole => d.refusal.is_none() && !whole_held(d),
        Place::Beside(r) => regions(d).contains(r),
        Place::Instead(r) => plan(d, &r.gone).as_ref() == Ok(r),
    }
}

/// Whether the drive is, in all that a plan rests on, what it was when the plan was made: the same drive, every byte of
/// its partition table, and what was found in each section.
pub fn unchanged(now: &Disk, then: &Disk) -> bool {
    now.same_as(then) && now.table_id == then.table_id && now.table == then.table && now.parts == then.parts
}

// ---- making room ---------------------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum With {
    /// Windows' own Disk Management; `locked` when BitLocker is on
    Windows { locked: bool },
    /// GParted, from a Linux started from a USB drive
    Linux,
}

/// The section to make smaller, and by how much, so that the free space right behind it becomes enough.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Shrink {
    pub number: u32,
    /// in units of 1,048,576 bytes, which Disk Management calls MB and GParted MiB: a number to type in as it is
    pub mib: u64,
    pub with: With,
}

/// A system is not told to squeeze itself into less than this.
const LEAVE: u64 = 32 * GIB;

/// The free space right behind a section.
pub fn free_behind(d: &Disk, p: &Part) -> u64 {
    let (_, last) = usable_bytes(d);
    let end = p.start + p.size;
    d.parts.iter().map(|q| q.start).filter(|&s| s >= end).min().unwrap_or(last).min(last).saturating_sub(end)
}

/// The best section to shrink: Windows before Linux, then the one that has the most left afterwards. None when nothing
/// on the drive can give enough in one piece.
pub fn shrink(d: &Disk) -> Option<Shrink> {
    if drive(d).is_some() {
        return None;
    }
    let plan = |p: &Part| -> Option<(bool, u64, Shrink)> {
        let with = match p.fs.as_str() {
            "NTFS" => With::Windows { locked: false },
            "BitLocker" => With::Windows { locked: true },
            "ext4" | "ext3" | "Btrfs" => With::Linux,
            _ => return None,
        };
        if p.reserved {
            return None;
        }
        // one MiB more on each side for the rounding: ours to whole MiB, theirs to whole clusters
        let missing = (need_beside() + 2 * MIB).saturating_sub(free_behind(d, p)).div_ceil(MIB);
        // a round number is easier to type, when there is room for it
        let round = missing.div_ceil(1000) * 1000;
        let mib = [round, missing].into_iter().find(|m| p.size >= m * MIB + LEAVE)?;
        Some((matches!(with, With::Windows { .. }), p.size - mib * MIB, Shrink { number: p.number, mib, with }))
    };
    d.parts.iter().filter_map(plan).max_by_key(|(windows, left, _)| (*windows, *left)).map(|(_, _, s)| s)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn disk(parts: Vec<Part>, gib: u64) -> Disk {
        Disk { id: "nvme0n1".into(), model: "Test".into(), serial: "S1".into(), size: gib * GIB, bus: Bus::Nvme, rotational: false, table: "GPT".into(), parts, systems: vec![], refusal: None, generation: "1".into(), loader: false, unrecognised: false, table_id: 0, guid: String::new(), usable: None, twin: false, asleep_elsewhere: false, erasing: false }
    }
    fn part(number: u32, start: u64, size: u64, fs: &str) -> Part {
        Part { number, start, size, kind: "Microsoft basic data".into(), name: String::new(), fs: fs.into(), label: String::new(), reserved: false, replaceable: true, blank: false, pending: false, windows: false, asleep: false, given_up: false }
    }

    #[test]
    fn every_piece_is_listed_in_order_with_its_reason() {
        let mut esp = part(1, MIB, 512 * MIB, "FAT32");
        esp.reserved = true;
        let mut empty = part(5, 300 * GIB, 150 * GIB, "");
        empty.blank = true;
        let d = disk(vec![esp, part(3, 10 * GIB, 90 * GIB, "NTFS"), part(2, 100 * GIB, 50 * GIB, "BitLocker"), part(4, 150 * GIB, 150 * GIB, ""), empty], 600);
        let got: Vec<(Option<u32>, Option<Why>)> = stretches(&d).into_iter().map(|s| (s.number, s.why)).collect();
        let gap = 10 * GIB - 513 * MIB;
        assert_eq!(got, [
            (Some(1), Some(Why::Needed)),
            (None, Some(Why::TooSmall { missing: need_beside() - gap })),
            (Some(3), Some(Why::HasData)),
            (Some(2), Some(Why::Locked)),
            (Some(4), Some(Why::Unknown)),
            (Some(5), None),
            (None, None),
        ]);
        let offered: Vec<Vec<u32>> = regions(&d).into_iter().map(|r| r.gone).collect();
        assert_eq!(offered, [vec![], vec![5]], "free space first");
    }

    fn marks(d: &Disk, m: &[u32]) -> Result<(u64, u64, Vec<u32>), NoPlan> {
        plan(d, m).map(|r| (r.start, r.size, r.gone))
    }

    #[test]
    fn sections_and_the_free_space_they_touch_become_one_place() {
        // [esp][free 9.5][3 NTFS 60][4 ext4 60][free 10][5 swap 4][6 ext4 200][free to 600]
        let mut esp = part(1, MIB, 512 * MIB, "FAT32");
        esp.reserved = true;
        let d = disk(vec![esp, part(3, 10 * GIB, 60 * GIB, "NTFS"), part(4, 70 * GIB, 60 * GIB, "ext4"), part(5, 140 * GIB, 4 * GIB, "swap"), part(6, 144 * GIB, 200 * GIB, "ext4")], 600);
        let end = 600 * GIB - MIB;
        assert_eq!(marks(&d, &[]), Err(NoPlan::Nothing));
        // one alone, with the free space beside it, and two that touch, in any order and named twice
        assert_eq!(marks(&d, &[3]), Err(NoPlan::TooSmall { size: 70 * GIB - 513 * MIB, missing: need_beside() - (70 * GIB - 513 * MIB) }));
        assert_eq!(marks(&d, &[4, 3, 4]), Ok((513 * MIB, 140 * GIB - 513 * MIB, vec![3, 4])));
        // over the free space between them
        assert_eq!(marks(&d, &[4, 5]), Err(NoPlan::TooSmall { size: 74 * GIB, missing: need_beside() - 74 * GIB }));
        assert_eq!(marks(&d, &[6]), Ok((144 * GIB, end - 144 * GIB, vec![6])));
        assert_eq!(marks(&d, &[3, 4, 5, 6]), Ok((513 * MIB, end - 513 * MIB, vec![3, 4, 5, 6])));
        // something that stays between them; one that isn't needed is never deleted along the way
        assert_eq!(marks(&d, &[3, 6]), Err(NoPlan::Apart));
        assert_eq!(marks(&d, &[3, 5, 6]), Err(NoPlan::Apart));
        // what may not go, what isn't there, and a drive nothing can go next to
        assert_eq!(marks(&d, &[1]), Err(NoPlan::Refused));
        assert_eq!(marks(&d, &[1, 3, 4]), Err(NoPlan::Refused));
        assert_eq!(marks(&d, &[6, 9]), Err(NoPlan::Refused));
        for f in [|d: &mut Disk| d.table = "MBR".into(), |d: &mut Disk| d.table = GPT_ODD.into(), |d: &mut Disk| d.bus = Bus::Usb, |d: &mut Disk| d.refusal = Some(Refusal::InUse)] {
            let mut x = d.clone();
            f(&mut x);
            assert_eq!(marks(&x, &[6]), Err(NoPlan::Refused));
        }
        // a table without room for our entries
        let mut full = d.clone();
        full.parts.extend((7..=128).map(|n| part(n, 599 * GIB + n as u64 * MIB, MIB, "ext4")));
        assert_eq!(marks(&full, &[6]), Err(NoPlan::Refused));
        assert!(regions(&full).is_empty());
    }

    #[test]
    fn what_may_be_deleted_and_what_has_to_be_said() {
        let with = |f: &dyn Fn(&mut Part)| {
            let mut p = part(3, MIB, 200 * GIB, "NTFS");
            f(&mut p);
            may_delete(&p)
        };
        assert_eq!(with(&|_| {}), Ok(Risk::Known));
        assert_eq!(with(&|p| p.reserved = true), Err(Why::Needed));
        assert_eq!(with(&|p| p.number = 0), Err(Why::Needed));
        assert_eq!(with(&|p| (p.reserved, p.blank, p.fs) = (true, true, String::new())), Err(Why::Needed), "even when it looks empty");
        assert_eq!(with(&|p| p.fs = "BitLocker".into()), Ok(Risk::Locked));
        assert_eq!(with(&|p| p.fs = "encrypted (LUKS)".into()), Ok(Risk::Locked));
        assert_eq!(with(&|p| p.fs = "LVM".into()), Ok(Risk::Piece));
        assert_eq!(with(&|p| p.replaceable = false), Err(Why::OtherKind));
        assert_eq!(with(&|p| (p.replaceable, p.blank, p.fs) = (false, true, String::new())), Err(Why::OtherKind), "even when it looks empty");
        assert_eq!(with(&|p| p.fs = String::new()), Ok(Risk::Unknown));
        assert_eq!(with(&|p| (p.fs, p.blank) = (String::new(), true)), Ok(Risk::Known), "nothing in it");
    }

    #[test]
    fn a_place_that_deletes_is_never_offered_as_one_that_does_not() {
        let d = disk(vec![part(1, MIB, 300 * GIB, "NTFS"), part(2, 300 * GIB + MIB, 200 * GIB, "ext4")], 501);
        let r = plan(&d, &[1]).unwrap();
        assert!(offered(&d, &Place::Instead(r.clone())));
        assert!(!offered(&d, &Place::Beside(r.clone())), "the plain way can't delete it, whoever asks");
        // the place has to be exactly what deleting these sections makes
        for x in [Region { gone: vec![], ..r.clone() }, Region { gone: vec![1, 2], ..r.clone() }, Region { gone: vec![2], ..r.clone() }, Region { size: r.size + MIB, ..r.clone() }, Region { start: r.start + MIB, ..r.clone() }] {
            assert!(!offered(&d, &Place::Instead(x.clone())) && !offered(&d, &Place::Beside(x.clone())), "{x:?}");
        }
        // and the drive what it was
        assert!(unchanged(&d, &d.clone()));
        for f in [|d: &mut Disk| d.table_id = 1, |d: &mut Disk| d.serial = "x".into(), |d: &mut Disk| d.generation = "x".into(), |d: &mut Disk| d.parts[1].fs = "XFS".into(), |d: &mut Disk| d.parts[1].size -= 512] {
            let mut x = d.clone();
            f(&mut x);
            assert!(!unchanged(&x, &d));
        }
    }

    /// Thousands of made-up drives and marks: a place never touches what stays, is big enough, and is as big as it can be.
    #[test]
    fn no_place_ever_touches_what_stays() {
        let mut seed = 0x9E37_79B9_7F4A_7C15u64;
        let mut rnd = move |n: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed % n
        };
        let mut found = 0;
        for _ in 0..20_000 {
            let gib = 200 + rnd(400);
            let (mut at, mut parts) = (34 * 512 + rnd(3) * 1007 * 512, vec![]);
            for number in 1..=1 + rnd(7) as u32 {
                at += [0, 0, 512 * rnd(5000), rnd(120) * GIB][rnd(4) as usize];
                let size = [512 * (1 + rnd(4000)), (1 + rnd(150)) * GIB + 512 * rnd(3000)][rnd(2) as usize];
                if at + size > gib * GIB - 34 * 512 {
                    break;
                }
                let mut p = part(number, at, size, ["NTFS", "ext4", "", "BitLocker"][rnd(4) as usize]);
                (p.reserved, p.blank) = (rnd(6) == 0, p.fs.is_empty() && rnd(2) == 0);
                parts.push(p);
                at += size;
            }
            let k = rnd(parts.len().max(1) as u64) as usize;
            parts.rotate_left(k); // the table need not be in the order of the drive
            let d = disk(parts, gib);
            let marked: Vec<u32> = d.parts.iter().filter(|_| rnd(2) == 0).map(|p| p.number).collect();
            for r in plan(&d, &marked).into_iter().chain(regions(&d)) {
                found += 1;
                assert!(r.size >= need_beside() && r.start % MIB == 0 && r.size % MIB == 0 && r.start >= MIB && r.start + r.size <= d.size - 34 * 512);
                for p in d.kept(&r) {
                    assert!(p.start + p.size <= r.start || r.start + r.size <= p.start, "{d:?} {marked:?} {r:?}");
                }
                for p in d.gone(&r) {
                    assert!(!p.reserved);
                    assert!(p.start < r.start + r.size && r.start < p.start + p.size || p.size < 2 * MIB, "a section that goes is part of the place: {r:?} {p:?}");
                }
            }
        }
        assert!(found > 1000, "{found}");
    }

    /// B5: after Stop the build area is given back to an SSD and reads as zeros. The next installation must not go inside it.
    #[test]
    fn nothing_goes_into_or_next_to_an_unfinished_installation() {
        use crate::gpt::{NAME_BUILD, NAME_ESP, NAME_MACOS};
        let ours = |number, start, size, kind: &str, name: &str, fs: &str, blank| Part { kind: kind.into(), name: name.into(), blank, ..part(number, start, size, fs) };
        let triple = |from: u32, at: u64| vec![ours(from, at, GIB, "Linux filesystem", NAME_ESP, "FAT32", false), ours(from + 1, at + GIB, 100 * GIB, "Linux filesystem", NAME_MACOS, "", false), ours(from + 2, at + 101 * GIB, 300 * GIB, "Encrypted Linux", NAME_BUILD, "", true)];
        let alone = disk(triple(1, MIB), 900);
        let mut beside = disk(vec![part(1, MIB, 100 * GIB, "NTFS")], 900);
        beside.parts.extend(triple(2, 110 * GIB));
        for d in [&alone, &beside] {
            assert_eq!(drive(d), Some(DriveWhy::Unfinished));
            assert!(regions(d).is_empty() && plan(d, &[d.parts.len() as u32]) == Err(NoPlan::Refused));
            assert!(offered(d, &Place::Whole));
        }
        // with one of the three gone nobody can say "Start over", but the build area is still not an empty partition
        let mut rest = beside.clone();
        rest.parts.remove(1);
        assert_eq!(drive(&rest), None);
        assert!(regions(&rest).iter().all(|r| r.gone.is_empty()), "{:?}", regions(&rest));
        assert!(plan(&rest, &[4]).is_ok(), "it can be deleted by name");
    }

    #[test]
    fn what_a_sleeping_windows_may_have_open_is_not_deleted() {
        let mut windows = part(1, MIB, 150 * GIB, "NTFS");
        windows.asleep = true;
        let mut d = disk(vec![windows, part(2, 151 * GIB, 150 * GIB, "ReFS"), part(3, 302 * GIB, 150 * GIB, "ext4"), part(4, 453 * GIB, 146 * GIB, "exFAT")], 800);
        for n in [2, 4] {
            assert_eq!(plan(&d, &[n]), Err(NoPlan::Asleep), "{n}");
        }
        // what Windows can't read it hasn't open; what goes together with it is never written to again; empty space is empty
        assert!(plan(&d, &[3]).is_ok() && plan(&d, &[1]).is_ok() && plan(&d, &[1, 2]).is_ok());
        assert!(regions(&d).iter().any(|r| r.gone.is_empty()));
        assert!(offered(&d, &Place::Whole), "it goes with the drive");
        // on another drive it stays, whatever goes here
        d.parts[0].asleep = false;
        assert!(plan(&d, &[2]).is_ok());
        d.asleep_elsewhere = true;
        assert!(plan(&d, &[1, 2]) == Err(NoPlan::Asleep) && plan(&d, &[3]).is_ok());
        assert!(!offered(&d, &Place::Whole));
        d.parts.retain(|p| p.fs == "ext4");
        assert!(offered(&d, &Place::Whole));
    }

    #[test]
    fn a_drive_gives_its_reason() {
        let d = disk(vec![part(1, MIB, 10 * GIB, "NTFS")], 600);
        assert_eq!(drive(&d), None);
        let with = |f: &dyn Fn(&mut Disk)| {
            let mut x = d.clone();
            f(&mut x);
            assert!(regions(&x).is_empty() || drive(&x).is_none());
            assert!(drive(&x).is_none() || shrink(&x).is_none());
            drive(&x)
        };
        assert_eq!(with(&|d| d.table = "MBR".into()), Some(DriveWhy::OldTable));
        assert_eq!(with(&|d| d.table = GPT_ODD.into()), Some(DriveWhy::OddTable));
        assert_eq!(with(&|d| d.table = String::new()), Some(DriveWhy::NoTable));
        assert_eq!(with(&|d| d.bus = Bus::Usb), Some(DriveWhy::NotInternal));
        assert_eq!(with(&|d| d.refusal = Some(Refusal::InUse)), Some(DriveWhy::Refused(Refusal::InUse)));
        assert_eq!(with(&|d| d.refusal = Some(Refusal::TooSmall { need: 1 })), None);
    }

    /// Does what the number says and looks whether the place is offered then, and not with one step less.
    fn shrunk(d: &Disk, s: &Shrink, mib: u64) -> Disk {
        let mut d = d.clone();
        d.parts.iter_mut().find(|p| p.number == s.number).unwrap().size -= mib * MIB;
        d
    }

    #[test]
    fn shrinking_by_the_number_that_is_said_makes_enough_room() {
        // odd sectors at the ends, a recovery section behind Windows, free space of many sizes between
        for free in [0, 1, 700 * MIB, 12 * GIB + 3 * 512, need_beside() - MIB] {
            let start = 117 * MIB;
            let size = 400 * GIB - 7 * 512;
            let mut rec = part(4, start + size + free, GIB, "NTFS");
            rec.reserved = true;
            let d = disk(vec![part(3, start, size, "NTFS"), rec], 420 + free.div_ceil(GIB));
            assert!(regions(&d).is_empty(), "{free}");
            let s = shrink(&d).unwrap();
            assert_eq!((s.number, s.with), (3, With::Windows { locked: false }));
            assert_eq!(regions(&shrunk(&d, &s, s.mib)).len(), 1, "{free}: {} is enough", s.mib);
            assert!(regions(&shrunk(&d, &s, s.mib.saturating_sub(1003))).is_empty(), "{free}: {} is not far too much", s.mib);
        }
    }

    #[test]
    fn only_a_section_that_can_give_enough_is_named() {
        let need = need_beside() / GIB + 1;
        // too small to give enough: nothing is said rather than something impossible
        assert_eq!(shrink(&disk(vec![part(1, MIB, (need + 10) * GIB, "NTFS")], need + 11)), None);
        // what cannot be made smaller (XFS, a locked Linux volume, unknown) is not named
        for fs in ["XFS", "encrypted (LUKS)", "LVM", "APFS", ""] {
            assert_eq!(shrink(&disk(vec![part(1, MIB, 900 * GIB, fs)], 901)), None, "{fs}");
        }
        let both = disk(vec![part(1, MIB, 500 * GIB, "ext4"), part(2, 501 * GIB, 300 * GIB, "BitLocker")], 802);
        assert_eq!(shrink(&both).map(|s| (s.number, s.with)), Some((2, With::Windows { locked: true })), "Windows can do it itself");
    }
}
