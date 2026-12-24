//! Which partitions a Windows boot partition starts Windows from, read from its boot configuration (`EFI\Microsoft\
//! Boot\BCD`). A partition left over from a Windows that is gone still starts Microsoft's boot manager, which then only
//! shows an error; nothing but this file tells the two apart.
//!
//! The file is a registry hive. Read only, from the public descriptions of the format, and only as much as is needed:
//! `Objects\{id}\Elements\{element}`, value `Element`. Whatever isn't understood is "unknown", never "gone".

/// Whether the system that a loader starts is still in this PC.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Behind {
    /// a partition of this PC is the one it starts from
    There,
    /// it names GPT partitions, and none of them is in this PC
    Gone,
    /// not a system that says so, or not understood, or its partition is there and what it holds isn't
    Unknown,
}

const BOOT_MANAGER: &str = "{9dea862c-5cdd-4e70-acc1-f32b344d4795}";
const DEFAULT_OBJECT: &str = "23000003";
const DISPLAY_ORDER: &str = "24000001";
/// the partition with Windows' folder
const OS_DEVICE: &str = "21000001";

/// The unique ids of partitions, as the partition tables store them. `present`: those a Windows can be on. `unread`:
/// those with something on them that isn't recognised, which a Windows encrypted by another program looks like.
pub fn behind(bcd: &[u8], present: &[[u8; 16]], unread: &[[u8; 16]]) -> Behind {
    let Some(devices) = devices(bcd) else { return Behind::Unknown };
    let known: Vec<Option<[u8; 16]>> = devices.iter().map(|d| gpt_partition(d)).collect();
    if known.iter().flatten().any(|id| present.contains(id)) {
        Behind::There
    } else if known.iter().flatten().any(|id| unread.contains(id)) {
        Behind::Unknown
    } else if !known.is_empty() && known.iter().all(Option::is_some) {
        Behind::Gone
    } else {
        Behind::Unknown
    }
}

/// The partitions its systems start from, those that can be told.
pub fn partitions(bcd: &[u8]) -> Vec<[u8; 16]> {
    devices(bcd).unwrap_or_default().iter().filter_map(|d| gpt_partition(d)).collect()
}

/// The devices of every system in the boot manager's list, the default one included.
fn devices(bcd: &[u8]) -> Option<Vec<Vec<u8>>> {
    let hive = Hive(bcd.get(4096..).filter(|_| bcd.starts_with(b"regf"))?);
    let root = u32::from_le_bytes(bcd.get(0x24..0x28)?.try_into().ok()?);
    let objects = hive.child(root, "Objects")?;
    let element = |object: &str, name: &str| -> Option<Vec<u8>> { hive.value(hive.child(hive.child(hive.child(objects, object)?, "Elements")?, name)?, "Element") };
    let mut systems: Vec<String> = vec![];
    for name in [DEFAULT_OBJECT, DISPLAY_ORDER] {
        let text: Vec<u16> = element(BOOT_MANAGER, name).unwrap_or_default().chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        systems.extend(String::from_utf16_lossy(&text).split('\0').filter(|s| !s.is_empty()).map(String::from));
    }
    systems.sort();
    systems.dedup();
    // an entry without this element is another program (a memory test, a chain loader)
    Some(systems.iter().filter_map(|s| element(s, OS_DEVICE)).collect())
}

/// The partition a device element names, when it is one on a GPT drive: 16 bytes of options, then the kind of device
/// (6: a partition), flags, the length, a spare word, the partition's id, the kind of drive and of table (0: a hard
/// drive with a GPT), and the drive's id.
fn gpt_partition(element: &[u8]) -> Option<[u8; 16]> {
    let word = |at: usize| element.get(at..at + 4).map(|b| u32::from_le_bytes(b.try_into().unwrap()));
    (word(16)? == 6 && word(48)? == 0 && word(52)? == 0).then(|| element[32..48].try_into().ok()).flatten()
}

/// The hive's blocks, without the first 4096 bytes. All offsets in it count from here.
struct Hive<'a>(&'a [u8]);

