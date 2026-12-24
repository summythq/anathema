//! A look into an NTFS volume without mounting it: its label, whether a Windows is installed in it, and whether that
//! Windows is only sleeping. Read-only, and every number in it is taken as possibly wrong: what doesn't add up ends the
//! look, and the partition is then shown without these.

use std::fs::File;
use std::os::unix::fs::FileExt;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Look {
    pub label: String,
    /// a `Windows` folder at the top
    pub windows: bool,
    /// `hiberfil.sys` holds a memory image that Windows will go on from
    pub asleep: bool,
}

const FILE_NAME: u32 = 0x30;
const VOLUME_NAME: u32 = 0x60;
const DATA: u32 = 0x80;
const INDEX_ROOT: u32 = 0x90;
const INDEX_ALLOCATION: u32 = 0xA0;

fn n(b: &[u8], at: usize, len: usize) -> Option<u64> {
    b.get(at..at.checked_add(len)?).map(|x| x.iter().rev().fold(0, |v, &y| v << 8 | y as u64))
}

struct Volume<'a> {
    f: &'a File,
    start: u64,
    size: u64,
    cluster: u64,
    record: u64,
    /// where the file table is: (length in clusters, first cluster)
    mft: Vec<(u64, u64)>,
}

/// One attribute of a file: resident data, or its size and where it lies.
enum Attr {
    Here(Vec<u8>),
    There(u64, Vec<(u64, u64)>),
}

impl Volume<'_> {
    fn read(&self, at: u64, len: u64) -> Option<Vec<u8>> {
        if len > 4 << 20 || at.checked_add(len)? > self.size {
            return None;
        }
        let mut b = vec![0; len as usize];
        self.f.read_exact_at(&mut b, self.start + at).ok()?;
        Some(b)
    }

    /// `len` bytes at `at` of something that lies in these runs, all in one of them.
    fn within(&self, runs: &[(u64, u64)], at: u64, len: u64) -> Option<Vec<u8>> {
        let mut from = 0u64;
        for &(count, first) in runs {
            let bytes = count.checked_mul(self.cluster)?;
            let to = from.checked_add(bytes)?;
            if at < to {
                if at.checked_add(len)? > to {
                    return None;
                }
                return self.read(first.checked_mul(self.cluster)?.checked_add(at - from)?, len);
            }
            from = to;
        }
        None
    }

    fn file(&self, number: u64) -> Option<Vec<u8>> {
        mend(self.within(&self.mft, number.checked_mul(self.record)?, self.record)?, b"FILE")
    }
}

/// Puts back the last two bytes of each sector, which NTFS keeps elsewhere to notice torn writes.
fn mend(mut b: Vec<u8>, magic: &[u8]) -> Option<Vec<u8>> {
    if b.get(..4)? != magic {
        return None;
    }
    let (at, count) = (n(&b, 4, 2)? as usize, n(&b, 6, 2)? as usize);
    let mark = b.get(at..at + 2)?.to_vec();
    for i in 1..count {
        let (end, real) = (i * 512, b.get(at + i * 2..at + i * 2 + 2)?.to_vec());
        if b.get(end - 2..end)? != mark {
            return None;
        }
        b[end - 2..end].copy_from_slice(&real);
    }
    Some(b)
}

fn runs(mut b: &[u8]) -> Option<Vec<(u64, u64)>> {
    let (mut out, mut at) = (vec![], 0i64);
    while let Some(&head) = b.first().filter(|&&h| h != 0) {
        let (len, off) = ((head & 15) as usize, (head >> 4) as usize);
        // a run without a place is a hole: none of what is read here has one
        if len == 0 || len > 8 || off == 0 || off > 8 || out.len() > 4096 {
            return None;
        }
        let count = n(b, 1, len)?;
        let raw = n(b, 1 + len, off)?;
        let shift = 64 - 8 * off as u32;
        at = at.checked_add((raw << shift) as i64 >> shift)?;
        out.push((count, u64::try_from(at).ok()?));
        b = b.get(1 + len + off..)?;
    }
    Some(out)
}

