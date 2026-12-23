//! A UEFI boot entry for the new installation, as the firmware's own variables. An entry for the new boot partition is
//! added (or the one already made for it found again, by label and partition id, and reused with its number and its
//! place), made the next boot only (BootNext), and put at the END of the boot order: ours is never put first, and the
//! PC's boot menu lists macOS. Nothing else in the order is moved, and no
//! other system's entry is removed or rewritten. The removable path on the boot partition stays the fallback when the
//! firmware forgets the entry.
//!
//! The order is left alone when there is none, or when nothing in it names another system's loader file on a
//! partition. The old system then starts through the firmware's own fallback or through an entry the firmware makes
//! for the drive by itself, and neither is safe to stand behind: ours would come before the fallback, and a firmware
//! that makes its drive entry anew puts it behind ours (OVMF was seen doing that once). Either way macOS would become
//! the default.
//!
//! Leaving the order alone does not keep what the PC starts by itself. The new boot partition has the removable path, so
//! a drive that nothing could start from before can be started now, and a firmware that puts that drive (or its own
//! entry for it) ahead of the other system's opens macOS from the second start on. Seen in OVMF with two drives, the
//! other system behind the target and starting only through the removable path. The screens say so.

use crate::gpt::SECTOR;
use crate::model::BootEntry;
use std::fs;
use std::path::Path;

pub const GLOBAL_VARIABLE: &str = "8be4df61-93ca-11d2-aa0d-00e098032b8c";
/// non-volatile, boot service and runtime access: what the firmware keeps across restarts
pub const ATTRIBUTES: u32 = 0x07;
pub const LOADER_PATH: &str = "\\EFI\\BOOT\\BOOTX64.EFI";

/// The file name of the variable `Boot0003` in the efivarfs folder.
pub fn entry_file(number: u16) -> String {
    format!("Boot{number:04X}-{GLOBAL_VARIABLE}")
}

pub fn next_file() -> String {
    format!("BootNext-{GLOBAL_VARIABLE}")
}

/// The lowest entry number no variable is named for, however the name is written: any case, any number of digits, any
/// vendor.
pub fn free_number<S: AsRef<str>>(names: &[S]) -> Option<u16> {
    let used = named_numbers(names);
    (0..=u16::MAX).find(|n| !used.contains(n))
}

fn named_numbers<S: AsRef<str>>(names: &[S]) -> Vec<u16> {
    names
        .iter()
        .filter_map(|n| {
            let n = n.as_ref();
            // "-" and the vendor's GUID after the name
            let name = n.len().checked_sub(37).and_then(|at| n.get(..at)).unwrap_or(n);
            let digits = name.get(4..).filter(|_| name.get(..4).is_some_and(|b| b.eq_ignore_ascii_case("Boot")))?;
            u32::from_str_radix(digits, 16).ok().and_then(|v| u16::try_from(v).ok())
        })
        .collect()
}

/// The number for a new entry: free as a name, and not spoken of by the boot order or BootNext either. An order can
/// still list an entry that was deleted, and an entry given that number would take over its place, possibly the first.
fn new_number<S: AsRef<str>>(vars: &Path, names: &[S]) -> Option<u16> {
    let mut used = named_numbers(names);
    used.extend([order_file(), next_file()].iter().filter_map(|f| fs::read(vars.join(f)).ok()).flat_map(|f| parse_order(&f)));
    (0..=u16::MAX).find(|n| !used.contains(n))
}

/// An EFI_LOAD_OPTION for a file on a GPT partition: active, the label, then a hard drive device path (the partition
/// by number, place, size and unique id) and the file's path.
pub fn load_option(label: &str, partition: u32, first_lba: u64, sectors: u64, unique: [u8; 16], path: &str) -> Vec<u8> {
    let mut list = Vec::new();
    // media, hard drive: number, start, size, signature, MBR type 2 (GPT), signature type 2 (a GUID)
    list.extend([4u8, 1, 42, 0]);
    list.extend(partition.to_le_bytes());
    list.extend(first_lba.to_le_bytes());
    list.extend(sectors.to_le_bytes());
    list.extend(unique);
    list.extend([2u8, 2]);
    // media, file path
    let file: Vec<u8> = path.encode_utf16().chain([0]).flat_map(|u| u.to_le_bytes()).collect();
    list.extend([4u8, 4]);
    list.extend(((file.len() + 4) as u16).to_le_bytes());
    list.extend(&file);
    // end of the device path
    list.extend([0x7f, 0xff, 4, 0]);
    let mut v = Vec::new();
    v.extend(1u32.to_le_bytes());
    v.extend((list.len() as u16).to_le_bytes());
    v.extend(label.encode_utf16().chain([0]).flat_map(|u| u.to_le_bytes()));
    v.extend(list);
    v
}

