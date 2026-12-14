//! Kext linker: clang's x86_64 Mach-O objects (`-mkernel -fapple-kext`) in, one `MH_KEXT_BUNDLE` out.
//!
//! This is the part of `ld64 -kext` that our kexts need, so they build without a Mac (LLVM's ld64.lld has no
//! `-kext`). Everything inside the kext is resolved here. What is left for kcbuild.py / `link.rs` is exactly
//! the three relocation forms they apply: external UNSIGNED 64 (pointers and GOT slots naming a kernel or kext
//! symbol), external BRANCH (calls into the kernel or another kext) and local UNSIGNED 64 (rebases). The
//! layout follows Apple's kexts: one image from address 0 (header included), 4 KiB pages, `__TEXT`, `__DATA`
//! (with a `__got`), optional `__DATA_CONST`, then `__LINKEDIT` with the relocations and the symbol table.
//! Unwind sections (`__compact_unwind`, `__eh_frame`) and debug sections are dropped, as in Apple's kexts.
//! Like ld64 it also merges identical C strings across objects, turns a GOT load of a symbol defined in the kext into
//! a `lea` (no slot), and keeps the local symbols (named in panic backtraces with keepsyms=1).

use anyhow::{bail, Context, Result};
use std::collections::{BTreeMap, HashMap};

const MH_MAGIC_64: u32 = 0xfeed_facf;
const MH_OBJECT: u32 = 1;
const MH_KEXT_BUNDLE: u32 = 0xb;
const CPU_X86_64: u32 = 0x0100_0007;
const CPU_SUBTYPE_ALL: u32 = 3;
const LC_SEGMENT_64: u32 = 0x19;
const LC_SYMTAB: u32 = 0x2;
const LC_DYSYMTAB: u32 = 0xb;
const LC_UUID: u32 = 0x1b;
/// what Apple's kexts carry: MH_NOUNDEFS | MH_DYLDLINK | MH_TWOLEVEL
const MH_FLAGS: u32 = 0x85;
const PAGE: u64 = 0x1000;

const N_STAB: u8 = 0xe0;
const N_PEXT: u8 = 0x10;
const N_TYPE: u8 = 0x0e;
const N_EXT: u8 = 0x01;
const N_UNDF: u8 = 0x0;
const N_ABS: u8 = 0x2;
const N_SECT: u8 = 0xe;
const N_WEAK_DEF: u16 = 0x80;

const SECTION_TYPE: u32 = 0xff;
const S_ZEROFILL: u32 = 0x1;
const S_CSTRING_LITERALS: u32 = 0x2;
const S_GB_ZEROFILL: u32 = 0xc;
const S_THREAD_LOCAL_ZEROFILL: u32 = 0x12;
const S_ATTR_DEBUG: u32 = 0x0200_0000;
const S_ATTR_PURE_INSTRUCTIONS: u32 = 0x8000_0000;
const S_ATTR_SOME_INSTRUCTIONS: u32 = 0x0000_0400;
const SG_READ_ONLY: u32 = 0x10;

const R_UNSIGNED: u8 = 0;
const R_SIGNED: u8 = 1;
const R_BRANCH: u8 = 2;
const R_GOT_LOAD: u8 = 3;
const R_GOT: u8 = 4;
const R_SUBTRACTOR: u8 = 5;
const R_SIGNED_1: u8 = 6;
const R_SIGNED_2: u8 = 7;
const R_SIGNED_4: u8 = 8;

/// sections Apple's kexts do not carry: unwind info (the kernel does not unwind kexts) and debug info
const DROPPED: &[(&str, &str)] = &[("__LD", "__compact_unwind"), ("__TEXT", "__eh_frame")];
const SEGMENT_ORDER: &[&str] = &["__TEXT", "__DATA", "__DATA_CONST"];
/// ld64's order inside a segment; sections not listed follow in the order the objects name them
const TEXT_ORDER: &[&str] = &["__text", "__const", "__cstring"];
const DATA_ORDER: &[&str] = &["__mod_init_func", "__mod_term_func", "__const", "__data"];

fn u16le(d: &[u8], o: usize) -> Result<u16> {
    Ok(u16::from_le_bytes(d.get(o..o + 2).context("truncated")?.try_into()?))
}
fn u32le(d: &[u8], o: usize) -> Result<u32> {
    Ok(u32::from_le_bytes(d.get(o..o + 4).context("truncated")?.try_into()?))
}
fn u64le(d: &[u8], o: usize) -> Result<u64> {
    Ok(u64::from_le_bytes(d.get(o..o + 8).context("truncated")?.try_into()?))
}
fn name16(d: &[u8], o: usize) -> Result<String> {
    let b = d.get(o..o + 16).context("truncated")?;
    let n = b.iter().position(|&c| c == 0).unwrap_or(16);
    Ok(String::from_utf8_lossy(&b[..n]).into_owned())
}
fn align(v: u64, a: u64) -> u64 {
    (v + a - 1) & !(a - 1)
}
fn is_zerofill(flags: u32) -> bool {
    matches!(flags & SECTION_TYPE, S_ZEROFILL | S_GB_ZEROFILL | S_THREAD_LOCAL_ZEROFILL)
}

struct InSect {
    seg: String,
    name: String,
    addr: u64,
    size: u64,
    offset: u32,
    align: u32,
    reloff: u32,
    nreloc: u32,
    flags: u32,
}

