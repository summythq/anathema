//! GUID partition tables: writing a fresh one, and changing an existing one without disturbing it. Plain bytes in,
//! plain bytes out, so every rule here is tested without a disk.
//!
//! Installing beside another system is the delicate part: the table already holds that system's entries, and each of
//! them has to come out of our change exactly as it went in. `Table` therefore keeps the entry array as raw bytes,
//! adds and retypes only our own entries, and checks the result against the original before anything is written.

pub const SECTOR: u64 = 512;
/// The sizes every table this installer writes or accepts has: 128 entries of 128 bytes after the header.
const ENTRIES: usize = 128;
const ENTRY: usize = 128;
const ENTRY_BYTES: usize = ENTRIES * ENTRY;
const MIB_SECTORS: u64 = 2048;
const ENTRY_SECTORS: u64 = (ENTRY_BYTES / SECTOR as usize) as u64;

pub const ESP_GUID: &str = "C12A7328-F81F-11D2-BA4B-00A0C93EC93B";
pub const APFS_GUID: &str = "7C3457EF-0000-11AA-AA11-00306543ECAC";
pub const LINUX_GUID: &str = "0FC63DAF-8483-4772-8E79-3D69D8477DE4";
pub const LUKS_GUID: &str = "CA7D7CCB-63ED-4C53-861C-1742536059CC";
/// Partitions a system needs to start or to recover that are never reused, even when they look empty: the EFI system
/// partition, Microsoft reserved, Windows recovery, and BIOS boot.
pub const KEEP_TYPES: [&str; 4] = [ESP_GUID, "E3C9E316-0B5C-4DB8-817D-F92DF00215AE", "DE94BBA4-06D1-4D40-A16A-BFD50179D6AC", "21686148-6449-6E6F-744E-656564454649"];

/// Parts of something bigger than themselves, or what another system starts from: the extended boot loader partition, the
/// two kinds a Windows dynamic disk has, and Storage Spaces.
const KEEP_ALSO: [&str; 4] = ["BC13C2FF-59E6-4262-A352-B275FD6F7172", "5808C8AA-7E8F-42E0-85D2-E1E90434CFB3", "AF9B60A0-1431-4F62-BC68-3311714A69AD", "E75CAF8F-F680-4CEE-AFA3-B001E56EFC2D"];

/// What may be deleted or replaced: types that are known to hold one system's files or its swap, and nothing a PC or
/// another part of a volume depends on. Windows data; Linux file systems, root (x86-64), /usr, /home, /srv, /var, swap,
/// LVM, LUKS and dm-crypt; Mac OS Extended and APFS. Any other type, however harmless it may be, is not touched.
const REPLACE_TYPES: [&str; 13] = [
    "EBD0A0A2-B9E5-4433-87C0-68B6B72699C7", LINUX_GUID, "4F68BCE3-E8CD-4DB1-96E7-FBCAF984B709", "8484680C-9521-48C6-9C11-B0720656F69E",
    "933AC7E1-2EB4-4F13-B844-0E14E2AEF915", "3B8F8425-20E0-4F3B-907F-1A25A76F98E8", "4D21B016-B534-45C2-A9FB-5C16E091FD2D",
    "0657FD6D-A4AB-43C4-84E5-0933C84B4F4F", "E6D6D379-F507-44C2-A23C-238F2A3DF928", LUKS_GUID, "7FFEC5C9-2D00-49B7-8941-3EA10A5586B7",
    "48465300-0000-11AA-AA11-00306543ECAC", APFS_GUID,
];

/// Whether a partition with this type and these attributes may be deleted or replaced at all.
pub fn may_replace(kind: &str, attributes: u64) -> bool {
    REPLACE_TYPES.contains(&kind) && !keep(kind, attributes)
}

/// Whether a partition with this type and these attributes is one that is never reused and never deleted, whatever is in
/// it. Attribute bit 0 is "required by the platform": PC makers set it on their recovery and diagnostic partitions.
pub fn keep(kind: &str, attributes: u64) -> bool {
    KEEP_TYPES.contains(&kind) || KEEP_ALSO.contains(&kind) || attributes & 1 != 0
}

/// The names the three partitions of an installation carry from the moment they are made. The text installer
/// (tools/m27/online/installer.py, PART_NAMES) uses the same ones, so each recognises the other's installations.
pub const NAME_ESP: &str = "Anathema EFI";
pub const NAME_MACOS: &str = "Anathema macOS";
pub const NAME_BUILD: &str = "Anathema build";
/// What the GUI called them before the two installers shared a layout; still recognised, never written.
pub const OLD_NAMES: [&str; 3] = ["EFI System Partition", "macOS", "anathema-build"];

pub fn crc32(data: &[u8]) -> u32 {
    let mut c = !0u32;
    for &b in data {
        c ^= b as u32;
        for _ in 0..8 {
            c = if c & 1 != 0 { (c >> 1) ^ 0xEDB8_8320 } else { c >> 1 };
        }
    }
    !c
}

/// A GUID in the mixed byte order GPT stores.
pub fn guid_bytes(s: &str) -> [u8; 16] {
    let h: Vec<u8> = s.replace('-', "").as_bytes().chunks(2).map(|c| u8::from_str_radix(std::str::from_utf8(c).unwrap_or("0"), 16).unwrap_or(0)).collect();
    let mut b = [0u8; 16];
    b[0..4].copy_from_slice(&[h[3], h[2], h[1], h[0]]);
    b[4..6].copy_from_slice(&[h[5], h[4]]);
    b[6..8].copy_from_slice(&[h[7], h[6]]);
    b[8..16].copy_from_slice(&h[8..16]);
    b
}

