//! Reader for the arm64/arm64e input Mach-O (thin, or the arm64e slice of a fat file).

use std::collections::BTreeMap;

pub const LC_SEGMENT_64: u32 = 0x19;
pub const LC_SYMTAB: u32 = 0x2;
pub const LC_DYSYMTAB: u32 = 0xb;
pub const LC_MAIN: u32 = 0x8000_0028;
pub const LC_FUNCTION_STARTS: u32 = 0x26;
pub const LC_DATA_IN_CODE: u32 = 0x29;
pub const LC_DYLD_CHAINED_FIXUPS: u32 = 0x8000_0034;
pub const LC_DYLD_EXPORTS_TRIE: u32 = 0x8000_0033;
pub const LC_CODE_SIGNATURE: u32 = 0x1d;
pub const LC_SOURCE_VERSION: u32 = 0x2a;
pub const LC_LOAD_DYLIB: u32 = 0xc;
pub const LC_LOAD_WEAK_DYLIB: u32 = 0x8000_0018;
pub const LC_REEXPORT_DYLIB: u32 = 0x8000_001f;
pub const LC_LAZY_LOAD_DYLIB: u32 = 0x20;
pub const LC_LOAD_UPWARD_DYLIB: u32 = 0x8000_0023;
pub const LC_UUID: u32 = 0x1b;
/// macOS 27: a linkedit_data_command per lazily loaded dylib (`__DATA,__lazy_load_got`, `_dyld_lazy_load`)
pub const LC_LAZY_LOAD_DYLIB_INFO: u32 = 0x3a;

pub fn rd32(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes(b[o..o + 4].try_into().unwrap())
}
pub fn rd64(b: &[u8], o: usize) -> u64 {
    u64::from_le_bytes(b[o..o + 8].try_into().unwrap())
}
pub fn rd16(b: &[u8], o: usize) -> u16 {
    u16::from_le_bytes(b[o..o + 2].try_into().unwrap())
}
pub fn cstr(b: &[u8], o: usize) -> String {
    let e = b[o..].iter().position(|&c| c == 0).map(|p| o + p).unwrap_or(b.len());
    String::from_utf8_lossy(&b[o..e]).into_owned()
}
fn name16(b: &[u8]) -> String {
    let e = b.iter().position(|&c| c == 0).unwrap_or(16);
    String::from_utf8_lossy(&b[..e]).into_owned()
}

#[derive(Clone, Debug)]
pub struct Sect {
    pub seg: String,
    pub name: String,
    pub addr: u64,
    pub size: u64,
    pub offset: u32,
    pub align: u32,
    pub flags: u32,
    pub reserved1: u32,
    pub reserved2: u32,
    pub reserved3: u32,
}

impl Sect {
    pub fn ty(&self) -> u32 {
        self.flags & 0xff
    }
    pub fn contains(&self, a: u64) -> bool {
        a >= self.addr && a < self.addr + self.size
    }
}

#[derive(Clone, Debug)]
pub struct Seg {
    pub name: String,
    pub vmaddr: u64,
    pub vmsize: u64,
    pub fileoff: u64,
    pub filesize: u64,
    pub maxprot: u32,
    pub initprot: u32,
    pub flags: u32,
    pub sects: Vec<Sect>,
}

#[derive(Clone, Debug)]
pub struct LoadCmd {
    pub cmd: u32,
    pub raw: Vec<u8>,
}

/// One fixup location in the input, normalised.
#[derive(Clone, Debug)]
pub enum Fixup {
    /// pointer to vmaddr `target` (unslid), with optional high8 tag
    Rebase { target: u64, high8: u8 },
    /// pointer to imported symbol (index into imports) plus addend
    Bind { import: usize, addend: i64 },
}

#[derive(Clone, Debug)]
pub struct Import {
    pub name: String,
    pub lib_ordinal: i32,
    pub weak: bool,
}

pub struct Macho {
    pub data: Vec<u8>,
    pub ncmds: u32,
    pub flags: u32,
    /// MH_EXECUTE, MH_DYLIB or MH_BUNDLE; kept in the output
    pub filetype: u32,
    pub cpusubtype: u32,
    pub segs: Vec<Seg>,
    pub cmds: Vec<LoadCmd>,
    pub entryoff: Option<u64>,
    pub func_starts: Vec<u64>,
    pub data_in_code: Vec<(u64, u64)>,
    pub imports: Vec<Import>,
    /// vmaddr of the fixup location -> fixup
    pub fixups: BTreeMap<u64, Fixup>,
    pub syms: Vec<(String, u64, u8)>,
    pub indirect: Vec<u32>,
    pub undef_names: Vec<String>,
    pub exports_trie: Option<(u32, u32)>,
    pub base: u64,
}