struct InSym {
    name: String,
    n_type: u8,
    n_sect: u8,
    n_desc: u16,
    value: u64,
}

struct Obj {
    path: String,
    data: Vec<u8>,
    sects: Vec<InSect>,
    syms: Vec<InSym>,
}

impl Obj {
    fn parse(path: &str, data: Vec<u8>) -> Result<Obj> {
        if u32le(&data, 0)? != MH_MAGIC_64 || u32le(&data, 4)? != CPU_X86_64 {
            bail!("{path}: not an x86_64 Mach-O");
        }
        if u32le(&data, 12)? != MH_OBJECT {
            bail!("{path}: not an object file (MH_OBJECT)");
        }
        let ncmds = u32le(&data, 16)?;
        let (mut sects, mut syms) = (Vec::new(), Vec::new());
        let mut off = 32usize;
        for _ in 0..ncmds {
            let (cmd, size) = (u32le(&data, off)?, u32le(&data, off + 4)? as usize);
            if cmd == LC_SEGMENT_64 {
                let mut so = off + 72;
                for _ in 0..u32le(&data, off + 64)? {
                    sects.push(InSect {
                        name: name16(&data, so)?,
                        seg: name16(&data, so + 16)?,
                        addr: u64le(&data, so + 32)?,
                        size: u64le(&data, so + 40)?,
                        offset: u32le(&data, so + 48)?,
                        align: u32le(&data, so + 52)?,
                        reloff: u32le(&data, so + 56)?,
                        nreloc: u32le(&data, so + 60)?,
                        flags: u32le(&data, so + 64)?,
                    });
                    so += 80;
                }
            } else if cmd == LC_SYMTAB {
                let (symoff, nsyms, stroff) = (u32le(&data, off + 8)? as usize, u32le(&data, off + 12)?, u32le(&data, off + 16)? as usize);
                for i in 0..nsyms as usize {
                    let o = symoff + 16 * i;
                    let strx = u32le(&data, o)? as usize;
                    let s = data.get(stroff + strx..).context("symbol name out of range")?;
                    let n = s.iter().position(|&c| c == 0).unwrap_or(s.len());
                    syms.push(InSym {
                        name: String::from_utf8_lossy(&s[..n]).into_owned(),
                        n_type: data[o + 4],
                        n_sect: data[o + 5],
                        n_desc: u16le(&data, o + 6)?,
                        value: u64le(&data, o + 8)?,
                    });
                }
            }
            if size < 8 {
                bail!("{path}: bad load command size");
            }
            off += size;
        }
        Ok(Obj { path: path.to_string(), data, sects, syms })
    }

    fn kept(&self, i: usize) -> bool {
        let s = &self.sects[i];
        s.flags & S_ATTR_DEBUG == 0 && s.seg != "__DWARF" && !DROPPED.contains(&(s.seg.as_str(), s.name.as_str()))
    }
}