pub const LABEL: &str = "Anathema";

pub fn order_file() -> String {
    format!("BootOrder-{GLOBAL_VARIABLE}")
}

/// The label and the device path nodes (type, subtype, data) of an EFI_LOAD_OPTION. None when it is not one.
pub fn parse_option(value: &[u8]) -> Option<(String, Vec<(u8, u8, Vec<u8>)>)> {
    let list_len = u16::from_le_bytes([*value.get(4)?, *value.get(5)?]) as usize;
    let mut label = Vec::new();
    let mut at = 6;
    loop {
        let u = u16::from_le_bytes([*value.get(at)?, *value.get(at + 1)?]);
        at += 2;
        if u == 0 {
            break;
        }
        label.push(u);
    }
    let list = value.get(at..at + list_len)?;
    let (mut nodes, mut i) = (Vec::new(), 0);
    while i + 4 <= list.len() {
        let len = u16::from_le_bytes([list[i + 2], list[i + 3]]) as usize;
        if len < 4 || i + len > list.len() {
            return None;
        }
        if list[i] == 0x7f {
            break;
        }
        nodes.push((list[i], list[i + 1], list[i + 4..i + len].to_vec()));
        i += len;
    }
    Some((String::from_utf16_lossy(&label), nodes))
}

/// The unique id of the GPT partition a load option starts from, when it names one.
pub fn partition_of(nodes: &[(u8, u8, Vec<u8>)]) -> Option<[u8; 16]> {
    nodes.iter().find(|n| n.0 == 4 && n.1 == 1 && n.2.len() == 38 && n.2[37] == 2).map(|n| n.2[20..36].try_into().unwrap())
}

/// Whether a load option is one this installer wrote for one of these partitions: its label and its partition both say so.
pub fn is_ours(value: &[u8], partitions: &[[u8; 16]]) -> bool {
    parse_option(value).is_some_and(|(label, nodes)| label == LABEL && partition_of(&nodes).is_some_and(|p| partitions.contains(&p)))
}

/// Whether a load option names a loader file on a partition (a hard drive node and a file path): what an installed
/// system writes for itself, and what a firmware does not throw away and make anew as it does its own entries for
/// drives, the network and its built-in programs.
pub fn names_a_loader(value: &[u8]) -> bool {
    parse_option(value).is_some_and(|(_, nodes)| partition_of(&nodes).is_some() && nodes.iter().any(|n| n.0 == 4 && n.1 == 4))
}

/// The numbers in a BootOrder variable's file (attributes, then 16-bit numbers).
pub fn parse_order(file: &[u8]) -> Vec<u16> {
    file.get(4..).unwrap_or_default().chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect()
}

fn order_bytes(attributes: &[u8], order: &[u16]) -> Vec<u8> {
    let mut v = attributes.to_vec();
    v.extend(order.iter().flat_map(|n| n.to_le_bytes()));
    v
}

fn entry_numbers(vars: &Path) -> Vec<u16> {
    let names: Vec<String> = fs::read_dir(vars).map(|d| d.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect()).unwrap_or_default();
    let mut v: Vec<u16> = (0..=u16::MAX).filter(|n| names.iter().any(|f| f.eq_ignore_ascii_case(&entry_file(*n)))).collect();
    v.sort();
    v
}