impl Macho {
    pub fn parse(file: Vec<u8>) -> Result<Macho, String> {
        let data = thin(file)?;
        let magic = rd32(&data, 0);
        if magic != 0xfeedfacf {
            return Err(format!("not a 64-bit Mach-O: {magic:#x}"));
        }
        let cputype = rd32(&data, 4);
        if cputype != 0x0100000c {
            return Err(format!("not arm64: cputype {cputype:#x}"));
        }
        let cpusubtype = rd32(&data, 8);
        let ncmds = rd32(&data, 16);
        let flags = rd32(&data, 24);
        let filetype = rd32(&data, 12);
        let mut m = Macho {
            data: Vec::new(),
            ncmds,
            flags,
            filetype,
            cpusubtype,
            segs: vec![],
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
            base: 0,
        };
        let mut off = 32usize;
        let mut chained: Option<(u32, u32)> = None;
        let mut fstarts: Option<(u32, u32)> = None;
        let mut dic: Option<(u32, u32)> = None;
        let mut symtab: Option<(u32, u32, u32, u32)> = None;
        let mut dysym: Option<(u32, u32)> = None;
        for _ in 0..ncmds {
            let cmd = rd32(&data, off);
            let sz = rd32(&data, off + 4) as usize;
            let raw = data[off..off + sz].to_vec();
            match cmd {
                LC_SEGMENT_64 => {
                    let mut s = Seg {
                        name: name16(&raw[8..24]),
                        vmaddr: rd64(&raw, 24),
                        vmsize: rd64(&raw, 32),
                        fileoff: rd64(&raw, 40),
                        filesize: rd64(&raw, 48),
                        maxprot: rd32(&raw, 56),
                        initprot: rd32(&raw, 60),
                        flags: rd32(&raw, 68),
                        sects: vec![],
                    };
                    let ns = rd32(&raw, 64) as usize;
                    for i in 0..ns {
                        let so = 72 + i * 80;
                        s.sects.push(Sect {
                            name: name16(&raw[so..so + 16]),
                            seg: name16(&raw[so + 16..so + 32]),
                            addr: rd64(&raw, so + 32),
                            size: rd64(&raw, so + 40),
                            offset: rd32(&raw, so + 48),
                            align: rd32(&raw, so + 52),
                            flags: rd32(&raw, so + 64),
                            reserved1: rd32(&raw, so + 68),
                            reserved2: rd32(&raw, so + 72),
                            reserved3: rd32(&raw, so + 76),
                        });
                    }
                    m.segs.push(s);
                }
                LC_MAIN => m.entryoff = Some(rd64(&raw, 8)),
                LC_DYLD_CHAINED_FIXUPS => chained = Some((rd32(&raw, 8), rd32(&raw, 12))),
                LC_FUNCTION_STARTS => fstarts = Some((rd32(&raw, 8), rd32(&raw, 12))),
                LC_DATA_IN_CODE => dic = Some((rd32(&raw, 8), rd32(&raw, 12))),
                LC_DYLD_EXPORTS_TRIE => m.exports_trie = Some((rd32(&raw, 8), rd32(&raw, 12))),
                LC_SYMTAB => symtab = Some((rd32(&raw, 8), rd32(&raw, 12), rd32(&raw, 16), rd32(&raw, 20))),
                LC_DYSYMTAB => dysym = Some((rd32(&raw, 56), rd32(&raw, 60))),
                _ => {}
            }
            m.cmds.push(LoadCmd { cmd, raw });
            off += sz;
        }
        m.base = m.segs.iter().find(|s| s.name == "__TEXT").map(|s| s.vmaddr).ok_or("no __TEXT")?;
        if let Some((o, s)) = fstarts {
            let mut p = o as usize;
            let end = (o + s) as usize;
            let mut addr = m.base;
            while p < end {
                let (v, n) = uleb(&data, p);
                p = n;
                if v == 0 {
                    break;
                }
                addr += v;
                m.func_starts.push(addr);
            }
        }
        if let Some((o, s)) = dic {
            for i in 0..(s / 8) as usize {
                let e = o as usize + i * 8;
                let off = rd32(&data, e) as u64;
                let len = rd16(&data, e + 4) as u64;
                m.data_in_code.push((m.base + off, len));
            }
        }
        if let Some((so, ns, stro, _strs)) = symtab {
            for i in 0..ns as usize {
                let e = so as usize + i * 16;
                let strx = rd32(&data, e) as usize;
                let ty = data[e + 4];
                let val = rd64(&data, e + 8);
                let name = cstr(&data, stro as usize + strx);
                if ty & 0xe == 0 && ty & 1 != 0 {
                    m.undef_names.push(name.clone());
                }
                m.syms.push((name, val, ty));
            }
        }
        if let Some((io, ni)) = dysym {
            for i in 0..ni as usize {
                m.indirect.push(rd32(&data, io as usize + i * 4));
            }
        }
        m.data = data;
        if let Some((o, _s)) = chained {
            m.parse_chained(o as usize)?;
        }
        Ok(m)
    }

