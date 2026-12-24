//! macOS's index of finished icon pictures (`store.index`, one for each account), as macOS 27.3 writes it.
//!
//! The pictures themselves are shared by all accounts. An account without an entry for a picture has it drawn again, which
//! costs a second of processor time on a PC without a graphics card. This module reads an index, checked against its own
//! size, and writes a new one. It never changes a file in place: the services keep theirs mapped.
//!
//! Layout, little-endian: header (20 bytes), table (8 bytes a place), entries (172 bytes each).

use crate::ident::Id;

const VERSION: u32 = 11;
/// Where the file says that it is the one in use (1) or was replaced by a new one (0).
pub const VALID: u64 = 4;
const HEADER: usize = 20;
pub const ENTRY: usize = 172;
/// What the icon service itself starts with. A chain in a fuller table is only longer, so this need not grow with us.
const CAPACITY: usize = 4000;
/// Room for entries, a table place, as the icon service sizes a new file.
const ROOM: usize = 136;

/// The names of the default looks: at scale 1, at scale 2.
const LOOKS: [[Id; 2]; 2] = [
    [0xD2EB4B7A_1417_3A4A_A4E0_A68C5EE018EC_u128.to_be_bytes(), 0x0E9F1465_D40D_34F0_9E65_ACE20C6F10F7_u128.to_be_bytes()],
    [0x658A1966_93E7_3384_B205_9C02FC2329D4_u128.to_be_bytes(), 0x153442CF_E122_388E_8184_D109DEE67BBE_u128.to_be_bytes()],
];

/// One picture under one name. The parts nobody here needs to understand are kept as they are.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Entry(Vec<u8>);

impl Entry {
    /// Without its place in the file and in the chain: those are given anew by `write`.
    fn new(b: &[u8]) -> Self {
        let mut b = b.to_vec();
        b[..8].fill(0);
        b[24..36].fill(0);
        Entry(b)
    }
    pub fn id(&self) -> Id {
        self.uuid(8)
    }
    fn uuid(&self, at: usize) -> Id {
        self.0[at..at + 16].try_into().unwrap()
    }
    fn f64(&self, at: usize) -> f64 {
        f64::from_le_bytes(self.0[at..at + 8].try_into().unwrap())
    }
    /// The size of the picture in points, and its screen scale.
    pub fn size(&self) -> (f64, u32) {
        (self.f64(68), u32::from_le_bytes(self.0[76..80].try_into().unwrap()))
    }
    /// The name of the picture's file in the store, without `.isdata`.
    pub fn picture(&self) -> Id {
        self.uuid(96)
    }
    /// The same picture under another name.
    pub fn renamed(&self, id: Id) -> Self {
        let mut e = self.clone();
        e.0[8..24].copy_from_slice(&id);
        e.0[36..52].copy_from_slice(&id);
        e
    }
    /// The same picture for the other of the two looks programs ask for, if this entry is for one of them. The service that
    /// sets up a new app container (`secinitd`) asks for every icon in both, and macOS draws both to the same picture: 154
    /// of 154 in an index of 27.3.
    pub fn other_look(&self) -> Option<Self> {
        let look = self.uuid(80);
        let other = LOOKS.iter().find_map(|p| if p[0] == look { Some(p[1]) } else if p[1] == look { Some(p[0]) } else { None })?;
        let mut e = self.clone();
        e.0[80..96].copy_from_slice(&other);
        Some(e)
    }
    /// With the mark macOS gives icons that don't depend on its database of apps. The mark of the database the picture was
    /// drawn with would make the service on another system draw it again. A changed app is still noticed: its date is
    /// part of its name.
    pub fn always_valid(&self) -> Self {
        const RECORDS: Id = [0x04, 0xB3, 0x70, 0xB7, 0x95, 0x73, 0x30, 0x78, 0xA4, 0x9C, 0x8A, 0xB0, 0xC5, 0xBE, 0xF2, 0x65];
        let mut e = self.clone();
        e.0[112..128].fill(0);
        e.0[128..136].fill(0xFF);
        e.0[136..152].copy_from_slice(&RECORDS);
        e
    }
    /// Whether both would answer the same question: same name, look, scale and size.
    fn same_question(&self, o: &Self) -> bool {
        self.0[36..96] == o.0[36..96]
    }
}

