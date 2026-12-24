//! Final link: keep every original segment byte-exact at its original address (so all
//! relative pointers in Swift/ObjC metadata stay valid), add __XTEXT/__XDATA with the
//! compiled x86_64 code, convert the arm64e chained fixups to DYLD_CHAINED_PTR_64_OFFSET,
//! patch a `jmp E_<addr>` over every arm function entry, and write an x86_64 header.

use crate::macho::{self, rd16, rd32, rd64, Fixup, Macho};
use std::collections::{BTreeMap, HashMap};

const PAGE: u64 = 0x4000;

fn align(v: u64, a: u64) -> u64 {
    (v + a - 1) & !(a - 1)
}

struct OSect {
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

struct OSym {
    name: String,
    ty: u8,
    /// 1-based section ordinal (a merged object can hold more than the 255 a symbol table can)
    sect: usize,
    value: u64,
}

pub struct Obj {
    data: Vec<u8>,
    sects: Vec<OSect>,
    syms: Vec<OSym>,
}

impl Obj {
    pub fn parse(data: Vec<u8>) -> Result<Obj, String> {
        if rd32(&data, 0) != 0xfeedfacf || rd32(&data, 4) != 0x01000007 || rd32(&data, 12) != 1 {
            return Err("expected an x86_64 MH_OBJECT".into());
        }
        let ncmds = rd32(&data, 16);
        let mut off = 32usize;
        let mut sects = vec![];
        let mut syms = vec![];
        for _ in 0..ncmds {
            let cmd = rd32(&data, off);
            let sz = rd32(&data, off + 4) as usize;
            if cmd == macho::LC_SEGMENT_64 {
                let ns = rd32(&data, off + 64) as usize;
                for i in 0..ns {
                    let so = off + 72 + i * 80;
                    let nm = |b: &[u8]| {
                        let e = b.iter().position(|&c| c == 0).unwrap_or(16);
                        String::from_utf8_lossy(&b[..e]).into_owned()
                    };
                    sects.push(OSect {
                        name: nm(&data[so..so + 16]),
                        seg: nm(&data[so + 16..so + 32]),
                        addr: rd64(&data, so + 32),
                        size: rd64(&data, so + 40),
                        offset: rd32(&data, so + 48),
                        align: rd32(&data, so + 52),
                        reloff: rd32(&data, so + 56),
                        nreloc: rd32(&data, so + 60),
                        flags: rd32(&data, so + 64),
                    });
                }
            } else if cmd == macho::LC_SYMTAB {
                let so = rd32(&data, off + 8) as usize;
                let ns = rd32(&data, off + 12) as usize;
                let stro = rd32(&data, off + 16) as usize;
                for i in 0..ns {
                    let e = so + i * 16;
                    syms.push(OSym {
                        name: macho::cstr(&data, stro + rd32(&data, e) as usize),
                        ty: data[e + 4],
                        sect: data[e + 5] as usize,
                        value: rd64(&data, e + 8),
                    });
                }
            }
            off += sz;
        }
        Ok(Obj { data, sects, syms })
    }
    /// the external symbols it defines
    pub fn defined(&self) -> impl Iterator<Item = &str> {
        self.syms.iter().filter(|s| s.ty & 0xe0 == 0 && s.ty & 0x01 != 0 && s.ty & 0x0e == 0x0e).map(|s| s.name.as_str())
    }
}

impl Obj {
    /// What `ld -r` does for this crate, without Apple's linker: concatenate several x86_64
    /// MH_OBJECTs into one. Sections stay separate (each keeps its own address space; relocs
    /// only ever reference a section through its own object), external symbols are unified by
    /// name (an undefined reference binds to the definition in a sibling object, a repeated
    /// definition is ignored), and local symbols with a clashing name are renamed because the
    /// linker resolves relocations by name.
    pub fn merge(objs: Vec<Obj>) -> Result<Obj, String> {
        let mut data: Vec<u8> = vec![];
        let mut sects: Vec<OSect> = vec![];
        let mut syms: Vec<OSym> = vec![];
        let mut sym_map: Vec<Vec<usize>> = vec![];
        let mut def: HashMap<String, usize> = HashMap::new();
        let mut dup_of: HashMap<usize, String> = HashMap::new();
        let mut local_seen: std::collections::HashSet<String> = Default::default();
        let ext_defs: std::collections::HashSet<String> = objs
            .iter()
            .flat_map(|o| o.syms.iter())
            .filter(|s| s.ty & 0xe0 == 0 && s.ty & 0x01 != 0 && s.ty & 0x0e == 0x0e)
            .map(|s| s.name.clone())
            .collect();
        let mut dbase: Vec<usize> = vec![];
        // like ld -r, group sections by (segment, name) in order of first appearance
        let mut rank: Vec<(String, String)> = vec![];
        let mut order: Vec<(usize, usize, usize)> = vec![]; // (rank, object, section)
        for (k, o) in objs.iter().enumerate() {
            for (si, s) in o.sects.iter().enumerate() {
                let key = (s.seg.clone(), s.name.clone());
                let r = rank.iter().position(|x| *x == key).unwrap_or_else(|| {
                    rank.push(key);
                    rank.len() - 1
                });
                order.push((r, k, si));
            }
        }
        order.sort();
        // merged 0-based index of (object, section)
        let mut sidx: Vec<Vec<usize>> = objs.iter().map(|o| vec![0; o.sects.len()]).collect();
        for (n, &(_, k, si)) in order.iter().enumerate() {
            sidx[k][si] = n;
        }
        for (k, o) in objs.iter().enumerate() {
            dbase.push(data.len());
            data.extend_from_slice(&o.data);
            let _ = o;
        }
        for &(_, k, si) in &order {
            {
                let s = &objs[k].sects[si];
                sects.push(OSect {
                    seg: s.seg.clone(),
                    name: s.name.clone(),
                    addr: s.addr,
                    size: s.size,
                    offset: if s.offset != 0 { s.offset + dbase[k] as u32 } else { 0 },
                    align: s.align,
                    reloff: if s.nreloc != 0 { s.reloff + dbase[k] as u32 } else { 0 },
                    nreloc: s.nreloc,
                    flags: s.flags,
                });
            }
        }
        for (k, o) in objs.iter().enumerate() {
            let mut map = vec![];
            for s in &o.syms {
                let sect = if s.ty & 0xe0 == 0 && s.ty & 0x0e == 0x0e { sidx[k][s.sect as usize - 1] + 1 } else { s.sect as usize };
                let mut ns = OSym { name: s.name.clone(), ty: s.ty, sect, value: s.value };
                let idx = syms.len();
                let stab = s.ty & 0xe0 != 0;
                let ext = s.ty & 0x01 != 0;
                let defined = s.ty & 0x0e == 0x0e;
                if !stab && ext && defined {
                    if def.contains_key(&s.name) {
                        // repeated definition: demoted to an unreachable local, references go to the first
                        ns.ty &= !0x01;
                        ns.name = format!("{}\u{1}dup{k}", s.name);
                        dup_of.insert(idx, s.name.clone());
                    } else {
                        def.insert(s.name.clone(), idx);
                    }
                } else if !stab && !ext && defined && (ext_defs.contains(&s.name) || !local_seen.insert(s.name.clone())) {
                    ns.name = format!("{}\u{1}{k}", s.name);
                }
                map.push(idx);
                syms.push(ns);
            }
            sym_map.push(map);
        }
        // relocations: point at merged symbols / sections
        for (k, o) in objs.iter().enumerate() {
            for (si, s) in o.sects.iter().enumerate() {
                let ns = &sects[sidx[k][si]];
                for r in 0..s.nreloc as usize {
                    let e = ns.reloff as usize + r * 8 + 4;
                    let info = rd32(&data, e);
                    let num = (info & 0xff_ffff) as usize;
                    let ext = (info >> 27) & 1 != 0;
                    let new = if ext {
                        let mut i = *sym_map[k].get(num).ok_or("reloc symbol out of range")?;
                        if syms[i].ty & 0xe0 == 0 && syms[i].ty & 0x0e == 0 {
                            if let Some(&d) = def.get(&syms[i].name) {
                                i = d;
                            }
                        } else if let Some(n) = dup_of.get(&i) {
                            i = def[n];
                        }
                        i
                    } else if num > 0 {
                        sidx[k][num - 1] + 1
                    } else {
                        0
                    };
                    if new > 0xff_ffff {
                        return Err("too many symbols to merge".into());
                    }
                    let info = (info & !0xff_ffff) | new as u32;
                    data[e..e + 4].copy_from_slice(&info.to_le_bytes());
                }
            }
        }
        Ok(Obj { data, sects, syms })
    }
}

#[derive(Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
struct ImpKey {
    name: String,
    ord: i32,
    weak: bool,
    addend: i64,
}

enum OutFix {
    Rebase(u64, u8),
    Bind(ImpKey),
}

pub struct LinkInput<'a> {
    pub m: &'a Macho,
    pub obj: Obj,
    /// arm function starts to patch with `jmp _E_<hex>`, with the bytes available there
    pub patch: Vec<(u64, u64)>,
    /// lib ordinal for symbols the object imports that the original did not
    pub default_ord: i32,
    /// where the entries too short for that jump go
    pub plan: crate::entries::Plan,
    /// addresses of entries without room that lifted code computes (for the report)
    pub nsites: usize,
    /// pointers for the second entry of a function (swiftdoors.rs): where, to which function, relative or not
    pub redirect: Vec<(u64, u64, bool)>,
    /// `--stamp`: the contents of a `__ANATHEMA,__xlate` section in a segment of its own after __XDATA
    pub stamp: Option<Vec<u8>>,
}