/// The text form of a stored GUID, upper case.
pub fn guid_text(b: &[u8]) -> String {
    format!("{:02X}{:02X}{:02X}{:02X}-{:02X}{:02X}-{:02X}{:02X}-{:02X}{:02X}-{:02X}{:02X}{:02X}{:02X}{:02X}{:02X}", b[3], b[2], b[1], b[0], b[5], b[4], b[7], b[6], b[8], b[9], b[10], b[11], b[12], b[13], b[14], b[15])
}

#[derive(Clone, Debug, PartialEq)]
pub struct GptPart {
    pub kind: &'static str,
    pub unique: [u8; 16],
    pub first: u64,
    pub last: u64,
    pub name: &'static str,
}

impl GptPart {
    fn entry(&self) -> [u8; ENTRY] {
        let mut e = [0u8; ENTRY];
        e[0..16].copy_from_slice(&guid_bytes(self.kind));
        e[16..32].copy_from_slice(&self.unique);
        e[32..40].copy_from_slice(&self.first.to_le_bytes());
        e[40..48].copy_from_slice(&self.last.to_le_bytes());
        for (k, u) in self.name.encode_utf16().take(36).enumerate() {
            e[56 + k * 2..58 + k * 2].copy_from_slice(&u.to_le_bytes());
        }
        e
    }
}

/// The usable range of a table: its first and last sector, as the header says.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Range {
    first: u64,
    last: u64,
}

fn header(disk_guid: [u8; 16], entries: &[u8], this: u64, other: u64, entries_lba: u64, range: Range) -> Vec<u8> {
    let mut h = vec![0u8; 512];
    h[0..8].copy_from_slice(b"EFI PART");
    h[8..12].copy_from_slice(&0x0001_0000u32.to_le_bytes());
    h[12..16].copy_from_slice(&92u32.to_le_bytes());
    h[24..32].copy_from_slice(&this.to_le_bytes());
    h[32..40].copy_from_slice(&other.to_le_bytes());
    h[40..48].copy_from_slice(&range.first.to_le_bytes());
    h[48..56].copy_from_slice(&range.last.to_le_bytes());
    h[56..72].copy_from_slice(&disk_guid);
    h[72..80].copy_from_slice(&entries_lba.to_le_bytes());
    h[80..84].copy_from_slice(&(ENTRIES as u32).to_le_bytes());
    h[84..88].copy_from_slice(&(ENTRY as u32).to_le_bytes());
    h[88..92].copy_from_slice(&crc32(entries).to_le_bytes());
    let c = crc32(&h[..92]);
    h[16..20].copy_from_slice(&c.to_le_bytes());
    h
}

/// Protective MBR, primary header and entries (34 sectors), and entries and backup header (33 sectors), for the
/// given entry array.
fn assemble(sectors: u64, disk_guid: [u8; 16], entries: &[u8], range: Range, mbr: Option<&[u8]>) -> (Vec<u8>, Vec<u8>) {
    let mut front = vec![0u8; 512];
    if let Some(m) = mbr {
        // an existing drive keeps its sector 0 exactly (boot code of another system, its own protective entry)
        front.copy_from_slice(&m[..512]);
    } else {
    // the protective MBR: one partition of type EE over the whole disk
    front[446 + 1..446 + 4].copy_from_slice(&[0x00, 0x02, 0x00]);
    front[446 + 4] = 0xEE;
    front[446 + 5..446 + 8].copy_from_slice(&[0xFF, 0xFF, 0xFF]);
    front[446 + 8..446 + 12].copy_from_slice(&1u32.to_le_bytes());
    front[446 + 12..446 + 16].copy_from_slice(&((sectors - 1).min(0xFFFF_FFFF) as u32).to_le_bytes());
    front[510] = 0x55;
    front[511] = 0xAA;
    }
    front.extend(header(disk_guid, entries, 1, sectors - 1, 2, range));
    front.extend(entries);
    let mut back = entries.to_vec();
    back.extend(header(disk_guid, entries, sectors - 1, 1, sectors - 1 - ENTRY_SECTORS, range));
    (front, back)
}

/// The whole table for a disk of `sectors`: (protective MBR + primary header + entries, entries + backup header).
pub fn gpt(sectors: u64, disk_guid: [u8; 16], parts: &[GptPart]) -> (Vec<u8>, Vec<u8>) {
    let mut entries = vec![0u8; ENTRY_BYTES];
    for (i, p) in parts.iter().enumerate() {
        entries[i * ENTRY..(i + 1) * ENTRY].copy_from_slice(&p.entry());
    }
    assemble(sectors, disk_guid, &entries, Range { first: 2 + ENTRY_SECTORS, last: sectors - 2 - ENTRY_SECTORS }, None)
}

/// One used entry of an existing table.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    /// 1 based, the partition's number in the kernel's names
    pub number: u32,
    pub kind: String,
    pub unique: [u8; 16],
    pub first: u64,
    pub last: u64,
    pub attributes: u64,
    pub name: String,
}

impl Entry {
    pub fn may_replace(&self) -> bool {
        may_replace(&self.kind, self.attributes)
    }
}

fn read_entry(number: u32, e: &[u8]) -> Entry {
    let name: String = char::decode_utf16(e[56..128].chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).take_while(|&c| c != 0)).map(|c| c.unwrap_or('?')).collect();
    Entry {
        number,
        kind: guid_text(&e[..16]),
        unique: e[16..32].try_into().unwrap(),
        first: u64::from_le_bytes(e[32..40].try_into().unwrap()),
        last: u64::from_le_bytes(e[40..48].try_into().unwrap()),
        attributes: u64::from_le_bytes(e[48..56].try_into().unwrap()),
        name,
    }
}