fn u32_at(b: &[u8], at: usize) -> usize {
    u32::from_le_bytes(b[at..at + 4].try_into().unwrap()) as usize
}

fn place(id: &Id, capacity: usize) -> usize {
    let half = |r: std::ops::Range<usize>| u64::from_le_bytes(id[r].try_into().unwrap());
    ((half(0..8) ^ half(8..16)) % capacity as u64) as usize
}

/// The entries in use. Refuses a file whose table or entries don't fit into it or that has a broken chain: a program that
/// maps such a file crashes or draws for ever, so nothing of it is worth keeping.
pub fn read(b: &[u8]) -> Result<Vec<Entry>, &'static str> {
    if b.len() < HEADER || u32_at(b, 0) != VERSION as usize {
        return Err("not an icon index of this version");
    }
    if b[4] != 1 {
        return Err("the icon index is marked as replaced");
    }
    let (count, capacity, used) = (u32_at(b, 8), u32_at(b, 12), u32_at(b, 16));
    let base = capacity.checked_mul(8).and_then(|t| t.checked_add(HEADER)).filter(|&t| t <= b.len()).ok_or("the table is larger than the file")?;
    if capacity == 0 || used > b.len() - base || used % ENTRY != 0 || count != used / ENTRY {
        return Err("the entries don't fit into the file");
    }
    let mut seen = 0;
    let mut out = Vec::new();
    for slot in 0..capacity {
        let mut at = HEADER + slot * 8;
        let mut last = None;
        while u32_at(b, at + 4) != 0 {
            let (off, len) = (u32_at(b, at), u32_at(b, at + 4));
            if len != ENTRY || off % ENTRY != 0 || off + ENTRY > used || last.is_some_and(|l| off <= l) {
                return Err("a broken chain");
            }
            let e = &b[base + off..base + off + ENTRY];
            if (u32_at(e, 0), u32_at(e, 4)) != (off, ENTRY) || e[8..24] != e[36..52] || place(e[8..24].try_into().unwrap(), capacity) != slot {
                return Err("an entry that isn't where it belongs");
            }
            if e[32] == 1 {
                out.push((off, Entry::new(e)));
            }
            seen += 1;
            last = Some(off);
            at = base + off + 24;
        }
    }
    if seen != count {
        return Err("entries that no chain reaches");
    }
    out.sort_by_key(|(off, _)| *off);
    Ok(out.into_iter().map(|(_, e)| e).collect())
}

