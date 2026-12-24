//! What a program's signature says, as far as an update needs it: its cdhashes (what the list of system programs holds)
//! and the two things a keychain item remembers a program by, the signing identifier and the designated requirement.

use sha2::{Digest, Sha256, Sha384, Sha512};
use std::io::{Read, Seek, SeekFrom};

const CPU_X86_64: u32 = 0x0100_0007;
const LC_CODE_SIGNATURE: u32 = 0x1d;
const CS_ADHOC: u32 = 2;
/// more than any load commands or signature we install
const PART_MAX: usize = 64 << 20;

pub type CdHash = [u8; 20];

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Signed {
    /// every CodeDirectory of every x86_64 slice, with its hash type
    pub hashes: Vec<(CdHash, u8)>,
    pub ident: String,
    /// the explicit designated requirement, as stored
    pub requirement: Option<Vec<u8>>,
    pub adhoc: bool,
    pub cms: bool,
    /// every page matches its hash (false when the pages were not looked at)
    pub verified: bool,
    pub slices: usize,
}

impl Signed {
    pub fn has(&self, h: &CdHash) -> bool {
        self.hashes.iter().any(|(x, _)| x == h)
    }
}

fn be32(b: &[u8], o: usize) -> Option<u32> {
    Some(u32::from_be_bytes(b.get(o..o.checked_add(4)?)?.try_into().ok()?))
}
fn le32(b: &[u8], o: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(o..o.checked_add(4)?)?.try_into().ok()?))
}

fn at<R: Read + Seek>(r: &mut R, off: u64, len: usize) -> Option<Vec<u8>> {
    if len > PART_MAX {
        return None;
    }
    r.seek(SeekFrom::Start(off)).ok()?;
    let mut b = vec![0u8; len];
    r.read_exact(&mut b).ok()?;
    Some(b)
}

fn digest(t: u8, d: &[u8]) -> Option<Vec<u8>> {
    Some(match t {
        1 => sha1::Sha1::digest(d).to_vec(),
        2 | 3 => Sha256::digest(d).to_vec(),
        4 => Sha384::digest(d).to_vec(),
        5 => Sha512::digest(d).to_vec(),
        _ => return None,
    })
}

/// Where the x86_64 slices start.
fn slices<R: Read + Seek>(r: &mut R) -> Option<Vec<u64>> {
    let head = at(r, 0, 8)?;
    if head[..4] == [0xcf, 0xfa, 0xed, 0xfe] {
        return Some(if le32(&head, 4)? == CPU_X86_64 { vec![0] } else { vec![] });
    }
    let wide = match be32(&head, 0)? {
        0xcafe_babe => false,
        0xcafe_babf => true,
        _ => return None,
    };
    let n = be32(&head, 4)? as usize;
    // a Java class file has the same first four bytes
    if n > 16 {
        return None;
    }
    let row = if wide { 32 } else { 20 };
    let t = at(r, 8, n * row)?;
    let mut out = Vec::new();
    for e in t.chunks(row) {
        if be32(e, 0)? == CPU_X86_64 {
            out.push(if wide { (be32(e, 8)? as u64) << 32 | be32(e, 12)? as u64 } else { be32(e, 8)? as u64 });
        }
    }
    Some(out)
}

/// None: not a Mach-O file with an x86_64 slice, or not signed in a way we can read. `pages`: check the pages too.
pub fn read<R: Read + Seek>(r: &mut R, pages: bool) -> Option<Signed> {
    let mut out = Signed { verified: pages, ..Default::default() };
    for base in slices(r)? {
        out.slices += 1;
        let head = at(r, base, 32)?;
        let cmds = at(r, base + 32, le32(&head, 20)? as usize)?;
        let (mut off, mut sig) = (0usize, None);
        for _ in 0..le32(&head, 16)? {
            let (cmd, size) = (le32(&cmds, off)?, le32(&cmds, off + 4)? as usize);
            if cmd == LC_CODE_SIGNATURE {
                sig = Some((le32(&cmds, off + 8)? as u64, le32(&cmds, off + 12)? as usize));
            }
            off = off.checked_add(size.max(8))?;
        }
        let (o, n) = sig?;
        let sb = at(r, base + o, n)?;
        if be32(&sb, 0)? != 0xfade_0cc0 {
            return None;
        }
        for i in 0..(be32(&sb, 8)? as usize).min(64) {
            let (slot, o) = (be32(&sb, 12 + 8 * i)?, be32(&sb, 16 + 8 * i)? as usize);
            let (magic, len) = (be32(&sb, o)?, be32(&sb, o.checked_add(4)?)? as usize);
            let blob = sb.get(o..o.checked_add(len)?)?;
            match (slot, magic) {
                (0 | 0x1000..=0x1004, 0xfade_0c02) => {
                    let kind = *blob.get(37)?;
                    let full = digest(kind, blob)?;
                    out.hashes.push((full[..20].try_into().ok()?, kind));
                    if out.ident.is_empty() {
                        let id = blob.get(be32(blob, 20)? as usize..)?;
                        out.ident = String::from_utf8(id[..id.iter().position(|c| *c == 0)?].to_vec()).ok()?;
                    }
                    out.adhoc |= be32(blob, 12)? & CS_ADHOC != 0;
                    if pages && !pages_match(r, base, o_limit(blob)?, blob) {
                        out.verified = false;
                    }
                }
                (2, 0xfade_0c01) if out.requirement.is_none() => {
                    for k in 0..(be32(blob, 8)? as usize).min(16) {
                        if be32(blob, 12 + 8 * k)? == 3 {
                            let at = be32(blob, 16 + 8 * k)? as usize;
                            let len = be32(blob, at.checked_add(4)?)? as usize;
                            out.requirement = Some(blob.get(at..at.checked_add(len)?)?.to_vec());
                        }
                    }
                }
                (0x10000, 0xfade_0b01) if len > 8 => out.cms = true,
                _ => {}
            }
        }
    }
    (!out.hashes.is_empty()).then_some(out)
}

fn o_limit(cd: &[u8]) -> Option<usize> {
    // codeLimit64 is for files past 4 GiB, which no system program is
    if be32(cd, 8)? >= 0x20300 && cd.get(56..64)?.iter().any(|x| *x != 0) {
        return None;
    }
    Some(be32(cd, 32)? as usize)
}

fn pages_match<R: Read + Seek>(r: &mut R, base: u64, limit: usize, cd: &[u8]) -> bool {
    let check = |r: &mut R| -> Option<()> {
        let (hashes, count) = (be32(cd, 16)? as usize, be32(cd, 28)? as usize);
        let (size, kind, shift) = (*cd.get(36)? as usize, *cd.get(37)?, *cd.get(39)?);
        if !(12..=20).contains(&shift) || limit.div_ceil(1 << shift) != count || size == 0 {
            return None;
        }
        for i in 0..count {
            let start = i << shift;
            let page = at(r, base + start as u64, (1usize << shift).min(limit - start))?;
            let at = hashes.checked_add(i * size)?;
            if digest(kind, &page)?.get(..size)? != cd.get(at..at.checked_add(size)?)? {
                return None;
            }
        }
        Some(())
    };
    check(r).is_some()
}