    fn parse_chained(&mut self, h: usize) -> Result<(), String> {
        let d = &self.data;
        let starts_off = rd32(d, h + 4) as usize;
        let imports_off = rd32(d, h + 8) as usize;
        let symbols_off = rd32(d, h + 12) as usize;
        let imports_count = rd32(d, h + 16) as usize;
        let imports_format = rd32(d, h + 20);
        let mut imports = Vec::new();
        let mut addends = Vec::new();
        for i in 0..imports_count {
            let (lib, weak, name_off, addend) = match imports_format {
                1 => {
                    let v = rd32(d, h + imports_off + i * 4);
                    ((v & 0xff) as u8 as i8 as i32, v & 0x100 != 0, (v >> 9) as usize, 0i64)
                }
                2 => {
                    let v = rd32(d, h + imports_off + i * 8);
                    let a = rd32(d, h + imports_off + i * 8 + 4) as i32 as i64;
                    ((v & 0xff) as u8 as i8 as i32, v & 0x100 != 0, (v >> 9) as usize, a)
                }
                3 => {
                    let v = rd64(d, h + imports_off + i * 16);
                    let a = rd64(d, h + imports_off + i * 16 + 8) as i64;
                    ((v & 0xffff) as u16 as i16 as i32, v & 0x10000 != 0, (v >> 32) as usize, a)
                }
                f => return Err(format!("imports format {f}")),
            };
            let name = cstr(d, h + symbols_off + name_off);
            // arm64 macOS gives the old macOS-only APIs (SecCertificateCopyPublicKey, ...) a $LEGACYMAC suffix
            // (SEC_SUFFIX_LEGACYMAC); on x86_64 the same function is exported under the plain name.
            let name = match name.strip_suffix("$LEGACYMAC") {
                Some(base) => base.to_string(),
                None => name,
            };
            imports.push(Import { name, lib_ordinal: lib, weak });
            addends.push(addend);
        }
        let seg_count = rd32(d, h + starts_off) as usize;
        let mut fixups = BTreeMap::new();
        for si in 0..seg_count {
            let so = rd32(d, h + starts_off + 4 + si * 4) as usize;
            if so == 0 {
                continue;
            }
            let b = h + starts_off + so;
            let page_size = rd16(d, b + 4) as u64;
            let fmt = rd16(d, b + 6);
            let seg_off = rd64(d, b + 8);
            let page_count = rd16(d, b + 20) as usize;
            let seg = &self.segs[si];
            for p in 0..page_count {
                let ps = rd16(d, b + 22 + p * 2);
                if ps == 0xffff {
                    continue;
                }
                if ps & 0x8000 != 0 {
                    return Err("multi-start chains not supported".into());
                }
                let mut voff = seg_off + p as u64 * page_size + ps as u64; // from image base
                loop {
                    let fo = (seg.fileoff + (voff - seg_off)) as usize;
                    let v = rd64(d, fo);
                    let vm = self.base + voff;
                    let (fx, next) = decode_ptr(fmt, v, self.base, &addends)?;
                    fixups.insert(vm, fx);
                    if next == 0 {
                        break;
                    }
                    voff += next * stride(fmt);
                }
            }
        }
        self.imports = imports;
        self.fixups = fixups;
        Ok(())
    }

    pub fn seg(&self, name: &str) -> Option<&Seg> {
        self.segs.iter().find(|s| s.name == name)
    }

    pub fn sect(&self, seg: &str, name: &str) -> Option<&Sect> {
        self.segs.iter().flat_map(|s| s.sects.iter()).find(|s| s.seg == seg && s.name == name)
    }

    pub fn sect_at(&self, a: u64) -> Option<&Sect> {
        self.segs.iter().flat_map(|s| s.sects.iter()).find(|s| s.contains(a))
    }

    /// File offset of vmaddr `a` (None for zerofill or outside).
    pub fn off_of(&self, a: u64) -> Option<usize> {
        for s in &self.segs {
            if a >= s.vmaddr && a < s.vmaddr + s.filesize {
                return Some((s.fileoff + (a - s.vmaddr)) as usize);
            }
        }
        None
    }

    pub fn r32(&self, a: u64) -> Option<u32> {
        self.off_of(a).map(|o| rd32(&self.data, o))
    }
    pub fn r64(&self, a: u64) -> Option<u64> {
        self.off_of(a).map(|o| rd64(&self.data, o))
    }

