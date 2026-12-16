//! The firmware's own variables: small numbers that its AML keeps in memory the firmware has reserved (Intel's
//! reference code calls it GNVS). They decide which devices the tables report and with what settings, and no operating
//! system lets anybody read them. With them, a PC's ACPI tables can be run elsewhere and give the same answers.
//!
//! What else is in that memory is not ours to keep: makers have buffers there for texts and commands (serial numbers,
//! setup passwords, keys). So there is never a copy of the memory, only a list of the number fields the tables name, none
//! from a region that has a buffer in it, and of the others only what does not look like such a thing: see `hidden`.

use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

/// A memory region at an address that is a constant in the tables
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Region {
    pub name: [u8; 4],
    pub base: u64,
    pub len: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Field {
    pub region: [u8; 4],
    pub name: [u8; 4],
    pub bit: u64,
    pub bits: u64,
}

/// Longest region looked at
pub const REGION_MAX: u64 = 0x2_0000;

fn name_seg(b: &[u8], p: usize) -> Option<[u8; 4]> {
    let s: [u8; 4] = b.get(p..p + 4)?.try_into().ok()?;
    let lead = s[0].is_ascii_uppercase() || s[0] == b'_';
    (lead && s[1..].iter().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || *c == b'_')).then_some(s)
}

/// Last segment of the NameString at `p` and the offset after it
fn name_string(b: &[u8], mut p: usize) -> Option<([u8; 4], usize)> {
    while matches!(b.get(p), Some(0x5c | 0x5e)) {
        p += 1;
    }
    let (first, count) = match *b.get(p)? {
        0x2e => (p + 1, 2),
        0x2f => (p + 2, *b.get(p + 1)? as usize),
        _ => (p, 1),
    };
    let mut last = None;
    for i in 0..count {
        last = Some(name_seg(b, first + 4 * i)?);
    }
    Some((last?, first + 4 * count))
}

fn pkg_len(b: &[u8], p: usize) -> Option<(u64, usize)> {
    let b0 = *b.get(p)? as u64;
    let extra = (b0 >> 6) as usize;
    let mut len = if extra == 0 { b0 & 0x3f } else { b0 & 0xf };
    for i in 0..extra {
        len |= (*b.get(p + 1 + i)? as u64) << (4 + 8 * i);
    }
    Some((len, p + 1 + extra))
}

fn int(b: &[u8], p: usize) -> Option<(u64, usize)> {
    let le = |n: usize| b.get(p + 1..p + 1 + n).map(|s| (s.iter().rev().fold(0u64, |a, &x| a << 8 | x as u64), p + 1 + n));
    match *b.get(p)? {
        0x00 => Some((0, p + 1)),
        0x01 => Some((1, p + 1)),
        0x0a => le(1),
        0x0b => le(2),
        0x0c => le(4),
        0x0e => le(8),
        _ => None,
    }
}

/// The regions in system memory whose address and length are numbers, or names of numbers, in `tables` (whole tables)
pub fn regions(tables: &[&[u8]]) -> Vec<Region> {
    let named = |n: &[u8; 4]| {
        tables.iter().find_map(|t| {
            let at = t.windows(5).position(|w| w[0] == 0x08 && &w[1..] == n)?;
            int(t, at + 5).map(|v| v.0)
        })
    };
    let value = |t: &[u8], p: usize| {
        int(t, p).or_else(|| name_string(t, p).and_then(|(n, next)| named(&n).map(|v| (v, next))))
    };
    let mut out: Vec<Region> = Vec::new();
    for t in tables {
        for at in 36..t.len().saturating_sub(8) {
            if t[at..at + 2] != [0x5b, 0x80] {
                continue;
            }
            let Some((name, p)) = name_string(t, at + 2) else { continue };
            if t.get(p) != Some(&0) {
                continue;
            }
            let Some((base, p)) = value(t, p + 1) else { continue };
            let Some((len, _)) = value(t, p) else { continue };
            if len != 0 && len <= REGION_MAX && base != 0 && !out.iter().any(|r| r.name == name) {
                out.push(Region { name, base, len });
            }
        }
    }
    out
}