/// One LC_LAZY_LOAD_DYLIB_INFO blob: u32 offset of the dylib path (the header size), image offset of the word
/// `_dyld_lazy_load` sets once the dylib is loaded, u16 flags + u16 chained pointer format of the slots, image offset
/// of the first slot, u32 symbol count, symbol name offsets, then the path and names. The slots (`__DATA,
/// __lazy_load_got`) are a chain outside the image's own fixup chains: the binds name a symbol by its index, and dyld
/// stores the resolved pointers there when the lazy helper calls it. On arm64e they are signed pointers (formats 9 and
/// 12); x86_64 dyld refuses those ("arm64e signing on non-arm64e"), so the chain and the format field are rewritten
/// to DYLD_CHAINED_PTR_64_OFFSET, the format of the image's own fixups, in `out` (the file image so far).
fn lazy_load_for_x86(m: &Macho, blob: &mut [u8], out: &mut [u8]) -> Result<(), String> {
    if blob.len() < 20 {
        return Err("lazy load dylib info: blob too short".into());
    }
    let fmt = rd16(blob, 10);
    let mask = match fmt {
        9 => 0xffff,
        12 => 0xff_ffff,
        f => return Err(format!("lazy load dylib info: pointer format {f}")),
    };
    let (got, count) = (rd32(blob, 12) as u64, rd32(blob, 16) as u64);
    blob[10..12].copy_from_slice(&6u16.to_le_bytes());
    let mut a = m.base + got;
    for _ in 0..count {
        let fo = m.off_of(a).ok_or_else(|| format!("lazy load slot {a:#x} outside the file"))?;
        let v = rd64(out, fo);
        if (v >> 62) & 1 == 0 || v & mask >= count {
            return Err(format!("lazy load slot {a:#x}: {v:#x} is not a bind of one of {count} symbols"));
        }
        let next = (v >> 51) & 0x7ff; // 8-byte steps; the new format counts 4-byte steps
        out[fo..fo + 8].copy_from_slice(&((1u64 << 63) | (next * 2) << 51 | (v & mask)).to_le_bytes());
        if next == 0 {
            return Ok(());
        }
        a += next * 8;
    }
    Err(format!("lazy load dylib info: chain at {got:#x} is longer than its {count} symbols"))
}

/// Value-witness tables whose extra inhabitants follow the x86 rule in libswiftCore, and their arm-rule copies in
/// rt/aot_abi.c (see swiftxi.rs for the rule).
pub const ARM_RULE_VWT: [(&str, &str); 3] = [("_$sBoWV", "_aot_xi_Bo"), ("_$sBOWV", "_aot_xi_BO"), ("_$sBbWV", "_aot_xi_Bb")];

