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

use crate::bcd::Behind;
use crate::gpt::SECTOR;
use crate::model::BootEntry;
use std::fs;
use std::path::Path;

pub const GLOBAL_VARIABLE: &str = "8be4df61-93ca-11d2-aa0d-00e098032b8c";
/// non-volatile, boot service and runtime access: what the firmware keeps across restarts
pub const ATTRIBUTES: u32 = 0x07;
pub const LOADER_PATH: &str = "\\EFI\\BOOT\\BOOTX64.EFI";
/// Our entry beside another system starts the start menu, which starts what the person chose. The loader itself is at
/// `\EFI\Anathema\BOOTX64.EFI`, where the updater looks for it; the menu is also at the removable path, so that a
/// firmware which picks the drive by itself lands in it too.
pub const OWN_PATH: &str = "\\EFI\\Anathema\\menu.efi";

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

/// `new_number` for the variables as they are.
pub fn new_entry_number(vars: &Path) -> Option<u16> {
    let names: Vec<String> = fs::read_dir(vars).ok()?.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    new_number(vars, &names)
}

/// Asks the start menu for one start of macOS. Our entry starts the menu, which would go on to the other system after
/// its ten seconds; it reads this, removes it, and has macOS as the default that once.
pub fn ask_menu_for_macos(vars: &Path) -> std::io::Result<()> {
    write_var(vars, "AnathemaOnce-a9a7be3a-6a2c-4f6e-9a5a-3c1d0b7e2f11", &variable(&[1]))
}

/// Which of these loaders the PC starts now: the one that the boot order comes to first, by an entry for exactly that
/// file, or by one for its partition that names the removable path or no file (what a firmware makes by itself).
/// Entries that are switched off do not count. None when the order leads to none of them.
pub fn started_first(vars: &Path, loaders: &[Loader]) -> Option<usize> {
    let order = fs::read(vars.join(order_file())).map(|f| parse_order(&f)).unwrap_or_default();
    order.iter().filter_map(|n| read_value(vars, &entry_file(*n))).filter(|v| v.first().is_some_and(|a| a & 1 != 0)).find_map(|v| {
        let by_partition = || {
            let (_, nodes) = parse_option(&v)?;
            let id = partition_of(&nodes)?;
            file_path(&nodes).is_none_or(|p| p.eq_ignore_ascii_case(FALLBACK_PATH)).then(|| loaders.iter().position(|l| l.unique == id)).flatten()
        };
        loaders.iter().position(|l| l.is_started_by(&v)).or_else(by_partition)
    })
}

/// Windows' place in the list of loaders we know, where a lower number is known better.
pub const WINDOWS: usize = 1;

/// What tells one found system from another.
#[derive(Clone, Debug)]
pub struct Seen {
    pub rank: usize,
    /// for Windows, where there is more than one: whether the partition it starts from is still in this PC
    pub behind: Behind,
    /// the boot order leads to it
    pub listed: bool,
}

/// The loaders found with what the boot order says of each, and the one it comes to first.
pub fn seen(vars: &Path, loaders: &[Loader], ranks: &[usize], behind: &[Behind]) -> (Vec<Seen>, Option<usize>) {
    let listed = |l: &Loader| started_first(vars, std::slice::from_ref(l)).is_some();
    let all = loaders.iter().zip(ranks).zip(behind).map(|((l, rank), behind)| Seen { rank: *rank, behind: *behind, listed: listed(l) }).collect();
    (all, started_first(vars, loaders))
}

/// An old Windows boot partition: its BCD names nothing that is there, while another Windows one does.
pub fn left_over(all: &[Seen], i: usize) -> bool {
    all[i].rank == WINDOWS && all[i].behind == Behind::Gone && all.iter().any(|s| s.rank == WINDOWS && s.behind == Behind::There)
}