    /// The value a pointer-sized slot holds after dyld fixups, if it is a rebase or plain data.
    pub fn ptr_at(&self, a: u64) -> Option<u64> {
        match self.fixups.get(&a) {
            Some(Fixup::Rebase { target, .. }) => Some(*target),
            Some(Fixup::Bind { .. }) => None,
            None => self.r64(a),
        }
    }

    /// Import name of a stub (S_SYMBOL_STUBS) address.
    pub fn stub_import(&self, a: u64) -> Option<String> {
        let s = self.sect_at(a)?;
        if s.ty() != 0x8 || s.reserved2 == 0 {
            return None;
        }
        let idx = s.reserved1 as usize + ((a - s.addr) / s.reserved2 as u64) as usize;
        let si = *self.indirect.get(idx)?;
        if si & 0xc000_0000 != 0 {
            return None;
        }
        self.syms.get(si as usize).map(|s| s.0.clone())
    }
}

fn stride(fmt: u16) -> u64 {
    match fmt {
        1 | 9 | 12 => 8,
        2 | 6 => 4,
        _ => 4,
    }
}

fn decode_ptr(fmt: u16, v: u64, base: u64, addends: &[i64]) -> Result<(Fixup, u64), String> {
    match fmt {
        1 | 9 | 12 => {
            let auth = v >> 63 != 0;
            let bind = (v >> 62) & 1 != 0;
            let next = (v >> 51) & 0x7ff;
            let fx = if bind {
                let ord = if fmt == 12 { v & 0xff_ffff } else { v & 0xffff } as usize;
                let addend = if auth {
                    0
                } else {
                    let a = (v >> 32) & 0x7_ffff;
                    ((a << 45) as i64) >> 45
                };
                Fixup::Bind { import: ord, addend: addend + addends.get(ord).copied().unwrap_or(0) }
            } else if auth {
                let t = v & 0xffff_ffff;
                Fixup::Rebase { target: base + t, high8: 0 }
            } else {
                let t = v & 0x7ff_ffff_ffff;
                let high8 = ((v >> 43) & 0xff) as u8;
                let target = if fmt == 1 { t } else { base + t };
                Fixup::Rebase { target, high8 }
            };
            Ok((fx, next))
        }
        2 | 6 => {
            let bind = v >> 63 != 0;
            let next = (v >> 51) & 0xfff;
            let fx = if bind {
                let ord = (v & 0xff_ffff) as usize;
                let addend = ((v >> 24) & 0xff) as i64;
                Fixup::Bind { import: ord, addend: addend + addends.get(ord).copied().unwrap_or(0) }
            } else {
                let t = v & 0xf_ffff_ffff;
                let high8 = ((v >> 36) & 0xff) as u8;
                Fixup::Rebase { target: if fmt == 2 { t } else { base + t }, high8 }
            };
            Ok((fx, next))
        }
        f => Err(format!("pointer format {f}")),
    }
}

pub fn uleb(b: &[u8], mut p: usize) -> (u64, usize) {
    let mut v = 0u64;
    let mut sh = 0;
    loop {
        let c = b[p];
        p += 1;
        v |= ((c & 0x7f) as u64) << sh;
        sh += 7;
        if c & 0x80 == 0 {
            break;
        }
    }
    (v, p)
}

fn thin(file: Vec<u8>) -> Result<Vec<u8>, String> {
    let be = u32::from_be_bytes(file[0..4].try_into().unwrap());
    if be == 0xcafebabe || be == 0xcafebabf {
        let n = u32::from_be_bytes(file[4..8].try_into().unwrap()) as usize;
        let wide = be == 0xcafebabf;
        let esz = if wide { 32 } else { 20 };
        let mut best: Option<(u32, usize, usize)> = None;
        for i in 0..n {
            let e = 8 + i * esz;
            let ct = u32::from_be_bytes(file[e..e + 4].try_into().unwrap());
            let st = u32::from_be_bytes(file[e + 4..e + 8].try_into().unwrap()) & 0xff;
            let (off, size) = if wide {
                (
                    u64::from_be_bytes(file[e + 8..e + 16].try_into().unwrap()) as usize,
                    u64::from_be_bytes(file[e + 16..e + 24].try_into().unwrap()) as usize,
                )
            } else {
                (
                    u32::from_be_bytes(file[e + 8..e + 12].try_into().unwrap()) as usize,
                    u32::from_be_bytes(file[e + 12..e + 16].try_into().unwrap()) as usize,
                )
            };
            if ct == 0x0100000c && best.map_or(true, |b| st == 2 && b.0 != 2) {
                best = Some((st, off, size));
            }
        }
        let (_, off, size) = best.ok_or("no arm64 slice")?;
        return Ok(file[off..off + size].to_vec());
    }
    Ok(file)
}