/// Writes a variable's file. One that exists is opened as it is and never truncated first: efivarfs takes the whole
/// value in one write, and a truncation would be a write of its own. A new one is created by its first write.
fn write_var(vars: &Path, name: &str, file: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let path = vars.join(name);
    match fs::OpenOptions::new().write(true).open(&path) {
        Ok(mut f) => {
            f.write_all(file)?;
            // the firmware replaces its variable whole. Only an ordinary folder (the tests' made-up one) keeps what
            // is behind a shorter value, and only there is the rest cut off; efivarfs is never truncated.
            if !is_efivarfs(vars) {
                f.set_len(file.len() as u64)?;
            }
            Ok(())
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => fs::write(&path, file),
        Err(e) => Err(e),
    }
}

fn is_efivarfs(dir: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    let Ok(c) = std::ffi::CString::new(dir.as_os_str().as_bytes()) else { return false };
    let mut st: libc::statfs = unsafe { std::mem::zeroed() };
    // EFIVARFS_MAGIC
    unsafe { libc::statfs(c.as_ptr(), &mut st) == 0 && st.f_type as u64 == 0xde5e_81e4 }
}

fn read_value(vars: &Path, name: &str) -> Option<Vec<u8>> {
    fs::read(vars.join(name)).ok().filter(|b| b.len() >= 4).map(|b| b[4..].to_vec())
}

/// Takes the entries this installer wrote for the given partitions out of the firmware: out of the boot order first,
/// then the "next start" if it points at one, then the entry itself. Entries of anyone else are not touched. Returns
/// the numbers removed. `vars` is the efivarfs folder.
pub fn remove_ours(vars: &Path, partitions: &[[u8; 16]]) -> Vec<u16> {
    let mut gone = Vec::new();
    for n in entry_numbers(vars) {
        let Some(value) = read_value(vars, &entry_file(n)) else { continue };
        if !is_ours(&value, partitions) {
            continue;
        }
        if let Ok(file) = fs::read(vars.join(order_file())) {
            let order = parse_order(&file);
            if order.contains(&n) {
                let rest: Vec<u16> = order.into_iter().filter(|x| *x != n).collect();
                // an entry that cannot be taken out of the order stays whole: an order that names nothing is worse
                if write_var(vars, &order_file(), &order_bytes(&file[..4], &rest)).is_err() {
                    continue;
                }
            }
        }
        if read_value(vars, &next_file()).is_some_and(|v| v == n.to_le_bytes()) {
            let _ = fs::remove_file(vars.join(next_file()));
        }
        if fs::remove_file(vars.join(entry_file(n))).is_ok() {
            gone.push(n);
        }
    }
    gone
}

/// Adds the entry `option` (a load option of ours for `partition`), makes it the next start, and puts it at the end of
/// the boot order when that keeps the PC's own choice what it was. An entry of ours that is there already for the same
/// partition is reused: it keeps its number and its place in the order. `vars` is the efivarfs folder.
pub fn add_entry(vars: &Path, option: &[u8], partition: [u8; 16]) -> BootEntry {
    let existing = entry_numbers(vars).into_iter().find(|n| read_value(vars, &entry_file(*n)).is_some_and(|v| is_ours(&v, &[partition])));
    let made = existing.is_none();
    let number = match existing {
        Some(n) => n,
        None => {
            let names: Vec<String> = fs::read_dir(vars).map(|d| d.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect()).unwrap_or_default();
            let Some(number) = new_number(vars, &names) else { return BootEntry::None { why: "no free entry number".into() } };
            if let Err(e) = write_var(vars, &entry_file(number), &variable(option)) {
                return BootEntry::None { why: format!("writing the boot entry: {e}") };
            }
            number
        }
    };
    if let Err(e) = write_var(vars, &next_file(), &variable(&number.to_le_bytes())) {
        // an entry that nothing points to would only clutter the menu; one that was there before stays as it was
        if made {
            let _ = fs::remove_file(vars.join(entry_file(number)));
        }
        return BootEntry::None { why: format!("writing BootNext: {e}") };
    }
    let once = |why: String| BootEntry::OnceOnly { number, why };
    let Ok(file) = fs::read(vars.join(order_file())) else { return once("this PC keeps no boot order".into()) };
    let order = parse_order(&file);
    if order.is_empty() {
        return once("this PC's boot order is empty".into());
    }
    // where ours belongs is at the end, wherever an earlier installation or something else has put it since
    if order.last() == Some(&number) {
        return BootEntry::Listed { number };
    }
    if !order.iter().any(|n| read_value(vars, &entry_file(*n)).is_some_and(|v| names_a_loader(&v) && !is_ours(&v, &[partition]))) {
        return once("nothing in this PC's boot order names another system's loader, so an entry of ours there could become the default".into());
    }
    let mut longer: Vec<u16> = order.iter().copied().filter(|n| *n != number).collect();
    longer.push(number);
    if let Err(e) = write_var(vars, &order_file(), &order_bytes(&file[..4], &longer)) {
        return once(format!("the firmware refused the new boot order: {e}"));
    }
    // read back: some firmware takes the write and keeps the old value
    match fs::read(vars.join(order_file())).map(|f| parse_order(&f)) {
        Ok(now) if now == longer => BootEntry::Listed { number },
        _ => once("the firmware did not keep the new boot order".into()),
    }
}

/// What is written to an efivarfs file: the attributes, then the value.
pub fn variable(value: &[u8]) -> Vec<u8> {
    let mut v = ATTRIBUTES.to_le_bytes().to_vec();
    v.extend(value);
    v
}

/// The partition's place in sectors from its byte range.
pub fn sectors_of(start: u64, size: u64) -> (u64, u64) {
    (start / SECTOR, size / SECTOR)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_follow_the_firmware_convention() {
        assert_eq!(entry_file(3), "Boot0003-8be4df61-93ca-11d2-aa0d-00e098032b8c");
        assert_eq!(entry_file(0x1A2B), "Boot1A2B-8be4df61-93ca-11d2-aa0d-00e098032b8c");
        assert_eq!(next_file(), "BootNext-8be4df61-93ca-11d2-aa0d-00e098032b8c");
    }

    #[test]
    fn the_lowest_free_number_is_taken_and_only_boot_entries_count() {
        let names = vec!["Boot0000-8be4df61-93ca-11d2-aa0d-00e098032b8c", "Boot0001-8be4df61-93ca-11d2-aa0d-00e098032b8c", "BootOrder-8be4df61-93ca-11d2-aa0d-00e098032b8c", "Boot0002-12345678-0000-0000-0000-000000000000", "BootCurrent-8be4df61-93ca-11d2-aa0d-00e098032b8c", "Boot0003"];
        assert_eq!(free_number(&names), Some(4), "a number another variable is named for, in any form, is taken");
        assert_eq!(free_number::<&str>(&[]), Some(0));
    }

    #[test]
    fn a_load_option_has_the_shape_the_specification_says() {
        let uniq = [7u8; 16];
        let o = load_option("Anathema", 4, 1_000_000, 409_600, uniq, LOADER_PATH);
        assert_eq!(&o[..4], &1u32.to_le_bytes(), "active");
        let len = u16::from_le_bytes([o[4], o[5]]) as usize;
        // the label, UTF-16 with its terminator
        let label_len = ("Anathema".len() + 1) * 2;
        assert_eq!(&o[6..6 + 4], &[b'A', 0, b'n', 0]);
        let list = &o[6 + label_len..];
        assert_eq!(list.len(), len, "the path list is exactly as long as it says");
        assert_eq!(&list[..4], &[4, 1, 42, 0]);
        assert_eq!(u32::from_le_bytes(list[4..8].try_into().unwrap()), 4);
        assert_eq!(u64::from_le_bytes(list[8..16].try_into().unwrap()), 1_000_000);
        assert_eq!(u64::from_le_bytes(list[16..24].try_into().unwrap()), 409_600);
        assert_eq!(&list[24..40], &uniq);
        assert_eq!(&list[40..42], &[2, 2]);
        assert_eq!(&list[42..44], &[4, 4]);
        assert_eq!(&list[list.len() - 4..], &[0x7f, 0xff, 4, 0], "ends with the end node");
        let file_len = u16::from_le_bytes([list[44], list[45]]) as usize;
        assert_eq!(file_len, 4 + (LOADER_PATH.len() + 1) * 2);
        let path: Vec<u16> = list[46..42 + file_len].chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        assert_eq!(String::from_utf16(&path[..path.len() - 1]).unwrap(), LOADER_PATH);
        assert_eq!(*path.last().unwrap(), 0);
    }

    // ---- the boot order, against a made-up efivarfs folder (files of attributes + value, as the kernel shows them)

    const OURS: [u8; 16] = [7; 16];

    fn folder(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("anathema-efi-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }
    fn put(d: &Path, name: &str, value: &[u8]) {
        fs::write(d.join(name), variable(value)).unwrap();
    }
    fn order_of(d: &Path) -> Vec<u16> {
        parse_order(&fs::read(d.join(order_file())).unwrap())
    }
    fn set_order(d: &Path, order: &[u16]) {
        put(d, &order_file(), &order.iter().flat_map(|n| n.to_le_bytes()).collect::<Vec<u8>>());
    }
    fn ours() -> Vec<u8> {
        load_option(LABEL, 3, 34_170_880, 1_048_576, OURS, LOADER_PATH)
    }
    /// what a Linux system writes for itself: a named entry for a file on its own boot partition
    fn linux() -> Vec<u8> {
        load_option("Linux Boot Manager", 1, 2048, 614_400, [1; 16], "\\EFI\\systemd\\systemd-bootx64.efi")
    }
    /// a load option with one raw device path node (and the end node)
    fn raw(label: &str, kind: u8, sub: u8, data: &[u8]) -> Vec<u8> {
        let mut list = vec![kind, sub];
        list.extend(((data.len() + 4) as u16).to_le_bytes());
        list.extend(data);
        list.extend([0x7f, 0xff, 4, 0]);
        let mut v = 1u32.to_le_bytes().to_vec();
        v.extend((list.len() as u16).to_le_bytes());
        v.extend(label.encode_utf16().chain([0]).flat_map(|u| u.to_le_bytes()));
        v.extend(list);
        v
    }
    /// the firmware's own entry for a whole drive (the old system starts through the drive's fallback file)
    fn drive() -> Vec<u8> {
        raw("UEFI QEMU NVMe Ctrl", 2, 1, &[0; 8])
    }
    fn setup() -> Vec<u8> {
        raw("EFI Firmware Setup", 4, 7, &[9; 16])
    }
    fn pxe() -> Vec<u8> {
        raw("UEFI PXEv4", 3, 11, &[0; 33])
    }

    #[test]
    fn a_load_option_is_read_back_and_ours_is_told_from_others() {
        let (label, nodes) = parse_option(&ours()).unwrap();
        assert_eq!(label, "Anathema");
        assert_eq!(partition_of(&nodes), Some(OURS));
        assert!(is_ours(&ours(), &[OURS]));
        assert!(!is_ours(&ours(), &[[8; 16]]), "ours, but for another partition");
        assert!(!is_ours(&linux(), &[[1; 16]]), "its partition, but not our label");
        assert!(!is_ours(&load_option("Anathema", 1, 2048, 614_400, [1; 16], LOADER_PATH), &[OURS]), "somebody's entry that happens to have our name");
        assert!(names_a_loader(&linux()) && names_a_loader(&ours()));
        assert!(!names_a_loader(&drive()) && !names_a_loader(&setup()) && !names_a_loader(&pxe()) && !names_a_loader(&[1, 2, 3]));
    }

    #[test]
    fn with_no_named_entry_for_the_old_system_the_order_is_left_alone() {
        // as in the QEMU run: firmware setup, the shell, and the firmware's own entry for the drive, through which the
        // old system starts. The firmware may make that entry anew behind ours, so ours does not go into the order.
        let d = folder("fallback");
        put(&d, &entry_file(0), &setup());
        put(&d, &entry_file(1), &setup());
        put(&d, &entry_file(2), &drive());
        set_order(&d, &[0, 1, 2]);
        let r = add_entry(&d, &ours(), OURS);
        assert!(matches!(&r, BootEntry::OnceOnly { number: 3, why } if why.contains("default")), "{r:?}");
        assert_eq!(order_of(&d), vec![0, 1, 2]);
        assert_eq!(fs::read(d.join(next_file())).unwrap(), variable(&3u16.to_le_bytes()));
        assert_eq!(fs::read(d.join(entry_file(2))).unwrap(), variable(&drive()), "nobody else's entry is rewritten");
        // an earlier installation of ours that is in the order is another system for a second one
        set_order(&d, &[0, 1, 2, 3]);
        let other = load_option(LABEL, 5, 200_000_000, 1_048_576, [9; 16], LOADER_PATH);
        assert!(matches!(add_entry(&d, &other, [9; 16]), BootEntry::Listed { number: 4 }), "a second system of ours next to a first one in the order is listed");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn a_named_entry_for_the_old_system_stays_first() {
        let d = folder("named");
        put(&d, &entry_file(0), &linux());
        put(&d, &entry_file(1), &pxe());
        set_order(&d, &[0, 1]);
        assert_eq!(add_entry(&d, &ours(), OURS), BootEntry::Listed { number: 2 });
        assert_eq!(order_of(&d), vec![0, 1, 2]);
        assert_eq!(fs::read(d.join(entry_file(0))).unwrap(), variable(&linux()));
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn with_no_boot_order_none_is_made_and_the_next_start_is_still_ours() {
        let d = folder("noorder");
        put(&d, &entry_file(0), &setup());
        let r = add_entry(&d, &ours(), OURS);
        assert!(matches!(r, BootEntry::OnceOnly { number: 1, .. }), "{r:?}");
        assert!(!d.join(order_file()).exists(), "an order of our own would make macOS the default");
        assert_eq!(fs::read(d.join(next_file())).unwrap(), variable(&1u16.to_le_bytes()));
        // the same with an empty one
        set_order(&d, &[]);
        assert!(matches!(add_entry(&d, &ours(), OURS), BootEntry::OnceOnly { .. }));
        assert_eq!(order_of(&d), Vec::<u16>::new());
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn an_order_with_nothing_that_starts_from_a_drive_is_left_alone() {
        // the old system starts through the firmware's fallback only: ours in the order would come before it
        let d = folder("onlyfirmware");
        put(&d, &entry_file(0), &setup());
        put(&d, &entry_file(1), &pxe());
        set_order(&d, &[0, 1]);
        let r = add_entry(&d, &ours(), OURS);
        assert!(matches!(&r, BootEntry::OnceOnly { number: 2, why } if why.contains("default")), "{r:?}");
        assert_eq!(order_of(&d), vec![0, 1]);
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn firmware_that_refuses_the_order_leaves_a_once_only_entry_and_firmware_that_refuses_everything_none() {
        use std::os::unix::fs::PermissionsExt;
        let d = folder("refuses");
        put(&d, &entry_file(0), &linux());
        set_order(&d, &[0]);
        // the order cannot be written (the file is read-only, as a firmware that refuses the write looks from here)
        fs::set_permissions(d.join(order_file()), fs::Permissions::from_mode(0o444)).unwrap();
        let r = add_entry(&d, &ours(), OURS);
        if unsafe { libc::geteuid() } != 0 {
            assert!(matches!(&r, BootEntry::OnceOnly { number: 1, why } if why.contains("refused")), "{r:?}");
            assert_eq!(order_of(&d), vec![0]);
            // nothing can be written at all
            let e = folder("refuses-all");
            fs::set_permissions(&e, fs::Permissions::from_mode(0o555)).unwrap();
            assert!(matches!(add_entry(&e, &ours(), OURS), BootEntry::None { .. }));
            fs::set_permissions(&e, fs::Permissions::from_mode(0o755)).unwrap();
            let _ = fs::remove_dir_all(&e);
        }
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn a_second_install_on_the_same_partition_leaves_one_entry_of_ours() {
        let d = folder("twice");
        put(&d, &entry_file(0), &linux());
        set_order(&d, &[0]);
        assert_eq!(add_entry(&d, &ours(), OURS), BootEntry::Listed { number: 1 });
        assert_eq!(add_entry(&d, &ours(), OURS), BootEntry::Listed { number: 1 });
        assert_eq!(order_of(&d), vec![0, 1]);
        assert_eq!(entry_numbers(&d), vec![0, 1]);
        // reused with its number, and put at the end again: nothing else moves
        put(&d, &entry_file(5), &drive());
        set_order(&d, &[0, 1, 5]);
        fs::remove_file(d.join(next_file())).unwrap();
        assert_eq!(add_entry(&d, &ours(), OURS), BootEntry::Listed { number: 1 });
        assert_eq!(order_of(&d), vec![0, 5, 1], "same number, at the end");
        assert_eq!(fs::read(d.join(next_file())).unwrap(), variable(&1u16.to_le_bytes()));
        set_order(&d, &[0, 1]);
        fs::remove_file(d.join(entry_file(5))).unwrap();
        // an entry of ours that somebody took out of the order goes back in at the end, with its number
        set_order(&d, &[0]);
        assert_eq!(add_entry(&d, &ours(), OURS), BootEntry::Listed { number: 1 });
        assert_eq!(order_of(&d), vec![0, 1]);
        assert_eq!(entry_numbers(&d), vec![0, 1]);
        // an installation of ours on another partition is a second system and keeps its own entry
        let other = load_option(LABEL, 5, 200_000_000, 1_048_576, [9; 16], LOADER_PATH);
        assert_eq!(add_entry(&d, &other, [9; 16]), BootEntry::Listed { number: 2 });
        assert_eq!(order_of(&d), vec![0, 1, 2]);
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn removing_an_installation_takes_its_entry_out_of_the_order_and_nothing_else() {
        let d = folder("remove");
        put(&d, &entry_file(0), &linux());
        put(&d, &entry_file(1), &drive());
        set_order(&d, &[0, 1]);
        assert_eq!(add_entry(&d, &ours(), OURS), BootEntry::Listed { number: 2 });
        // a partition that is not ours changes nothing
        assert_eq!(remove_ours(&d, &[[1; 16]]), Vec::<u16>::new());
        assert_eq!(order_of(&d), vec![0, 1, 2]);
        assert_eq!(remove_ours(&d, &[[3; 16], OURS]), vec![2]);
        assert_eq!(order_of(&d), vec![0, 1]);
        assert!(!d.join(entry_file(2)).exists() && !d.join(next_file()).exists());
        assert_eq!(fs::read(d.join(entry_file(0))).unwrap(), variable(&linux()));
        assert_eq!(fs::read(d.join(entry_file(1))).unwrap(), variable(&drive()));
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn a_shorter_order_replaces_a_longer_one_whole() {
        // removal writes a shorter value over the existing variable without truncating first
        let d = folder("shorter");
        put(&d, &entry_file(0), &linux());
        set_order(&d, &[0]);
        add_entry(&d, &ours(), OURS);
        assert_eq!(fs::read(d.join(order_file())).unwrap().len(), 4 + 4);
        remove_ours(&d, &[OURS]);
        assert_eq!(fs::read(d.join(order_file())).unwrap(), variable(&[0, 0]));
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn a_number_the_order_still_lists_is_not_given_to_a_new_entry() {
        // the first in the order is an entry that was deleted: ours must not inherit its place
        let d = folder("dead-number");
        put(&d, &entry_file(1), &linux());
        set_order(&d, &[0, 1]);
        put(&d, &next_file(), &2u16.to_le_bytes());
        assert_eq!(add_entry(&d, &ours(), OURS), BootEntry::Listed { number: 3 });
        assert_eq!(order_of(&d), vec![0, 1, 3], "the dead number is left as it is, ours goes last");
        let _ = fs::remove_dir_all(&d);
        // names in other case and length, and another vendor's variable, are taken too
        let names = ["boot0000-8be4df61-93ca-11d2-aa0d-00e098032b8c", "Boot1-8be4df61-93ca-11d2-aa0d-00e098032b8c", "BOOT00002-8be4df61-93ca-11d2-aa0d-00e098032b8c", "Boot0003-12345678-0000-0000-0000-000000000000"];
        assert_eq!(free_number(&names), Some(4));
    }

    #[test]
    fn a_variable_starts_with_its_attributes() {
        assert_eq!(variable(&[5, 0]), vec![7, 0, 0, 0, 5, 0]);
    }
}