pub fn link(li: LinkInput) -> Result<Vec<u8>, String> {
    let m = li.m;
    let obj = &li.obj;
    // Original layout.
    let linkedit = m.seg("__LINKEDIT").ok_or("no __LINKEDIT")?;
    let orig_end_vm = m.segs.iter().filter(|s| s.name != "__LINKEDIT").map(|s| s.vmaddr + s.vmsize).max().unwrap();
    let orig_end_file = m
        .segs
        .iter()
        .filter(|s| s.name != "__LINKEDIT")
        .map(|s| s.fileoff + s.filesize)
        .max()
        .unwrap();

    // Assign object sections.
    let xtext_vm = align(orig_end_vm, PAGE);
    // Leave zeros in the file under every segment's whole vmsize: a loader that maps a
    // segment's zero-fill tail from the file must find zeros there, not the start of __XTEXT.
    // (Seen while the fixup chains counted zero-fill pages, see npages below. It can't help
    // where another of the original's segments follows.)
    let zero_tail_end = m
        .segs
        .iter()
        .filter(|s| s.name != "__LINKEDIT" && s.filesize > 0)
        .map(|s| s.fileoff + s.vmsize)
        .max()
        .unwrap_or(orig_end_file);
    let xtext_file = align(orig_end_file.max(zero_tail_end), PAGE);
    let mut sect_new: Vec<Option<u64>> = vec![None; obj.sects.len()];
    let mut cur = xtext_vm;
    let keep = |s: &OSect| s.seg != "__LD" && s.seg != "__DWARF" && s.name != "__eh_frame" && s.name != "__compact_unwind";
    for (i, s) in obj.sects.iter().enumerate() {
        if s.seg == "__TEXT" && keep(s) {
            cur = align(cur, 1 << s.align);
            sect_new[i] = Some(cur);
            cur += s.size;
        }
    }
    // undefined symbols called by BRANCH get stubs; GOT relocs get GOT slots
    let undef: HashMap<usize, String> = obj
        .syms
        .iter()
        .enumerate()
        .filter(|(_, s)| s.ty & 0x0e == 0 && s.name != "___aot_img" && s.name != "___dso_handle")
        .map(|(i, s)| (i, s.name.clone()))
        .collect();
    let mut need_stub: BTreeMap<String, u64> = BTreeMap::new();
    let mut need_got: BTreeMap<String, u64> = BTreeMap::new();
    for (si, s) in obj.sects.iter().enumerate() {
        if sect_new[si].is_none() && !(keep(s) && s.seg != "__TEXT") {
            continue;
        }
        for r in 0..s.nreloc as usize {
            let e = s.reloff as usize + r * 8;
            let info = rd32(&obj.data, e + 4);
            let symnum = (info & 0xff_ffff) as usize;
            let ext = (info >> 27) & 1 != 0;
            let ty = info >> 28;
            if !ext {
                continue;
            }
            let sym = &obj.syms[symnum];
            let is_undef = undef.contains_key(&symnum);
            match ty {
                2 if is_undef => {
                    need_stub.insert(sym.name.clone(), 0);
                    need_got.insert(sym.name.clone(), 0);
                }
                3 | 4 => {
                    need_got.insert(sym.name.clone(), 0);
                }
                _ => {}
            }
        }
    }
    cur = align(cur, 16);
    for (_, v) in need_stub.iter_mut() {
        *v = cur;
        cur += 8;
    }
    let xtext_end = cur;
    let xdata_vm = align(xtext_end, PAGE);
    let xdata_file = xtext_file + (xdata_vm - xtext_vm);
    cur = xdata_vm;
    for (i, s) in obj.sects.iter().enumerate() {
        if s.seg != "__TEXT" && keep(s) {
            cur = align(cur, 1 << s.align);
            sect_new[i] = Some(cur);
            cur += s.size;
        }
    }
    cur = align(cur, 8);
    for (_, v) in need_got.iter_mut() {
        *v = cur;
        cur += 8;
    }
    let xdata_end = align(cur.max(xdata_vm + 8), 8);

    // Symbol addresses.
    let mut sym_addr: HashMap<String, u64> = HashMap::new();
    let sym_value = |i: usize| -> Option<u64> {
        let s = &obj.syms[i];
        if s.ty & 0xe0 != 0 {
            return None; // stab
        }
        match s.ty & 0x0e {
            0x0e => {
                let si = s.sect as usize - 1;
                sect_new[si].map(|n| n + (s.value - obj.sects[si].addr))
            }
            0x02 => Some(s.value),
            _ => None,
        }
    };
    for (i, s) in obj.syms.iter().enumerate() {
        if let Some(a) = sym_value(i) {
            sym_addr.insert(s.name.clone(), a);
        }
    }
    sym_addr.insert("___aot_img".into(), m.base);
    // the image's own header, for __cxa_atexit in rt/aot_cxx.cpp
    sym_addr.insert("___dso_handle".into(), m.base);
    // ld64's section$start$SEG$SECT / section$end$SEG$SECT (rt/aot_cxx.cpp's AOT_EH section, for its unwind rule)
    for (i, s) in obj.syms.iter().enumerate() {
        if !undef.contains_key(&i) {
            continue;
        }
        let Some((end, rest)) = s.name.strip_prefix("section$start$").map(|r| (false, r)).or_else(|| s.name.strip_prefix("section$end$").map(|r| (true, r))) else {
            continue;
        };
        let Some((seg, sect)) = rest.split_once('$') else { continue };
        let found = obj.sects.iter().enumerate().find(|(_, x)| x.seg == seg && x.name == sect).and_then(|(k, x)| sect_new[k].map(|a| a + if end { x.size } else { 0 }));
        // a section that is not there is empty: both ends the same, at the start of __XTEXT
        sym_addr.insert(s.name.clone(), found.unwrap_or(xtext_vm));
    }
    // external definitions in the object, for binds the runtime satisfies itself
    let obj_defs: HashMap<String, u64> = obj
        .syms
        .iter()
        .enumerate()
        .filter(|(_, s)| s.ty & 0x01 != 0 && s.ty & 0x0e == 0x0e)
        .filter_map(|(i, s)| sym_value(i).map(|a| (s.name.clone(), a)))
        .collect();
    if let Ok(path) = std::env::var("AOT_MAPFILE") {
        let mut v: Vec<(&u64, &String)> = sym_addr.iter().map(|(k, v)| (v, k)).collect();
        v.sort();
        let txt: String = v.iter().map(|(a, n)| format!("{a:x} {n}\n")).collect();
        let _ = std::fs::write(path, txt);
    }

    // Import info for undefined symbols.
    let orig_imp: HashMap<&str, (i32, bool)> = m.imports.iter().map(|i| (i.name.as_str(), (i.lib_ordinal, i.weak))).collect();
    let imp_key = |name: &str, addend: i64| -> ImpKey {
        let (ord, weak) = orig_imp
            .get(name)
            .or_else(|| crate::x86names::arm_names(name).find_map(|a| orig_imp.get(a)))
            .copied()
            .unwrap_or((li.default_ord, false));
        ImpKey { name: name.to_string(), ord, weak, addend }
    };

    // Build x-segment contents.
    let mut xtext = vec![0u8; (xtext_end - xtext_vm) as usize];
    let mut xdata = vec![0u8; (xdata_end - xdata_vm) as usize];
    for (i, s) in obj.sects.iter().enumerate() {
        let Some(na) = sect_new[i] else { continue };
        let zerofill = matches!(s.flags & 0xff, 1 | 0x0c | 0x12);
        if zerofill {
            continue;
        }
        let src = &obj.data[s.offset as usize..(s.offset as u64 + s.size) as usize];
        if s.seg == "__TEXT" {
            let o = (na - xtext_vm) as usize;
            xtext[o..o + src.len()].copy_from_slice(src);
        } else {
            let o = (na - xdata_vm) as usize;
            xdata[o..o + src.len()].copy_from_slice(src);
        }
    }
    let mut fixups: BTreeMap<u64, OutFix> = BTreeMap::new();
    // stubs: jmp qword ptr [rip + got]
    for (name, &sa) in &need_stub {
        let got = need_got[name];
        let o = (sa - xtext_vm) as usize;
        xtext[o] = 0xff;
        xtext[o + 1] = 0x25;
        let disp = (got as i64 - (sa as i64 + 6)) as i32;
        xtext[o + 2..o + 6].copy_from_slice(&disp.to_le_bytes());
        xtext[o + 6] = 0xcc;
        xtext[o + 7] = 0xcc;
    }
    for (name, &ga) in &need_got {
        if let Some(&a) = sym_addr.get(name) {
            fixups.insert(ga, OutFix::Rebase(a, 0));
        } else {
            fixups.insert(ga, OutFix::Bind(imp_key(name, 0)));
        }
    }
    // Apply relocations.
    for (si, s) in obj.sects.iter().enumerate() {
        let Some(sa) = sect_new[si] else { continue };
        let in_text = s.seg == "__TEXT";
        let mut pending_sub: Option<u64> = None;
        for r in 0..s.nreloc as usize {
            let e = s.reloff as usize + r * 8;
            let raddr = rd32(&obj.data, e) as u64;
            let info = rd32(&obj.data, e + 4);
            let symnum = (info & 0xff_ffff) as usize;
            let pcrel = (info >> 24) & 1 != 0;
            let len = (info >> 25) & 3;
            let ext = (info >> 27) & 1 != 0;
            let ty = info >> 28;
            let p = sa + raddr;
            let (buf, base) = if in_text { (&mut xtext, xtext_vm) } else { (&mut xdata, xdata_vm) };
            let o = (p - base) as usize;
            let content: i64 = if len == 3 {
                rd64(buf, o) as i64
            } else {
                rd32(buf, o) as i32 as i64
            };
            let sname = if ext { obj.syms[symnum].name.clone() } else { String::new() };
            let target_of_ext = |n: &str| -> Option<u64> { sym_addr.get(n).copied() };
            let sect_delta = |k: usize| -> i64 {
                let k = k - 1;
                match sect_new[k] {
                    Some(n) => n as i64 - obj.sects[k].addr as i64,
                    None => 0,
                }
            };
            let write32 = |buf: &mut Vec<u8>, v: i64| {
                buf[o..o + 4].copy_from_slice(&(v as i32).to_le_bytes());
            };
            match ty {
                5 => {
                    // SUBTRACTOR: symbol B, followed by UNSIGNED A
                    let b = if ext {
                        target_of_ext(&sname).ok_or_else(|| format!("subtractor of undefined {sname}"))?
                    } else {
                        return Err("non-extern subtractor".into());
                    };
                    pending_sub = Some(b);
                }
                0 => {
                    if let Some(b) = pending_sub.take() {
                        let v = if ext {
                            let a = target_of_ext(&sname).ok_or_else(|| format!("unsigned of undefined {sname}"))?;
                            a as i64 - b as i64 + content
                        } else {
                            // clang without linker-private `l` literal symbols (< 21, e.g. Linux clang-19) leaves A
                            // section-relative: the field holds A's address in the object
                            content + sect_delta(symnum) - b as i64
                        };
                        if len == 3 {
                            buf[o..o + 8].copy_from_slice(&v.to_le_bytes());
                        } else {
                            write32(buf, v);
                        }
                        continue;
                    }
                    if len != 3 {
                        return Err(format!("32-bit absolute reloc in {},{}", s.seg, s.name));
                    }
                    if in_text {
                        return Err(format!("absolute pointer in text section {} (sym {sname})", s.name));
                    }
                    if ext {
                        match target_of_ext(&sname) {
                            Some(t) => {
                                fixups.insert(p, OutFix::Rebase((t as i64 + content) as u64, 0));
                            }
                            None => {
                                fixups.insert(p, OutFix::Bind(imp_key(&sname, content)));
                            }
                        }
                    } else {
                        let t = (content + sect_delta(symnum)) as u64;
                        fixups.insert(p, OutFix::Rebase(t, 0));
                    }
                    buf[o..o + 8].copy_from_slice(&0u64.to_le_bytes());
                }
                1 | 2 | 6 | 7 | 8 => {
                    if !pcrel || len != 2 {
                        return Err(format!("odd pc-rel reloc type {ty}"));
                    }
                    if ext {
                        let t = match target_of_ext(&sname) {
                            Some(t) => t,
                            None if ty == 2 => need_stub[&sname],
                            None => return Err(format!("pc-relative reference to undefined {sname}")),
                        };
                        write32(buf, t as i64 + content - (p as i64 + 4));
                    } else {
                        let v = content + sect_delta(symnum) - sect_delta(si + 1);
                        write32(buf, v);
                    }
                }
                3 | 4 => {
                    let g = need_got[&sname];
                    write32(buf, g as i64 + content - (p as i64 + 4));
                }
                _ => return Err(format!("unsupported x86_64 reloc type {ty} in {}", s.name)),
            }
        }
    }

    // Original fixups, converted.
    for (&a, fx) in &m.fixups {
        match fx {
            Fixup::Rebase { target, high8 } => {
                fixups.insert(a, OutFix::Rebase(*target, *high8));
            }
            Fixup::Bind { import, addend } => {
                let imp = &m.imports[*import];
                let name = crate::x86names::x86_name(&imp.name);
                // a name the runtime defines itself (rt/aot_cxx.cpp's alternate-layout libc++
                // vtables and VTTs) points at that definition instead of the dylib's
                if let Some(&t) = obj_defs.get(&name) {
                    fixups.insert(a, OutFix::Rebase((t as i64 + addend) as u64, 0));
                    continue;
                }
                // libswiftCore's builtin value witnesses of a single reference, which the image's own metadata uses:
                // arm-rule copies (rt/aot_abi.c), so a generic path agrees with the image's inlined Optionals
                if let Some(&t) = ARM_RULE_VWT.iter().find(|e| e.0 == name && !crate::swiftxi::off()).and_then(|e| obj_defs.get(e.1)) {
                    fixups.insert(a, OutFix::Rebase((t as i64 + addend) as u64, 0));
                    continue;
                }
                // the runtime's compact value witnesses in the image's value witness tables (rt/aot_swhook.c, when linked in)
                if let Some(&t) = crate::swiftdoors::native_witness(&name).and_then(|n| obj_defs.get(n.as_str())) {
                    fixups.insert(a, OutFix::Rebase((t as i64 + addend) as u64, 0));
                    continue;
                }
                fixups.insert(a, OutFix::Bind(ImpKey { name, ord: imp.lib_ordinal, weak: imp.weak, addend: *addend }));
            }
        }
    }

    // Output file image: original segments first.
    let mut out = vec![0u8; xtext_file as usize];
    out[..orig_end_file as usize].copy_from_slice(&m.data[..orig_end_file as usize]);
    out.extend_from_slice(&xtext);
    out.resize(xdata_file as usize, 0);
    out.extend_from_slice(&xdata);
    let linkedit_file = align(out.len() as u64, PAGE);
    out.resize(linkedit_file as usize, 0);
    let stamp_vm = align(xdata_end, PAGE);
    let stamp_size = li.stamp.as_ref().map(|b| align(b.len() as u64, PAGE)).unwrap_or(0);
    let linkedit_vm = stamp_vm + stamp_size;

    // Patch arm entries with jmp rel32 to E_ stubs.
    // Functions of 5+ bytes get `jmp rel32` in place; shorter ones a `jmp rel8` to a nearby slot holding their
    // `jmp rel32` (entries.rs plan).
    let mut patched = 0;
    let put_jmp = |out: &mut Vec<u8>, at: u64, to: u64| -> Result<(), String> {
        let fo = m.off_of(at).ok_or("entry outside file")?;
        let rel = to as i64 - (at as i64 + 5);
        out[fo] = 0xe9;
        out[fo + 1..fo + 5].copy_from_slice(&(rel as i32).to_le_bytes());
        Ok(())
    };
    let stub_of = |f: u64| {
        sym_addr.get(&format!("_T_{f:x}")).or_else(|| sym_addr.get(&format!("_E_{f:x}"))).copied().ok_or_else(|| format!("no entry stub for {f:#x}"))
    };
    for &(f, _) in li.patch.iter().filter(|p| p.1 >= 5) {
        put_jmp(&mut out, f, stub_of(f)?)?;
        patched += 1;
    }
    for &(f, slot) in &li.plan.trampolines {
        put_jmp(&mut out, slot, stub_of(f)?)?;
        let fo = m.off_of(f).ok_or("entry outside file")?;
        out[fo] = 0xeb;
        out[fo + 1] = (slot as i64 - (f as i64 + 2)) as i8 as u8;
    }
    eprintln!("m27aot: {} small entries patched via trampolines", li.plan.trampolines.len());
    // Entries with no room for any jmp (dense runs of 4-byte thunks): x86 must never land on their arm bytes, so every
    // pointer to them goes to the stub instead. What code computes was handled when lifting (entries.rs). The `ud2`
    // over the arm bytes is the last resort: it makes a pointer nobody saw trap at the entry, where the runtime's
    // SIGILL handler finds it in aot_noroom, instead of running arm bytes.
    let mut unpatched: HashMap<u64, u64> = HashMap::new();
    for &f in &li.plan.noroom {
        unpatched.insert(f, stub_of(f)?);
        let fo = m.off_of(f).ok_or("entry outside file")?;
        out[fo..fo + 4].copy_from_slice(&[0x0f, 0x0b, 0x0f, 0x0b]);
    }
    let mut nretarget = 0;
    for fx in fixups.values_mut() {
        if let OutFix::Rebase(t, _) = fx {
            if let Some(&e) = unpatched.get(t) {
                *t = e;
                nretarget += 1;
            }
        }
    }
    // Swift metadata and relative method lists reach functions through 32-bit relative pointers in data (accessors,
    // method and witness impls). An exact int32 hit on an unpatched entry is retargeted to the stub: code lies before
    // the data, so a false hit would take a negative word that is the distance to one of these entries exactly.
    // __init_offsets holds offsets from the image base instead.
    let mut nrel = 0;
    if !unpatched.is_empty() {
        for sc in m.segs.iter().filter(|g| g.name != "__LINKEDIT").flat_map(|g| g.sects.iter()) {
            // the arm exception tables stay as they are: rt/aot_eh.c looks functions up in them by arm address
            if sc.flags & 0x8000_0400 != 0
                || matches!(sc.flags & 0xff, 0x1 | 0xc | 0x12)
                || matches!(sc.name.as_str(), "__unwind_info" | "__eh_frame" | "__gcc_except_tab")
            {
                continue;
            }
            let Some(fo) = m.off_of(sc.addr) else { continue };
            let from_base = sc.ty() == 0x16;
            let mut o = 0u64;
            while o + 4 <= sc.size {
                let at = fo + o as usize;
                let loc = sc.addr + o;
                o += 4;
                if fixups.contains_key(&(loc & !7)) {
                    continue; // a pointer, written by the fixup chain
                }
                let rel = if from_base { m.base } else { loc };
                let v = i32::from_le_bytes(out[at..at + 4].try_into().unwrap()) as i64;
                if let Some(&e) = unpatched.get(&((rel as i64 + v) as u64)) {
                    let nv = e as i64 - rel as i64;
                    let nv = i32::try_from(nv).map_err(|_| format!("relative pointer at {loc:#x} cannot reach {e:#x}"))?;
                    out[at..at + 4].copy_from_slice(&nv.to_le_bytes());
                    nrel += 1;
                }
            }
        }
    }
    let exp = m.exports_trie.map(|(o, s)| m.data[o as usize..(o + s) as usize].to_vec()).unwrap_or_default();
    let from_base: HashMap<u64, u64> = unpatched.iter().map(|(f, e)| (f - m.base, e - m.base)).collect();
    let (exp, nexp) = crate::entries::retarget_exports(&exp, &from_base)?;
    eprintln!(
        "m27aot: {} entries have no room for a jmp; to their stubs go {nretarget} data pointers, {nrel} relative pointers, {nexp} exports and {} addresses computed by code",
        unpatched.len(),
        li.nsites
    );
    eprintln!("m27aot: patched {patched} arm entries");
    for &(at, f, relative) in &li.redirect {
        let to = *sym_addr.get(&format!("_D_{f:x}")).ok_or_else(|| format!("no second entry for {f:#x}"))?;
        if relative {
            let v = i32::try_from(to as i64 - at as i64).map_err(|_| format!("relative pointer at {at:#x} cannot reach {to:#x}"))?;
            let fo = m.off_of(at).ok_or("relative pointer outside file")?;
            out[fo..fo + 4].copy_from_slice(&v.to_le_bytes());
        } else if let Some(OutFix::Rebase(t, _)) = fixups.get_mut(&at) {
            *t = to;
        }
    }

    // Segment table for the new image.
    struct NSeg {
        name: String,
        vm: u64,
        vmsize: u64,
        fo: u64,
        fsize: u64,
        maxprot: u32,
        initprot: u32,
        flags: u32,
        sects: Vec<macho::Sect>,
    }
    let mut segs: Vec<NSeg> = vec![];
    for s in &m.segs {
        if s.name == "__LINKEDIT" {
            continue;
        }
        let sects = s
            .sects
            .iter()
            .filter(|x| !matches!(x.name.as_str(), "__unwind_info" | "__eh_frame" | "__gcc_except_tab"))
            .cloned()
            .map(|mut x| {
                // stubs and GOTs are plain bytes now; dyld binds through chained fixups
                if matches!(x.ty(), 0x6 | 0x7 | 0x8) {
                    x.flags &= !0xff;
                    x.reserved1 = 0;
                    x.reserved2 = 0;
                }
                x
            })
            .collect();
        segs.push(NSeg {
            name: s.name.clone(),
            vm: s.vmaddr,
            vmsize: s.vmsize,
            fo: s.fileoff,
            fsize: s.filesize,
            maxprot: s.maxprot,
            initprot: s.initprot,
            // x86_64 dyld refuses a __DATA_CONST without SG_READ_ONLY (arm64e dyld lets some
            // dylibs through without it); it is made read-only only after fixups
            flags: if s.name == "__DATA_CONST" { s.flags | 0x10 } else { s.flags },
            sects,
        });
    }
    segs.push(NSeg {
        name: "__XTEXT".into(),
        vm: xtext_vm,
        vmsize: align(xtext_end - xtext_vm, PAGE),
        fo: xtext_file,
        fsize: align(xtext_end - xtext_vm, PAGE),
        maxprot: 5,
        initprot: 5,
        flags: 0,
        sects: vec![],
    });
    segs.push(NSeg {
        name: "__XDATA".into(),
        vm: xdata_vm,
        vmsize: align(xdata_end - xdata_vm, PAGE),
        fo: xdata_file,
        fsize: align(xdata_end - xdata_vm, PAGE),
        maxprot: 3,
        initprot: 3,
        flags: 0,
        // dyld only runs initializers it finds through section headers: describe the
        // runtime's constructor pointers (S_MOD_INIT_FUNC_POINTERS) so they run.
        sects: obj
            .sects
            .iter()
            .enumerate()
            .filter(|(i, s)| s.flags & 0xff == 0x9 && sect_new[*i].is_some())
            .map(|(i, s)| {
                let a = sect_new[i].unwrap();
                macho::Sect {
                    seg: "__XDATA".into(),
                    name: "__mod_init_func".into(),
                    addr: a,
                    size: s.size,
                    offset: (xdata_file + (a - xdata_vm)) as u32,
                    align: 3,
                    flags: 0x9,
                    reserved1: 0,
                    reserved2: 0,
                    reserved3: 0,
                }
            })
            .collect(),
    });
    // make sure the file covers the x segments fully
    if (out.len() as u64) < xdata_file + align(xdata_end - xdata_vm, PAGE) {
        out.resize((xdata_file + align(xdata_end - xdata_vm, PAGE)) as usize, 0);
    }
    if let Some(b) = &li.stamp {
        let fo = align(out.len() as u64, PAGE);
        out.resize(fo as usize, 0);
        out.extend_from_slice(b);
        out.resize((fo + stamp_size) as usize, 0);
        segs.push(NSeg {
            name: "__ANATHEMA".into(),
            vm: stamp_vm,
            vmsize: stamp_size,
            fo,
            fsize: stamp_size,
            maxprot: 1,
            initprot: 1,
            flags: 0,
            sects: vec![macho::Sect {
                seg: "__ANATHEMA".into(),
                name: "__xlate".into(),
                addr: stamp_vm,
                size: b.len() as u64,
                offset: fo as u32,
                align: 0,
                flags: 0,
                reserved1: 0,
                reserved2: 0,
                reserved3: 0,
            }],
        });
    }
    let linkedit_file = align(out.len() as u64, PAGE);
    out.resize(linkedit_file as usize, 0);
    let _ = linkedit;

    // Chained fixups (DYLD_CHAINED_PTR_64_OFFSET, page size 4K) over all segments.
    let mut imports: Vec<ImpKey> = vec![];
    let mut imp_idx: HashMap<ImpKey, usize> = HashMap::new();
    let nseg_total = segs.len() + 1; // + __LINKEDIT
    let mut seg_fix: Vec<Vec<(u64, u64)>> = vec![vec![]; nseg_total]; // (vmaddr, encoded w/o next)
    for (&a, fx) in &fixups {
        let si = segs
            .iter()
            .position(|s| a >= s.vm && a < s.vm + s.vmsize)
            .ok_or_else(|| format!("fixup at {a:#x} outside segments"))?;
        if segs[si].initprot & 2 == 0 && segs[si].name != "__DATA_CONST" && segs[si].flags & 0x10 == 0 {
            // dyld can still apply fixups to read-only data, but never to code
            if segs[si].initprot & 4 != 0 {
                return Err(format!("fixup in executable segment {} at {a:#x}", segs[si].name));
            }
        }
        let enc = match fx {
            OutFix::Rebase(t, h8) => {
                let off = t.wrapping_sub(m.base);
                if off >> 36 != 0 {
                    return Err(format!("rebase target {t:#x} out of range"));
                }
                off | ((*h8 as u64) << 36)
            }
            OutFix::Bind(k) => {
                let idx = *imp_idx.entry(k.clone()).or_insert_with(|| {
                    imports.push(k.clone());
                    imports.len() - 1
                });
                (1u64 << 63) | idx as u64
            }
        };
        seg_fix[si].push((a, enc));
    }
    // write chain words
    let file_of = |a: u64| -> usize {
        let s = segs.iter().find(|s| a >= s.vm && a < s.vm + s.fsize).expect("fixup in zerofill");
        (s.fo + (a - s.vm)) as usize
    };
    let mut starts_segs: Vec<Option<(u64, Vec<u16>)>> = vec![None; nseg_total];
    for si in 0..segs.len() {
        let fx = &seg_fix[si];
        if fx.is_empty() {
            continue;
        }
        let s = &segs[si];
        // Only the pages that have bytes in the file, as Apple's linker counts them: dyld has the kernel map
        // page_count pages from the file, so a zero-fill page counted here shows what follows it there.
        let npages = s.fsize.div_ceil(0x1000) as usize;
        let mut page_start = vec![0xffffu16; npages];
        for (k, &(a, enc)) in fx.iter().enumerate() {
            let page = ((a - s.vm) / 0x1000) as usize;
            if page_start[page] == 0xffff {
                page_start[page] = ((a - s.vm) % 0x1000) as u16;
            }
            let next = match fx.get(k + 1) {
                Some(&(b, _)) if (b - s.vm) / 0x1000 == page as u64 => {
                    let d = b - a;
                    if d % 4 != 0 {
                        return Err(format!("misaligned fixup at {b:#x}"));
                    }
                    d / 4
                }
                _ => 0,
            };
            if a % 4 != 0 {
                return Err(format!("misaligned fixup at {a:#x}"));
            }
            let v = enc | (next << 51);
            let fo = file_of(a);
            out[fo..fo + 8].copy_from_slice(&v.to_le_bytes());
        }
        starts_segs[si] = Some((s.vm - m.base, page_start));
    }
    let mut cf: Vec<u8> = vec![];
    let push32 = |v: &mut Vec<u8>, x: u32| v.extend_from_slice(&x.to_le_bytes());
    // header placeholder
    cf.resize(28, 0);
    let starts_off = align(cf.len() as u64, 8) as usize;
    cf.resize(starts_off, 0);
    push32(&mut cf, nseg_total as u32);
    let table_at = cf.len();
    cf.resize(table_at + 4 * nseg_total, 0);
    for si in 0..nseg_total {
        if let Some((segoff, ps)) = &starts_segs[si] {
            while cf.len() % 8 != 0 {
                cf.push(0);
            }
            let rel = (cf.len() - starts_off) as u32;
            cf[table_at + 4 * si..table_at + 4 * si + 4].copy_from_slice(&rel.to_le_bytes());
            let size = 22 + 2 * ps.len() as u32;
            push32(&mut cf, size);
            cf.extend_from_slice(&0x1000u16.to_le_bytes());
            cf.extend_from_slice(&6u16.to_le_bytes());
            cf.extend_from_slice(&segoff.to_le_bytes());
            push32(&mut cf, 0);
            cf.extend_from_slice(&(ps.len() as u16).to_le_bytes());
            for p in ps {
                cf.extend_from_slice(&p.to_le_bytes());
            }
        }
    }
    while cf.len() % 4 != 0 {
        cf.push(0);
    }
    let imports_off = cf.len();
    let mut syms: Vec<u8> = vec![0];
    let mut name_off: HashMap<String, u32> = HashMap::new();
    for k in &imports {
        let no = *name_off.entry(k.name.clone()).or_insert_with(|| {
            let o = syms.len() as u32;
            syms.extend_from_slice(k.name.as_bytes());
            syms.push(0);
            o
        });
        if no >= 1 << 23 {
            return Err("import names too large".into());
        }
        let ord = (k.ord as i8) as u8 as u32;
        let v = ord | ((k.weak as u32) << 8) | (no << 9);
        push32(&mut cf, v);
        push32(&mut cf, k.addend as i32 as u32);
    }
    let symbols_off = cf.len();
    cf.extend_from_slice(&syms);
    while cf.len() % 8 != 0 {
        cf.push(0);
    }
    {
        let h = &mut cf[0..28];
        h[0..4].copy_from_slice(&0u32.to_le_bytes());
        h[4..8].copy_from_slice(&(starts_off as u32).to_le_bytes());
        h[8..12].copy_from_slice(&(imports_off as u32).to_le_bytes());
        h[12..16].copy_from_slice(&(symbols_off as u32).to_le_bytes());
        h[16..20].copy_from_slice(&(imports.len() as u32).to_le_bytes());
        h[20..24].copy_from_slice(&2u32.to_le_bytes());
        h[24..28].copy_from_slice(&0u32.to_le_bytes());
    }

    // __LINKEDIT contents
    let mut le: Vec<u8> = vec![];
    let cf_off = linkedit_file + le.len() as u64;
    le.extend_from_slice(&cf);
    let exp_off = linkedit_file + le.len() as u64;
    le.extend_from_slice(&exp);
    // LC_LAZY_LOAD_DYLIB_INFO (one per lazily loaded dylib; 27.3's xpcproxy, nsurlsessiond, Preview): a blob in the
    // input's __LINKEDIT that dyld reads back through the load command (`_dyld_lazy_load` asserts its file offset lies
    // inside __LINKEDIT), moved to the new __LINKEDIT.
    let mut lazy_off: HashMap<usize, u64> = HashMap::new();
    for (ci, lc) in m.cmds.iter().enumerate() {
        if lc.cmd != macho::LC_LAZY_LOAD_DYLIB_INFO {
            continue;
        }
        let (o, n) = (rd32(&lc.raw, 8) as usize, rd32(&lc.raw, 12) as usize);
        let mut blob = m.data.get(o..o + n).ok_or_else(|| format!("lazy load dylib info {o:#x}+{n:#x} outside the file"))?.to_vec();
        lazy_load_for_x86(m, &mut blob, &mut out)?;
        while le.len() % 8 != 0 {
            le.push(0);
        }
        lazy_off.insert(ci, linkedit_file + le.len() as u64);
        le.extend_from_slice(&blob);
    }
    while le.len() % 8 != 0 {
        le.push(0);
    }
    let sym_off = linkedit_file + le.len() as u64;
    let str_off = sym_off;
    le.extend_from_slice(&[0, 0, 0, 0, 0, 0, 0, 0]); // empty string table (" " + pad)
    let str_size = 8u32;
    out.extend_from_slice(&le);
    let linkedit_size = align(le.len() as u64, PAGE);
    let total = linkedit_file + le.len() as u64;
    out.resize(total as usize, 0);

    // Load commands.
    let mut cmds: Vec<Vec<u8>> = vec![];
    let seg_cmd = |name: &str, vm: u64, vmsize: u64, fo: u64, fsize: u64, maxp: u32, initp: u32, flags: u32, sects: &[macho::Sect]| -> Vec<u8> {
        let mut c = vec![];
        c.extend_from_slice(&macho::LC_SEGMENT_64.to_le_bytes());
        c.extend_from_slice(&((72 + 80 * sects.len()) as u32).to_le_bytes());
        let mut n = [0u8; 16];
        n[..name.len()].copy_from_slice(name.as_bytes());
        c.extend_from_slice(&n);
        for v in [vm, vmsize, fo, fsize] {
            c.extend_from_slice(&v.to_le_bytes());
        }
        for v in [maxp, initp, sects.len() as u32, flags] {
            c.extend_from_slice(&v.to_le_bytes());
        }
        for s in sects {
            let mut n = [0u8; 16];
            n[..s.name.len()].copy_from_slice(s.name.as_bytes());
            c.extend_from_slice(&n);
            let mut n = [0u8; 16];
            n[..s.seg.len()].copy_from_slice(s.seg.as_bytes());
            c.extend_from_slice(&n);
            c.extend_from_slice(&s.addr.to_le_bytes());
            c.extend_from_slice(&s.size.to_le_bytes());
            for v in [s.offset, s.align, 0, 0, s.flags, s.reserved1, s.reserved2, s.reserved3] {
                c.extend_from_slice(&v.to_le_bytes());
            }
        }
        c
    };
    for s in &segs {
        cmds.push(seg_cmd(&s.name, s.vm, s.vmsize, s.fo, s.fsize, s.maxprot, s.initprot, s.flags, &s.sects));
    }
    cmds.push(seg_cmd("__LINKEDIT", linkedit_vm, linkedit_size, linkedit_file, le.len() as u64, 1, 1, 0, &[]));
    let lc2 = |cmd: u32, a: u32, b: u32| -> Vec<u8> {
        let mut c = vec![];
        for v in [cmd, 16, a, b] {
            c.extend_from_slice(&v.to_le_bytes());
        }
        c
    };
    cmds.push(lc2(macho::LC_DYLD_CHAINED_FIXUPS, cf_off as u32, cf.len() as u32));
    cmds.push(lc2(macho::LC_DYLD_EXPORTS_TRIE, exp_off as u32, exp.len() as u32));
    {
        let mut c = vec![];
        for v in [macho::LC_SYMTAB, 24, sym_off as u32, 0, str_off as u32, str_size] {
            c.extend_from_slice(&v.to_le_bytes());
        }
        cmds.push(c);
    }
    {
        let mut c = vec![0u8; 80];
        c[0..4].copy_from_slice(&macho::LC_DYSYMTAB.to_le_bytes());
        c[4..8].copy_from_slice(&80u32.to_le_bytes());
        cmds.push(c);
    }
    for (ci, lc) in m.cmds.iter().enumerate() {
        match lc.cmd {
            macho::LC_LAZY_LOAD_DYLIB_INFO => {
                let mut r = lc.raw.clone();
                r[8..12].copy_from_slice(&(lazy_off[&ci] as u32).to_le_bytes());
                cmds.push(r);
            }
            macho::LC_SEGMENT_64
            | macho::LC_DYLD_CHAINED_FIXUPS
            | macho::LC_DYLD_EXPORTS_TRIE
            | macho::LC_DYLD_INFO
            | macho::LC_DYLD_INFO_ONLY
            | macho::LC_SYMTAB
            | macho::LC_DYSYMTAB
            | macho::LC_FUNCTION_STARTS
            | macho::LC_DATA_IN_CODE
            | macho::LC_CODE_SIGNATURE
            | macho::LC_SOURCE_VERSION => {}
            // linkedit data that describes the arm image (split-seg info, linker hints,
            // code-sign DRs, atom info): stale offsets once __LINKEDIT is rebuilt
            0x1e | 0x2b | 0x2e | 0x36 => {}
            macho::LC_UUID => {
                let mut r = lc.raw.clone();
                r[23] ^= 0x86; // differ from the arm64 slice
                cmds.push(r);
            }
            macho::LC_MAIN => {
                let mut r = lc.raw.clone();
                if let Some(&e) = from_base.get(&rd64(&r, 8)) {
                    r[8..16].copy_from_slice(&e.to_le_bytes());
                }
                cmds.push(r);
            }
            _ => cmds.push(lc.raw.clone()),
        }
    }
    let mut sizeofcmds: usize = cmds.iter().map(|c| c.len()).sum();
    let first_sect = m
        .seg("__TEXT")
        .unwrap()
        .sects
        .iter()
        .map(|s| s.offset as usize)
        .filter(|&o| o > 0)
        .min()
        .unwrap_or(0x4000);
    // Small binaries leave little header padding. Arm code and arm unwind sections mean nothing
    // to x86 (lifted code lives in __XTEXT), so their headers can go when the commands do not fit.
    // Last come data sections that nothing looks up by name at run time (dyld reads
    // __init_offsets, Swift its __swift5_* sections and CFBundle __info_plist: those stay).
    for drop in [
        "__auth_stubs", "__stubs", "__objc_stubs", "__unwind_info", "__eh_frame", "__text", "__gcc_except_tab",
        "__oslogstring", "__objc_methtype", "__objc_classname", "__objc_methname", "__ustring", "__cstring", "__const",
    ] {
        if 32 + sizeofcmds + 16 <= first_sect {
            break;
        }
        if let Some(i) = segs.iter().position(|g| g.name == "__TEXT") {
            let n = segs[i].sects.len();
            segs[i].sects.retain(|x| x.name != drop);
            if segs[i].sects.len() != n {
                let g = &segs[i];
                cmds[i] = seg_cmd(&g.name, g.vm, g.vmsize, g.fo, g.fsize, g.maxprot, g.initprot, g.flags, &g.sects);
                sizeofcmds = cmds.iter().map(|c| c.len()).sum();
            }
        }
    }
    if 32 + sizeofcmds + 16 > first_sect {
        return Err(format!("load commands ({}) do not fit before the first section at {first_sect:#x}", 32 + sizeofcmds));
    }
    let mut hdr = vec![];
    for v in [0xfeedfacfu32, 0x01000007, 3, m.filetype, cmds.len() as u32, sizeofcmds as u32, m.flags, 0] {
        hdr.extend_from_slice(&v.to_le_bytes());
    }
    for c in &cmds {
        hdr.extend_from_slice(c);
    }
    // clear the old header area and write the new one
    for b in &mut out[0..first_sect] {
        *b = 0;
    }
    out[..hdr.len()].copy_from_slice(&hdr);
    let _ = rd16;
    Ok(out)
}

