//! What the drive screen says about places that are not offered, and how to make room: the rules of `offer.rs` in plain
//! words.

use crate::model::*;
use crate::offer::{self, DriveWhy, Shrink, Stretch, Why, With};

/// Free space that is called none at all: the small rests every partitioning program leaves.
const NOTHING: u64 = GIB;

/// Who has the drive now, for "next to Windows".
pub fn who(d: &Disk) -> String {
    let real: Vec<&str> = d.systems.iter().map(|s| s.as_str()).filter(|s| *s != UNFINISHED).collect();
    if real.is_empty() { "what’s on it".into() } else { real.join(" and ") }
}

/// What a person calls a partition. "(C:)" is the letter a Windows gives the partition it is installed in; a letter of any
/// other partition is not written on the drive, so none is claimed.
pub fn name(p: &Part) -> String {
    use crate::gpt::{NAME_BUILD, NAME_ESP, NAME_MACOS};
    let labelled = |what: &str| if p.label.is_empty() { what.to_string() } else { format!("{what} “{}”", p.label) };
    if p.given_up {
        return "Deleted, not finished".into();
    }
    match (p.kind.as_str(), p.name.as_str()) {
        ("EFI system", NAME_ESP) => return "Start-up files for macOS".into(),
        ("EFI system", _) => return "Start-up files (EFI)".into(),
        ("Microsoft reserved", _) => return "Reserved by Windows".into(),
        ("Windows recovery", _) => return "Windows recovery".into(),
        ("BIOS boot", _) => return "Start-up files (BIOS)".into(),
        ("Linux boot loader", _) => return "Start-up files for Linux".into(),
        ("Linux filesystem" | "Encrypted Linux", NAME_ESP | NAME_MACOS | NAME_BUILD) => return "Unfinished macOS installation".into(),
        _ => {}
    }
    if p.windows {
        return if p.label.is_empty() || p.label == "Windows" { "Windows (C:)".into() } else { format!("Windows (C:) “{}”", p.label) };
    }
    match p.fs.as_str() {
        "NTFS" | "exFAT" if p.reserved && p.label.to_lowercase().contains("recovery") => labelled("Recovery"),
        "NTFS" => labelled("Windows files"),
        "BitLocker" => "Windows, locked with BitLocker".into(),
        "ReFS" => "Windows Dev Drive".into(),
        "exFAT" | "FAT32" | "FAT" => labelled("Files"),
        "encrypted (LUKS)" => "Linux, locked".into(),
        "LVM" => "Linux (LVM)".into(),
        "swap" => "Linux swap space".into(),
        "APFS" => "macOS".into(),
        "Mac OS Extended" => "Mac files".into(),
        "" if p.blank => "Nothing in it".into(),
        "" => match p.kind.as_str() {
            "Linux swap" => "Linux swap space".into(),
            "APFS" => "macOS".into(),
            "Linux LVM" => "Linux (LVM)".into(),
            _ if p.number == 0 => "Something we don’t recognise".into(),
            _ => format!("Partition {}, not recognised", p.number),
        },
        _ if p.kind == "Linux home" => labelled("Linux home folders"),
        _ => labelled("Linux"),
    }
}

/// How a Windows is shut down for real.
pub const WAKE: &str = "Start Windows, hold Shift, and choose Shut down. Then start this installer again.";

/// A Windows of this PC only sleeps: what is to be said about that when nothing it may have open is deleted (which isn't
/// possible, `offer::held`). None when every Windows goes, or was shut down for real.
pub fn sleeping(all: &[Disk], d: &Disk, gone: &[u32]) -> Option<String> {
    let stays = |on: &Disk, p: &Part| on.id != d.id || !gone.contains(&p.number);
    let left = |f: &dyn Fn(&Part) -> bool| all.iter().any(|on| on.parts.iter().any(|p| f(p) && stays(on, p)));
    if left(&|p| p.asleep) {
        Some(format!("Windows on this PC isn’t fully shut down, only sleeping. It’s safer to shut it down first. {WAKE}"))
    } else if !gone.is_empty() && left(&|p| p.fs == "BitLocker") {
        Some(format!("If Windows is on this PC, make sure it’s fully shut down. Otherwise it may still use what you delete, and damage macOS later. {WAKE}"))
    } else {
        None
    }
}