/// The first attribute of this kind in a file record. The file table and the root folder of a volume keep theirs in the
/// record itself; one that doesn't isn't found here.
fn attribute(file: &[u8], kind: u32) -> Option<Attr> {
    let mut at = n(file, 20, 2)? as usize;
    loop {
        let (k, len) = (n(file, at, 4)? as u32, n(file, at + 4, 4)? as usize);
        if k == u32::MAX || len < 16 {
            return None;
        }
        let a = file.get(at..at.checked_add(len)?)?;
        if k == kind {
            return if a[8] == 0 {
                let (size, from) = (n(a, 16, 4)? as usize, n(a, 20, 2)? as usize);
                Some(Attr::Here(a.get(from..from.checked_add(size)?)?.to_vec()))
            } else {
                Some(Attr::There(n(a, 48, 8)?, runs(a.get(n(a, 32, 2)? as usize..)?)?))
            };
        }
        at += len;
    }
}

/// The names in a folder's index with their file numbers. `node`: from the index header on.
fn entries(node: &[u8], names: &mut Vec<(String, u64)>, below: &mut Vec<u64>) -> Option<()> {
    let mut at = n(node, 0, 4)? as usize;
    loop {
        let (len, flags) = (n(node, at + 8, 2)? as usize, n(node, at + 12, 4)?);
        if len < 16 {
            return None;
        }
        let e = node.get(at..at.checked_add(len)?)?;
        if flags & 1 != 0 {
            below.push(n(e, len.checked_sub(8)?, 8)?);
        }
        if flags & 2 != 0 {
            return Some(());
        }
        let count = n(e, 16 + 64, 1)? as usize;
        let name: Vec<u16> = e.get(16 + 66..16 + 66 + count * 2)?.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        names.push((String::from_utf16_lossy(&name).to_lowercase(), n(e, 0, 6)?));
        at += len;
    }
}

fn root_folder(v: &Volume) -> Option<Vec<(String, u64)>> {
    let file = v.file(5)?;
    let Attr::Here(root) = attribute(&file, INDEX_ROOT)? else { return None };
    if n(&root, 0, 4)? as u32 != FILE_NAME {
        return None;
    }
    let block = n(&root, 8, 4)?;
    if !(512..=65536).contains(&block) {
        return None;
    }
    let step = if v.cluster <= block { v.cluster } else { 512 };
    let (mut names, mut below) = (vec![], vec![]);
    entries(root.get(16..)?, &mut names, &mut below)?;
    let places = match attribute(&file, INDEX_ALLOCATION) {
        Some(Attr::There(_, r)) => r,
        _ => vec![],
    };
    let mut seen = 0;
    while let Some(at) = below.pop() {
        seen += 1;
        if seen > 2048 {
            return None;
        }
        let b = mend(v.within(&places, at.checked_mul(step)?, block)?, b"INDX")?;
        entries(b.get(24..)?, &mut names, &mut below)?;
    }
    Some(names)
}

fn asleep(v: &Volume, number: u64) -> Option<bool> {
    let head = match attribute(&v.file(number)?, DATA)? {
        Attr::Here(b) => b,
        Attr::There(size, _) if size < 4096 => return Some(false),
        Attr::There(_, r) => v.within(&r, 0, 512)?,
    };
    // after Windows has started again it writes something else here
    Some(head.get(..4).is_some_and(|m| m.eq_ignore_ascii_case(b"hibr")))
}

/// Looks into the NTFS volume that begins at `start` of `f` and is `size` bytes long.
pub fn look(f: &File, start: u64, size: u64) -> Look {
    look_far(f, start, size).0
}

/// Whether there is a Windows folder at the top; None when the look did not get that far.
pub fn windows_in(f: &File, start: u64, size: u64) -> Option<bool> {
    let (l, read) = look_far(f, start, size);
    read.then_some(l.windows)
}