/// An existing table, read and checked, that can be changed in the ways installing needs.
#[derive(Clone, Debug)]
pub struct Table {
    pub sectors: u64,
    pub disk_guid: [u8; 16],
    pub first_usable: u64,
    pub last_usable: u64,
    entries: Vec<u8>,
    /// sector 0 as it was read: written back as it is, never rebuilt
    mbr: Vec<u8>,
}

fn u64_at(b: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(b[at..at + 8].try_into().unwrap())
}
fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(b[at..at + 4].try_into().unwrap())
}

/// Two copies of the entry array are what a power cut between the two writes of a change of ours leaves, `front` being the
/// new one: every slot that differs is empty or ours (by name) in both. Or the change was one that put our three
/// partitions where others had been: then the old copy may still have those, each inside the room our three take now.
fn only_ours_differ(front: &[u8], back: &[u8]) -> bool {
    let empty = |e: &[u8]| e[..16].iter().all(|&x| x == 0);
    let ours = |e: &[u8]| empty(e) || {
        let n = read_entry(0, e).name;
        [NAME_ESP, NAME_MACOS, NAME_BUILD].contains(&n.as_str()) || OLD_NAMES.contains(&n.as_str())
    };
    let room = fresh_room(front);
    let gave_way = |e: &[u8]| {
        let e = read_entry(0, e);
        e.may_replace() && room.is_some_and(|(first, last)| e.first <= e.last && e.first >= first && e.last <= last)
    };
    front.chunks_exact(ENTRY).zip(back.chunks_exact(ENTRY)).all(|(f, b)| f == b || (ours(f) && (ours(b) || gave_way(b))))
}

/// The front copy was being written when the power went, so its entries don't add up: some of its sectors are the new ones
/// and some still the old, which the back copy has whole. Ours to put right only when every slot that differs is one
/// a change of ours writes (ours or emptied, where the old one was empty, ours, or one that may be replaced), and at least
/// one of them is ours: it is always the first to be written, because ours take the lowest slots.
fn torn_by_us(front: &[u8], back: &[u8]) -> bool {
    let empty = |e: &[u8]| e[..16].iter().all(|&x| x == 0);
    let named = |e: &[u8]| !empty(e) && [NAME_ESP, NAME_MACOS, NAME_BUILD].contains(&read_entry(0, e).name.as_str());
    let differ: Vec<(&[u8], &[u8])> = front.chunks_exact(ENTRY).zip(back.chunks_exact(ENTRY)).filter(|(f, b)| f != b).collect();
    differ.is_empty() || differ.iter().any(|(f, b)| named(f) || named(b)) && differ.iter().all(|(f, b)| (empty(f) || named(f)) && (empty(b) || named(b) || read_entry(0, b).may_replace()))
}

/// Where the three partitions of an installation that was just begun are: exactly one of each name, of the types they
/// have until the end, one behind the other. With the MiB on each side that the rounding may have taken.
fn fresh_room(entries: &[u8]) -> Option<(u64, u64)> {
    let used: Vec<Entry> = entries.chunks_exact(ENTRY).filter(|e| e[..16].iter().any(|&b| b != 0)).map(|e| read_entry(0, e)).collect();
    let one = |name: &str, kind: &str| {
        let mut hits = used.iter().filter(|e| e.name == name && e.kind == kind);
        hits.next().filter(|_| hits.next().is_none())
    };
    let (esp, mac, build) = (one(NAME_ESP, LINUX_GUID)?, one(NAME_MACOS, LINUX_GUID)?, one(NAME_BUILD, LUKS_GUID)?);
    let next = |a: &Entry, b: &Entry| a.first <= a.last && a.last.checked_add(1) == Some(b.first) && b.first <= b.last;
    (next(esp, mac) && next(mac, build)).then(|| (esp.first.saturating_sub(MIB_SECTORS - 1), build.last.saturating_add(MIB_SECTORS - 1)))
}

/// Whether the entries are the ones this header was written for.
fn sums_up(h: &[u8], entries: &[u8]) -> bool {
    crc32(entries) == u32_at(h, 88)
}

fn check_header(h: &[u8], this: u64, sectors: u64) -> Result<(), String> {
    if &h[..8] != b"EFI PART" || u32_at(h, 12) != 92 {
        return Err("no GPT header".into());
    }
    let mut copy = h[..92].to_vec();
    copy[16..20].fill(0);
    if crc32(&copy) != u32_at(h, 16) {
        return Err("a GPT header does not add up".into());
    }
    if u64_at(h, 24) != this || u32_at(h, 80) as usize != ENTRIES || u32_at(h, 84) as usize != ENTRY {
        return Err("a GPT of a shape this installer does not change".into());
    }
    let (first, last) = (u64_at(h, 40), u64_at(h, 48));
    if first < 2 + ENTRY_SECTORS || last >= sectors - 1 - ENTRY_SECTORS || first > last {
        return Err("the GPT's usable range is not one this installer knows".into());
    }
    Ok(())
}

impl Table {
    /// From the first 34 sectors and the last 33 of a disk of `sectors`. Both copies must be valid and agree; a table
    /// that is damaged, of another shape or inconsistent is refused, never repaired.
    pub fn parse(front: &[u8], back: &[u8], sectors: u64) -> Result<Table, String> {
        Self::parse_inner(front, back, sectors, false)
    }

    /// Like `parse`, but two valid copies of the table that differ only in entries of ours, or in ones ours took the place
    /// of (the PC lost power between the two writes of a change of ours), are accepted. So is one copy that was cut in the
    /// middle of being written, when it can be told that it was a change of ours: then the table is the whole copy. Of two
    /// whole copies the table is the primary one. Writing it back mends the other. Copies that differ anywhere else are refused as ever.
    pub fn parse_repairable(front: &[u8], back: &[u8], sectors: u64) -> Result<Table, String> {
        Self::parse_inner(front, back, sectors, true)
    }