/// a symbol as a relocation names it: a global by name, or one object's local symbol
#[derive(Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
enum SymRef {
    Global(String),
    Local(usize, usize),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Target {
    /// address inside the kext image
    Here(u64),
    /// an absolute value (N_ABS), not moved with the kext
    Abs(u64),
    /// an import: index into the output's undefined symbols
    Import(usize),
}

struct OutSect {
    seg: String,
    name: String,
    align: u32,
    flags: u32,
    addr: u64,
    size: u64,
    /// (object, section index, offset inside this output section)
    parts: Vec<(usize, usize, u64)>,
}

/// What the linker made, for `--map` and for tests.
pub struct Report {
    pub exports: Vec<(String, u64)>,
    pub imports: Vec<String>,
    pub got_slots: usize,
    pub ext_relocs: usize,
    pub local_relocs: usize,
    /// lea of an imported symbol rewritten to a load from its GOT slot
    pub lea_to_got: usize,
    /// GOT loads of symbols defined in the kext rewritten to lea (no slot)
    pub got_relaxed: usize,
    /// local symbols in the symbol table (statics, private externs)
    pub locals: usize,
    /// duplicate C strings merged away
    pub strings_merged: usize,
}

struct Global {
    obj: usize,
    sym: usize,
    weak: bool,
}

pub fn link_files(paths: &[String]) -> Result<(Vec<u8>, Report)> {
    let mut objs = Vec::new();
    for p in paths {
        let d = std::fs::read(p).with_context(|| format!("reading {p}"))?;
        objs.push(Obj::parse(p, d)?);
    }
    link(objs)
}

pub fn link_objects(inputs: Vec<(String, Vec<u8>)>) -> Result<(Vec<u8>, Report)> {
    let mut objs = Vec::new();
    for (p, d) in inputs {
        objs.push(Obj::parse(&p, d)?);
    }
    link(objs)
}

fn link(objs: Vec<Obj>) -> Result<(Vec<u8>, Report)> {
    // ---- globals: strong beats weak (C++ inline functions and vtables come weak from every object), two strong
    // definitions are an error. Tentative definitions (commons) are kept apart.
    let mut globals: HashMap<String, Global> = HashMap::new();
    let mut commons: BTreeMap<String, (u64, u64)> = BTreeMap::new();
    for (oi, o) in objs.iter().enumerate() {
        for (si, s) in o.syms.iter().enumerate() {
            if s.n_type & N_STAB != 0 || s.n_type & N_EXT == 0 {
                continue;
            }
            match s.n_type & N_TYPE {
                N_SECT | N_ABS => {
                    if s.n_type & N_TYPE == N_SECT && !o.kept(s.n_sect as usize - 1) {
                        continue;
                    }
                    let weak = s.n_desc & N_WEAK_DEF != 0;
                    match globals.get(&s.name) {
                        Some(g) if !g.weak && !weak => {
                            bail!("duplicate symbol {} in {} and {}", s.name, objs[g.obj].path, o.path)
                        }
                        Some(g) if !g.weak || weak => {}
                        _ => {
                            globals.insert(s.name.clone(), Global { obj: oi, sym: si, weak });
                        }
                    }
                }
                N_UNDF if s.value != 0 => {
                    let al = 1u64 << ((s.n_desc >> 8) & 0xf).max(if s.value >= 8 { 3 } else { 0 });
                    let e = commons.entry(s.name.clone()).or_insert((0, 1));
                    *e = (e.0.max(s.value), e.1.max(al));
                }
                N_UNDF => {}
                t => bail!("{}: symbol {} has unsupported type {t:#x}", o.path, s.name),
            }
        }
    }
    commons.retain(|n, _| !globals.contains_key(n));

    // ---- symbol and target lookup (addresses are filled in after layout)
    let symref = |oi: usize, si: usize| -> SymRef {
        let s = &objs[oi].syms[si];
        if s.n_type & N_EXT != 0 {
            SymRef::Global(s.name.clone())
        } else {
            SymRef::Local(oi, si)
        }
    };
    let is_import = |r: &SymRef| -> bool {
        match r {
            SymRef::Global(n) => !globals.contains_key(n) && !commons.contains_key(n),
            SymRef::Local(..) => false,
        }
    };
    // defined in a section of the kext (so it moves with it): not an import, not N_ABS
    let in_kext = |r: &SymRef| -> bool {
        match r {
            SymRef::Global(n) => commons.contains_key(n) || globals.get(n).is_some_and(|g| objs[g.obj].syms[g.sym].n_type & N_TYPE == N_SECT),
            SymRef::Local(oi, si) => objs[*oi].syms[*si].n_type & N_TYPE == N_SECT,
        }
    };
    // ld64's GOT relaxation: `movq sym@GOTPCREL(%rip), %reg` (REX.W 8b, mod 00 rm 101, addend 0) of a symbol in the
    // kext becomes `leaq sym(%rip), %reg`, and needs no slot. Decided on the object's bytes, so both passes agree.
    let relaxable = |o: &Obj, s: &InSect, raddr: usize, r: &SymRef| -> bool {
        let at = s.offset as usize + raddr;
        raddr >= 3
            && in_kext(r)
            && o.data.get(at - 3..at + 4).is_some_and(|b| b[0] & 0xfb == 0x48 && b[1] == 0x8b && b[2] & 0xc7 == 0x05 && b[3..7] == [0, 0, 0, 0])
    };

    // ---- GOT slots: GOT/GOT_LOAD relocations, and `lea sym(%rip)` of an import (rewritten to a slot load)
    let mut got: Vec<SymRef> = Vec::new();
    let mut got_index: HashMap<SymRef, usize> = HashMap::new();
    for (oi, o) in objs.iter().enumerate() {
        for (si, s) in o.sects.iter().enumerate() {
            if !o.kept(si) {
                continue;
            }
            for k in 0..s.nreloc as usize {
                let raddr = u32le(&o.data, s.reloff as usize + 8 * k)? as usize;
                let w = u32le(&o.data, s.reloff as usize + 8 * k + 4)?;
                let (sym, ext, ty) = ((w & 0xff_ffff) as usize, (w >> 27) & 1 == 1, (w >> 28) as u8);
                if !ext {
                    continue;
                }
                let r = symref(oi, sym);
                let relax = ty == R_GOT_LOAD && relaxable(o, s, raddr, &r);
                let want = (matches!(ty, R_GOT | R_GOT_LOAD) && !relax) || (ty == R_SIGNED && is_import(&r));
                if want && !got_index.contains_key(&r) {
                    got_index.insert(r.clone(), got.len());
                    got.push(r);
                }
            }
        }
    }

    // ---- output sections and segments
    let mut outs: Vec<OutSect> = Vec::new();
    let mut out_of: HashMap<(usize, usize), usize> = HashMap::new();
    // merged C string sections: (object, section) -> [(input offset, length, offset in the output section)]
    let mut merged: HashMap<(usize, usize), Vec<(u64, u64, u64)>> = HashMap::new();
    let mut strings: HashMap<usize, HashMap<Vec<u8>, u64>> = HashMap::new();
    let mut strings_merged = 0usize;
    let mut seg_names: Vec<String> = SEGMENT_ORDER.iter().map(|s| s.to_string()).collect();
    for (oi, o) in objs.iter().enumerate() {
        for (si, s) in o.sects.iter().enumerate() {
            if !o.kept(si) {
                continue;
            }
            if s.flags & SECTION_TYPE == S_THREAD_LOCAL_ZEROFILL || (s.flags & SECTION_TYPE) == 0x11 || (s.flags & SECTION_TYPE) == 0x13 {
                bail!("{}: thread-local section {},{} (kexts cannot have TLV)", o.path, s.seg, s.name);
            }
            if !seg_names.contains(&s.seg) {
                seg_names.push(s.seg.clone());
            }
            let idx = match outs.iter().position(|x| x.seg == s.seg && x.name == s.name) {
                Some(i) => i,
                None => {
                    outs.push(OutSect { seg: s.seg.clone(), name: s.name.clone(), align: 0, flags: s.flags, addr: 0, size: 0, parts: vec![] });
                    outs.len() - 1
                }
            };
            let os = &mut outs[idx];
            os.align = os.align.max(s.align);
            os.flags |= s.flags & !SECTION_TYPE & (S_ATTR_PURE_INSTRUCTIONS | S_ATTR_SOME_INSTRUCTIONS);
            out_of.insert((oi, si), idx);
            // C strings: each distinct string once per output section, as ld64 does (1-byte aligned, no relocations)
            if s.flags & SECTION_TYPE == S_CSTRING_LITERALS && s.align == 0 && s.nreloc == 0 {
                let body = o.data.get(s.offset as usize..(s.offset as u64 + s.size) as usize).with_context(|| format!("{}: {} out of range", o.path, s.name))?;
                let seen = strings.entry(idx).or_default();
                let mut map = Vec::new();
                let mut start = 0usize;
                while start < body.len() {
                    let end = body[start..].iter().position(|&c| c == 0).map(|n| start + n + 1).unwrap_or(body.len());
                    let text = body[start..end].to_vec();
                    let out_off = match seen.get(&text) {
                        Some(&off) => {
                            strings_merged += 1;
                            off
                        }
                        None => {
                            let off = os.size;
                            os.size += text.len() as u64;
                            seen.insert(text, off);
                            off
                        }
                    };
                    map.push((start as u64, (end - start) as u64, out_off));
                    start = end;
                }
                merged.insert((oi, si), map);
                continue;
            }
            let at = align(os.size, 1 << s.align);
            os.parts.push((oi, si, at));
            os.size = at + s.size;
        }
    }
    let common_sect = if commons.is_empty() {
        None
    } else {
        outs.push(OutSect { seg: "__DATA".into(), name: "__common".into(), align: 3, flags: S_ZEROFILL, addr: 0, size: 0, parts: vec![] });
        Some(outs.len() - 1)
    };
    let mut common_off: HashMap<String, u64> = HashMap::new();
    if let Some(ci) = common_sect {
        let cs = &mut outs[ci];
        for (n, (size, al)) in &commons {
            let at = align(cs.size, *al);
            cs.align = cs.align.max(al.trailing_zeros());
            common_off.insert(n.clone(), at);
            cs.size = at + size;
        }
    }
    let got_sect = if got.is_empty() {
        None
    } else {
        outs.push(OutSect { seg: "__DATA".into(), name: "__got".into(), align: 3, flags: 0, addr: 0, size: 8 * got.len() as u64, parts: vec![] });
        Some(outs.len() - 1)
    };
    // order: segments as SEGMENT_ORDER, sections by ld64's order, the GOT after the other data, zerofill last
    let rank = |o: &OutSect| -> (usize, usize, usize) {
        let seg = seg_names.iter().position(|s| *s == o.seg).unwrap_or(usize::MAX);
        let order: &[&str] = match o.seg.as_str() {
            "__TEXT" => TEXT_ORDER,
            "__DATA" => DATA_ORDER,
            _ => &[],
        };
        let class = if is_zerofill(o.flags) { 3 } else if o.name == "__got" && o.seg == "__DATA" { 2 } else if order.contains(&o.name.as_str()) { 0 } else { 1 };
        (seg, class, order.iter().position(|n| *n == o.name).unwrap_or(usize::MAX))
    };
    let mut order: Vec<usize> = (0..outs.len()).collect();
    order.sort_by_key(|&i| (rank(&outs[i]), i));
    let segs: Vec<String> = seg_names.iter().filter(|s| outs.iter().any(|o| &o.seg == *s)).cloned().collect();
    if !segs.iter().any(|s| s == "__TEXT") {
        bail!("no __TEXT sections in the input");
    }

    // ---- header size, then addresses (file offset == address for everything but __LINKEDIT)
    let nsects_total = outs.len();
    let lc_size = (segs.len() + 1) * 72 + nsects_total * 80 + 24 + 80 + 24;
    let mut cur = 32 + lc_size as u64;
    let mut seg_layout: Vec<(String, u64, u64, u64, Vec<usize>)> = Vec::new(); // name, vm, vmsize, filesize, sections
    for (k, sname) in segs.iter().enumerate() {
        let vm = if k == 0 { 0 } else { align(cur, PAGE) };
        cur = cur.max(vm);
        let mut file_end = vm;
        let mut members = Vec::new();
        let in_seg: Vec<usize> = order.iter().copied().filter(|&i| &outs[i].seg == sname).collect();
        for i in in_seg {
            cur = align(cur, 1u64 << outs[i].align);
            outs[i].addr = cur;
            cur += outs[i].size;
            if !is_zerofill(outs[i].flags) {
                file_end = cur;
            }
            members.push(i);
        }
        let vmsize = align(cur - vm, PAGE).max(PAGE);
        seg_layout.push((sname.clone(), vm, vmsize, align(file_end - vm, PAGE), members));
        cur = vm + vmsize;
    }
    let image_end = cur;
    // section ordinals for n_sect follow the load command order
    let mut ordinal = HashMap::new();
    for (_, _, _, _, members) in &seg_layout {
        for &i in members {
            let n = ordinal.len() + 1;
            ordinal.insert(i, n as u8);
        }
    }
    // where offset `off` of input section `si` of object `oi` ends up (None: dropped, or not inside a merged string)
    let addr_of = |oi: usize, si: usize, off: i64| -> Option<u64> {
        let oidx = *out_of.get(&(oi, si))?;
        if let Some(map) = merged.get(&(oi, si)) {
            let off = u64::try_from(off).ok()?;
            let k = map.partition_point(|e| e.0 <= off).checked_sub(1)?;
            let (start, len, out) = map[k];
            return (off < start + len).then(|| outs[oidx].addr + out + off - start);
        }
        let part = outs[oidx].parts.iter().find(|p| p.0 == oi && p.1 == si)?;
        Some((outs[oidx].addr as i64 + part.2 as i64 + off) as u64)
    };
    let in_addr = |oi: usize, si: usize| -> Option<u64> { addr_of(oi, si, 0) };

    // ---- imports (in first-use order) and target resolution
    let mut imports: Vec<String> = Vec::new();
    let mut import_index: HashMap<String, usize> = HashMap::new();
    let mut target_of = |r: &SymRef, imports: &mut Vec<String>| -> Result<Target> {
        let (oi, si) = match r {
            SymRef::Local(oi, si) => (*oi, *si),
            SymRef::Global(n) => {
                if let Some(g) = globals.get(n) {
                    (g.obj, g.sym)
                } else if let Some(off) = common_off.get(n) {
                    return Ok(Target::Here(outs[common_sect.unwrap()].addr + off));
                } else {
                    let i = *import_index.entry(n.clone()).or_insert_with(|| {
                        imports.push(n.clone());
                        imports.len() - 1
                    });
                    return Ok(Target::Import(i));
                }
            }
        };
        let s = &objs[oi].syms[si];
        match s.n_type & N_TYPE {
            N_ABS => Ok(Target::Abs(s.value)),
            N_SECT => {
                let sec = s.n_sect as usize - 1;
                let off = s.value as i64 - objs[oi].sects[sec].addr as i64;
                let a = addr_of(oi, sec, off).with_context(|| format!("{}: symbol {} is in a dropped section", objs[oi].path, s.name))?;
                Ok(Target::Here(a))
            }
            _ => bail!("{}: relocation to local undefined symbol {}", objs[oi].path, s.name),
        }
    };

    // ---- image: copy section contents, then apply every relocation
    let mut img = vec![0u8; image_end as usize];
    for (oi, o) in objs.iter().enumerate() {
        for (si, s) in o.sects.iter().enumerate() {
            if !o.kept(si) || is_zerofill(s.flags) || s.size == 0 {
                continue;
            }
            if let Some(map) = merged.get(&(oi, si)) {
                let base = outs[out_of[&(oi, si)]].addr as usize;
                for &(start, len, out) in map {
                    let src = &o.data[s.offset as usize + start as usize..][..len as usize];
                    img[base + out as usize..][..len as usize].copy_from_slice(src);
                }
                continue;
            }
            let at = in_addr(oi, si).unwrap() as usize;
            let src = o.data.get(s.offset as usize..s.offset as usize + s.size as usize).with_context(|| format!("{}: section {} out of range", o.path, s.name))?;
            img[at..at + s.size as usize].copy_from_slice(src);
        }
    }
    let mut extrel: Vec<(u32, u32)> = Vec::new(); // (address, info)
    let mut locrel: Vec<u32> = Vec::new();
    let mut lea_to_got = 0usize;
    let mut got_relaxed = 0usize;
    let got_addr = |i: usize| outs[got_sect.unwrap()].addr + 8 * i as u64;
    let ext_info = |sym: usize, ty: u8, len: u32, pcrel: bool| -> u32 { (sym as u32) | ((pcrel as u32) << 24) | (len << 25) | (1 << 27) | ((ty as u32) << 28) };
    for (oi, o) in objs.iter().enumerate() {
        for (si, s) in o.sects.iter().enumerate() {
            if !o.kept(si) || s.nreloc == 0 {
                continue;
            }
            let base = in_addr(oi, si).unwrap();
            let mut k = 0usize;
            let mut pending_sub: Option<Target> = None;
            while k < s.nreloc as usize {
                let ro = s.reloff as usize + 8 * k;
                let (raddr, w) = (u32le(&o.data, ro)? as i32, u32le(&o.data, ro + 4)?);
                k += 1;
                if raddr < 0 {
                    bail!("{}: scattered relocation in {},{}", o.path, s.seg, s.name);
                }
                let (symn, pcrel, len, ext, ty) = ((w & 0xff_ffff) as usize, (w >> 24) & 1 == 1, (w >> 25) & 3, (w >> 27) & 1 == 1, (w >> 28) as u8);
                let p = base + raddr as u64;
                let at = p as usize;
                let embedded: i64 = match len {
                    2 => i32::from_le_bytes(img[at..at + 4].try_into()?) as i64,
                    3 => i64::from_le_bytes(img[at..at + 8].try_into()?),
                    _ => bail!("{}: relocation of length {len} in {},{}", o.path, s.seg, s.name),
                };
                let bias: i64 = match ty {
                    R_SIGNED_1 => 1,
                    R_SIGNED_2 => 2,
                    R_SIGNED_4 => 4,
                    _ => 0,
                };
                // what the relocation names; section relocations carry the object's own address of the target
                let (target, addend) = if ext {
                    let r = symref(oi, symn);
                    (target_of(&r, &mut imports)?, embedded + bias)
                } else {
                    if symn == 0 || symn > o.sects.len() {
                        bail!("{}: section relocation to section {symn}", o.path);
                    }
                    let rs = symn - 1;
                    let old = if pcrel { s.addr as i64 + raddr as i64 + 4 + embedded + bias } else { embedded };
                    let a = addr_of(oi, rs, old - o.sects[rs].addr as i64)
                        .with_context(|| format!("{}: relocation into {} at {old:#x}: dropped, or not inside one of its strings", o.path, o.sects[rs].name))?;
                    (Target::Here(a), 0)
                };
                if ty == R_SUBTRACTOR {
                    if !ext {
                        bail!("{}: SUBTRACTOR without a symbol in {},{}", o.path, s.seg, s.name);
                    }
                    pending_sub = Some(target);
                    continue;
                }
                if let Some(sub) = pending_sub.take() {
                    if ty != R_UNSIGNED {
                        bail!("{}: SUBTRACTOR not followed by UNSIGNED", o.path);
                    }
                    // a symbol minuend keeps its addend in the field; a section minuend's field is its address,
                    // which `target` already holds
                    let add = if ext { embedded } else { 0 };
                    let v = match (target, sub) {
                        (Target::Here(a), Target::Here(b)) => a as i64 - b as i64 + add,
                        (Target::Abs(a), Target::Abs(b)) => a as i64 - b as i64 + add,
                        _ => bail!("{}: difference between symbols that do not move together", o.path),
                    };
                    write(&mut img, at, len, v);
                    continue;
                }
                let r = if ext { Some(symref(oi, symn)) } else { None };
                match ty {
                    R_UNSIGNED if !pcrel => match (target, len) {
                        (Target::Here(a), 3) => {
                            write(&mut img, at, 3, a as i64 + addend);
                            locrel.push(p as u32);
                        }
                        (Target::Abs(v), _) => write(&mut img, at, len, v as i64 + addend),
                        (Target::Import(i), 3) => {
                            write(&mut img, at, 3, addend);
                            extrel.push((p as u32, ext_info(i, R_UNSIGNED, 3, false)));
                        }
                        _ => bail!("{}: 32-bit absolute address in {},{} (kexts load above 4 GiB)", o.path, s.seg, s.name),
                    },
                    R_BRANCH if pcrel && len == 2 => match target {
                        Target::Here(a) => write(&mut img, at, 2, a as i64 + addend - (p as i64 + 4)),
                        Target::Import(i) => {
                            write(&mut img, at, 2, addend);
                            extrel.push((p as u32, ext_info(i, R_BRANCH, 2, true)));
                        }
                        Target::Abs(_) => bail!("{}: call to an absolute symbol", o.path),
                    },
                    R_SIGNED | R_SIGNED_1 | R_SIGNED_2 | R_SIGNED_4 if pcrel && len == 2 => match target {
                        Target::Here(a) => write(&mut img, at, 2, a as i64 + addend - (p as i64 + 4 + bias)),
                        Target::Import(_) => {
                            // `lea sym(%rip), %reg` of an import: load its address from the GOT instead (8d -> 8b)
                            let rex = if at >= 3 { img[at - 3] } else { 0 };
                            if ty != R_SIGNED || addend != 0 || at < 3 || img[at - 2] != 0x8d || rex & 0xf8 != 0x48 {
                                bail!("{}: pc-relative data reference to imported {} that is not a plain lea", o.path, sym_name(&objs, r.as_ref().unwrap()));
                            }
                            img[at - 2] = 0x8b;
                            let slot = got_addr(got_index[r.as_ref().unwrap()]);
                            write(&mut img, at, 2, slot as i64 - (p as i64 + 4));
                            lea_to_got += 1;
                        }
                        Target::Abs(_) => bail!("{}: pc-relative reference to an absolute symbol", o.path),
                    },
                    R_GOT_LOAD if pcrel && len == 2 && relaxable(o, s, raddr as usize, r.as_ref().context("GOT relocation without a symbol")?) => {
                        let Target::Here(a) = target else { bail!("{}: internal: relaxed GOT load of a symbol outside the kext", o.path) };
                        img[at - 2] = 0x8d;
                        write(&mut img, at, 2, a as i64 - (p as i64 + 4));
                        got_relaxed += 1;
                    }
                    R_GOT_LOAD | R_GOT if pcrel && len == 2 => {
                        let slot = got_addr(got_index[r.as_ref().context("GOT relocation without a symbol")?]);
                        write(&mut img, at, 2, slot as i64 + embedded - (p as i64 + 4));
                    }
                    _ => bail!("{}: unsupported relocation type {ty} (pcrel {pcrel}, length {len}) in {},{}", o.path, s.seg, s.name),
                }
            }
            if pending_sub.is_some() {
                bail!("{}: SUBTRACTOR at the end of {},{}", o.path, s.seg, s.name);
            }
        }
    }
    // GOT slots: the address itself (rebased) or an external pointer relocation
    for (i, r) in got.iter().enumerate() {
        let slot = got_addr(i);
        match target_of(r, &mut imports)? {
            Target::Here(a) => {
                write(&mut img, slot as usize, 3, a as i64);
                locrel.push(slot as u32);
            }
            Target::Abs(v) => write(&mut img, slot as usize, 3, v as i64),
            Target::Import(n) => extrel.push((slot as u32, ext_info(n, R_UNSIGNED, 3, false))),
        }
    }

    // ---- exports: every external definition that is not private extern, sorted by name (as ld64)
    let mut exports: Vec<(String, u64, u8, u16)> = Vec::new();
    for (n, g) in &globals {
        let s = &objs[g.obj].syms[g.sym];
        if s.n_type & N_PEXT != 0 {
            continue;
        }
        match target_of(&SymRef::Global(n.clone()), &mut imports)? {
            Target::Here(a) => {
                let sec = s.n_sect as usize - 1;
                exports.push((n.clone(), a, ordinal[&out_of[&(g.obj, sec)]], s.n_desc & N_WEAK_DEF));
            }
            Target::Abs(v) => exports.push((n.clone(), v, 0, 0)),
            Target::Import(_) => unreachable!(),
        }
    }
    for (n, off) in &common_off {
        exports.push((n.clone(), outs[common_sect.unwrap()].addr + off, ordinal[&common_sect.unwrap()], 0));
    }
    exports.sort_by(|a, b| a.0.cmp(&b.0));
    // local symbols, as ld64 keeps them: each object's statics (not the assembler's `l`/`L` temporaries) and the
    // private externs, which become non-external (N_PEXT kept, "was a private external")
    let mut locals: Vec<(String, u64, u8, u8)> = Vec::new(); // name, address, n_type, section ordinal
    for (oi, o) in objs.iter().enumerate() {
        for (si, sy) in o.syms.iter().enumerate() {
            if sy.n_type & N_STAB != 0 || sy.n_type & N_TYPE != N_SECT || sy.name.is_empty() || sy.name.starts_with(['l', 'L']) {
                continue;
            }
            let pext = sy.n_type & N_EXT != 0;
            if pext && (sy.n_type & N_PEXT == 0 || globals.get(&sy.name).is_none_or(|g| (g.obj, g.sym) != (oi, si))) {
                continue; // an export, or a weak copy that lost to another object's
            }
            let sec = sy.n_sect as usize - 1;
            if !o.kept(sec) {
                continue;
            }
            let Target::Here(a) = target_of(&SymRef::Local(oi, si), &mut imports)? else { continue };
            locals.push((sy.name.clone(), a, if pext { N_SECT | N_PEXT } else { N_SECT }, ordinal[&out_of[&(oi, sec)]]));
        }
    }
    // an import's symbol index comes after the locals and the exports
    for (_, info) in extrel.iter_mut() {
        let i = *info & 0xff_ffff;
        *info = (*info & !0xff_ffff) | (i + (locals.len() + exports.len()) as u32);
    }
    extrel.sort_by_key(|e| e.0);
    locrel.sort();

    // ---- __LINKEDIT: local relocations, external relocations, symbols, strings
    let mut le: Vec<u8> = Vec::new();
    let locoff = image_end as usize;
    for a in &locrel {
        le.extend_from_slice(&(*a as i32).to_le_bytes());
        le.extend_from_slice(&((R_UNSIGNED as u32) << 28 | 3 << 25).to_le_bytes());
    }
    let extoff = locoff + le.len();
    for (a, info) in &extrel {
        le.extend_from_slice(&(*a as i32).to_le_bytes());
        le.extend_from_slice(&info.to_le_bytes());
    }
    while le.len() % 8 != 0 {
        le.push(0);
    }
    let symoff = locoff + le.len();
    let mut strtab: Vec<u8> = b" \0".to_vec();
    let mut add_str = |s: &str| -> u32 {
        let o = strtab.len() as u32;
        strtab.extend_from_slice(s.as_bytes());
        strtab.push(0);
        o
    };
    let nlist = |le: &mut Vec<u8>, strx: u32, ty: u8, sect: u8, desc: u16, value: u64| {
        le.extend_from_slice(&strx.to_le_bytes());
        le.push(ty);
        le.push(sect);
        le.extend_from_slice(&desc.to_le_bytes());
        le.extend_from_slice(&value.to_le_bytes());
    };
    for (n, v, t, sect) in &locals {
        let sx = add_str(n);
        nlist(&mut le, sx, *t, *sect, 0, *v);
    }
    for (n, v, sect, desc) in &exports {
        let t = if *sect == 0 { N_ABS | N_EXT } else { N_SECT | N_EXT };
        let sx = add_str(n);
        nlist(&mut le, sx, t, *sect, *desc, *v);
    }
    for n in &imports {
        let sx = add_str(n);
        nlist(&mut le, sx, N_UNDF | N_EXT, 0, 0, 0);
    }
    let stroff = locoff + le.len();
    while strtab.len() % 8 != 0 {
        strtab.push(0);
    }
    le.extend_from_slice(&strtab);
    let nsyms = (locals.len() + exports.len() + imports.len()) as u32;

    // ---- header and load commands
    let mut h: Vec<u8> = Vec::new();
    let p32 = |h: &mut Vec<u8>, v: u32| h.extend_from_slice(&v.to_le_bytes());
    let p64 = |h: &mut Vec<u8>, v: u64| h.extend_from_slice(&v.to_le_bytes());
    let pname = |h: &mut Vec<u8>, s: &str| {
        let mut b = [0u8; 16];
        b[..s.len().min(16)].copy_from_slice(&s.as_bytes()[..s.len().min(16)]);
        h.extend_from_slice(&b);
    };
    let ncmds = segs.len() as u32 + 1 + 3;
    p32(&mut h, MH_MAGIC_64);
    p32(&mut h, CPU_X86_64);
    p32(&mut h, CPU_SUBTYPE_ALL);
    p32(&mut h, MH_KEXT_BUNDLE);
    p32(&mut h, ncmds);
    p32(&mut h, lc_size as u32);
    p32(&mut h, MH_FLAGS);
    p32(&mut h, 0);
    for (name, vm, vmsize, filesize, members) in &seg_layout {
        let (prot, flags) = match name.as_str() {
            "__TEXT" => (5, 0),
            "__DATA_CONST" => (3, SG_READ_ONLY),
            _ => (3, 0),
        };
        p32(&mut h, LC_SEGMENT_64);
        p32(&mut h, 72 + 80 * members.len() as u32);
        pname(&mut h, name);
        p64(&mut h, *vm);
        p64(&mut h, *vmsize);
        p64(&mut h, *vm);
        p64(&mut h, *filesize);
        p32(&mut h, prot);
        p32(&mut h, prot);
        p32(&mut h, members.len() as u32);
        p32(&mut h, flags);
        for &i in members {
            let o = &outs[i];
            pname(&mut h, &o.name);
            pname(&mut h, &o.seg);
            p64(&mut h, o.addr);
            p64(&mut h, o.size);
            p32(&mut h, if is_zerofill(o.flags) { 0 } else { o.addr as u32 });
            p32(&mut h, o.align);
            p32(&mut h, 0);
            p32(&mut h, 0);
            p32(&mut h, o.flags);
            p32(&mut h, 0);
            p32(&mut h, 0);
            p32(&mut h, 0);
        }
    }
    let le_size = align(le.len() as u64, PAGE);
    p32(&mut h, LC_SEGMENT_64);
    p32(&mut h, 72);
    pname(&mut h, "__LINKEDIT");
    p64(&mut h, image_end);
    p64(&mut h, le_size);
    p64(&mut h, image_end);
    p64(&mut h, le.len() as u64);
    p32(&mut h, 1);
    p32(&mut h, 1);
    p32(&mut h, 0);
    p32(&mut h, 0);
    p32(&mut h, LC_SYMTAB);
    p32(&mut h, 24);
    p32(&mut h, symoff as u32);
    p32(&mut h, nsyms);
    p32(&mut h, stroff as u32);
    p32(&mut h, strtab.len() as u32);
    p32(&mut h, LC_DYSYMTAB);
    p32(&mut h, 80);
    let (nl, ne, ni) = (locals.len() as u32, exports.len() as u32, imports.len() as u32);
    for v in [0, nl, nl, ne, nl + ne, ni, 0, 0, 0, 0, 0, 0, 0, 0] {
        p32(&mut h, v);
    }
    p32(&mut h, if extrel.is_empty() { 0 } else { extoff as u32 });
    p32(&mut h, extrel.len() as u32);
    p32(&mut h, if locrel.is_empty() { 0 } else { locoff as u32 });
    p32(&mut h, locrel.len() as u32);
    p32(&mut h, LC_UUID);
    p32(&mut h, 24);
    let uuid_at = h.len();
    h.extend_from_slice(&[0u8; 16]);
    if h.len() != 32 + lc_size {
        bail!("internal: load commands are {} bytes, expected {}", h.len() - 32, lc_size);
    }
    if h.len() as u64 > outs[order[0]].addr {
        bail!("internal: header overlaps the first section");
    }
    img[..h.len()].copy_from_slice(&h);
    img.extend_from_slice(&le);
    // a stable UUID from the content (two FNV-1a 64 hashes), so the same inputs give the same kext
    let mut u = [0u8; 16];
    for (k, seed) in [0xcbf2_9ce4_8422_2325u64, 0x6c62_272e_07bb_0142].into_iter().enumerate() {
        let mut x = seed;
        for &b in &img {
            x = (x ^ b as u64).wrapping_mul(0x100_0000_01b3);
        }
        u[8 * k..8 * k + 8].copy_from_slice(&x.to_be_bytes());
    }
    u[6] = (u[6] & 0x0f) | 0x30;
    u[8] = (u[8] & 0x3f) | 0x80;
    img[uuid_at..uuid_at + 16].copy_from_slice(&u);

    // the kernel exports no __cxa_atexit: upstream LLVM registers static destructors with it on Mach-O, even for kexts
    if let Some(n) = imports.iter().find(|n| *n == "___cxa_atexit" || *n == "___dso_handle") {
        bail!("the objects import {n}, which the kernel does not export: compile with \
               `-mllvm -disable-atexit-based-global-dtor-lowering` (static destructors then go in __mod_term_func)");
    }
    let report = Report {
        exports: exports.iter().map(|e| (e.0.clone(), e.1)).collect(),
        imports,
        got_slots: got.len(),
        ext_relocs: extrel.len(),
        local_relocs: locrel.len(),
        lea_to_got,
        got_relaxed,
        locals: locals.len(),
        strings_merged,
    };
    Ok((img, report))
}

fn sym_name(objs: &[Obj], r: &SymRef) -> String {
    match r {
        SymRef::Global(n) => n.clone(),
        SymRef::Local(o, s) => objs[*o].syms[*s].name.clone(),
    }
}

fn write(img: &mut [u8], at: usize, len: u32, v: i64) {
    if len == 2 {
        img[at..at + 4].copy_from_slice(&(v as i32).to_le_bytes());
    } else {
        img[at..at + 8].copy_from_slice(&v.to_le_bytes());
    }
}