/// An installation was cut off while it was making room: what state the drive is in.
pub fn cut_off(d: &Disk) -> Option<String> {
    let gone = d.parts.iter().filter(|p| p.given_up).map(|p| human_size(p.size)).collect::<Vec<_>>();
    (!gone.is_empty()).then(|| format!("An installation stopped here while it was making room, perhaps because the power went. The {} it was deleting ({}) can’t be used any more. Everything else on the drive is as it was. To go on, choose {} again below.", if gone.len() == 1 { "partition" } else { "partitions" }, gone.join(", "), if gone.len() == 1 { "it" } else { "them" }))
}

/// A copy of this drive is attached too: easy to take one for the other.
pub fn copies(all: &[Disk], d: &Disk) -> Option<String> {
    let c = crate::model::copies(all, d);
    let end = |d: &Disk| d.serial.trim().chars().rev().take(6).collect::<Vec<_>>().into_iter().rev().collect::<String>();
    let names: Vec<String> = c.iter().map(|o| format!("the {} with the serial number ending in {}", o.friendly(), end(o))).collect();
    (!names.is_empty()).then(|| format!("This drive has an exact copy in this PC: {}. This one’s serial number ends in {}. They may also belong together as a mirror (RAID): then changing one damages both. Go on only if you know that they don’t, and that this is the right one.", names.join(" and "), end(d)))
}

/// What has to be said about a section besides its name before it is deleted.
pub fn risk(r: offer::Risk) -> Option<&'static str> {
    match r {
        offer::Risk::Known => None,
        offer::Risk::Locked => Some("It’s locked, so the installer can’t see what’s in it. Everything in it is lost, and there’s no way to look first."),
        offer::Risk::Unknown => Some("There’s something in it that the installer doesn’t recognise. It may be somebody’s files, and they are lost."),
        offer::Risk::Piece => Some("It may be one piece of a volume that goes on in other partitions or on another drive. All of that volume is lost with it."),
    }
}

/// Why the marked sections make no place yet.
pub fn no_plan(why: &offer::NoPlan) -> String {
    match why {
        offer::NoPlan::Nothing => "Tick what may be deleted.".into(),
        offer::NoPlan::Refused => "This can’t be done on this drive.".into(),
        offer::NoPlan::Asleep => format!("Windows isn’t fully shut down, only sleeping, and may still use this partition. It can’t be deleted now, because Windows could damage macOS later. {WAKE}"),
        offer::NoPlan::Apart => "Something that stays lies between them, and macOS needs one piece. Untick one side.".into(),
        offer::NoPlan::TooSmall { size, missing } => format!("That makes {} in one piece, {} too little.", human_size(*size), human_size_needed(*missing)),
    }
}

/// Why a refused drive can't be used at all, and what to do about it.
pub fn refusal(r: &Refusal, size: u64) -> String {
    match r {
        Refusal::BootMedium => "This is the installer’s own USB drive.".into(),
        Refusal::External => "This is a removable drive. macOS goes on a drive inside the PC, or on an empty USB drive.".into(),
        Refusal::UsbNotEmpty => "This USB drive isn’t empty. The easiest way is to use a new, empty one. To use this one, first save what you need from it, then overwrite the whole drive with zeros on another computer. Deleting the files or formatting it isn’t enough.".into(),
        Refusal::TooSmall { need } => format!("This drive is {} too small. macOS needs a drive of {} or larger.", human_size_needed(need.saturating_sub(size)), human_size_needed(*need)),
        Refusal::ReadOnly => "This drive can’t be written to right now. It may have a write-protect switch, or it may be failing. Use another drive.".into(),
        Refusal::Sector(n) => format!("This drive stores data in blocks of {n} bytes, and the installer can only use drives with blocks of 512. Use another drive."),
        Refusal::InUse => "Something on this drive is in use. Restart the PC from the installer’s USB drive and try again.".into(),
        Refusal::NoSerial => "This drive doesn’t report a serial number, so the installer can’t be sure it always has the right one. Use another drive.".into(),
        Refusal::Group => "This drive works together with another drive as one (RAID or similar). Erasing it could destroy what’s on the other one too. Use another drive.".into(),
        Refusal::SameSerial => "Another drive here has the same serial number. Unplug one of the two, then choose Look again.".into(),
    }
}