#[cfg(test)]
mod lazy_load_tests {
    use super::*;
    use crate::macho::Seg;

    /// An image whose __DATA (0x100008000, file offset 0x8000) holds the slots `lazy_load_for_x86` rewrites.
    fn image() -> (Macho, Vec<u8>) {
        let seg = |name: &str, vmaddr: u64, fileoff: u64| Seg {
            name: name.into(),
            vmaddr,
            vmsize: 0x4000,
            fileoff,
            filesize: 0x4000,
            maxprot: 3,
            initprot: 3,
            flags: 0,
            sects: vec![],
        };
        let m = Macho {
            data: vec![],
            ncmds: 0,
            flags: 0,
            filetype: 2,
            cpusubtype: 0,
            segs: vec![seg("__TEXT", 0x1_0000_0000, 0), seg("__DATA", 0x1_0000_8000, 0x8000)],
            cmds: vec![],
            entryoff: None,
            func_starts: vec![],
            data_in_code: vec![],
            imports: vec![],
            fixups: BTreeMap::new(),
            syms: vec![],
            indirect: vec![],
            undef_names: vec![],
            exports_trie: None,
            encrypted: false,
            base: 0x1_0000_0000,
        };
        (m, vec![0u8; 0xc000])
    }

    /// xpcproxy's first blob, trimmed: header size, "loaded" word, flags 1 + format 9, first slot, 2 symbols.
    fn blob(fmt: u16) -> Vec<u8> {
        let mut b = vec![];
        for w in [0x20u32, 0x8058, 1 | (fmt as u32) << 16, 0x8020, 2, 0x18, 0x6d, 0x8b] {
            b.extend_from_slice(&w.to_le_bytes());
        }
        b.extend_from_slice(b"/usr/lib/libx.dylib\0_a\0_b\0");
        b
    }