    fn parse_inner(front: &[u8], back: &[u8], sectors: u64, repairable: bool) -> Result<Table, String> {
        if front.len() < 34 * 512 || back.len() < 33 * 512 || sectors < 100 {
            return Err("too little data".into());
        }
        if front[510] != 0x55 || front[511] != 0xAA {
            return Err("no protective MBR".into());
        }
        // a hybrid MBR (real partitions in the MBR next to the GPT) is another system's own arrangement: not ours to change
        if (0..4).any(|i| !matches!(front[446 + 16 * i + 4], 0x00 | 0xEE)) {
            return Err("a hybrid MBR".into());
        }
        // exactly one protective entry, beginning where the table does: without it the kernel (and Windows) sees no
        // partitions at all, whatever the GPT says
        let protective: Vec<usize> = (0..4).map(|i| 446 + 16 * i).filter(|&e| front[e + 4] == 0xEE).collect();
        if protective.len() != 1 || u32_at(front, protective[0] + 8) != 1 {
            return Err("no protective MBR entry".into());
        }
        let (pe, be) = (&front[1024..1024 + ENTRY_BYTES], &back[..ENTRY_BYTES]);
        check_header(&front[512..1024], 1, sectors)?;
        check_header(&back[ENTRY_BYTES..ENTRY_BYTES + 512], sectors - 1, sectors)?;
        let (p, b) = (&front[512..1024], &back[ENTRY_BYTES..ENTRY_BYTES + 512]);
        let (front_whole, back_whole) = (sums_up(p, pe), sums_up(b, be));
        let (entries, entries_agree) = match (front_whole, back_whole) {
            (true, true) => (pe, pe == be || (repairable && only_ours_differ(pe, be))),
            (true, false) if repairable => (pe, only_ours_differ(pe, be)),
            (false, true) if repairable => (be, torn_by_us(pe, be)),
            _ => return Err("the GPT's entries do not add up".into()),
        };
        if !entries_agree || p[56..72] != b[56..72] || p[40..56] != b[40..56] || u64_at(p, 72) != 2 || u64_at(b, 72) != sectors - 1 - ENTRY_SECTORS {
            return Err("the two copies of the GPT differ".into());
        }
        let t = Table { sectors, disk_guid: p[56..72].try_into().unwrap(), first_usable: u64_at(p, 40), last_usable: u64_at(p, 48), entries: entries.to_vec(), mbr: front[..512].to_vec() };
        // every entry sane: inside the usable range, not overlapping another
        let used = t.used();
        for e in &used {
            if e.first > e.last || e.first < t.first_usable || e.last > t.last_usable {
                return Err(format!("partition {} lies outside the disk's usable range", e.number));
            }
        }
        for (i, a) in used.iter().enumerate() {
            if used[i + 1..].iter().any(|b| a.first <= b.last && b.first <= a.last) {
                return Err("two partitions overlap".into());
            }
        }
        Ok(t)
    }

    pub fn used(&self) -> Vec<Entry> {
        self.entries.chunks_exact(ENTRY).enumerate().filter(|(_, e)| e[..16].iter().any(|&b| b != 0)).map(|(i, e)| read_entry(i as u32 + 1, e)).collect()
    }

    /// The raw bytes of every entry, in order: what "unchanged" is measured against.
    pub fn raw(&self) -> &[u8] {
        &self.entries
    }

    pub fn raw_entry(&self, number: u32) -> &[u8] {
        &self.entries[(number as usize - 1) * ENTRY..number as usize * ENTRY]
    }

    /// Adds `p` in the lowest free slot, which must not be one of `avoid`. Returns its number.
    pub fn add(&mut self, p: &GptPart) -> Result<u32, String> {
        if p.first > p.last || p.first < self.first_usable || p.last > self.last_usable {
            return Err("a new partition would lie outside the disk".into());
        }
        if self.used().iter().any(|e| p.first <= e.last && e.first <= p.last) {
            return Err("a new partition would overlap an existing one".into());
        }
        let slot = self.entries.chunks_exact(ENTRY).position(|e| e[..16].iter().all(|&b| b == 0)).ok_or("the partition table has no room for another entry")?;
        self.entries[slot * ENTRY..(slot + 1) * ENTRY].copy_from_slice(&p.entry());
        Ok(slot as u32 + 1)
    }

    pub fn remove(&mut self, number: u32) {
        self.entries[(number as usize - 1) * ENTRY..number as usize * ENTRY].fill(0);
    }

    /// Gives the entry with this unique id another type. False when there is no such entry.
    pub fn retype(&mut self, unique: [u8; 16], kind: &str) -> bool {
        match self.entries.chunks_exact_mut(ENTRY).find(|e| e[16..32] == unique && e[..16].iter().any(|&b| b != 0)) {
            Some(e) => {
                e[..16].copy_from_slice(&guid_bytes(kind));
                true
            }
            None => false,
        }
    }

    pub fn number_of(&self, unique: [u8; 16]) -> Option<u32> {
        self.used().into_iter().find(|e| e.unique == unique).map(|e| e.number)
    }

    pub fn write_bytes(&self) -> (Vec<u8>, Vec<u8>) {
        assemble(self.sectors, self.disk_guid, &self.entries, Range { first: self.first_usable, last: self.last_usable }, Some(&self.mbr))
    }
}

