//! Just enough Mach-O parsing to classify a file and follow its bundle-local dylibs.
//! Reads only headers and load commands, never the whole file.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;

const MH_MAGIC_64: u32 = 0xfeed_facf;
const FAT_MAGIC: u32 = 0xcafe_babe;
const FAT_MAGIC_64: u32 = 0xcafe_babf;
const CPU_X86_64: u32 = 0x0100_0007;
const CPU_ARM64: u32 = 0x0100_000c;
/// Java class files share FAT_MAGIC; their version field reads as 45 or more here.
const MAX_FAT_ARCHS: u32 = 30;
const MAX_CMDS_SIZE: u32 = 4 << 20;

const LC_LOAD_DYLIB: u32 = 0xc;
const LC_LOAD_WEAK_DYLIB: u32 = 0x8000_0018;
const LC_REEXPORT_DYLIB: u32 = 0x8000_001f;
const LC_LOAD_UPWARD_DYLIB: u32 = 0x8000_0023;
const LC_RPATH: u32 = 0x8000_001c;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// has arm64 (or arm64e) and no x86_64 slice: needs translating
    Arm64Only,
    /// has an x86_64 slice: runs natively, leave alone
    HasX86,
    /// not a 64-bit Mach-O we care about
    Other,
}

#[derive(Debug, Default)]
pub struct Info {
    pub dylibs: Vec<String>,
    pub rpaths: Vec<String>,
}

#[derive(Debug)]
pub struct MachO {
    pub kind: Kind,
    /// filled for Arm64Only files, from the arm64 slice
    pub info: Info,
}

fn be32(b: &[u8], o: usize) -> u32 {
    u32::from_be_bytes(b[o..o + 4].try_into().unwrap())
}
fn be64(b: &[u8], o: usize) -> u64 {
    u64::from_be_bytes(b[o..o + 8].try_into().unwrap())
}
fn le32(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes(b[o..o + 4].try_into().unwrap())
}

fn other() -> MachO {
    MachO { kind: Kind::Other, info: Info::default() }
}

/// Reads exactly `buf.len()` bytes at `off`; false when the file is too short.
fn read_at<R: Read + Seek>(r: &mut R, off: u64, buf: &mut [u8]) -> io::Result<bool> {
    r.seek(SeekFrom::Start(off))?;
    match r.read_exact(buf) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => Ok(false),
        Err(e) => Err(e),
    }
}

pub fn parse<R: Read + Seek>(r: &mut R) -> io::Result<MachO> {
    let mut head = [0u8; 8];
    if !read_at(r, 0, &mut head)? {
        return Ok(other());
    }
    if le32(&head, 0) == MH_MAGIC_64 {
        return Ok(match le32(&head, 4) {
            CPU_X86_64 => MachO { kind: Kind::HasX86, info: Info::default() },
            CPU_ARM64 => MachO { kind: Kind::Arm64Only, info: load_commands(r, 0)? },
            _ => other(),
        });
    }
    let magic = be32(&head, 0);
    let count = be32(&head, 4);
    if (magic != FAT_MAGIC && magic != FAT_MAGIC_64) || count == 0 || count > MAX_FAT_ARCHS {
        return Ok(other());
    }
    let wide = magic == FAT_MAGIC_64;
    let size = if wide { 32 } else { 20 };
    let mut table = vec![0u8; size * count as usize];
    if !read_at(r, 8, &mut table)? {
        return Ok(other());
    }
    let mut arm = None;
    for a in table.chunks_exact(size) {
        match be32(a, 0) {
            CPU_X86_64 => return Ok(MachO { kind: Kind::HasX86, info: Info::default() }),
            CPU_ARM64 => arm = arm.or(Some(if wide { be64(a, 8) } else { be32(a, 8) as u64 })),
            _ => {}
        }
    }
    match arm {
        // a fat static library holds ar archives, not Mach-Os: nothing to translate
        Some(off) => {
            let mut m = [0u8; 4];
            if !read_at(r, off, &mut m)? || le32(&m, 0) != MH_MAGIC_64 {
                return Ok(other());
            }
            Ok(MachO { kind: Kind::Arm64Only, info: load_commands(r, off)? })
        }
        None => Ok(other()),
    }
}

fn load_commands<R: Read + Seek>(r: &mut R, base: u64) -> io::Result<Info> {
    let mut info = Info::default();
    let mut h = [0u8; 32];
    if !read_at(r, base, &mut h)? {
        return Ok(info);
    }
    let (ncmds, size) = (le32(&h, 16), le32(&h, 20));
    if size > MAX_CMDS_SIZE {
        return Ok(info);
    }
    let mut cmds = vec![0u8; size as usize];
    if !read_at(r, base + 32, &mut cmds)? {
        return Ok(info);
    }
    let mut o = 0usize;
    for _ in 0..ncmds {
        if o + 8 > cmds.len() {
            break;
        }
        let (cmd, len) = (le32(&cmds, o), le32(&cmds, o + 4) as usize);
        if len < 8 || len > cmds.len() - o {
            break;
        }
        let dylib = matches!(cmd, LC_LOAD_DYLIB | LC_LOAD_WEAK_DYLIB | LC_REEXPORT_DYLIB | LC_LOAD_UPWARD_DYLIB);
        if (dylib || cmd == LC_RPATH) && len >= 12 {
            let at = le32(&cmds, o + 8) as usize;
            if at < len {
                let s = &cmds[o + at..o + len];
                let s = String::from_utf8_lossy(s.split(|&c| c == 0).next().unwrap_or(&[])).into_owned();
                if dylib {
                    info.dylibs.push(s);
                } else {
                    info.rpaths.push(s);
                }
            }
        }
        o += len;
    }
    Ok(info)
}

pub fn read(path: &Path) -> io::Result<MachO> {
    parse(&mut File::open(path)?)
}