/// The fields of `regions`, in the order of the tables
pub fn fields(tables: &[&[u8]], regions: &[Region]) -> Vec<Field> {
    let mut out = Vec::new();
    for t in tables {
        for at in 36..t.len().saturating_sub(8) {
            if t[at..at + 2] != [0x5b, 0x81] {
                continue;
            }
            let Some((len, p)) = pkg_len(t, at + 2) else { continue };
            let end = at + 2 + len as usize;
            let Some((region, flags)) = name_string(t, p) else { continue };
            let Some(r) = regions.iter().find(|r| r.name == region) else { continue };
            if end > t.len() || flags + 1 > end {
                continue;
            }
            let (mut p, mut bit) = (flags + 1, 0u64);
            while p < end {
                match t[p] {
                    0x00 => {
                        let Some((n, next)) = pkg_len(t, p + 1) else { break };
                        bit += n;
                        p = next;
                    }
                    0x01 => p += 3,
                    0x03 => p += 4,
                    _ => {
                        let Some(name) = name_seg(t, p) else { break };
                        let Some((bits, next)) = pkg_len(t, p + 4) else { break };
                        if bit + bits <= r.len * 8 && bits != 0 {
                            out.push(Field { region, name, bit, bits });
                        }
                        bit += bits;
                        p = next;
                    }
                }
            }
        }
    }
    out
}

/// The bytes of `mem` that are text (four or more printable characters in a row, or that many with a zero after each)
/// or one of `secrets`
fn private(mem: &[u8], secrets: &[Vec<u8>]) -> Vec<bool> {
    let printable = |c: u8| (0x20..0x7f).contains(&c);
    let mut out = vec![false; mem.len()];
    for step in [1usize, 2] {
        for first in 0..step {
            let mut run = 0;
            let mut i = first;
            while i < mem.len() {
                let good = printable(mem[i]) && (step == 1 || mem.get(i + 1) == Some(&0));
                run = if good { run + 1 } else { 0 };
                if run >= 4 {
                    let from = i - (run - 1) * step;
                    out[from..(i + step).min(mem.len())].fill(true);
                }
                i += step;
            }
        }
    }
    for s in secrets.iter().filter(|s| s.len() >= 4) {
        let backwards: Vec<u8> = s.iter().rev().copied().collect();
        for want in [&s[..], &backwards[..]] {
            for at in 0..(mem.len() + 1).saturating_sub(want.len()) {
                if mem[at..at + want.len()].eq_ignore_ascii_case(want) {
                    out[at..at + want.len()].fill(true);
                }
            }
        }
    }
    out
}

/// Why a field's value is not written down, if so
fn hidden(f: &Field, value: u64, private: bool) -> Option<&'static str> {
    const NAMES: [&[u8]; 8] = [b"PWD", b"PSW", b"PASW", b"KEY", b"KSV", b"MAC", b"UUID", b"SERN"];
    if private {
        return Some("text, or this PC's serial number, UUID or network address");
    }
    if NAMES.iter().any(|n| f.name.starts_with(n)) {
        return Some("its name");
    }
    // an address or a size is a whole number of pages; a network address or a key is not
    match value {
        v if f.bits > 32 && v & 0xfff != 0 && v > u32::MAX as u64 => Some("a wide number that is no address"),
        _ => None,
    }
}