    fn put(out: &mut [u8], at: usize, v: u64) {
        out[at..at + 8].copy_from_slice(&v.to_le_bytes());
    }
    fn get(out: &[u8], at: usize) -> u64 {
        rd64(out, at)
    }

    #[test]
    fn arm64e_chain_becomes_plain_binds() {
        for fmt in [9u16, 12] {
            let (m, mut out) = image();
            // auth binds (key IB, address diversified): symbol 0 then symbol 1, one 8-byte step apart; the chain ends there
            put(&mut out, 0x8020, 0xc00b_0000_0000_0000 | 0);
            put(&mut out, 0x8028, 0xc003_0000_0000_0001);
            let mut b = blob(fmt);
            lazy_load_for_x86(&m, &mut b, &mut out).unwrap();
            assert_eq!(rd16(&b, 8), 1, "flags kept");
            assert_eq!(rd16(&b, 10), 6, "DYLD_CHAINED_PTR_64_OFFSET");
            assert_eq!(&b[12..], &blob(fmt)[12..], "offsets, names and the rest untouched");
            // bind | next (4-byte steps) | ordinal
            assert_eq!(get(&out, 0x8020), (1 << 63) | (2 << 51));
            assert_eq!(get(&out, 0x8028), (1 << 63) | 1);
        }
    }

    #[test]
    fn rejects_what_x86_dyld_cannot_take() {
        let (m, mut out) = image();
        put(&mut out, 0x8020, 0xc003_0000_0000_0000);
        assert!(lazy_load_for_x86(&m, &mut blob(1), &mut out).is_err(), "unknown pointer format");
        put(&mut out, 0x8020, 0x8003_0000_0000_0000); // an auth rebase, not a bind
        assert!(lazy_load_for_x86(&m, &mut blob(9), &mut out).is_err());
        put(&mut out, 0x8020, 0xc003_0000_0000_0005); // symbol 5 of 2
        assert!(lazy_load_for_x86(&m, &mut blob(9), &mut out).is_err());
        put(&mut out, 0x8020, 0xc00b_0000_0000_0000); // chain never ends
        put(&mut out, 0x8028, 0xc00b_0000_0000_0001);
        put(&mut out, 0x8030, 0xc00b_0000_0000_0001);
        assert!(lazy_load_for_x86(&m, &mut blob(9), &mut out).is_err());
    }
}