/// A complete index with these entries, in this order; of two that answer the same question the first stays.
pub fn write(entries: &[Entry]) -> Vec<u8> {
    let mut keep: Vec<&Entry> = Vec::new();
    let mut chains: Vec<Vec<usize>> = vec![Vec::new(); CAPACITY.max(entries.len() * 2)];
    let capacity = chains.len();
    for e in entries {
        let chain = &mut chains[place(&e.id(), capacity)];
        if !chain.iter().any(|&i| keep[i].same_question(e)) {
            chain.push(keep.len());
            keep.push(e);
        }
    }
    let base = HEADER + capacity * 8;
    let mut b = vec![0u8; (HEADER + capacity * 44 + capacity * ROOM).next_multiple_of(4096)];
    b[0..4].copy_from_slice(&VERSION.to_le_bytes());
    b[4] = 1;
    let used = keep.len() * ENTRY;
    for (at, v) in [(8, keep.len()), (12, capacity), (16, used)] {
        b[at..at + 4].copy_from_slice(&(v as u32).to_le_bytes());
    }
    let reference = |i: usize| (((ENTRY as u64) << 32) | (i * ENTRY) as u64).to_le_bytes();
    for (i, e) in keep.iter().enumerate() {
        let at = base + i * ENTRY;
        b[at..at + ENTRY].copy_from_slice(&e.0);
        b[at..at + 8].copy_from_slice(&reference(i));
        b[at + 24..at + 32].fill(0);
        b[at + 32..at + 36].copy_from_slice(&[1, 0, 0, 0]);
    }
    for (slot, chain) in chains.iter().enumerate() {
        let mut at = HEADER + slot * 8;
        for &i in chain {
            b[at..at + 8].copy_from_slice(&reference(i));
            at = base + i * ENTRY + 24;
        }
    }
    b
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn entry(id: Id, points: f64, scale: u32, picture: u8) -> Entry {
        let mut b = vec![0u8; ENTRY];
        b[8..24].copy_from_slice(&id);
        b[36..52].copy_from_slice(&id);
        b[60..68].copy_from_slice(&points.to_le_bytes());
        b[68..76].copy_from_slice(&points.to_le_bytes());
        b[76..80].copy_from_slice(&scale.to_le_bytes());
        b[96..112].fill(picture);
        b[112..152].fill(0x77);
        Entry(b)
    }
    fn id(n: u64) -> Id {
        let mut i = [0; 16];
        i[..8].copy_from_slice(&n.to_le_bytes());
        i
    }

    /// What is written reads back in order, with several names in one chain, and is as large as macOS's own new file.
    #[test]
    fn round_trip() {
        let all: Vec<Entry> = [1, 4001, 8001, 7, 2].iter().map(|&n| entry(id(n), 128.0, 1, n as u8)).collect();
        let b = write(&all);
        assert_eq!(b.len(), 720896);
        let back = read(&b).unwrap();
        assert_eq!(back.iter().map(|e| (e.id(), e.picture(), e.size())).collect::<Vec<_>>(), all.iter().map(|e| (e.id(), e.picture(), e.size())).collect::<Vec<_>>());
        assert_eq!(write(&back), b);
        // the same question twice: the first answer stays, another size is another question
        let two = [entry(id(1), 32.0, 1, 1), entry(id(1), 32.0, 1, 2), entry(id(1), 16.0, 1, 3), entry(id(1), 32.0, 2, 4)];
        assert_eq!(read(&write(&two)).unwrap().iter().map(|e| e.picture()[0]).collect::<Vec<_>>(), [1, 3, 4]);
        assert!(read(&write(&[])).unwrap().is_empty());
    }

    /// The table places macOS itself uses for these names.
    #[test]
    fn places() {
        let at = |u: &str| place(&crate::ident::by_url(u, 1_796_594_400, 0), 4000);
        assert_eq!([at("file:///System/Applications/Mail.app/"), at("file:///System/Applications/Mail.app"), at("file:///.file/id=6571367.390008/")], [3825, 2974, 1808]);
    }

    /// Files that would make a program crash, or lose all pictures, are refused.
    #[test]
    fn broken_files() {
        let good = write(&[entry(id(1), 128.0, 1, 1), entry(id(4001), 128.0, 1, 2)]);
        let bad = |at: usize, v: &[u8]| {
            let mut b = good.clone();
            b[at..at + v.len()].copy_from_slice(v);
            read(&b).is_err()
        };
        let first = HEADER + 4000 * 8;
        assert!(read(&good).is_ok());
        assert!(bad(0, &[12]) && bad(4, &[0]), "version, valid byte");
        assert!(bad(12, &[0, 0, 0, 0]) && bad(12, &0x00FF_FFFFu32.to_le_bytes()) && bad(12, &u32::MAX.to_le_bytes()), "capacity");
        assert!(bad(16, &u32::MAX.to_le_bytes()) && bad(8, &[9]), "counters");
        assert!(bad(first, &[1]), "self reference");
        assert!(bad(first + ENTRY + 24, &[0, 0, 0, 0, ENTRY as u8]), "circle");
        assert!(read(&good[..first + ENTRY]).is_err() && read(&[]).is_err() && read(&good[..19]).is_err(), "cut");
    }

    #[test]
    fn both_looks() {
        let mut e = entry(id(1), 128.0, 1, 1);
        assert_eq!(e.other_look(), None);
        e.0[80..96].copy_from_slice(&LOOKS[1][0]);
        let o = e.other_look().unwrap();
        assert_eq!((o.uuid(80), o.picture(), o.other_look()), (LOOKS[1][1], e.picture(), Some(e.clone())));
        assert_eq!(read(&write(&[e, o])).unwrap().len(), 2);
    }

    #[test]
    fn marks_and_names() {
        let e = entry(id(1), 128.0, 1, 1).always_valid().renamed(id(9));
        assert_eq!(e.id(), id(9));
        assert_eq!(&e.0[112..136], &[[0u8; 16].as_slice(), &[0xFF; 8]].concat()[..]);
        assert_eq!(e.picture(), [1; 16]);
    }
}