/// Why macOS can't go next to what is on this drive, in one or two sentences. None when it can, and when there is
/// nothing on the drive to keep.
pub fn no_room(d: &Disk) -> Option<String> {
    Some(match offer::drive(d) {
        Some(DriveWhy::Refused(r)) => refusal(&r, d.size),
        Some(DriveWhy::NoTable) if d.parts.is_empty() && !d.unrecognised => return None,
        Some(DriveWhy::NoTable) => "This drive isn’t divided into partitions, so nothing can go next to what’s on it.".into(),
        Some(DriveWhy::NotInternal) => "That only works on a normal hard disk or SSD inside the PC.".into(),
        Some(DriveWhy::Twin) => "Another drive in this PC has the same serial number, so the installer can’t be sure which of the two it would change. Shut the PC down, disconnect the other one and start again.".into(),
        Some(DriveWhy::Erasing) => "An installation stopped while it was erasing this drive, perhaps because the power went. What was on it can’t be used any more.".into(),
        Some(DriveWhy::Unfinished) => "An installation of macOS was started on this drive and never finished. First choose Start over… below the drive: it gives back the room, and leaves everything else on the drive as it is.".into(),
        Some(DriveWhy::OldTable) => "The drive uses an old way of dividing itself up (MBR). That only works with the newer one (GPT).".into(),
        Some(DriveWhy::OddTable) => "The drive’s list of partitions is damaged or unusual, so the installer doesn’t touch it. Your files are most likely still there.".into(),
        None if d.parts.is_empty() || !offer::regions(d).is_empty() => return None,
        None => {
            let free: Vec<u64> = offer::stretches(d).iter().filter(|s| s.number.is_none() && s.size >= NOTHING).map(|s| s.size).collect();
            let need = human_size_needed(offer::need_beside());
            match (free.iter().max(), free.len()) {
                (None, _) => format!("There’s no empty space, and macOS needs {need}."),
                (Some(m), 1) => format!("There’s {} of empty space, and macOS needs {need}.", human_size(*m)),
                (Some(m), n) => format!("The empty space is in {n} pieces. The largest is {}, and macOS needs {need} in one piece.", human_size(*m)),
            }
        }
    })
}

/// One piece of a drive that is not offered: what it is, and why.
pub fn why(s: &Stretch) -> Option<String> {
    Some(match s.why? {
        Why::Needed => "Needed to start or repair the PC. Never touched.".into(),
        Why::OtherKind => "A kind of partition the installer doesn’t know. Never touched.".into(),
        Why::HasData => "Has files on it.".into(),
        Why::Locked => "Locked. Only the system it belongs to can open it.".into(),
        Why::Unknown => "Has something on it we don’t recognise.".into(),
        Why::TooSmall { missing } => format!("{} too small.", human_size_needed(missing)),
    })
}