impl<'a> Hive<'a> {
    fn cell(&self, at: u32) -> Option<&'a [u8]> {
        let at = at as usize;
        let size = i32::from_le_bytes(self.0.get(at..at.checked_add(4)?)?.try_into().ok()?);
        // in use: the size is stored negative
        let size = usize::try_from(size.checked_neg()?).ok()?;
        self.0.get(at + 4..at.checked_add(size)?)
    }

    fn name(bytes: &[u8], ascii: bool) -> String {
        if ascii {
            bytes.iter().map(|b| *b as char).collect()
        } else {
            String::from_utf16_lossy(&bytes.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect::<Vec<_>>())
        }
    }

    fn child(&self, key: u32, name: &str) -> Option<u32> {
        let k = self.cell(key).filter(|k| k.starts_with(b"nk"))?;
        self.in_list(word(k, 0x1c)?, name, 0)
    }

    fn in_list(&self, list: u32, name: &str, depth: u8) -> Option<u32> {
        let l = self.cell(list)?;
        let count = half(l, 2)? as usize;
        let step = match l.get(..2)? {
            b"lf" | b"lh" => 8,
            b"li" | b"ri" => 4,
            _ => return None,
        };
        (0..count).filter_map(|i| word(l, 4 + i * step)).find_map(|at| {
            if l.starts_with(b"ri") {
                return (depth < 2).then(|| self.in_list(at, name, depth + 1)).flatten();
            }
            let k = self.cell(at).filter(|k| k.starts_with(b"nk"))?;
            let own = Self::name(k.get(0x4c..0x4c + half(k, 0x48)? as usize)?, half(k, 2)? & 0x20 != 0);
            own.eq_ignore_ascii_case(name).then_some(at)
        })
    }

    fn value(&self, key: u32, name: &str) -> Option<Vec<u8>> {
        let k = self.cell(key).filter(|k| k.starts_with(b"nk"))?;
        let values = self.cell(word(k, 0x28)?)?;
        (0..word(k, 0x24)?.min(64) as usize).filter_map(|i| self.cell(word(values, i * 4)?)).filter(|v| v.starts_with(b"vk")).find_map(|v| {
            let own = Self::name(v.get(0x14..0x14 + half(v, 2)? as usize)?, half(v, 0x10)? & 1 != 0);
            let size = word(v, 4)?;
            if !own.eq_ignore_ascii_case(name) {
                None
            } else if size & 0x8000_0000 != 0 {
                v.get(8..8 + (size & 0xf) as usize).map(<[u8]>::to_vec)
            } else {
                self.cell(word(v, 8)?)?.get(..size as usize).map(<[u8]>::to_vec)
            }
        })
    }
}

fn word(b: &[u8], at: usize) -> Option<u32> {
    b.get(at..at + 4).map(|b| u32::from_le_bytes(b.try_into().unwrap()))
}