/// Which of the found systems is the one this PC uses (`first`: the one its boot order comes to first), or those the
/// person has to choose from. Never a guess: the order has to lead to it, and to no second one of its kind; and of two
/// Windows the order alone proves nothing, because 0.1.2 could put a left-over one first. Systems whose rank is not
/// below `known` are files we do not know.
pub fn the_one(all: &[Seen], first: Option<usize>, known: usize) -> Result<usize, Vec<usize>> {
    let kept: Vec<usize> = (0..all.len()).filter(|i| !left_over(all, *i)).collect();
    let listed: Vec<usize> = kept.iter().copied().filter(|i| all[*i].listed).collect();
    let candidate = match first.filter(|f| kept.contains(f)) {
        Some(f) => (listed.iter().filter(|i| all[**i].rank == all[f].rank).count() <= 1).then_some(f),
        None => <[usize; 1]>::try_from(&listed[..]).ok().map(|[one]| one),
    };
    let another_windows = |c: usize| kept.iter().any(|i| *i != c && all[*i].rank == WINDOWS);
    if let Some(c) = candidate.filter(|c| all[*c].rank != WINDOWS || all[*c].behind == Behind::There || !another_windows(*c)) {
        return Ok(c);
    }
    // files we do not know are only offered when nothing we know is there
    let better: Vec<usize> = kept.iter().copied().filter(|i| all[*i].rank < known).collect();
    let pool = if better.is_empty() { kept } else { better };
    match pool[..] {
        [one] => Ok(one),
        _ => Err(pool),
    }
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
    nodes.iter().find(|n| n.0 == 4 && n.1 == 1 && n.2.len() == 38 && matches!(n.2[37], 1 | 2)).map(|n| n.2[20..36].try_into().unwrap())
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
pub(crate) fn write_var(vars: &Path, name: &str, file: &[u8]) -> std::io::Result<()> {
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

pub(crate) fn is_efivarfs(dir: &Path) -> bool {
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
    add_entry_among(vars, option, partition, None)
}

/// `add_entry`, told which partitions there are: an entry that names a loader on one that is gone (a system erased with
/// its drive) does not count as another system.
pub fn add_entry_among(vars: &Path, option: &[u8], partition: [u8; 16], present: Option<&[[u8; 16]]>) -> BootEntry {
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
    if !order.iter().any(|n| read_value(vars, &entry_file(*n)).is_some_and(|v| {
        names_a_loader(&v) && !is_ours(&v, &[partition]) && present.is_none_or(|there| parse_option(&v).and_then(|(_, n)| partition_of(&n)).is_some_and(|p| there.contains(&p)))
    })) {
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

/// Every entry and the boot order, as text for the log: what to put back by hand if it is ever needed.
pub fn snapshot(vars: &Path) -> Vec<String> {
    let hex = |b: &[u8]| b.iter().map(|x| format!("{x:02x}")).collect::<String>();
    let mut out = vec![];
    for name in [order_file(), next_file()] {
        if let Some(v) = read_value(vars, &name) {
            out.push(format!("{}: {}", name.split('-').next().unwrap_or_default(), hex(&v)));
        }
    }
    for n in entry_numbers(vars) {
        if let Some(v) = read_value(vars, &entry_file(n)) {
            let label = parse_option(&v).map(|(l, _)| l).unwrap_or_default();
            out.push(format!("Boot{n:04X} {label:?}: {}", hex(&v)));
        }
    }
    out
}

fn others(vars: &Path, except: u16) -> Vec<(u16, Vec<u8>)> {
    entry_numbers(vars).into_iter().filter(|n| *n != except).filter_map(|n| read_value(vars, &entry_file(n)).map(|v| (n, v))).collect()
}

/// Another system's loader, found as a file on a boot partition that is still there.
#[derive(Clone, Debug)]
pub struct Loader {
    /// what its entry is called when one has to be made
    pub label: String,
    pub partition: u32,
    pub first_lba: u64,
    pub sectors: u64,
    pub unique: [u8; 16],
    /// with backslashes, from the root of the partition
    pub path: String,
    /// on a drive with an old MBR table: `unique` is then the drive's 4-byte signature
    pub mbr: bool,
}

/// `load_option` for another system's partition, on a GPT or an MBR drive.
fn loader_option(l: &Loader) -> Vec<u8> {
    let mut v = load_option(&l.label, l.partition, l.first_lba, l.sectors, l.unique, &l.path);
    if l.mbr {
        // the last two bytes of the hard drive node: MBR table, 32-bit signature
        let at = 6 + (l.label.encode_utf16().count() + 1) * 2 + 40;
        v[at..at + 2].copy_from_slice(&[1, 1]);
    }
    v
}

impl Loader {
    /// Whether a load option starts exactly this file on this partition. FAT names know no case.
    fn is_started_by(&self, value: &[u8]) -> bool {
        parse_option(value).is_some_and(|(_, nodes)| {
            partition_of(&nodes) == Some(self.unique)
                && nodes.iter().any(|n| n.0 == 4 && n.1 == 4 && String::from_utf16_lossy(&n.2.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect::<Vec<_>>()).trim_end_matches('\0').trim_start_matches('\\').eq_ignore_ascii_case(self.path.trim_start_matches('\\')))
        })
    }
}

/// What the firmware holds after `arrange`, read back from it. This checks our own writes only: a firmware may add an
/// entry of its own at the NEXT start (for a file at the removable path), which no reading back now can see. What
/// protects against that is that no file of ours is at that path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Arranged {
    pub ours: u16,
    pub other: u16,
    /// the order is exactly what was asked for
    pub kept: bool,
    /// what is first in the order now
    pub first: Option<u16>,
}

/// Puts the two systems in the order the person chose. Ours: a named entry for our loader at its own path. The other:
/// its own entry if it has one for that file, else one is made. macOS first: ours, then the other right behind it. The
/// other first: it, then everything that was there, ours last. No BootNext in either case, and one that names us is
/// removed. Everything is read back; if anything but what was asked changed, the old order is written back.
pub fn arrange(vars: &Path, ours: &[u8], partition: [u8; 16], other: &Loader, macos_first: bool) -> Result<Arranged, String> {
    let names = || -> Vec<String> { fs::read_dir(vars).map(|d| d.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect()).unwrap_or_default() };
    let entry = |found: Option<u16>, option: &[u8], whose: &str| -> Result<u16, String> {
        let number = match found {
            Some(n) => n,
            None => new_number(vars, &names()).ok_or("no free entry number")?,
        };
        if read_value(vars, &entry_file(number)).as_deref() != Some(option) {
            write_var(vars, &entry_file(number), &variable(option)).map_err(|e| format!("writing the boot entry for {whose}: {e}"))?;
        }
        if read_value(vars, &entry_file(number)).as_deref() != Some(option) {
            return Err(format!("the firmware did not keep the boot entry for {whose}"));
        }
        Ok(number)
    };
    let mine = ours_numbers(vars, partition).first().copied();
    let ours_n = entry(mine, ours, "macOS")?;
    // an entry that already starts that file is used as it is, never rewritten
    // the one the PC uses, where there are two for that file: in the boot order first, and not switched off
    let listed = fs::read(vars.join(order_file())).map(|f| parse_order(&f)).unwrap_or_default();
    let candidates: Vec<u16> = listed.iter().copied().chain(entry_numbers(vars)).filter(|n| read_value(vars, &entry_file(*n)).is_some_and(|v| other.is_started_by(&v))).collect();
    let on = |n: &&u16| read_value(vars, &entry_file(**n)).is_some_and(|v| v.first().is_some_and(|a| a & 1 != 0));
    let theirs = candidates.iter().find(on).or(candidates.first()).copied();
    let other_n = match theirs {
        Some(n) => n,
        None => entry(None, &loader_option(other), &other.label)?,
    };
    let _ = clear_next(vars, partition);
    let file = fs::read(vars.join(order_file())).map_err(|_| "this PC keeps no boot order".to_string())?;
    let before = parse_order(&file);
    if before.is_empty() {
        return Err("this PC's boot order is empty".into());
    }
    let rest: Vec<u16> = before.iter().copied().filter(|n| *n != ours_n && *n != other_n).collect();
    let wanted: Vec<u16> = if macos_first { [vec![ours_n, other_n], rest].concat() } else { [vec![other_n], rest, vec![ours_n]].concat() };
    let entries: Vec<(u16, Vec<u8>)> = others(vars, ours_n);
    write_var(vars, &order_file(), &order_bytes(&file[..4], &wanted)).map_err(|e| format!("the firmware refused the new boot order: {e}"))?;
    let now = fs::read(vars.join(order_file())).map(|f| parse_order(&f)).unwrap_or_default();
    let kept = now == wanted && others(vars, ours_n) == entries;
    if !kept {
        let _ = write_var(vars, &order_file(), &file);
    }
    let first = fs::read(vars.join(order_file())).ok().and_then(|f| parse_order(&f).first().copied());
    Ok(Arranged { ours: ours_n, other: other_n, kept, first })
}

/// What a firmware puts behind the path of an entry it made itself (seen on two ASUS boards with AMI firmware: the
/// entry "UEFI OS" for the removable path on an internal drive).
const MADE_BY_FIRMWARE: [u8; 4] = [0, 0, 0x42, 0x4f];
const FALLBACK_PATH: &str = "\\EFI\\BOOT\\BOOTX64.EFI";

fn file_path(nodes: &[(u8, u8, Vec<u8>)]) -> Option<String> {
    let n = nodes.iter().find(|n| n.0 == 4 && n.1 == 4)?;
    Some(String::from_utf16_lossy(&n.2.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect::<Vec<_>>()).trim_end_matches('\0').to_string())
}

/// The label and file path of every entry that names a file on this partition, ours left out.
pub fn named_files(vars: &Path, partition: [u8; 16]) -> Vec<(String, String)> {
    entry_numbers(vars)
        .into_iter()
        .filter_map(|n| read_value(vars, &entry_file(n)))
        .filter(|v| !is_ours(v, &[partition]))
        .filter_map(|v| {
            let (label, nodes) = parse_option(&v)?;
            (partition_of(&nodes) == Some(partition)).then(|| file_path(&nodes)).flatten().map(|p| (label, p))
        })
        .filter(|(_, p)| !p.eq_ignore_ascii_case(FALLBACK_PATH))
        .collect()
}

/// The boot list in plain words, in the order the PC goes through it.
pub fn boot_list(vars: &Path) -> Vec<String> {
    let order = fs::read(vars.join(order_file())).map(|f| parse_order(&f)).unwrap_or_default();
    order
        .iter()
        .filter_map(|n| read_value(vars, &entry_file(*n)))
        .filter_map(|v| parse_option(&v).map(|(label, _)| (label, v.ends_with(&MADE_BY_FIRMWARE))))
        .enumerate()
        .map(|(i, (label, added))| format!("{}. {label}{}", i + 1, if added { " (added by your PC)" } else { "" }))
        .collect()
}

/// Removes entries for the removable path on OUR partition that are not the installer's own, to be called only once our
/// file is gone from there. Each is logged in full before it goes. If the firmware makes one again it starts nothing.
pub fn remove_firmware_fallback(vars: &Path, partition: [u8; 16]) -> Vec<String> {
    let mut said = vec![];
    for n in entry_numbers(vars) {
        let Some(value) = read_value(vars, &entry_file(n)) else { continue };
        let Some((label, nodes)) = parse_option(&value) else { continue };
        if partition_of(&nodes) != Some(partition) || is_ours(&value, &[partition]) || !file_path(&nodes).is_some_and(|p| p.eq_ignore_ascii_case(FALLBACK_PATH)) {
            continue;
        }
        said.push(format!("removing the entry Boot{n:04X} {label:?}, which the PC made for the removable path of our partition: {}", value.iter().map(|b| format!("{b:02x}")).collect::<String>()));
        if let Ok(file) = fs::read(vars.join(order_file())) {
            let order = parse_order(&file);
            if order.contains(&n) {
                let rest: Vec<u16> = order.into_iter().filter(|x| *x != n).collect();
                if write_var(vars, &order_file(), &order_bytes(&file[..4], &rest)).is_err() {
                    said.push("the boot order could not be written: the entry stays".into());
                    continue;
                }
            }
        }
        if fs::remove_file(vars.join(entry_file(n))).is_err() {
            said.push(format!("the PC did not let Boot{n:04X} be removed"));
        }
    }
    said
}

/// Our entry at the END of the boot order and nothing else: beside a drive that could not be read, where nothing is
/// known to move. No BootNext. Read back; if anything else changed, the old order is written back.
pub fn add_listed(vars: &Path, option: &[u8], partition: [u8; 16]) -> BootEntry {
    let names: Vec<String> = fs::read_dir(vars).map(|d| d.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect()).unwrap_or_default();
    let Some(number) = ours_numbers(vars, partition).first().copied().or_else(|| new_number(vars, &names)) else { return BootEntry::None { why: "no free entry number".into() } };
    let before = others(vars, number);
    if write_var(vars, &entry_file(number), &variable(option)).is_err() || read_value(vars, &entry_file(number)).as_deref() != Some(option) {
        return BootEntry::None { why: "the firmware did not keep the boot entry".into() };
    }
    let _ = clear_next(vars, partition);
    let once = |why: &str| BootEntry::OnceOnly { number, why: why.into() };
    let Ok(file) = fs::read(vars.join(order_file())) else { return once("this PC keeps no boot order") };
    let order = parse_order(&file);
    if order.is_empty() {
        return once("this PC's boot order is empty");
    }
    let mut wanted: Vec<u16> = order.iter().copied().filter(|n| *n != number).collect();
    wanted.push(number);
    let written = write_var(vars, &order_file(), &order_bytes(&file[..4], &wanted)).is_ok();
    let now = fs::read(vars.join(order_file())).map(|f| parse_order(&f)).unwrap_or_default();
    if !written || now != wanted || others(vars, number) != before {
        let _ = write_var(vars, &order_file(), &file);
        return once("the firmware did not keep the new boot order");
    }
    BootEntry::Listed { number }
}

/// The numbers of our entries for this partition.
pub fn ours_numbers(vars: &Path, partition: [u8; 16]) -> Vec<u16> {
    entry_numbers(vars).into_iter().filter(|n| read_value(vars, &entry_file(*n)).is_some_and(|v| is_ours(&v, &[partition]))).collect()
}

/// Asks for one start of our entry, because a person asked for it.
pub fn start_once(vars: &Path, number: u16) -> std::io::Result<()> {
    write_var(vars, &next_file(), &variable(&number.to_le_bytes()))
}

/// Deletes BootNext if it names an entry of ours, and reads it back. Ok(true): there was one and it is gone.
pub fn clear_next(vars: &Path, partition: [u8; 16]) -> std::io::Result<bool> {
    let Some(next) = read_value(vars, &next_file()) else { return Ok(false) };
    if !ours_numbers(vars, partition).iter().any(|n| next == n.to_le_bytes()) {
        return Ok(false);
    }
    fs::remove_file(vars.join(next_file()))?;
    if read_value(vars, &next_file()).is_some() {
        return Err(std::io::Error::other("the firmware kept BootNext"));
    }
    Ok(true)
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
    fn an_entry_for_a_system_that_was_erased_is_not_another_system() {
        let d = folder("dead");
        put(&d, &entry_file(0), &linux());
        set_order(&d, &[0]);
        // its partition is gone with the drive it was on
        let r = add_entry_among(&d, &ours(), OURS, Some(&[OURS]));
        assert!(matches!(r, BootEntry::OnceOnly { .. }), "{r:?}");
        assert_eq!(order_of(&d), vec![0]);
        assert_eq!(add_entry_among(&d, &ours(), OURS, Some(&[OURS, [1; 16]])), BootEntry::Listed { number: 1 });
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

    fn own() -> Vec<u8> {
        load_option(LABEL, 3, 34_170_880, 1_048_576, OURS, OWN_PATH)
    }

    fn windows_loader() -> Loader {
        Loader { label: "Windows Boot Manager".into(), partition: 1, first_lba: 2048, sectors: 204_800, unique: [1; 16], path: "\\EFI\\Microsoft\\Boot\\bootmgfw.efi".into(), mbr: false }
    }
    fn windows() -> Vec<u8> {
        // as Windows writes it: the same file, in capitals
        load_option("Windows Boot Manager", 1, 2048, 204_800, [1; 16], "\\EFI\\MICROSOFT\\BOOT\\BOOTMGFW.EFI")
    }

    #[test]
    fn the_chosen_system_is_first_and_no_next_start_is_left() {
        let d = folder("arrange");
        put(&d, &entry_file(0), &setup());
        put(&d, &entry_file(1), &windows());
        put(&d, &entry_file(2), &ours()); // beta1's entry, at the removable path
        set_order(&d, &[2, 0, 1]);
        put(&d, &next_file(), &2u16.to_le_bytes());
        let a = arrange(&d, &own(), OURS, &windows_loader(), false).unwrap();
        assert_eq!(a, Arranged { ours: 2, other: 1, kept: true, first: Some(1) });
        assert_eq!(order_of(&d), vec![1, 0, 2]);
        assert!(!d.join(next_file()).exists());
        assert_eq!(fs::read(d.join(entry_file(1))).unwrap(), variable(&windows()), "theirs is used as it is");
        assert_eq!(fs::read(d.join(entry_file(2))).unwrap(), variable(&own()));
        let a = arrange(&d, &own(), OURS, &windows_loader(), true).unwrap();
        assert_eq!((a.first, order_of(&d)), (Some(2), vec![2, 1, 0]));
        let _ = fs::remove_dir_all(&d);
    }

    /// Two systems beside us: "the other system" is the one this PC starts now, not the one we know best.
    #[test]
    fn of_two_systems_the_one_the_pc_starts_is_the_other_system() {
        let d = folder("two");
        let ubuntu = Loader { label: "Ubuntu".into(), path: "\\EFI\\ubuntu\\shimx64.efi".into(), ..windows_loader() };
        let on_a_stick = Loader { label: "OpenCore".into(), unique: [0x5a; 16], path: "\\EFI\\OC\\OpenCore.efi".into(), ..windows_loader() };
        let known_best_first = [on_a_stick, windows_loader(), ubuntu.clone()];
        put(&d, &entry_file(0), &windows());
        put(&d, &entry_file(1), &load_option("ubuntu", 1, 2048, 2048, ubuntu.unique, &ubuntu.path));
        set_order(&d, &[1, 0]);
        assert_eq!(started_first(&d, &known_best_first), Some(2));
        set_order(&d, &[0, 1]);
        assert_eq!(started_first(&d, &known_best_first), Some(1));
        // switched off, gone, or not in the order: not what starts
        let mut off = windows();
        off[0] &= !1;
        put(&d, &entry_file(0), &off);
        set_order(&d, &[7, 0]);
        assert_eq!(started_first(&d, &known_best_first), None);
        // the entry a firmware made for the partition's removable path
        put(&d, &entry_file(3), &load_option("UEFI OS", 1, 2048, 2048, [0x5a; 16], "\\EFI\\BOOT\\BOOTX64.EFI"));
        set_order(&d, &[7, 0, 3]);
        assert_eq!(started_first(&d, &known_best_first), Some(0));
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn of_two_entries_for_one_file_the_one_the_pc_uses_is_taken() {
        let d = folder("twins");
        let mut off = windows();
        off[0] &= !1;
        put(&d, &entry_file(0), &off);
        put(&d, &entry_file(1), &windows()); // not in the order
        put(&d, &entry_file(4), &windows()); // the PC's own
        set_order(&d, &[0, 4]);
        let a = arrange(&d, &own(), OURS, &windows_loader(), false).unwrap();
        assert_eq!((a.other, a.first), (4, Some(4)));
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn with_more_than_one_windows_the_person_is_asked_unless_the_pc_says_which() {
        use Behind::*;
        let one = |all: &[Seen], first| the_one(all, first, 9);
        let s = |rank, behind, listed| Seen { rank, behind, listed };
        let w = |behind, listed| s(WINDOWS, behind, listed);
        // one system: it is that one, listed or not
        assert_eq!(one(&[w(Unknown, false)], None), Ok(0));
        // two Windows, both there, and the order leads to one of them
        assert_eq!(one(&[w(There, false), w(There, true)], Some(1)), Ok(1));
        // to neither, or to both: never a guess
        assert_eq!(one(&[w(There, false), w(There, false)], None), Err(vec![0, 1]));
        assert_eq!(one(&[w(There, true), w(There, true)], Some(0)), Err(vec![0, 1]));
        // a left-over one is skipped, also where it is first in the order (an earlier installation of ours put it there)
        assert_eq!(one(&[w(Gone, true), w(There, true)], Some(0)), Ok(1));
        assert_eq!(one(&[w(Gone, true), w(There, false)], Some(0)), Ok(1));
        assert_eq!(one(&[w(Gone, false), w(There, false)], None), Ok(1));
        // nothing is skipped when no other is shown to be good, and then the order is no proof either
        for (a, b) in [(Unknown, Unknown), (Gone, Unknown), (Gone, Gone), (Unknown, There)] {
            for listed in [(true, false), (true, true), (false, false)] {
                assert_eq!(one(&[w(a, listed.0), w(b, listed.1)], listed.0.then_some(0)), Err(vec![0, 1]), "{a:?} {b:?} {listed:?}");
            }
        }
        // the one that is certainly there is what the order leads to: a second one that can't be read changes nothing
        assert_eq!(one(&[w(Unknown, false), w(There, true)], Some(1)), Ok(1));
        // Windows and Linux: the order says which, and without it the person does
        assert_eq!(one(&[w(Unknown, true), s(2, Unknown, true)], Some(1)), Ok(1));
        assert_eq!(one(&[w(Unknown, true), s(2, Unknown, true)], Some(0)), Ok(0));
        assert_eq!(one(&[w(Unknown, false), s(2, Unknown, false)], None), Err(vec![0, 1]));
        // a maker's own tool beside Windows is not a second choice
        assert_eq!(one(&[w(Unknown, false), s(9, Unknown, false)], None), Ok(0));
    }

    /// 0.1.2 on a PC with two Windows boot partitions: it took the left-over one and put its entry first. The next look
    /// ("Change which system starts first") has to find the right one, and put that first.
    #[test]
    fn a_pc_where_an_earlier_installation_put_the_left_over_windows_first_is_repaired() {
        let right = windows_loader();
        let stale = Loader { unique: [0x55; 16], ..windows_loader() };
        for (right_has_an_entry, stale_is_first_drive) in [(true, true), (true, false), (false, true), (false, false)] {
            let d = folder("repair");
            put(&d, &entry_file(0), &load_option("Windows Boot Manager", 1, 2048, 204_800, stale.unique, &stale.path));
            if right_has_an_entry {
                put(&d, &entry_file(1), &windows());
            }
            set_order(&d, if right_has_an_entry { &[0, 1] } else { &[0] });
            // what 0.1.2 did
            let before = arrange(&d, &own(), OURS, &stale, false).unwrap();
            assert_eq!((before.other, before.first), (0, Some(0)));
            let (loaders, behind, r) = if stale_is_first_drive { ([stale.clone(), right.clone()], [Behind::Gone, Behind::There], 1) } else { ([right.clone(), stale.clone()], [Behind::There, Behind::Gone], 0) };
            let (all, first) = seen(&d, &loaders, &[WINDOWS, WINDOWS], &behind);
            assert_eq!(first, Some(1 - r), "the order leads to the left-over one");
            assert_eq!(the_one(&all, first, 9), Ok(r));
            let after = arrange(&d, &own(), OURS, &loaders[r], false).unwrap();
            assert!(after.kept && after.other != 0 && after.first == Some(after.other), "{after:?}");
            assert!(right.is_started_by(&fs::read(d.join(entry_file(after.other))).unwrap()[4..]));
            assert_eq!(after.ours, before.ours, "no second entry of ours");
            // a drive that can't be read: then the person is asked, whatever the order says
            let (all, first) = seen(&d, &loaders, &[WINDOWS, WINDOWS], &[Behind::Unknown; 2]);
            assert_eq!(the_one(&all, first, 9), Err(vec![0, 1]));
            let _ = fs::remove_dir_all(&d);
        }
    }

    #[test]
    fn a_missing_entry_for_the_other_system_is_made() {
        let d = folder("made");
        put(&d, &entry_file(0), &setup());
        set_order(&d, &[0]);
        let a = arrange(&d, &own(), OURS, &windows_loader(), false).unwrap();
        assert!(a.kept && a.first == Some(a.other));
        assert_eq!(order_of(&d), vec![a.other, 0, a.ours]);
        assert!(windows_loader().is_started_by(&read_value(&d, &entry_file(a.other)).unwrap()));
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn an_entry_the_pc_made_for_our_old_path_is_named_and_removed() {
        let d = folder("fwmade");
        let made = |mut v: Vec<u8>| {
            v.extend(MADE_BY_FIRMWARE);
            v
        };
        put(&d, &entry_file(0), &windows());
        put(&d, &entry_file(1), &made(load_option("UEFI OS", 3, 34_170_880, 1_048_576, OURS, LOADER_PATH)));
        put(&d, &entry_file(2), &made(load_option("UEFI OS", 1, 2048, 204_800, [1; 16], LOADER_PATH)));
        put(&d, &entry_file(3), &own());
        set_order(&d, &[1, 0, 2, 3]);
        assert_eq!(boot_list(&d), vec!["1. UEFI OS (added by your PC)", "2. Windows Boot Manager", "3. UEFI OS (added by your PC)", "4. Anathema"]);
        let said = remove_firmware_fallback(&d, OURS);
        assert!(said.len() == 1 && said[0].contains("Boot0001"), "{said:?}");
        assert_eq!(order_of(&d), vec![0, 2, 3]);
        assert!(d.join(entry_file(2)).exists(), "the same kind of entry for another partition is not ours to touch");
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
    fn a_system_on_an_mbr_drive_gets_an_mbr_entry() {
        let l = Loader { label: "Windows Boot Manager".into(), partition: 1, first_lba: 2048, sectors: 204_800, unique: [9, 8, 7, 6, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0], path: "\\EFI\\Microsoft\\Boot\\bootmgfw.efi".into(), mbr: true };
        let v = loader_option(&l);
        let (_, nodes) = parse_option(&v).unwrap();
        assert_eq!(&nodes[0].2[36..], &[1, 1]);
        assert!(l.is_started_by(&v));
    }

    #[test]
    fn a_variable_starts_with_its_attributes() {
        assert_eq!(variable(&[5, 0]), vec![7, 0, 0, 0, 5, 0]);
    }
}