/// How to make room, step by step. Empty when there is no way that leaves everything on the drive.
pub fn steps(d: &Disk) -> Vec<(String, String)> {
    let step = |t: &str, b: String| (t.to_string(), b);
    let again = || step("Come back here", "Start the PC from this USB drive again. The free space is then offered on this screen.".into());
    if !offer::regions(d).is_empty() {
        return vec![];
    }
    if offer::drive(d) == Some(DriveWhy::OldTable) && d.systems.iter().any(|s| s == "Windows") {
        return vec![
            step("Save your files somewhere else first", "The next step changes how the PC starts Windows.".into()),
            step("Let Windows convert the drive", "Windows 10 and 11 have a tool for this called mbr2gpt, which keeps your files. Search the web for “mbr2gpt” and follow Microsoft’s own page. Afterwards the PC has to be set to start with UEFI.".into()),
            step("Come back here", "Start the PC from this USB drive again. This screen then says how much free space is needed.".into()),
        ];
    }
    if offer::drive(d) == Some(DriveWhy::OddTable) {
        // the drive keeps the list twice, and UEFI firmware writes the damaged first copy anew from the second when it starts.
        // The installer doesn't: it can't tell whose change was cut off, and this may be the only copy of somebody's files
        return vec![
            step("Turn the PC off and on again", "Start it from this USB drive once more. The drive keeps a second copy of the list, and many PCs mend the first one from it while they start.".into()),
            step("If the system on this drive still starts, save your files", "Copy them to another drive before anything else. Then this drive can be erased and used.".into()),
            step("If it doesn’t start, don’t erase or format the drive", "Ask on the Anathema Discord or somebody who knows about drives. Programs such as gdisk can bring the list back from the second copy.".into()),
        ];
    }
    let Some(Shrink { number, mib, with }) = offer::shrink(d) else { return vec![] };
    let p = d.parts.iter().find(|p| p.number == number);
    let size = p.map(|p| human_size(p.size)).unwrap_or_default();
    match with {
        With::Windows { locked } => {
            let mut v = vec![];
            if locked {
                v.push(step("In Windows, turn off BitLocker", "Search for “BitLocker” or “Device encryption” in Settings, turn it off and wait until it’s done. You can turn it on again later.".into()));
            }
            v.push(step("Open Disk Management", "In Windows, right-click the Start button and choose Disk Management.".into()));
            v.push(step("Choose Shrink Volume", format!("Right-click the {size} partition{}, choose Shrink Volume and type {mib} as the amount of space to shrink in MB. If Windows offers less than that, move large files to another drive and try again.", p.filter(|p| !p.label.is_empty()).map(|p| format!(" called “{}”", p.label)).unwrap_or_default())));
            v.push(step("Leave the new space empty", "Don’t create a new volume in it. Then restart Windows once.".into()));
            v.push(again());
            v
        }
        With::Linux => vec![
            step("Save your files somewhere else first", String::new()),
            step("Start the PC from a Linux USB drive", "Linux can’t make its own partition smaller while it’s running from it. Then open GParted.".into()),
            step("Make the Linux partition smaller", format!("Choose the {size} partition, then Resize/Move, and type {} as the free space following. Leave the new space empty.", mib + p.map_or(0, |p| offer::free_behind(d, p) / MIB))),
            again(),
        ],
    }
}