fn half(b: &[u8], at: usize) -> Option<u16> {
    b.get(at..at + 2).map(|b| u16::from_le_bytes(b.try_into().unwrap()))
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// A hive with the few keys that are read here, laid out as Windows does it.
    #[derive(Default)]
    struct Build(Vec<u8>);

    impl Build {
        fn cell(&mut self, data: &[u8]) -> u32 {
            let at = self.0.len() as u32;
            let size = (data.len() + 4).next_multiple_of(8);
            self.0.extend((-(size as i32)).to_le_bytes());
            self.0.extend(data);
            self.0.resize(at as usize + size, 0);
            at
        }
        fn key(&mut self, name: &str, children: &[u32], value: Option<&[u8]>) -> u32 {
            let mut list = b"lh".to_vec();
            list.extend((children.len() as u16).to_le_bytes());
            children.iter().for_each(|c| list.extend([c.to_le_bytes(), [0; 4]].concat()));
            let list = self.cell(&list);
            let values = value.map_or(u32::MAX, |v| {
                let data = self.cell(v);
                let mut k = b"vk".to_vec();
                k.extend(7u16.to_le_bytes());
                k.extend((v.len() as u32).to_le_bytes());
                k.extend(data.to_le_bytes());
                k.extend([3, 0, 0, 0, 1, 0, 0, 0]);
                k.extend(b"Element");
                let k = self.cell(&k);
                self.cell(&k.to_le_bytes())
            });
            let mut k = vec![0u8; 0x4c];
            k[..4].copy_from_slice(b"nk\x20\0");
            k[0x14..0x18].copy_from_slice(&(children.len() as u32).to_le_bytes());
            k[0x1c..0x20].copy_from_slice(&list.to_le_bytes());
            k[0x24..0x28].copy_from_slice(&u32::from(value.is_some()).to_le_bytes());
            k[0x28..0x2c].copy_from_slice(&values.to_le_bytes());
            k[0x48..0x4a].copy_from_slice(&(name.len() as u16).to_le_bytes());
            k.extend(name.as_bytes());
            self.cell(&k)
        }
    }

    /// `kind` 6 and `table` 0: a partition on a GPT drive.
    fn device(partition: [u8; 16], kind: u32, table: u32) -> Vec<u8> {
        let mut v = vec![0u8; 88];
        v[16..20].copy_from_slice(&kind.to_le_bytes());
        v[24..28].copy_from_slice(&72u32.to_le_bytes());
        v[32..48].copy_from_slice(&partition);
        v[52..56].copy_from_slice(&table.to_le_bytes());
        v[56..72].copy_from_slice(&[0xdd; 16]);
        v
    }

    /// The boot configuration of a PC with these systems, the first one the default.
    fn store(systems: &[Vec<u8>]) -> Vec<u8> {
        let mut b = Build(vec![0; 32]);
        let id = |i: usize| format!("{{0000000{i}-0000-0000-0000-000000000000}}");
        let wide = |s: String| -> Vec<u8> { s.encode_utf16().flat_map(u16::to_le_bytes).collect() };
        let mut objects = vec![];
        for (i, d) in systems.iter().enumerate() {
            let element = b.key(OS_DEVICE, &[], Some(d));
            let elements = b.key("Elements", &[element], None);
            objects.push(b.key(&id(i), &[elements], None));
        }
        let default = b.key(DEFAULT_OBJECT, &[], Some(&wide(id(0) + "\0")));
        let order = b.key(DISPLAY_ORDER, &[], Some(&wide((0..systems.len()).map(|i| id(i) + "\0").collect::<String>() + "\0")));
        let elements = b.key("Elements", &[default, order], None);
        objects.push(b.key(BOOT_MANAGER, &[elements], None));
        let objects = b.key("Objects", &objects, None);
        let root = b.key("NewStoreRoot", &[objects], None);
        let mut file = vec![0u8; 4096];
        file[..4].copy_from_slice(b"regf");
        file[0x24..0x28].copy_from_slice(&root.to_le_bytes());
        [file, b.0].concat()
    }

    pub fn windows_on(partition: [u8; 16]) -> Vec<u8> {
        store(&[device(partition, 6, 0)])
    }

    #[test]
    fn a_windows_whose_partition_is_gone_is_told_from_one_that_is_there() {
        let here = [[1; 16], [2; 16]];
        assert_eq!(behind(&windows_on([2; 16]), &here, &[]), Behind::There);
        assert_eq!(behind(&windows_on([3; 16]), &here, &[]), Behind::Gone);
        // two in Microsoft's own list, one of them still there
        assert_eq!(behind(&store(&[device([3; 16], 6, 0), device([1; 16], 6, 0)]), &here, &[]), Behind::There);
    }

    /// Left behind by a Windows that is gone: its boot files still name the recovery partition, which is often still
    /// there. That is no Windows, so the caller leaves recovery partitions out of `here`.
    #[test]
    fn a_configuration_that_only_reaches_recovery_partitions_is_gone() {
        let (windows, recovery) = ([1; 16], [8; 16]);
        assert_eq!(behind(&store(&[device(recovery, 6, 0)]), &[windows], &[]), Behind::Gone);
        assert_eq!(behind(&store(&[device(recovery, 6, 0), device([3; 16], 6, 0)]), &[windows], &[]), Behind::Gone);
        assert_eq!(partitions(&store(&[device(recovery, 6, 0)])), vec![recovery]);
        // recovery started from a file in memory can't be followed: nothing is proven
        assert_eq!(behind(&store(&[device(recovery, 4, 0)]), &[windows], &[]), Behind::Unknown);
    }

    /// VeraCrypt leaves nothing in the first sector that names a file system.
    #[test]
    fn a_windows_whose_partition_is_there_but_not_recognised_is_never_gone() {
        let (here, odd) = ([[1; 16]], [[4; 16]]);
        assert_eq!(behind(&windows_on([4; 16]), &here, &odd), Behind::Unknown);
        assert_eq!(behind(&store(&[device([3; 16], 6, 0), device([4; 16], 6, 0)]), &here, &odd), Behind::Unknown, "one of two");
        assert_eq!(behind(&store(&[device([4; 16], 6, 0), device([1; 16], 6, 0)]), &here, &odd), Behind::There, "the other one is a Windows");
        assert_eq!(behind(&windows_on([3; 16]), &here, &odd), Behind::Gone, "an id that no table has");
    }

    /// "Gone" makes the installer prefer another Windows, so it takes proof.
    #[test]
    fn what_is_not_understood_is_unknown_and_never_gone() {
        let here = [[1; 16]];
        let good = windows_on([3; 16]);
        assert_eq!(behind(&store(&[device([3; 16], 6, 1)]), &here, &[]), Behind::Unknown, "a drive with an old MBR table");
        assert_eq!(behind(&store(&[device([3; 16], 4, 0)]), &here, &[]), Behind::Unknown, "a system in a memory disk");
        assert_eq!(behind(&store(&[device([3; 16], 6, 0), device([0; 16], 5, 0)]), &here, &[]), Behind::Unknown, "one of two not understood");
        assert_eq!(behind(&store(&[]), &here, &[]), Behind::Unknown);
        assert_eq!(behind(b"", &here, &[]), Behind::Unknown);
        for cut in 0..good.len() {
            behind(&good[..cut], &here, &[]); // no panic, whatever is missing
        }
        for at in 0..good.len() {
            let mut bad = good.clone();
            bad[at] ^= 0xff;
            behind(&bad, &here, &[]);
        }
    }

    /// Real files, not in the repository: ANATHEMA_BCD="FILE=there|gone|unknown=PARTITION ID IN HEX;..."
    #[test]
    fn real_files_when_given() {
        for one in std::env::var("ANATHEMA_BCD").unwrap_or_default().split(';').filter(|s| !s.is_empty()) {
            let [file, want, id] = one.split('=').collect::<Vec<_>>()[..] else { panic!("{one}") };
            let id: Vec<u8> = (0..16).map(|i| u8::from_str_radix(&id[2 * i..2 * i + 2], 16).unwrap()).collect();
            let got = behind(&std::fs::read(file).unwrap(), &[id.try_into().unwrap()], &[]);
            assert_eq!(format!("{got:?}").to_lowercase(), want, "{file}");
        }
    }
}