/// The list of variables. `may_read` says whether a range is memory that can be read without side effects; `read`
/// fills the buffer from an address. `secrets` are this PC's identifiers, as bytes; `unknown` is the number of network
/// cards whose address is not among them.
pub fn list(
    tables: &[&[u8]],
    may_read: &dyn Fn(u64, u64) -> bool,
    read: &mut dyn FnMut(u64, &mut [u8]),
    secrets: &[Vec<u8>],
    unknown: usize,
) -> String {
    let text = |n: &[u8]| String::from_utf8_lossy(n).into_owned();
    let regions = regions(tables);
    let fields = fields(tables, &regions);
    let mut out = String::from(
        "# firmware variables 1: numbers the ACPI tables of this PC keep in reserved memory\n\
         # region NAME ADDRESS LENGTH, then NAME BIT BITS VALUE of its fields; fields that are not listed are zero\n",
    );
    if unknown != 0 {
        out.push_str(&format!(
            "# CAUTION: the address of {} network card(s) could not be found out, so it was not looked for below\n",
            unknown
        ));
    }
    for r in &regions {
        let mine: Vec<&Field> = fields.iter().filter(|f| f.region == r.name).collect();
        if mine.is_empty() {
            continue;
        }
        if !may_read(r.base, r.len) {
            out.push_str(&format!("# region {} {:#x} {:#x} not read: not reserved RAM\n", text(&r.name), r.base, r.len));
            continue;
        }
        // a region with a buffer is how the AML and the maker's programs hand each other texts and commands; the numbers
        // next to the buffer are lengths, or the next piece of it
        if let Some(b) = mine.iter().find(|f| f.bits > 64) {
            out.push_str(&format!("# region {} {:#x} {:#x} not read: {} is a buffer\n", text(&r.name), r.base, r.len, text(&b.name)));
            continue;
        }
        out.push_str(&format!("region {} {:#x} {:#x}\n", text(&r.name), r.base, r.len));
        let mut mem = vec![0u8; r.len as usize];
        read(r.base, &mut mem);
        let private = private(&mem, secrets);
        for f in mine {
            let (from, to) = ((f.bit / 8) as usize, (f.bit + f.bits).div_ceil(8) as usize);
            if mem[from..to].iter().all(|&b| b == 0) {
                continue;
            }
            let v = mem[from..to].iter().rev().fold(0u128, |a, &b| a << 8 | b as u128) >> (f.bit % 8);
            let value = (v & ((1u128 << f.bits) - 1)) as u64;
            if value == 0 {
                continue;
            }
            let line = match hidden(f, value, private[from..to].iter().any(|&p| p)) {
                Some(why) => format!("# {} {} {} not kept: {}\n", text(&f.name), f.bit, f.bits, why),
                None => format!("{} {} {} {:#x}\n", text(&f.name), f.bit, f.bits, value),
            };
            out.push_str(&line);
        }
    }
    out
}

/// The network address in a PCI function's Device Serial Number capability (PCI Express extended capability 3), where
/// network cards have it as EUI-64. `config` is the whole configuration space.
pub fn network_address(config: &[u8]) -> Option<Vec<u8>> {
    let rd = |o: usize| config.get(o..o + 4).map(|b| u32::from_le_bytes(b.try_into().unwrap()));
    let mut at = 0x100;
    for _ in 0..64 {
        let h = rd(at)?;
        if h == 0 || h == u32::MAX {
            return None;
        }
        if h & 0xffff == 3 {
            let s: Vec<u8> = config.get(at + 4..at + 12)?.iter().rev().copied().collect();
            let filler = s[3..5] == [0xff, 0xff] || s[3..5] == [0xff, 0xfe];
            return (filler && s[..3] != [0, 0, 0]).then(|| [&s[..3], &s[5..]].concat());
        }
        at = (h >> 20) as usize;
        if at < 0x100 {
            return None;
        }
    }
    None
}

/// This PC's identifiers in an SMBIOS table (the structures, without the entry point): serial numbers and asset tags
/// of system, board and chassis, and the system UUID
pub fn smbios_identifiers(table: &[u8]) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    let mut at = 0;
    while let (Some(&kind), Some(&len)) = (table.get(at), table.get(at + 1)) {
        let len = len as usize;
        let Some(end) = (len >= 4).then(|| table.get(at + len..)).flatten().and_then(|s| s.windows(2).position(|w| w == [0, 0])) else { break };
        let strings = &table[at + len..at + len + end];
        let offsets: &[usize] = match kind {
            1 => &[7, 0x19],
            2 | 3 => &[7, 8],
            _ => &[],
        };
        for &o in offsets.iter().filter(|&&o| o < len) {
            let n = table[at + o] as usize;
            if let Some(s) = n.checked_sub(1).and_then(|n| strings.split(|&b| b == 0).nth(n)) {
                out.push(s.to_vec());
            }
        }
        if kind == 1 && len >= 0x18 {
            out.push(table[at + 8..at + 24].to_vec());
        }
        if kind == 127 {
            break;
        }
        at += len + end + 2;
    }
    // "Default string" and a UUID of zeros identify nobody, and zeros are everywhere
    out.retain(|s| s.len() >= 4 && s.iter().any(|&b| b != s[0]));
    out
}