/// Sector 0, the drive's id and the usable range are the same, every entry in `before` that is not in `except` is in `after` byte for byte, and nothing else changed but
/// entries that were empty before or are listed in `except`/`added`.
pub fn others_unchanged(before: &Table, after: &Table, except: &[u32], added: &[u32]) -> bool {
    if before.disk_guid != after.disk_guid || before.first_usable != after.first_usable || before.last_usable != after.last_usable || before.mbr != after.mbr {
        return false;
    }
    (1..=ENTRIES as u32).all(|n| except.contains(&n) || added.contains(&n) || before.raw_entry(n) == after.raw_entry(n))
        && added.iter().all(|n| before.raw_entry(*n).iter().all(|&b| b == 0) || except.contains(n))
}

/// The entries of a drive's partition table for LOOKING only, never for writing: from whichever copy has its signature,
/// without the checks `read_table` makes. A drive whose two copies differ (a system cloned to a larger drive) or that
/// has no protective MBR still has its systems, and they must not be overlooked.
///
/// Only for 512-byte sectors. A drive with larger ones (`has_4k_table`) shows nothing here, and is one that could not be read.
pub fn entries_to_look_at(f: &std::fs::File, sectors: u64) -> Vec<Entry> {
    use std::os::unix::fs::FileExt;
    for lba in [1, sectors.saturating_sub(1)] {
        let mut h = [0u8; 512];
        if f.read_exact_at(&mut h, lba * SECTOR).is_err() || &h[..8] != b"EFI PART" {
            continue;
        }
        let at = u64::from_le_bytes(h[72..80].try_into().unwrap_or_default());
        let count = u32::from_le_bytes(h[80..84].try_into().unwrap_or_default()) as usize;
        let size = u32::from_le_bytes(h[84..88].try_into().unwrap_or_default()) as usize;
        if count > 1024 || !(ENTRY..=4096).contains(&size) || at >= sectors {
            continue;
        }
        let mut all = vec![0u8; count * size];
        if f.read_exact_at(&mut all, at * SECTOR).is_err() {
            continue;
        }
        let found: Vec<Entry> = all.chunks_exact(size).enumerate().filter(|(_, e)| e[..16].iter().any(|&b| b != 0)).map(|(i, e)| read_entry(i as u32 + 1, &e[..ENTRY])).collect();
        if !found.is_empty() {
            return found;
        }
    }
    vec![]
}