/// What to do when there are no steps that keep everything.
pub fn otherwise(d: &Disk) -> &'static str {
    match offer::drive(d) {
        Some(DriveWhy::Refused(_)) => "Use another drive.",
        Some(DriveWhy::Erasing) if d.refusal.is_none() => "Erase the whole drive to go on.",
        Some(DriveWhy::Unfinished) => "Close this, and choose Start over… below the drive.",
        Some(DriveWhy::OldTable) if d.refusal.is_none() => "You can use another drive, or save your files somewhere else and erase this one.",
        _ if d.refusal.is_none() => "The partitions on this drive can’t be made small enough to give macOS its room. You can use another drive, or save your files somewhere else and erase this one.",
        _ => "The partitions on this drive can’t be made small enough to give macOS its room. Use another drive.",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn disk(table: &str, parts: Vec<Part>, gib: u64) -> Disk {
        Disk { id: "sda".into(), model: "Test".into(), serial: "S1".into(), size: gib * GIB, bus: Bus::Sata, rotational: false, table: table.into(), parts, systems: vec!["Windows".into()], refusal: None, generation: "1".into(), loader: false, unrecognised: false, table_id: 0, guid: String::new(), usable: None, twin: false, asleep_elsewhere: false, erasing: false }
    }
    fn part(number: u32, start: u64, size: u64, fs: &str) -> Part {
        Part { number, start, size, kind: "Microsoft basic data".into(), name: String::new(), fs: fs.into(), label: "Data".into(), reserved: false, replaceable: true, blank: false, pending: false, windows: false, asleep: false, given_up: false }
    }

    #[test]
    fn a_full_windows_drive_says_how_much_is_missing_and_the_number_to_type() {
        let d = disk("GPT", vec![part(1, MIB, 499 * GIB, "NTFS")], 500);
        assert!(no_room(&d).unwrap().contains(&human_size_needed(offer::need_beside())));
        let s = steps(&d);
        let mib = offer::shrink(&d).unwrap().mib;
        assert!(s.iter().any(|(t, b)| t == "Choose Shrink Volume" && b.contains(&format!("type {mib} as"))), "{s:?}");
        assert!(!s[0].0.contains("BitLocker"));
        let d = disk("GPT", vec![part(1, MIB, 499 * GIB, "BitLocker")], 500);
        assert!(steps(&d)[0].0.contains("turn off BitLocker"));
    }

    #[test]
    fn free_space_in_pieces_is_explained() {
        let d = disk("GPT", vec![part(1, 40 * GIB, 100 * GIB, "ext4"), part(2, 180 * GIB, 20 * GIB, "ext4")], 200);
        let t = no_room(&d).unwrap();
        assert!(t.contains("2 pieces") && t.contains(&human_size(40 * GIB)), "{t}");
    }

    #[test]
    fn an_old_table_is_explained_and_a_usable_drive_needs_no_words() {
        assert!(no_room(&disk("MBR", vec![part(1, MIB, 100 * GIB, "NTFS")], 500)).unwrap().contains("MBR"));
        assert!(steps(&disk("MBR", vec![part(1, MIB, 100 * GIB, "NTFS")], 500))[1].1.contains("mbr2gpt"));
        let roomy = disk("GPT", vec![part(1, MIB, 100 * GIB, "NTFS")], 500);
        assert_eq!(no_room(&roomy), None);
        assert!(steps(&roomy).is_empty());
        assert_eq!(no_room(&disk("", vec![], 500)), None, "an empty drive has nothing to go next to");
    }

    #[test]
    fn a_damaged_table_is_never_answered_with_making_sections_smaller_or_erasing_first() {
        let d = disk(GPT_ODD, vec![part(1, MIB, 499 * GIB, "NTFS")], 500);
        let t: String = steps(&d).into_iter().map(|(t, b)| format!("{t}. {b} ")).collect();
        assert!(t.contains("don’t erase or format") && t.contains("save your files") && !t.contains("Shrink"), "{t}");
        assert!(!otherwise(&disk("MBR", vec![part(1, MIB, 499 * GIB, "ext4")], 500)).contains("small enough"), "room is not what is missing there");
    }

    /// Every reason there is, on a drive with every kind of piece: each has words, and none of them a word from the workshop.
    #[test]
    fn every_reason_has_plain_words() {
        let mut all: Vec<String> = [Refusal::BootMedium, Refusal::External, Refusal::TooSmall { need: offer::need_whole() }, Refusal::ReadOnly, Refusal::Sector(4096), Refusal::InUse, Refusal::NoSerial, Refusal::SameSerial, Refusal::Group, Refusal::UsbNotEmpty].iter().map(|r| refusal(r, 60 * GIB)).collect();
        for w in [Why::Needed, Why::HasData, Why::Locked, Why::Unknown, Why::TooSmall { missing: 5 * GIB }] {
            all.push(why(&Stretch { start: 0, size: GIB, number: None, why: Some(w) }).unwrap());
        }
        for fs in ["NTFS", "BitLocker", "ext4", "XFS"] {
            for table in ["GPT", "MBR", GPT_ODD, ""] {
                let d = disk(table, vec![part(1, MIB, 499 * GIB, fs)], 500);
                all.push(no_room(&d).unwrap());
                all.extend(steps(&d).into_iter().map(|(t, b)| format!("{t}. {b}")));
                all.push(otherwise(&d).into());
            }
        }
        for t in &all {
            assert!(t.len() > 10, "{t:?}");
            for bad in ["ection", "sector", "GUID", "volume group", " mount", "LBA", "MiB", "  "] {
                assert!(!t.contains(bad), "{bad:?} in {t:?}");
            }
        }
    }
}