/// The look, and whether the top folder was read.
fn look_far(f: &File, start: u64, size: u64) -> (Look, bool) {
    let volume = || -> Option<Volume> {
        let mut b = [0u8; 512];
        f.read_exact_at(&mut b, start).ok()?;
        let sector = n(&b, 11, 2)?;
        if !(512..=4096).contains(&sector) {
            return None;
        }
        let per = b[13] as u64;
        // more than 128 sectors in a cluster are written as a power of two, negative; so is the size of a record in bytes
        let cluster = sector.checked_mul(if per > 128 { 1u64.checked_shl(256 - per as u32)? } else { per })?;
        let r = b[64] as i8;
        let record = if r < 0 { 1u64.checked_shl(-(r as i32) as u32)? } else { cluster * r as u64 };
        if !(512..=2 << 20).contains(&cluster) || !(512..=65536).contains(&record) {
            return None;
        }
        let mut v = Volume { f, start, size, cluster, record, mft: vec![(record.div_ceil(cluster), n(&b, 48, 8)?)] };
        if let Attr::There(_, r) = attribute(&v.file(0)?, DATA)? {
            v.mft = r;
        }
        Some(v)
    };
    let Some(v) = volume() else { return (Look::default(), false) };
    let label = v.file(3).and_then(|f| match attribute(&f, VOLUME_NAME)? {
        Attr::Here(b) => Some(String::from_utf16_lossy(&b.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect::<Vec<_>>())),
        _ => None,
    });
    let root = root_folder(&v);
    let read = root.is_some();
    let names = root.unwrap_or_default();
    let number = |name: &str| names.iter().find(|(x, _)| x == name).map(|(_, i)| *i);
    (Look { label: label.unwrap_or_default().trim().to_string(), windows: number("windows").is_some(), asleep: number("hiberfil.sys").and_then(|i| asleep(&v, i)).unwrap_or(false) }, read)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A volume with nothing sensible in it, whatever its numbers say, gives nothing and doesn't stop the list.
    #[test]
    fn damaged_volumes_say_nothing() {
        let path = std::env::temp_dir().join(format!("anathema-ntfs-{}", std::process::id()));
        let mut seed = 7u64;
        for round in 0..300 {
            let mut b = vec![0u8; 256 * 1024];
            for x in b.iter_mut() {
                seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                *x = (seed >> 56) as u8;
            }
            if round % 2 == 0 {
                // a believable start, so that the look goes further in
                b[11..14].copy_from_slice(&[0, 2, 8]);
                b[48..56].copy_from_slice(&4u64.to_le_bytes());
                b[64] = 0xF6;
                b[4 * 4096..4 * 4096 + 8].copy_from_slice(&[b'F', b'I', b'L', b'E', 48, 0, 1, 0]);
                b[4 * 4096 + 20..4 * 4096 + 22].copy_from_slice(&56u16.to_le_bytes());
                b[4 * 4096 + 56..4 * 4096 + 64].copy_from_slice(&[0x80, 0, 0, 0, 72, 0, 0, 0]);
            }
            std::fs::write(&path, &b).unwrap();
            let l = look(&File::open(&path).unwrap(), 0, b.len() as u64);
            assert!(!l.windows && !l.asleep, "{l:?}");
        }
        std::fs::remove_file(path).unwrap();
    }

    /// A volume made by mkntfs and filled through ntfs-3g (`docs/partition-rules.md` says how): ANATHEMA_NTFS names it.
    #[test]
    fn a_real_volume_is_read() {
        let Some(path) = std::env::var_os("ANATHEMA_NTFS") else { return };
        let f = File::open(path).unwrap();
        let size = f.metadata().unwrap().len();
        assert_eq!(look(&f, 0, size), Look { label: "Büro".into(), windows: true, asleep: std::env::var_os("ANATHEMA_NTFS_ASLEEP").is_some() });
    }
}