/// Whether a drive has a GPT in 4096-byte sectors: its header is at byte 4096. (With 512-byte sectors that place is in
/// the middle of the table.)
pub fn has_4k_table(f: &std::fs::File) -> bool {
    use std::os::unix::fs::FileExt;
    let mut h = [0u8; 8];
    f.read_exact_at(&mut h, 4096).is_ok() && &h == b"EFI PART"
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A small drive with one boot partition: copies at the front and at `back` (None: no backup).
    fn drawn(front: bool, back: Option<u64>, differ: bool, protective: bool) -> Vec<u8> {
        let mut d = vec![0u8; 128 * 512];
        let mut copy = |d: &mut Vec<u8>, header: u64, table: u64, id: u8| {
            let h = header as usize * 512;
            d[h..h + 8].copy_from_slice(b"EFI PART");
            d[h + 56..h + 72].copy_from_slice(&[id; 16]);
            d[h + 72..h + 80].copy_from_slice(&table.to_le_bytes());
            d[h + 80..h + 84].copy_from_slice(&4u32.to_le_bytes());
            d[h + 84..h + 88].copy_from_slice(&128u32.to_le_bytes());
            let t = table as usize * 512;
            d[t..t + 16].copy_from_slice(&guid_bytes(ESP_GUID));
            d[t + 16..t + 32].copy_from_slice(&[5; 16]);
            d[t + 32..t + 40].copy_from_slice(&40u64.to_le_bytes());
            d[t + 40..t + 48].copy_from_slice(&50u64.to_le_bytes());
        };
        if front {
            copy(&mut d, 1, 2, 1);
        }
        if let Some(at) = back {
            copy(&mut d, at, at - 1, if differ { 2 } else { 1 });
        }
        if protective {
            d[450] = 0xee;
            d[510] = 0x55;
            d[511] = 0xaa;
        }
        d
    }
    fn looked(name: &str, d: &[u8]) -> usize {
        let path = std::env::temp_dir().join(format!("anathema-look-{name}-{}", std::process::id()));
        std::fs::write(&path, d).unwrap();
        let n = entries_to_look_at(&std::fs::File::open(&path).unwrap(), 128).len();
        let _ = std::fs::remove_file(&path);
        n
    }

    #[test]
    fn drives_the_strict_reader_would_refuse_are_still_seen() {
        assert_eq!(looked("differ", &drawn(true, Some(127), true, true)), 1, "the two copies differ");
        assert_eq!(looked("nobackup", &drawn(true, None, false, true)), 1, "no backup copy");
        assert_eq!(looked("cloned", &drawn(true, Some(60), false, true)), 1, "a clone on a larger drive: the backup is not at the end");
        assert_eq!(looked("nomb", &drawn(true, Some(127), false, false)), 1, "no protective MBR");
        assert_eq!(looked("front-gone", &drawn(false, Some(127), false, true)), 1, "only the backup at the end");
        // an old MBR drive has no GPT entries: what decides there is that partitions are seen on it
        let mut mbr = vec![0u8; 128 * 512];
        mbr[450] = 0x07;
        mbr[510] = 0x55;
        mbr[511] = 0xaa;
        assert_eq!(looked("mbr", &mbr), 0);
        // 4096-byte sectors: the header at byte 4096, the table at block 2. Known for what it is, and not read
        let mut big = vec![0u8; 128 * 512];
        big[4096..4104].copy_from_slice(b"EFI PART");
        big[4096 + 72..4096 + 80].copy_from_slice(&2u64.to_le_bytes());
        big[4096 + 80..4096 + 84].copy_from_slice(&4u32.to_le_bytes());
        big[4096 + 84..4096 + 88].copy_from_slice(&128u32.to_le_bytes());
        big[8192..8208].copy_from_slice(&guid_bytes(ESP_GUID));
        assert_eq!(looked("4k", &big), 0);
        // a drive that gives read errors
        let path = std::env::temp_dir().join(format!("anathema-noread-{}", std::process::id()));
        let f = std::fs::File::create(&path).unwrap();
        assert!(entries_to_look_at(&f, 128).is_empty());
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn a_table_that_may_not_be_written_is_still_looked_at() {
        // one copy only, and no protective MBR: read_table refuses it, and its boot partition is still found
        let mut d = vec![0u8; 64 * 512];
        d[512..520].copy_from_slice(b"EFI PART");
        d[512 + 72..512 + 80].copy_from_slice(&2u64.to_le_bytes());
        d[512 + 80..512 + 84].copy_from_slice(&4u32.to_le_bytes());
        d[512 + 84..512 + 88].copy_from_slice(&128u32.to_le_bytes());
        d[1024..1040].copy_from_slice(&guid_bytes(ESP_GUID));
        d[1024 + 16..1024 + 32].copy_from_slice(&[5; 16]);
        d[1024 + 32..1024 + 40].copy_from_slice(&40u64.to_le_bytes());
        d[1024 + 40..1024 + 48].copy_from_slice(&50u64.to_le_bytes());
        let path = std::env::temp_dir().join(format!("anathema-loose-{}", std::process::id()));
        std::fs::write(&path, &d).unwrap();
        let f = std::fs::File::open(&path).unwrap();
        let found = entries_to_look_at(&f, 64);
        assert_eq!(found.iter().map(|e| (e.number, e.kind.as_str(), e.unique, e.first)).collect::<Vec<_>>(), vec![(1, ESP_GUID, [5; 16], 40)]);
        // (the reader that writing relies on refuses this one: it has one copy and no protective MBR)
        let _ = std::fs::remove_file(&path);
    }

    const SECT: u64 = 2_000_000;

    #[test]
    fn sections_that_must_stay_are_known_by_type_and_by_mark() {
        for t in KEEP_TYPES.iter().chain(&KEEP_ALSO) {
            assert!(keep(t, 0), "{t}");
        }
        let data = "EBD0A0A2-B9E5-4433-87C0-68B6B72699C7";
        assert!(!keep(data, 0) && !keep(LINUX_GUID, 0) && !keep(APFS_GUID, 0) && !keep(LUKS_GUID, 0));
        assert!(keep(data, 1) && keep(data, 0x8000_0000_0000_0001) && !keep(data, 0x8000_0000_0000_0000), "bit 0 is the mark, no other");
    }

    /// The copies a cut leaves when ours took the place of others: front new, back old. `f` changes the two before they
    /// are looked at.
    fn cut_after_replacing(f: impl Fn(&mut Table, &mut Table)) -> Result<Table, String> {
        let old = |kind, first, last, name, u| GptPart { kind, unique: [u; 16], first, last, name };
        let (fr, ba) = gpt(SECT, [9; 16], &[old(ESP_GUID, 2048, 4095, "EFI", 1), old("EBD0A0A2-B9E5-4433-87C0-68B6B72699C7", 4096, 500_100, "Windows", 2), old(LINUX_GUID, 501_000, 799_999, "root", 3), old(LINUX_GUID, 800_000, 900_000, "home", 4)]);
        let mut back = Table::parse(&fr, &ba, SECT).unwrap();
        let mut front = back.clone();
        front.remove(2);
        front.remove(3);
        for p in [old(LINUX_GUID, 4096, 8191, NAME_ESP, 5), old(LINUX_GUID, 8192, 600_063, NAME_MACOS, 6), old(LUKS_GUID, 600_064, 798_719, NAME_BUILD, 7)] {
            front.add(&p).unwrap();
        }
        f(&mut front, &mut back);
        let (fr, _) = front.write_bytes();
        let (_, ba) = back.write_bytes();
        assert!(Table::parse(&fr, &ba, SECT).is_err());
        Table::parse_repairable(&fr, &ba, SECT)
    }

    #[test]
    fn a_cut_between_the_copies_after_replacing_sections_is_known_and_nothing_else_is() {
        let t = cut_after_replacing(|_, _| {}).unwrap();
        assert_eq!(t.used().iter().map(|e| e.name.clone()).collect::<Vec<_>>(), ["EFI", NAME_ESP, NAME_MACOS, "home", NAME_BUILD]);
        let set = |t: &mut Table, n: usize, at: usize, bytes: &[u8]| t.entries[(n - 1) * ENTRY + at..(n - 1) * ENTRY + at + bytes.len()].copy_from_slice(bytes);
        // a section that stays differs: in anything
        assert!(cut_after_replacing(|_, b| set(b, 4, 48, &[4])).is_err());
        assert!(cut_after_replacing(|_, b| set(b, 4, 40, &900_001u64.to_le_bytes())).is_err());
        assert!(cut_after_replacing(|_, b| b.remove(4)).is_err());
        assert!(cut_after_replacing(|f, _| f.remove(4)).is_err());
        // the section in the old copy isn't inside the room ours take
        assert!(cut_after_replacing(|_, b| set(b, 2, 40, &900_002u64.to_le_bytes())).is_err());
        assert!(cut_after_replacing(|_, b| set(b, 2, 32, &1_000_000u64.to_le_bytes())).is_err());
        assert!(cut_after_replacing(|_, b| set(b, 3, 32, &100u64.to_le_bytes())).is_err());
        // it is one that is never deleted, so this is not our doing
        assert!(cut_after_replacing(|_, b| set(b, 2, 48, &[1])).is_err());
        assert!(cut_after_replacing(|_, b| set(b, 2, 0, &guid_bytes(ESP_GUID))).is_err());
        // ours are not the three of an installation just begun
        assert!(cut_after_replacing(|f, _| f.remove(5)).is_err());
        assert!(cut_after_replacing(|f, _| set(f, 3, 0, &guid_bytes(APFS_GUID))).is_err());
        assert!(cut_after_replacing(|f, _| set(f, 3, 32, &8193u64.to_le_bytes())).is_err());
        // and the other way round, the old table in front, is nothing that can come from us
        let old = |first, last, name, u| GptPart { kind: LINUX_GUID, unique: [u; 16], first, last, name };
        let a = gpt(SECT, [9; 16], &[old(4096, 700_000, "root", 1)]);
        let b = gpt(SECT, [9; 16], &[old(4096, 8191, NAME_ESP, 5), old(8192, 600_063, NAME_MACOS, 6), GptPart { kind: LUKS_GUID, ..old(600_064, 700_415, NAME_BUILD, 7) }]);
        assert!(Table::parse_repairable(&a.0, &b.1, SECT).is_err());
        assert!(Table::parse_repairable(&b.0, &a.1, SECT).is_ok());
    }

    fn p(kind: &'static str, first: u64, last: u64, name: &'static str, u: u8) -> GptPart {
        GptPart { kind, unique: [u; 16], first, last, name }
    }

    /// a Windows-looking disk: ESP, reserved, Windows, recovery
    fn windows() -> Table {
        let parts = [
            p(ESP_GUID, 2048, 206_847, "EFI system partition", 1),
            p("E3C9E316-0B5C-4DB8-817D-F92DF00215AE", 206_848, 239_615, "Microsoft reserved", 2),
            p("EBD0A0A2-B9E5-4433-87C0-68B6B72699C7", 239_616, 800_000, "Basic data partition", 3),
        ];
        let (f, b) = gpt(SECT, [9; 16], &parts);
        Table::parse(&f, &b[..], SECT).unwrap()
    }

    fn ours(first: u64) -> [GptPart; 3] {
        [p(LINUX_GUID, first, first + 409_599, NAME_ESP, 0xA1), p(APFS_GUID, first + 409_600, first + 900_000, NAME_MACOS, 0xA2), p(LUKS_GUID, first + 900_001, first + 1_000_000, NAME_BUILD, 0xA3)]
    }

    #[test]
    fn a_table_we_wrote_reads_back_with_its_entries() {
        let t = windows();
        let u = t.used();
        assert_eq!(u.len(), 3);
        assert_eq!((u[0].number, u[0].first, u[0].last), (1, 2048, 206_847));
        assert_eq!(u[0].kind, ESP_GUID);
        assert_eq!(u[2].name, "Basic data partition");
        assert_eq!(t.disk_guid, [9; 16]);
    }

    #[test]
    fn adding_our_partitions_leaves_every_other_entry_byte_for_byte() {
        let before = windows();
        let mut t = before.clone();
        let nums: Vec<u32> = ours(810_000).iter().map(|x| t.add(x).unwrap()).collect();
        assert_eq!(nums, vec![4, 5, 6]);
        let (f, b) = t.write_bytes();
        let after = Table::parse(&f, &b, SECT).unwrap();
        assert!(others_unchanged(&before, &after, &[], &nums));
        assert_eq!(after.used().len(), 6);
        assert_eq!(after.used()[3].name, NAME_ESP);
        // the old entries are the very same bytes
        for n in 1..=3 {
            assert_eq!(before.raw_entry(n), after.raw_entry(n));
        }
    }

    /// A drive as `sfdisk` makes it: first usable sector 2048, GRUB's boot code in sector 0, the protective entry.
    fn sfdisk_drive(hybrid: bool) -> (Vec<u8>, Vec<u8>, Vec<u8>) {
        let parts = [p(LINUX_GUID, 2048, 400_000, "root", 5)];
        let mut entries = vec![0u8; ENTRY_BYTES];
        entries[..ENTRY].copy_from_slice(&parts[0].entry());
        let mut mbr = vec![0u8; 512];
        for (i, b) in mbr[..440].iter_mut().enumerate() {
            *b = (i as u8).wrapping_mul(7) | 1;
        }
        mbr[446 + 4] = if hybrid { 0x07 } else { 0xEE };
        mbr[446 + 8] = 1;
        mbr[510] = 0x55;
        mbr[511] = 0xAA;
        let (f, b) = assemble(SECT, [4; 16], &entries, Range { first: 2048, last: SECT - 34 }, Some(&mbr));
        (f, b, mbr)
    }

    #[test]
    fn a_drive_made_by_sfdisk_keeps_its_range_and_its_sector_zero() {
        let (f, b, mbr) = sfdisk_drive(false);
        let before = Table::parse(&f, &b, SECT).unwrap();
        assert_eq!((before.first_usable, before.last_usable), (2048, SECT - 34));
        let mut t = before.clone();
        let nums: Vec<u32> = ours(810_000).iter().map(|x| t.add(x).unwrap()).collect();
        let (f2, b2) = t.write_bytes();
        assert_eq!(&f2[..512], &mbr[..], "sector 0 is exactly what it was");
        let after = Table::parse(&f2, &b2, SECT).unwrap();
        assert_eq!((after.first_usable, after.last_usable), (2048, SECT - 34), "the usable range is not rewritten");
        assert!(others_unchanged(&before, &after, &[], &nums), "no false alarm after the write");
    }

    #[test]
    fn a_cut_between_the_two_table_writes_can_be_mended_when_only_our_entries_differ() {
        // the new table is on the front, the old one still on the back
        let old = windows();
        let mut new = old.clone();
        let nums: Vec<u32> = ours(810_000).iter().map(|x| new.add(x).unwrap()).collect();
        let (front, _) = new.write_bytes();
        let (_, back) = old.write_bytes();
        assert!(Table::parse(&front, &back, SECT).is_err(), "the strict reader still refuses it");
        let t = Table::parse_repairable(&front, &back, SECT).unwrap();
        assert_eq!(t.used().len(), 6, "the front copy is the table");
        assert!(others_unchanged(&old, &t, &[], &nums));
        // the other way round (a cut while removing ours): the front is the old copy with our entries removed
        let (front, _) = old.write_bytes();
        let (_, back) = new.write_bytes();
        assert_eq!(Table::parse_repairable(&front, &back, SECT).unwrap().used().len(), 3);
        // copies that differ in someone else's entry are never mended
        let mut other = old.clone();
        other.remove(3);
        let (_, back) = other.write_bytes();
        let (front, _) = old.write_bytes();
        assert!(Table::parse_repairable(&front, &back, SECT).is_err());
    }

    #[test]
    fn a_hybrid_mbr_is_refused() {
        let (f, b, _) = sfdisk_drive(true);
        assert!(Table::parse(&f, &b, SECT).unwrap_err().contains("hybrid"));
    }

    #[test]
    fn overlap_and_range_are_refused() {
        let mut t = windows();
        assert!(t.add(&p(LINUX_GUID, 700_000, 900_000, "x", 7)).is_err(), "inside Windows");
        assert!(t.add(&p(LINUX_GUID, 10, 1000, "x", 7)).is_err(), "before the usable range");
        assert!(t.add(&p(LINUX_GUID, 900_000, SECT, "x", 7)).is_err(), "past the usable range");
        assert!(t.add(&p(LINUX_GUID, 5, 4, "x", 7)).is_err(), "backwards");
    }

    #[test]
    fn finishing_retypes_ours_and_drops_the_build_area_and_nothing_else() {
        let before = windows();
        let mut t = before.clone();
        let nums: Vec<u32> = ours(810_000).iter().map(|x| t.add(x).unwrap()).collect();
        let (mid_before, _) = (t.clone(), 0);
        assert!(t.retype([0xA1; 16], ESP_GUID) && t.retype([0xA2; 16], APFS_GUID));
        t.remove(nums[2]);
        let (f, b) = t.write_bytes();
        let after = Table::parse(&f, &b, SECT).unwrap();
        assert!(others_unchanged(&mid_before, &after, &nums, &[]));
        assert!(others_unchanged(&before, &after, &[], &nums[..2].to_vec()));
        let u = after.used();
        assert_eq!(u.len(), 5);
        assert_eq!((u[3].kind.as_str(), u[3].name.as_str()), (ESP_GUID, NAME_ESP));
        assert_eq!((u[4].kind.as_str(), u[4].name.as_str()), (APFS_GUID, NAME_MACOS));
        assert!(!t.retype([0xEE; 16], ESP_GUID), "an unknown id changes nothing");
    }

    #[test]
    fn a_changed_other_entry_is_noticed() {
        let before = windows();
        let mut t = before.clone();
        let n = t.add(&ours(810_000)[0]).unwrap();
        t.retype([3; 16], LINUX_GUID);
        let (f, b) = t.write_bytes();
        let after = Table::parse(&f, &b, SECT).unwrap();
        assert!(!others_unchanged(&before, &after, &[], &[n]));
    }

    #[test]
    fn a_damaged_or_odd_table_is_refused() {
        let parts = [p(ESP_GUID, 2048, 206_847, "x", 1)];
        let (f, b) = gpt(SECT, [9; 16], &parts);
        assert!(Table::parse(&f, &b, SECT).is_ok());
        let mut bad = f.clone();
        bad[1024 + 40] ^= 1; // an entry changed after the checksum was made
        assert!(Table::parse(&bad, &b, SECT).is_err());
        let mut bad = f.clone();
        bad[512 + 56] ^= 1; // the header's own checksum
        assert!(Table::parse(&bad, &b, SECT).is_err());
        let mut bad_back = b.clone();
        let n = bad_back.len();
        bad_back[n - 512 + 40] ^= 1;
        assert!(Table::parse(&f, &bad_back, SECT).is_err());
        assert!(Table::parse(&vec![0u8; 34 * 512], &b, SECT).is_err(), "a blank disk");
        // two copies that are each valid but disagree
        let other = [p(ESP_GUID, 4096, 206_847, "x", 1)];
        let (_, b2) = gpt(SECT, [9; 16], &other);
        assert!(Table::parse(&f, &b2, SECT).is_err());
        // an entry that overlaps another
        let two = [p(ESP_GUID, 2048, 206_847, "a", 1), p(LINUX_GUID, 100_000, 300_000, "b", 2)];
        let (f3, b3) = gpt(SECT, [9; 16], &two);
        assert!(Table::parse(&f3, &b3, SECT).is_err());
    }

    #[test]
    fn a_full_table_has_no_room() {
        let mut t = windows();
        for i in 0..125u64 {
            t.add(&p(LINUX_GUID, 1_000_000 + i * 10, 1_000_000 + i * 10 + 5, "x", 5)).unwrap();
        }
        assert!(t.add(&p(LINUX_GUID, 1_100_000, 1_100_005, "x", 5)).is_err());
    }

    #[test]
    fn guids_are_stored_in_gpt_byte_order_and_read_back() {
        assert_eq!(guid_bytes(ESP_GUID), [0x28, 0x73, 0x2A, 0xC1, 0x1F, 0xF8, 0xD2, 0x11, 0xBA, 0x4B, 0x00, 0xA0, 0xC9, 0x3E, 0xC9, 0x3B]);
        assert_eq!(guid_text(&guid_bytes(APFS_GUID)), APFS_GUID);
    }
}
