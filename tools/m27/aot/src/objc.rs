//! Objective-C metadata of the input image: the method lists of its classes, metaclasses and
//! categories give each method IMP's type encoding. x86 code (objc_msgSend in libobjc, AppKit
//! calling an override) enters those IMPs with the SysV convention; where the encoding has
//! structs or many arguments the plain register mapping is wrong, so those entries are
//! marshalled by signature instead.

use crate::macho::{cstr, Macho};
use std::collections::BTreeMap;

fn sects<'a>(m: &'a Macho, name: &'a str) -> impl Iterator<Item = &'a crate::macho::Sect> + 'a {
    m.segs.iter().flat_map(|s| s.sects.iter()).filter(move |s| s.name == name)
}

fn types_at(m: &Macho, a: u64) -> Option<String> {
    let o = m.off_of(a)?;
    let s = cstr(&m.data, o);
    if s.is_empty() { None } else { Some(s) }
}

fn method_list(m: &Macho, ml: u64, out: &mut BTreeMap<u64, String>) {
    if ml == 0 {
        return;
    }
    let (Some(flags), Some(count)) = (m.r32(ml), m.r32(ml + 4)) else { return };
    let entsize = (flags & 0xfffc) as u64;
    let relative = flags & 0x8000_0000 != 0;
    if count > 100_000 || entsize == 0 {
        return;
    }
    for i in 0..count as u64 {
        let e = ml + 8 + i * entsize;
        let (types, imp) = if relative {
            let rel = |f: u64| m.r32(f).map(|v| (f as i64 + v as i32 as i64) as u64);
            (rel(e + 4), rel(e + 8))
        } else {
            (m.ptr_at(e + 8), m.ptr_at(e + 16))
        };
        if let (Some(t), Some(imp)) = (types, imp) {
            if imp == 0 {
                continue;
            }
            if let Some(enc) = types_at(m, t) {
                out.insert(imp, enc);
            }
        }
    }
}

fn class(m: &Macho, cls: u64, out: &mut BTreeMap<u64, String>) {
    let Some(data) = m.ptr_at(cls + 32) else { return };
    let ro = data & !7;
    if let Some(ml) = m.ptr_at(ro + 32) {
        method_list(m, ml, out);
    }
}

/// IMP address -> method type encoding, for every method defined in the image.
pub fn method_types(m: &Macho) -> BTreeMap<u64, String> {
    let mut out = BTreeMap::new();
    for s in sects(m, "__objc_classlist").chain(sects(m, "__objc_nlclslist")) {
        for k in 0..s.size / 8 {
            let Some(c) = m.ptr_at(s.addr + 8 * k) else { continue };
            class(m, c, &mut out);
            if let Some(meta) = m.ptr_at(c) {
                class(m, meta, &mut out);
            }
        }
    }
    for s in sects(m, "__objc_catlist").chain(sects(m, "__objc_nlcatlist")) {
        for k in 0..s.size / 8 {
            let Some(cat) = m.ptr_at(s.addr + 8 * k) else { continue };
            for off in [16, 24] {
                if let Some(ml) = m.ptr_at(cat + off) {
                    method_list(m, ml, &mut out);
                }
            }
        }
    }
    out
}

/// Does entering a function of this encoding from SysV need signature-driven marshalling?
/// Structs/unions anywhere, long double, or more arguments than both ABIs keep in registers.
pub fn needs_typed(enc: &str) -> bool {
    if enc.contains('{') || enc.contains('(') || enc.contains('D') {
        return true;
    }
    // count arguments: each type starts after the previous one's frame offset digits
    let mut n = 0;
    let b = enc.as_bytes();
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        if c.is_ascii_digit() {
            while i < b.len() && b[i].is_ascii_digit() {
                i += 1;
            }
            n += 1;
            continue;
        }
        if c == b'"' {
            i += 1;
            while i < b.len() && b[i] != b'"' {
                i += 1;
            }
        }
        i += 1;
    }
    // n counts the return's total size plus one offset per argument (self and _cmd included)
    n > 1 + 6
}
