//! Weaken what the target's x86_64 dyld shared cache cannot satisfy (a port of tools/m27 importcheck.py + machox.py).
//!
//! Every x86_64 Mach-O the root ships is linked against the host it was made on but runs against the cache the root
//! ships. When the host is a newer build than that cache, a binary can import a symbol or a whole dylib the cache
//! lacks and dyld refuses to launch it. Each such import is made weak (a missing symbol binds to 0, a missing
//! LC_LOAD_DYLIB becomes LC_LOAD_WEAK_DYLIB) and the binary is re-signed ad hoc with its own identifier and
//! entitlements.
//!
//! The shipped cache is the source of truth: its images and export tries, read straight from the cache files, with
//! re-exports followed. A dylib that is not in the cache counts as present when the root ships a x86_64 file at that
//! path; the symbols of such an on-disk dylib are not checked.


use crate::ev;
use anyhow::{anyhow, bail, Context, Result};
use memmap2::Mmap;
use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;

const MH_MAGIC_64: u32 = 0xFEED_FACF;
const FAT_MAGIC: u32 = 0xCAFE_BABE;
const FAT_MAGIC_64: u32 = 0xCAFE_BABF;
const CPU_X86_64: u32 = 0x0100_0007;

const LC_DYLD_INFO: u32 = 0x22;
const LC_DYLD_INFO_ONLY: u32 = 0x8000_0022;
const LC_DYLD_CHAINED_FIXUPS: u32 = 0x8000_0034;
const LC_SYMTAB: u32 = 0x2;
const LC_LOAD_DYLIB: u32 = 0xC;
const LC_LAZY_LOAD_DYLIB: u32 = 0x20;
const LC_LOAD_WEAK_DYLIB: u32 = 0x8000_0018;
const LC_REEXPORT_DYLIB: u32 = 0x8000_001F;
const LC_LOAD_UPWARD_DYLIB: u32 = 0x8000_0023;
const DYLIB_CMDS: [u32; 5] = [LC_LOAD_DYLIB, LC_LOAD_WEAK_DYLIB, LC_REEXPORT_DYLIB, LC_LOAD_UPWARD_DYLIB, LC_LAZY_LOAD_DYLIB];
const MH_EXECUTE: u32 = 2;
const MH_DYLIB: u32 = 6;
const MH_BUNDLE: u32 = 8;
/// not kexts, dyld, objects
const CHECKED_TYPES: [u32; 3] = [MH_EXECUTE, MH_DYLIB, MH_BUNDLE];

pub struct Inputs {
    /// dyld cache sets (the system cache, the DriverKit one), each as (file name, host file) for
    /// dyld_shared_cache_x86_64[.NN]: the host file may be an extracted blob of another name
    pub caches: Vec<Vec<(String, crate::inputs::Loc)>>,
    /// source roots for "does the root ship a file at this install name", in override order
    pub layers: Vec<Layer>,
    /// root-relative paths m27aot builds (the rel column of list.tsv)
    pub aot_paths: HashSet<String>,
    /// the binary that signs
    pub m27aot: PathBuf,
}

/// Where "is there a file at this path" is asked.
pub enum Layer {
    /// an extracted tree on the host (symlinks followed on the host)
    Dir(PathBuf),
    /// an extracted part's entry list (symlinks followed in the list): any host
    Part(std::sync::Arc<crate::inputs::Part>),
}

/// The cache files in a host folder, as `Inputs::caches` takes them.
pub fn cache_files(dir: &Path) -> Vec<(String, crate::inputs::Loc)> {
    std::fs::read_dir(dir)
        .map(|rd| rd.filter_map(|e| e.ok()).map(|e| (e.file_name().to_string_lossy().into_owned(), crate::inputs::Loc::whole(e.path()))).collect())
        .unwrap_or_default()
}

/// What would be made weak in one slice.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Plan {
    /// LC_LOAD_DYLIB install names missing from the target
    pub dylibs: Vec<String>,
    /// (symbol, library) imports the library's cache image does not export
    pub imports: Vec<(String, String)>,
    /// missing dylibs that cannot be weak (re-export or upward)
    pub stuck: Vec<String>,
}

#[derive(Debug, Default, Clone)]
pub struct Summary {
    pub changed: usize,
    pub total: usize,
    pub dylibs: usize,
    pub imports: usize,
    pub notes: Vec<String>,
}

/// (original thin bytes, changed bytes, fallback identifier) -> the changed bytes, signed
type Signer<'a> = dyn Fn(&[u8], Vec<u8>, &str) -> Result<Vec<u8>> + 'a;

// ---------------------------------------------------------------------------------------------------------------
// byte helpers (every read is bounds checked: a malformed file is an Err, which `fix` reports as checkfailed)

fn short() -> anyhow::Error {
    anyhow!("read past the end of the data")
}

fn u32at(b: &[u8], p: usize) -> Result<u32> {
    let s = b.get(p..p.checked_add(4).ok_or_else(short)?).ok_or_else(short)?;
    Ok(u32::from_le_bytes(s.try_into().unwrap()))
}

fn u64at(b: &[u8], p: usize) -> Result<u64> {
    let s = b.get(p..p.checked_add(8).ok_or_else(short)?).ok_or_else(short)?;
    Ok(u64::from_le_bytes(s.try_into().unwrap()))
}

fn u8at(b: &[u8], p: usize) -> Result<u8> {
    b.get(p).copied().ok_or_else(short)
}

fn uleb(b: &[u8], mut p: usize) -> Result<(u64, usize)> {
    let (mut v, mut sh) = (0u64, 0u32);
    loop {
        let c = u8at(b, p)?;
        p += 1;
        if sh < 64 {
            v |= u64::from(c & 0x7F) << sh;
        }
        sh += 7;
        if c & 0x80 == 0 {
            return Ok((v, p));
        }
    }
}

/// index of the first NUL in b[from..end]
fn find0(b: &[u8], from: usize, end: usize) -> Result<usize> {
    let end = end.min(b.len());
    let s = b.get(from..end).ok_or_else(short)?;
    s.iter().position(|&c| c == 0).map(|i| from + i).ok_or_else(|| anyhow!("unterminated string"))
}

fn cstr(b: &[u8], from: usize) -> Result<String> {
    let e = find0(b, from, b.len())?;
    Ok(String::from_utf8_lossy(&b[from..e]).into_owned())
}

/// b[a..z] clamped to the data, like a Python slice
fn clamp(b: &[u8], a: usize, z: usize) -> &[u8] {
    let z = z.min(b.len());
    if a >= z {
        &[]
    } else {
        &b[a..z]
    }
}

fn to_usize(v: u64) -> Result<usize> {
    usize::try_from(v).map_err(|_| short())
}

// ---------------------------------------------------------------------------------------------------------------
// Mach-O (thin x86_64 only)

fn is_thin(head: &[u8]) -> bool {
    head.len() >= 8 && u32::from_be_bytes(head[..4].try_into().unwrap()) != FAT_MAGIC
        && u32::from_be_bytes(head[..4].try_into().unwrap()) != FAT_MAGIC_64
        && u32::from_le_bytes(head[..4].try_into().unwrap()) == MH_MAGIC_64
}

/// Is any slice of this head of a file x86_64 (machox.slices on the first 4096 bytes)
fn has_x86_slice(head: &[u8]) -> bool {
    if head.len() < 8 {
        return false;
    }
    let be = u32::from_be_bytes(head[..4].try_into().unwrap());
    if be == FAT_MAGIC || be == FAT_MAGIC_64 {
        let n = u32::from_be_bytes(head[4..8].try_into().unwrap());
        if !(0 < n && n < 32) {
            return false;
        }
        let esz = if be == FAT_MAGIC { 20 } else { 32 };
        for i in 0..n as usize {
            let off = 8 + i * esz;
            match head.get(off..off + 4) {
                Some(c) if u32::from_be_bytes(c.try_into().unwrap()) == CPU_X86_64 => return true,
                Some(_) => {}
                None => return false,
            }
        }
        return false;
    }
    u32::from_le_bytes(head[..4].try_into().unwrap()) == MH_MAGIC_64 && head.len() >= 12 && u32::from_le_bytes(head[4..8].try_into().unwrap()) == CPU_X86_64
}

/// [(cmd, offset, size)] of the load commands
fn load_commands(buf: &[u8]) -> Result<Vec<(u32, usize, usize)>> {
    let ncmds = u32at(buf, 16)?;
    let _sizeofcmds = u32at(buf, 20)?;
    let mut off = 32usize;
    let mut out = Vec::new();
    for _ in 0..ncmds {
        let cmd = u32at(buf, off)?;
        let size = u32at(buf, off + 4)? as usize;
        out.push((cmd, off, size));
        off = off.checked_add(size).ok_or_else(short)?;
    }
    Ok(out)
}

fn filetype(thin: &[u8]) -> Result<u32> {
    u32at(thin, 12)
}

/// [(load command, install name)] in order: a bind's library ordinal N is entry N-1
fn dylibs(thin: &[u8]) -> Result<Vec<(u32, String)>> {
    let mut out = Vec::new();
    for (cmd, off, size) in load_commands(thin)? {
        if DYLIB_CMDS.contains(&cmd) {
            let no = u32at(thin, off + 8)? as usize;
            let raw = clamp(thin, off + no, off + size);
            let name = raw.split(|&c| c == 0).next().unwrap_or(&[]);
            out.push((cmd, String::from_utf8_lossy(name).into_owned()));
        }
    }
    Ok(out)
}

/// Turn the LC_LOAD_DYLIB of the install names in `names` into LC_LOAD_WEAK_DYLIB (same layout)
fn weaken_dylibs(thin: &[u8], names: &HashSet<&str>) -> Result<Vec<u8>> {
    let mut buf = thin.to_vec();
    for (cmd, off, size) in load_commands(&buf)? {
        if cmd == LC_LOAD_DYLIB {
            let no = u32at(&buf, off + 8)? as usize;
            let raw = clamp(&buf, off + no, off + size);
            let name = raw.split(|&c| c == 0).next().unwrap_or(&[]);
            if names.contains(String::from_utf8_lossy(name).as_ref()) {
                buf[off..off + 4].copy_from_slice(&LC_LOAD_WEAK_DYLIB.to_le_bytes());
            }
        }
    }
    Ok(buf)
}

/// a bind's library ordinal: 1.. an index into dylibs(), 0 self, -1 main executable, -2 flat lookup, -3 weak lookup
fn special_ordinal(o: i64, bits: u32) -> i64 {
    if o > (1i64 << bits) - 16 {
        o - (1i64 << bits)
    } else {
        o
    }
}

/// One entry of the chained fixups import table, as the Python reads it.
struct ChainedImport {
    /// position of the import entry
    at: usize,
    v: u64,
    width: usize,
    weak_bit: u64,
    /// position of the symbol name
    name: usize,
    ordinal: i64,
}

/// The import table of the LC_DYLD_CHAINED_FIXUPS at `dataoff`; None when the symbol format is not 0
fn chained_imports(buf: &[u8], dataoff: usize) -> Result<Option<Vec<ChainedImport>>> {
    let imp_off = u32at(buf, dataoff + 8)? as usize;
    let sym_off = u32at(buf, dataoff + 12)? as usize;
    let imp_count = u32at(buf, dataoff + 16)? as usize;
    let imp_fmt = u32at(buf, dataoff + 20)?;
    let sym_fmt = u32at(buf, dataoff + 24)?;
    if sym_fmt != 0 {
        return Ok(None);
    }
    let esz = match imp_fmt {
        1 => 4,
        2 => 8,
        3 => 16,
        f => bail!("unknown chained import format {f}"),
    };
    let mut out = Vec::new();
    for i in 0..imp_count {
        let p = dataoff + imp_off + i * esz;
        let (v, width, weak_bit, name_off, ordinal) = if imp_fmt == 1 || imp_fmt == 2 {
            let v = u64::from(u32at(buf, p)?);
            (v, 4, 1u64 << 8, (v >> 9) as usize, special_ordinal((v & 0xFF) as i64, 8))
        } else {
            let v = u64at(buf, p)?;
            (v, 8, 1u64 << 16, (v >> 32) as usize, special_ordinal((v & 0xFFFF) as i64, 16))
        };
        out.push(ChainedImport { at: p, v, width, weak_bit, name: dataoff + sym_off + name_off, ordinal });
    }
    Ok(Some(out))
}

/// [(name, library ordinal, weak)] of every bind of a thin slice, from chained fixups or bind opcodes. The chained
/// fixups win when an image has both.
fn bind_imports(thin: &[u8]) -> Result<Vec<(String, i64, bool)>> {
    let mut opcodes = Vec::new();
    for (cmd, off, _) in load_commands(thin)? {
        if cmd == LC_DYLD_CHAINED_FIXUPS {
            let dataoff = u32at(thin, off + 8)? as usize;
            if let Some(imps) = chained_imports(thin, dataoff)? {
                let mut out = Vec::new();
                for im in imps {
                    out.push((cstr(thin, im.name)?, im.ordinal, im.v & im.weak_bit != 0));
                }
                return Ok(out);
            }
        } else if cmd == LC_DYLD_INFO || cmd == LC_DYLD_INFO_ONLY {
            let f = info_fields(thin, off)?;
            for (o, sz) in [(f[2], f[3]), (f[6], f[7])] {
                // bind, lazy_bind
                bind_opcodes(thin, o as usize, sz as usize, &mut opcodes)?;
            }
        }
    }
    Ok(opcodes)
}

fn info_fields(buf: &[u8], off: usize) -> Result<[u32; 10]> {
    let mut f = [0u32; 10];
    for (i, x) in f.iter_mut().enumerate() {
        *x = u32at(buf, off + 8 + 4 * i)?;
    }
    Ok(f)
}

/// the (name, ordinal, weak) every DO_BIND of a bind opcode stream resolves
fn bind_opcodes(buf: &[u8], start: usize, size: usize, out: &mut Vec<(String, i64, bool)>) -> Result<()> {
    let end = start.checked_add(size).ok_or_else(short)?;
    let mut p = start;
    let (mut name, mut ordinal, mut weak): (Option<String>, i64, bool) = (None, 0, false);
    while p < end {
        let b = u8at(buf, p)?;
        let (op, imm) = (b & 0xF0, b & 0x0F);
        p += 1;
        match op {
            0x10 => ordinal = i64::from(imm), // SET_DYLIB_ORDINAL_IMM
            0x20 => {
                // SET_DYLIB_ORDINAL_ULEB
                let (v, q) = uleb(buf, p)?;
                ordinal = v as i64;
                p = q;
            }
            0x30 => ordinal = if imm != 0 { i64::from(imm) - 16 } else { 0 }, // SET_DYLIB_SPECIAL_IMM
            0x40 => {
                // SET_SYMBOL_TRAILING_FLAGS_IMM
                let e = find0(buf, p, buf.len())?;
                name = Some(String::from_utf8_lossy(&buf[p..e]).into_owned());
                weak = imm & 1 != 0;
                p = e + 1;
            }
            0x60 | 0x70 | 0x80 => p = uleb(buf, p)?.1, // addend_sleb, segment_and_offset_uleb, add_addr_uleb
            0x90 | 0xA0 | 0xB0 | 0xC0 => {
                // the DO_BIND forms
                if op == 0xA0 {
                    p = uleb(buf, p)?.1;
                } else if op == 0xC0 {
                    p = uleb(buf, p)?.1;
                    p = uleb(buf, p)?.1;
                }
                if let Some(n) = &name {
                    out.push((n.clone(), ordinal, weak));
                }
            }
            0xD0 => {
                // THREADED (arm64e): not in x86_64 images
                if imm == 0 {
                    p = uleb(buf, p)?.1;
                }
            }
            _ => {} // 0x00 DONE, 0x50 TYPE_IMM: no operands
        }
    }
    Ok(())
}

/// Mark imports whose names are in `names` as weak: chained fixups, bind opcodes and the symbol table.
fn weaken(thin: &[u8], names: &HashSet<&str>) -> Result<Vec<u8>> {
    if names.is_empty() {
        return Ok(thin.to_vec());
    }
    let mut buf = thin.to_vec();
    for (cmd, off, _size) in load_commands(&buf)? {
        if cmd == LC_DYLD_CHAINED_FIXUPS {
            let dataoff = u32at(&buf, off + 8)? as usize;
            let Some(imps) = chained_imports(&buf, dataoff)? else { continue };
            for im in imps {
                let name = cstr(&buf, im.name)?;
                if names.contains(name.as_str()) && im.v & im.weak_bit == 0 {
                    let v = im.v | im.weak_bit;
                    buf[im.at..im.at + im.width].copy_from_slice(&v.to_le_bytes()[..im.width]);
                }
            }
        } else if cmd == LC_DYLD_INFO || cmd == LC_DYLD_INFO_ONLY {
            let f = info_fields(&buf, off)?;
            for (o, sz) in [(f[2], f[3]), (f[6], f[7])] {
                weaken_opcodes(&mut buf, o as usize, sz as usize, names)?;
            }
        } else if cmd == LC_SYMTAB {
            // keep the symbol table consistent: N_WEAK_REF on the undefined entries
            let symoff = u32at(&buf, off + 8)? as usize;
            let nsyms = u32at(&buf, off + 12)? as usize;
            let stroff = u32at(&buf, off + 16)? as usize;
            for i in 0..nsyms {
                let p = symoff + i * 16;
                let strx = u32at(&buf, p)? as usize;
                let ntype = u8at(&buf, p + 4)?;
                let desc = u16::from_le_bytes([u8at(&buf, p + 6)?, u8at(&buf, p + 7)?]);
                if ntype & 0x0E != 0 || ntype & 0x01 == 0 {
                    continue;
                }
                if names.contains(cstr(&buf, stroff + strx)?.as_str()) {
                    buf[p + 6..p + 8].copy_from_slice(&(desc | 0x40).to_le_bytes());
                }
            }
        }
    }
    Ok(buf)
}

/// Walk bind opcodes; set the weak-import flag on SET_SYMBOL_TRAILING_FLAGS_IMM for the names.
fn weaken_opcodes(buf: &mut [u8], start: usize, size: usize, names: &HashSet<&str>) -> Result<()> {
    let end = start.checked_add(size).ok_or_else(short)?;
    let mut p = start;
    // a uleb's end without decoding it, as the Python does
    let skip = |buf: &[u8], mut q: usize| -> Result<usize> {
        while u8at(buf, q)? & 0x80 != 0 {
            q += 1;
        }
        Ok(q + 1)
    };
    while p < end {
        let b = u8at(buf, p)?;
        let (op, imm) = (b & 0xF0, b & 0x0F);
        p += 1;
        match op {
            0x40 => {
                // SET_SYMBOL_TRAILING_FLAGS_IMM
                let e = find0(buf, p, buf.len())?;
                if names.contains(String::from_utf8_lossy(&buf[p..e]).as_ref()) && imm & 1 == 0 {
                    buf[p - 1] = op | imm | 1;
                }
                p = e + 1;
            }
            0x20 | 0x60 | 0x80 | 0xA0 | 0x70 => p = skip(buf, p)?, // ordinal_uleb, addend_sleb, add_addr_uleb, do_bind_add_addr_uleb, segment_and_offset_uleb
            0xC0 => p = skip(buf, skip(buf, p)?)?, // DO_BIND_ULEB_TIMES_SKIPPING_ULEB
            0xF0 => {
                // THREADED
                if imm == 0 {
                    p = skip(buf, p)?;
                }
            }
            _ => {} // 0x00 DONE, 0x10 ORDINAL_IMM, 0x30 SPECIAL_IMM, 0x50 TYPE_IMM, 0x90 DO_BIND, 0xB0 IMM_SCALED
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------------------------------
// the dyld shared cache

/// Look `name` up in the export trie `t`, following one path instead of walking the whole trie. None, or (flags,
/// re-export ordinal, re-export name) with the last two only for a re-export.
fn trie_lookup(t: &[u8], name: &[u8]) -> Result<Option<(u64, u64, String)>> {
    let (mut p, mut rest) = (0usize, name);
    loop {
        let (size, mut q) = uleb(t, p)?;
        if rest.is_empty() {
            if size == 0 {
                return Ok(None);
            }
            let (flags, q) = uleb(t, q)?;
            if flags & 8 != 0 {
                // EXPORT_SYMBOL_FLAGS_REEXPORT: ordinal, then the name in that dylib ("" = same name)
                let (o, q) = uleb(t, q)?;
                let e = find0(t, q, t.len())?;
                return Ok(Some((flags, o, String::from_utf8_lossy(&t[q..e]).into_owned())));
            }
            return Ok(Some((flags, 0, String::new())));
        }
        q = q.checked_add(to_usize(size)?).ok_or_else(short)?;
        let n = u8at(t, q)?;
        q += 1;
        let mut next = None;
        for _ in 0..n {
            let e = find0(t, q, t.len())?;
            let label = &t[q..e];
            let (off, nq) = uleb(t, e + 1)?;
            q = nq;
            if rest.starts_with(label) {
                next = Some((to_usize(off)?, label.len()));
                break;
            }
        }
        match next {
            Some((off, l)) => {
                p = off;
                rest = &rest[l..];
            }
            None => return Ok(None),
        }
    }
}

/// What the import check needs to know of the target's caches (a trait so tests need no real cache).
pub trait Images {
    fn has_image(&self, path: &str) -> bool;
    /// Does the cache image `path` export `sym`: Some(true/false), None when it cannot tell
    fn exports(&self, path: &str, sym: &str) -> Result<Option<bool>>;
}

struct ImageInfo {
    file: usize,
    start: usize,
    end: usize,
    deps: Vec<(u32, String)>,
}

/// The x86_64 dyld shared cache files in a directory (dyld_shared_cache_x86_64 and its .01 ...)
struct DyldCache {
    files: Vec<Mmap>,
    maps: Vec<(u64, u64, u64, usize)>, // vmaddr, size, fileoff, file index
    images: HashMap<String, u64>,
    info: RefCell<HashMap<String, Option<Rc<ImageInfo>>>>,
    memo: RefCell<HashMap<(String, String), Option<bool>>>,
}

impl DyldCache {
    fn open(set: &[(String, crate::inputs::Loc)]) -> Result<DyldCache> {
        let mut names: Vec<&(String, crate::inputs::Loc)> = set
            .iter()
            .filter(|(n, _)| n.starts_with("dyld_shared_cache_x86_64") && !(n.ends_with(".map") || n.ends_with(".atlas") || n.ends_with(".symbols")))
            .collect();
        names.sort_by(|a, b| a.0.cmp(&b.0));
        let where_ = set.first().map(|(_, p)| p.path.display().to_string()).unwrap_or_default();
        let (mut files, mut maps, mut main) = (Vec::new(), Vec::new(), None);
        for (_, loc) in names {
            let f = &loc.path;
            let fh = std::fs::File::open(f).with_context(|| format!("opening {}", f.display()))?;
            let mut opts = memmap2::MmapOptions::new();
            opts.offset(loc.off);
            if let Some(n) = loc.len {
                opts.len(n as usize);
            }
            // SAFETY: the cache files are read only inputs nothing else writes while the check runs
            let mm = unsafe { opts.map(&fh) }.with_context(|| format!("mapping {}", f.display()))?;
            if mm.len() < 0x20 || &mm[..7] != b"dyld_v1" {
                continue;
            }
            let moff = u32at(&mm, 0x10)? as usize;
            let mcnt = u32at(&mm, 0x14)? as usize;
            let idx = files.len();
            for i in 0..mcnt {
                let o = moff + 32 * i;
                maps.push((u64at(&mm, o)?, u64at(&mm, o + 8)?, u64at(&mm, o + 16)?, idx));
            }
            files.push(mm);
            main.get_or_insert(idx);
        }
        let Some(main) = main else { bail!("no dyld_shared_cache_x86_64 next to {where_}") };
        let m: &[u8] = &files[main];
        let (mut io, mut ic) = (u32at(m, 0x18)? as usize, u32at(m, 0x1C)? as usize);
        if ic == 0 {
            // newer header layout
            io = u32at(m, 0x1C0)? as usize;
            ic = u32at(m, 0x1C4)? as usize;
        }
        let mut images = HashMap::new();
        for i in 0..ic {
            let o = io + 32 * i;
            let addr = u64at(m, o)?;
            let po = u32at(m, o + 24)? as usize;
            images.insert(cstr(m, po)?, addr);
        }
        Ok(DyldCache { files, maps, images, info: RefCell::new(HashMap::new()), memo: RefCell::new(HashMap::new()) })
    }

    /// (file index, file offset) of a vm address
    fn at(&self, va: u64) -> Result<(usize, usize)> {
        for &(a, s, fo, f) in &self.maps {
            if a <= va && va < a.wrapping_add(s) {
                return Ok((f, to_usize(fo + va - a)?));
            }
        }
        bail!("address {va:#x} is not in the cache")
    }

    /// the image's export trie and dependencies; None when it has no export trie
    fn image(&self, path: &str) -> Result<Option<Rc<ImageInfo>>> {
        if let Some(i) = self.info.borrow().get(path) {
            return Ok(i.clone());
        }
        let (file, off) = self.at(self.images[path])?;
        let mm: &[u8] = &self.files[file];
        let ncmds = u32at(mm, off + 16)?;
        let sizeofcmds = u32at(mm, off + 20)? as usize;
        let lc = mm.get(off + 32..off + 32 + sizeofcmds).ok_or_else(short)?;
        let (mut p, mut linkedit, mut trie, mut deps) = (0usize, None, None::<(u32, u32)>, Vec::new());
        for _ in 0..ncmds {
            let cmd = u32at(lc, p)?;
            let size = u32at(lc, p + 4)? as usize;
            if cmd == 0x19 && lc.get(p + 8..p + 24).ok_or_else(short)?.split(|&c| c == 0).next() == Some(b"__LINKEDIT") {
                linkedit = Some((u64at(lc, p + 24)?, u64at(lc, p + 40)?)); // vmaddr, fileoff
            } else if cmd == 0x8000_0033 {
                // LC_DYLD_EXPORTS_TRIE
                trie = Some((u32at(lc, p + 8)?, u32at(lc, p + 12)?));
            } else if cmd == LC_DYLD_INFO || cmd == LC_DYLD_INFO_ONLY {
                // the older place of the trie
                let f = info_fields(lc, p)?;
                trie = trie.or(Some((f[8], f[9])));
            } else if DYLIB_CMDS.contains(&cmd) {
                let no = u32at(lc, p + 8)? as usize;
                let raw = clamp(lc, p + no, p + size);
                let n = raw.split(|&c| c == 0).next().unwrap_or(&[]);
                deps.push((cmd, String::from_utf8_lossy(n).into_owned()));
            }
            p += size;
        }
        let mut res = None;
        if let (Some((lva, lfo)), Some((toff, tsize))) = (linkedit, trie) {
            if tsize != 0 {
                let (tf, to) = self.at(lva.wrapping_add(u64::from(toff)).wrapping_sub(lfo))?;
                res = Some(Rc::new(ImageInfo { file: tf, start: to, end: to + tsize as usize, deps }));
            }
        }
        self.info.borrow_mut().insert(path.to_string(), res.clone());
        Ok(res)
    }

    fn raw_exports(&self, path: &str, sym: &str, depth: u32) -> Result<Option<bool>> {
        if !self.images.contains_key(path) {
            return Ok(None);
        }
        let Some(info) = self.image(path)? else { return Ok(None) };
        if depth > 8 {
            return Ok(None);
        }
        let mm: &[u8] = &self.files[info.file];
        let trie = mm.get(info.start..info.end).ok_or_else(short)?;
        if let Some((flags, ordinal, name)) = trie_lookup(trie, sym.as_bytes())? {
            if flags & 8 == 0 {
                return Ok(Some(true));
            }
            if !(0 < ordinal && ordinal as usize <= info.deps.len()) {
                return Ok(None);
            }
            let dep = &info.deps[ordinal as usize - 1].1;
            return self.exports(dep, if name.is_empty() { sym } else { &name }, depth + 1);
        }
        let mut answer = Some(false);
        for (cmd, dep) in &info.deps {
            if *cmd == LC_REEXPORT_DYLIB {
                match self.exports(dep, sym, depth + 1)? {
                    Some(true) => return Ok(Some(true)),
                    None => answer = None, // a re-exported library we cannot see might have it
                    Some(false) => {}
                }
            }
        }
        Ok(answer)
    }

    fn exports(&self, path: &str, sym: &str, depth: u32) -> Result<Option<bool>> {
        let key = (path.to_string(), sym.to_string());
        if let Some(r) = self.memo.borrow().get(&key) {
            return Ok(*r);
        }
        let r = self.raw_exports(path, sym, depth)?;
        self.memo.borrow_mut().insert(key, r);
        Ok(r)
    }
}

/// The target's dyld caches: the system one and the DriverKit one (a dext links its own set of libraries)
pub struct CacheSet {
    caches: Vec<DyldCache>,
}

impl CacheSet {
    pub fn open(sets: &[Vec<(String, crate::inputs::Loc)>]) -> Result<CacheSet> {
        let mut caches = Vec::new();
        for set in sets {
            // part of a larger file is there by its record: with `--store target` that file is a partition, not a regular file
            if set.iter().any(|(n, p)| n == "dyld_shared_cache_x86_64" && (p.is_part() || p.path.is_file())) {
                caches.push(DyldCache::open(set)?);
            }
        }
        if caches.is_empty() {
            bail!("no x86_64 dyld shared cache to check imports against");
        }
        Ok(CacheSet { caches })
    }
}

impl Images for CacheSet {
    fn has_image(&self, path: &str) -> bool {
        self.caches.iter().any(|c| c.images.contains_key(path))
    }

    fn exports(&self, path: &str, sym: &str) -> Result<Option<bool>> {
        for c in &self.caches {
            if c.images.contains_key(path) {
                return c.exports(path, sym, 0);
            }
        }
        Ok(None)
    }
}

// ---------------------------------------------------------------------------------------------------------------
// what the root ships

/// Does the root ship a file at a dylib's install name? Symlinks are followed inside each layer.
pub(crate) struct Shipped<'a> {
    layers: &'a [Layer],
    aot: &'a HashSet<String>,
    cache: &'a dyn Images,
    memo: RefCell<HashMap<String, bool>>,
}

impl Shipped<'_> {
    /// rel with symlinks resolved inside `root` (absolute targets stay in it); the tail past the first missing
    /// component is kept as is
    pub(crate) fn real(root: &Path, rel: &str) -> String {
        let mut todo: Vec<String> = rel.split('/').filter(|c| !c.is_empty()).map(String::from).collect();
        todo.reverse(); // a stack: the next component is last
        let (mut done, mut hops): (Vec<String>, u32) = (Vec::new(), 0);
        while let Some(c) = todo.pop() {
            if c == "." {
                continue;
            }
            if c == ".." {
                done.pop();
                continue;
            }
            let mut p = root.to_path_buf();
            for d in &done {
                p.push(d);
            }
            p.push(&c);
            let link = if hops < 40 { std::fs::symlink_metadata(&p).ok().filter(|m| m.file_type().is_symlink()).and_then(|_| std::fs::read_link(&p).ok()) } else { None };
            match link {
                Some(t) => {
                    hops += 1;
                    let t = t.to_string_lossy().into_owned();
                    if t.starts_with('/') {
                        done.clear();
                    }
                    for x in t.split('/').filter(|x| !x.is_empty()).rev() {
                        todo.push(x.to_string());
                    }
                }
                None => done.push(c),
            }
        }
        done.join("/")
    }

    /// Some(true/false), or None for @rpath-style names that cannot be judged
    fn present(&self, path: &str) -> Option<bool> {
        if path.starts_with('@') {
            return None;
        }
        if let Some(&r) = self.memo.borrow().get(path) {
            return Some(r);
        }
        let r = self.is_present(path);
        self.memo.borrow_mut().insert(path.to_string(), r);
        Some(r)
    }

    fn is_present(&self, path: &str) -> bool {
        let rel = path.trim_start_matches('/');
        if self.cache.has_image(&format!("/{rel}")) || self.aot.contains(rel) {
            return true;
        }
        for layer in self.layers {
            let (real, f) = match layer {
                Layer::Dir(root) => {
                    let real = Self::real(root, rel);
                    let f = root.join(&real);
                    (real, f.is_file().then(|| crate::inputs::Loc::whole(f)))
                }
                Layer::Part(p) => {
                    let real = p.real(rel);
                    let f = p.file(&real);
                    (real, f)
                }
            };
            if self.cache.has_image(&format!("/{real}")) || self.aot.contains(&real) {
                return true;
            }
            if let Some(f) = f {
                // plain File::open as before (an owner-unreadable file counts as not shipped)
                let Ok(head) = (|| -> std::io::Result<Vec<u8>> {
                    use std::io::{Read, Seek, SeekFrom};
                    let mut fh = std::fs::File::open(&f.path)?;
                    fh.seek(SeekFrom::Start(f.off))?;
                    let mut head = Vec::new();
                    fh.take(f.len.unwrap_or(u64::MAX).min(4096)).read_to_end(&mut head)?;
                    Ok(head)
                })() else {
                    continue;
                };
                if has_x86_slice(&head) {
                    return true;
                }
            }
        }
        false
    }
}

// ---------------------------------------------------------------------------------------------------------------
// the check

struct Checker<'a> {
    cache: &'a dyn Images,
    shipped: Shipped<'a>,
}

impl Checker<'_> {
    /// dylibs to make weak, imports to make weak, dylibs missing that cannot be weak: all empty when the slice is
    /// fine. Weak dylibs and imports are left alone, and so are @rpath names.
    fn plan(&self, thin: &[u8]) -> Result<Plan> {
        if !CHECKED_TYPES.contains(&filetype(thin)?) {
            return Ok(Plan::default());
        }
        let deps = dylibs(thin)?;
        let gone: Vec<usize> = (1..=deps.len()).filter(|&o| self.shipped.present(&deps[o - 1].1) == Some(false)).collect();
        let mut plan = Plan::default();
        for &o in &gone {
            match deps[o - 1].0 {
                LC_LOAD_DYLIB => plan.dylibs.push(deps[o - 1].1.clone()),
                LC_REEXPORT_DYLIB | LC_LOAD_UPWARD_DYLIB => plan.stuck.push(deps[o - 1].1.clone()),
                _ => {}
            }
        }
        for (name, ordinal, weak) in bind_imports(thin)? {
            if weak || !(0 < ordinal && ordinal as usize <= deps.len()) {
                continue;
            }
            let (cmd, lib) = &deps[ordinal as usize - 1];
            if gone.contains(&(ordinal as usize)) {
                if *cmd != LC_REEXPORT_DYLIB && *cmd != LC_LOAD_UPWARD_DYLIB {
                    plan.imports.push((name, lib.clone()));
                }
            } else if self.cache.exports(lib, &name)? == Some(false) {
                plan.imports.push((name, lib.clone()));
            }
        }
        Ok(plan)
    }

    /// (changed bytes or None when nothing needed changing, one note per change for the build log)
    fn fix(&self, rel: &str, thin: &[u8], signer: &Signer) -> Result<(Option<Vec<u8>>, Vec<String>)> {
        let plan = match self.plan(thin) {
            Ok(p) => p,
            Err(e) => return Ok((None, vec![format!("checkfailed {rel} {e}")])),
        };
        let mut notes: Vec<String> = plan.stuck.iter().map(|n| format!("unfixable {rel} {n}")).collect();
        if plan.dylibs.is_empty() && plan.imports.is_empty() {
            return Ok((None, notes));
        }
        let out = match weaken_dylibs(thin, &plan.dylibs.iter().map(String::as_str).collect())
            .and_then(|o| weaken(&o, &plan.imports.iter().map(|(s, _)| s.as_str()).collect()))
        {
            Ok(o) => o,
            Err(e) => return Ok((None, vec![format!("checkfailed {rel} {e}")])),
        };
        let base = rel.rsplit('/').next().unwrap_or(rel);
        let out = signer(thin, out, base).with_context(|| format!("signing {rel}"))?;
        notes.extend(plan.dylibs.iter().map(|n| format!("weakdylib {rel} {n}")));
        let uniq: BTreeSet<&(String, String)> = plan.imports.iter().collect();
        notes.extend(uniq.into_iter().map(|(s, l)| format!("weakimport {rel} {l} {s}")));
        Ok((Some(out), notes))
    }
}

fn with_checker<T>(inp: &Inputs, f: impl FnOnce(&Checker) -> Result<T>) -> Result<T> {
    let cache = CacheSet::open(&inp.caches)?;
    let shipped = Shipped { layers: &inp.layers, aot: &inp.aot_paths, cache: &cache, memo: RefCell::new(HashMap::new()) };
    f(&Checker { cache: &cache, shipped })
}

/// What the shipped check answers for each install name (None for @rpath-style names), for comparing two ways of
/// looking at the same inputs (a host tree and its entry list).
pub fn shipped_answers(inp: &Inputs, names: &[String]) -> Result<Vec<Option<bool>>> {
    with_checker(inp, |c| Ok(names.iter().map(|n| c.shipped.present(n)).collect()))
}

/// The install names a thin Mach-O file links (empty for anything else).
pub fn install_names(data: &[u8]) -> Vec<String> {
    if !is_thin(data) {
        return Vec::new();
    }
    dylibs(data).map(|d| d.into_iter().map(|(_, n)| n).collect()).unwrap_or_default()
}

/// What would be made weak in a thin x86_64 file (nothing for anything else).
pub fn check(file: &Path, inp: &Inputs) -> Result<Plan> {
    let data = std::fs::read(file).with_context(|| format!("reading {}", file.display()))?;
    if !is_thin(&data) {
        return Ok(Plan::default());
    }
    with_checker(inp, |c| c.plan(&data))
}

/// Weaken the m27aot builds listed in `aotdir`/list.tsv in place.
pub fn run(aotdir: &Path, inp: &Inputs) -> Result<Summary> {
    run_with(aotdir, inp, &|orig, changed, fallback| sign_with_m27aot(&inp.m27aot, orig, changed, fallback))
}

fn run_with(aotdir: &Path, inp: &Inputs, signer: &Signer) -> Result<Summary> {
    let tsv = aotdir.join("list.tsv");
    let text = std::fs::read_to_string(&tsv).with_context(|| format!("reading {}", tsv.display()))?;
    let mut rows = Vec::new();
    for l in text.lines().filter(|l| !l.trim().is_empty()) {
        match l.split('\t').collect::<Vec<_>>()[..] {
            [rel, fname] => rows.push((rel, fname)),
            _ => bail!("{}: expected rel<TAB>file, got {l:?}", tsv.display()),
        }
    }
    let mut sum = Summary { total: rows.len(), ..Summary::default() };
    with_checker(inp, |chk| {
        for (rel, fname) in rows {
            let p = aotdir.join(fname);
            let data = std::fs::read(&p).with_context(|| format!("reading {}", p.display()))?;
            if !is_thin(&data) {
                continue;
            }
            let (out, notes) = chk.fix(rel, &data, signer)?;
            for n in &notes {
                ev::log(n);
            }
            sum.notes.extend(notes.iter().cloned());
            let Some(out) = out else { continue };
            sum.changed += 1;
            sum.dylibs += notes.iter().filter(|n| n.starts_with("weakdylib")).count();
            sum.imports += notes.iter().filter(|n| n.starts_with("weakimport")).count();
            let perms = std::fs::metadata(&p)?.permissions();
            let mut tmp = p.clone().into_os_string();
            tmp.push(".tmp");
            let tmp = PathBuf::from(tmp);
            std::fs::write(&tmp, &out).with_context(|| format!("writing {}", tmp.display()))?;
            std::fs::set_permissions(&tmp, perms)?;
            std::fs::rename(&tmp, &p).with_context(|| format!("replacing {}", p.display()))?;
        }
        Ok(())
    })?;
    ev::log(format!("importcheck: {} of {} builds changed: {} dylibs, {} imports made weak", sum.changed, sum.total, sum.dylibs, sum.imports));
    Ok(sum)
}

// ---------------------------------------------------------------------------------------------------------------
// signing (m27aot, as the Python shim)

static TMP_N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Result<TempDir> {
        let n = TMP_N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let d = std::env::temp_dir().join(format!("anathema-importcheck-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&d)?;
        Ok(TempDir(d))
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// `changed` signed ad hoc with the identifier and entitlements of `original`'s signature. The identity must be read
/// from the original: once the bytes change its signature no longer validates.
/// The signing identifier and the XML entitlements in a thin Mach-O's own code signature (LC_CODE_SIGNATURE:
/// the CodeDirectory's identifier, the entitlements blob 0xfade7171).
pub fn signature_of(thin: &[u8]) -> Result<(Option<String>, Option<Vec<u8>>)> {
    const LC_CODE_SIGNATURE: u32 = 0x1d;
    let Some(&(_, off, _)) = load_commands(thin)?.iter().find(|c| c.0 == LC_CODE_SIGNATURE) else { return Ok((None, None)) };
    let (dataoff, datasize) = (to_usize(u32at(thin, off + 8)? as u64)?, to_usize(u32at(thin, off + 12)? as u64)?);
    let sb = thin.get(dataoff..dataoff + datasize).ok_or_else(short)?;
    let be = |at: usize| -> Result<u32> { Ok(u32::from_be_bytes(sb.get(at..at + 4).ok_or_else(short)?.try_into().unwrap())) };
    if be(0)? != 0xFADE_0CC0 {
        return Ok((None, None));
    }
    let (mut ident, mut ents) = (None, None);
    for i in 0..be(8)? as usize {
        let (slot, at) = (be(12 + 8 * i)?, be(16 + 8 * i)? as usize);
        match (slot, be(at)?) {
            (0, 0xFADE_0C02) => {
                let io = be(at + 20)? as usize;
                ident = Some(cstr(sb, at + io)?);
            }
            (5, 0xFADE_7171) => {
                let len = be(at + 4)? as usize;
                ents = Some(sb.get(at + 8..at + len).ok_or_else(short)?.to_vec());
            }
            _ => {}
        }
    }
    Ok((ident, ents))
}

fn sign_with_m27aot(m27aot: &Path, original: &[u8], changed: Vec<u8>, fallback: &str) -> Result<Vec<u8>> {
    use std::process::Command;
    let tmp = TempDir::new()?;
    // the build's own signature says who it is and what it may do: re-signing must keep both. (m27aot's --dump-ident
    // and --dump-ents read arm64 files only; on these x86_64 builds they answered nothing, and every weakened
    // program lost its entitlements: loginwindow got no session from WindowServer and quit, so no desktop.)
    let (own_ident, own_ents) = signature_of(original).unwrap_or((None, None));
    let ident = own_ident.unwrap_or_default();
    let ents = match own_ents {
        Some(x) => {
            let p = tmp.0.join("ents.plist");
            std::fs::write(&p, x)?;
            Some(p)
        }
        None => None,
    };
    let bin = tmp.0.join("bin");
    std::fs::write(&bin, &changed)?;
    let mut cmd = Command::new(m27aot);
    crate::root::keep_requirements(&mut cmd);
    cmd.arg("--sign").arg(&bin).arg("--ident").arg(if ident.is_empty() { fallback } else { &ident });
    if let Some(e) = &ents {
        cmd.arg("--entitlements").arg(e);
    }
    let r = cmd.output().with_context(|| format!("running {}", m27aot.display()))?;
    if !r.status.success() {
        let err = String::from_utf8_lossy(&r.stderr);
        bail!("m27aot --sign failed: {}", err.trim().chars().take(200).collect::<String>());
    }
    Ok(std::fs::read(&bin)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Mock(HashMap<String, HashSet<String>>);

    impl Images for Mock {
        fn has_image(&self, path: &str) -> bool {
            self.0.contains_key(path)
        }
        fn exports(&self, path: &str, sym: &str) -> Result<Option<bool>> {
            Ok(self.0.get(path).map(|s| s.contains(sym)))
        }
    }

    fn mock() -> Mock {
        let mut m = HashMap::new();
        m.insert("/usr/lib/libhere.dylib".to_string(), ["_have".to_string()].into_iter().collect());
        Mock(m)
    }

    fn dylib_cmd(cmd: u32, name: &str) -> Vec<u8> {
        let mut nm = name.as_bytes().to_vec();
        nm.push(0);
        while (24 + nm.len()) % 8 != 0 {
            nm.push(0);
        }
        let mut v = Vec::new();
        for x in [cmd, (24 + nm.len()) as u32, 24, 2, 0x10000, 0x10000] {
            v.extend(x.to_le_bytes());
        }
        v.extend(nm);
        v
    }

    /// thin x86_64 Mach-O: the dylib load commands, then chained fixups (format 1) for `imports`
    /// [(name, ordinal, weak)] or a LC_DYLD_INFO_ONLY whose bind stream is `opcodes`
    fn macho(filetype: u32, deps: &[(u32, &str)], imports: Option<&[(&str, u32, bool)]>, opcodes: Option<&[u8]>) -> Vec<u8> {
        let mut cmds: Vec<Vec<u8>> = deps.iter().map(|&(c, n)| dylib_cmd(c, n)).collect();
        let fixed: usize = cmds.iter().map(Vec::len).sum::<usize>() + if imports.is_some() { 16 } else if opcodes.is_some() { 48 } else { 0 };
        let mut data = Vec::new();
        if let Some(imps) = imports {
            let dataoff = 32 + fixed;
            let mut names = vec![0u8];
            let mut offs = Vec::new();
            for (n, _, _) in imps {
                offs.push(names.len() as u32);
                names.extend(n.as_bytes());
                names.push(0);
            }
            let imp_off = 36u32;
            let sym_off = imp_off + 4 * imps.len() as u32;
            for x in [0, 32, imp_off, sym_off, imps.len() as u32, 1, 0, 0, 0] {
                data.extend(x.to_le_bytes());
            }
            for ((_, o, w), no) in imps.iter().zip(offs) {
                data.extend(((o & 0xFF) | (u32::from(*w) << 8) | (no << 9)).to_le_bytes());
            }
            data.extend(names);
            let mut c = Vec::new();
            for x in [LC_DYLD_CHAINED_FIXUPS, 16, dataoff as u32, data.len() as u32] {
                c.extend(x.to_le_bytes());
            }
            cmds.push(c);
        } else if let Some(ops) = opcodes {
            let dataoff = 32 + fixed;
            let mut c = Vec::new();
            for x in [LC_DYLD_INFO_ONLY, 48, 0, 0, dataoff as u32, ops.len() as u32, 0, 0, 0, 0, 0, 0] {
                c.extend(x.to_le_bytes());
            }
            cmds.push(c);
            data = ops.to_vec();
        }
        let body: Vec<u8> = cmds.concat();
        let mut out = Vec::new();
        for x in [MH_MAGIC_64, CPU_X86_64, 3, filetype, cmds.len() as u32, body.len() as u32, 0, 0] {
            out.extend(x.to_le_bytes());
        }
        out.extend(body);
        out.extend(data);
        out
    }

    fn with<T>(f: impl FnOnce(&Checker) -> T) -> T {
        let cache = mock();
        let aot = HashSet::new();
        let shipped = Shipped { layers: &[], aot: &aot, cache: &cache, memo: RefCell::new(HashMap::new()) };
        f(&Checker { cache: &cache, shipped })
    }

    fn identity(_orig: &[u8], changed: Vec<u8>, _fallback: &str) -> Result<Vec<u8>> {
        Ok(changed)
    }

    const GONE: &str = "/usr/lib/libgone.dylib";
    const HERE: &str = "/usr/lib/libhere.dylib";

    #[test]
    fn missing_dylib_is_weakened() {
        let m = macho(MH_EXECUTE, &[(LC_LOAD_DYLIB, GONE), (LC_LOAD_DYLIB, HERE)], Some(&[("_x", 1, false), ("_have", 2, false)]), None);
        with(|c| {
            let plan = c.plan(&m).unwrap();
            assert_eq!(plan.dylibs, vec![GONE.to_string()]);
            assert_eq!(plan.imports, vec![("_x".to_string(), GONE.to_string())]);
            let (out, notes) = c.fix("usr/bin/t", &m, &identity).unwrap();
            let out = out.expect("changed");
            let deps = dylibs(&out).unwrap();
            assert_eq!(deps[0].0, LC_LOAD_WEAK_DYLIB);
            assert_eq!(deps[1].0, LC_LOAD_DYLIB);
            let binds = bind_imports(&out).unwrap();
            assert_eq!(binds, vec![("_x".to_string(), 1, true), ("_have".to_string(), 2, false)]);
            assert_eq!(notes, vec![format!("weakdylib usr/bin/t {GONE}"), format!("weakimport usr/bin/t {GONE} _x")]);
            // a second pass over the fixed file has nothing left to do except the weak dylib's (weak) imports
            assert!(c.plan(&out).unwrap().dylibs.is_empty());
        });
    }

    #[test]
    fn missing_symbol_gets_weak_flag() {
        with(|c| {
            let m_here = macho(MH_DYLIB, &[(LC_LOAD_DYLIB, HERE)], None, Some(&[&[0x11u8][..], &[0x40], b"_gone\0", &[0x90], &[0x40], b"_have\0", &[0x90, 0x00]].concat()));
            let plan = c.plan(&m_here).unwrap();
            assert_eq!(plan.imports, vec![("_gone".to_string(), HERE.to_string())]);
            assert!(plan.dylibs.is_empty());
            let (out, _) = c.fix("usr/lib/t.dylib", &m_here, &identity).unwrap();
            let out = out.expect("changed");
            assert_eq!(bind_imports(&out).unwrap(), vec![("_gone".to_string(), 1, true), ("_have".to_string(), 1, false)]);
            // the flag is the low bit of the SET_SYMBOL opcode
            let at = out.windows(6).position(|w| w == b"_gone\0").unwrap();
            assert_eq!(out[at - 1], 0x41);
        });
    }

    #[test]
    fn clean_binary_is_untouched() {
        let m = macho(MH_EXECUTE, &[(LC_LOAD_DYLIB, HERE)], Some(&[("_have", 1, false)]), None);
        with(|c| {
            assert_eq!(c.plan(&m).unwrap(), Plan::default());
            let (out, notes) = c.fix("usr/bin/t", &m, &|_, _, _| panic!("must not sign")).unwrap();
            assert!(out.is_none() && notes.is_empty());
        });
    }

    #[test]
    fn rpath_is_never_judged() {
        let m = macho(MH_EXECUTE, &[(LC_LOAD_DYLIB, "@rpath/libfoo.dylib")], Some(&[("_foo", 1, false)]), None);
        with(|c| assert_eq!(c.plan(&m).unwrap(), Plan::default()));
    }

    #[test]
    fn reexport_that_is_missing_is_stuck() {
        let m = macho(MH_DYLIB, &[(LC_REEXPORT_DYLIB, GONE), (LC_LOAD_WEAK_DYLIB, "/usr/lib/libweak.dylib")], Some(&[("_x", 1, false)]), None);
        with(|c| {
            let plan = c.plan(&m).unwrap();
            assert_eq!(plan.stuck, vec![GONE.to_string()]);
            assert!(plan.dylibs.is_empty() && plan.imports.is_empty());
        });
    }

    #[test]
    fn kexts_and_fat_are_skipped() {
        let m = macho(11, &[(LC_LOAD_DYLIB, GONE)], None, None);
        with(|c| assert_eq!(c.plan(&m).unwrap(), Plan::default()));
        assert!(!is_thin(&[0xCA, 0xFE, 0xBA, 0xBE, 0, 0, 0, 2]));
        assert!(is_thin(&m));
    }

    #[test]
    fn trie_lookup_follows_labels_and_reexports() {
        // root -> "_a" (terminal, flags 0, addr 0x10) and "_b" (re-export of ordinal 1, same name)
        // node 0: no terminal, 1 child "_" -> node at 6; node at 6: no terminal, 2 children a, b
        let mut t = vec![0u8, 1];
        t.extend(b"_\0");
        t.push(5); // offset of the child node
        assert_eq!(t.len(), 5);
        t.extend([0, 2]); // node at 5: no terminal, two children
        t.extend(b"a\0");
        let a_off_at = t.len();
        t.push(0);
        t.extend(b"b\0");
        let b_off_at = t.len();
        t.push(0);
        let a = t.len();
        t.extend([3, 0, 0x10, 0x00]); // size 3: flags 0, addr 0x10, then 0 children
        t.push(0);
        let b = t.len();
        t.extend([3, 8, 1, 0]); // size 3: flags 8, ordinal 1, empty name; 0 children
        t.push(0);
        t[a_off_at] = a as u8;
        t[b_off_at] = b as u8;
        assert_eq!(trie_lookup(&t, b"_a").unwrap(), Some((0, 0, String::new())));
        assert_eq!(trie_lookup(&t, b"_b").unwrap(), Some((8, 1, String::new())));
        assert_eq!(trie_lookup(&t, b"_c").unwrap(), None);
        assert_eq!(trie_lookup(&t, b"_").unwrap(), None);
    }

    /// `--store target` leaves the cache on the target's partition, and a device is not a regular file. /dev/null stands
    /// in for one: it holds no cache, but it must be opened and judged, not passed over.
    #[test]
    #[cfg(unix)]
    fn a_cache_on_a_device_is_looked_at() {
        let at = |path: &str, len| vec![("dyld_shared_cache_x86_64".to_string(), crate::inputs::Loc { path: path.into(), off: 0, len })];
        let said = |set| CacheSet::open(&[set]).err().unwrap().to_string();
        let none = "no x86_64 dyld shared cache to check imports against";
        assert_ne!(said(at("/dev/null", Some(64))), none);
        assert_eq!(said(at("/nonexistent/cache", None)), none);
    }

    /// Against the Rosetta cryptex of this Mac, when it is there: `cargo test -- --ignored real_cache`
    #[test]
    #[ignore]
    fn real_cache() {
        let d = PathBuf::from("/System/Volumes/Preboot/Cryptexes/Rosetta/System/Library/dyld");
        let cache = CacheSet::open(&[cache_files(&d)]).unwrap();
        assert!(cache.has_image("/usr/lib/libSystem.B.dylib"));
        assert_eq!(cache.exports("/usr/lib/libSystem.B.dylib", "_malloc").unwrap(), Some(true));
        assert_eq!(cache.exports("/usr/lib/libSystem.B.dylib", "_definitely_not_a_symbol").unwrap(), Some(false));
        if let Ok(files) = std::env::var("IC_FILES") {
            let inp = Inputs {
                caches: vec![cache_files(Path::new("/System/Volumes/Preboot/Cryptexes/Rosetta/System/Library/dyld"))],
                layers: vec![],
                aot_paths: HashSet::new(),
                m27aot: PathBuf::new(),
            };
            for f in files.split(',') {
                let p = check(Path::new(f), &inp).unwrap();
                let mut s: Vec<_> = p.imports.iter().collect::<BTreeSet<_>>().into_iter().collect();
                s.truncate(3);
                println!("{f} {} {} {} {s:?}", p.dylibs.len(), p.imports.len(), p.stuck.len());
            }
        }
    }

    /// The identifier and entitlements come back from a thin x86_64 file's own signature (what re-signing keeps).
    #[test]
    fn signature_of_reads_ident_and_ents() {
        let ents = b"<?xml version=\"1.0\"?><plist><dict><key>com.apple.private.sessionowner.spi</key><true/></dict></plist>".to_vec();
        let ident = b"com.apple.logind\0";
        // CodeDirectory: magic, length, version, flags, hashOffset, identOffset(20) ...
        let mut cd = vec![0u8; 48];
        cd[0..4].copy_from_slice(&0xFADE_0C02u32.to_be_bytes());
        cd[20..24].copy_from_slice(&48u32.to_be_bytes());
        cd.extend_from_slice(ident);
        let l = cd.len() as u32;
        cd[4..8].copy_from_slice(&l.to_be_bytes());
        let mut eb = 0xFADE_7171u32.to_be_bytes().to_vec();
        eb.extend(((ents.len() + 8) as u32).to_be_bytes());
        eb.extend(&ents);
        let mut sb = 0xFADE_0CC0u32.to_be_bytes().to_vec();
        let start = 12 + 16;
        sb.extend(((start + cd.len() + eb.len()) as u32).to_be_bytes());
        sb.extend(2u32.to_be_bytes());
        sb.extend(0u32.to_be_bytes());
        sb.extend((start as u32).to_be_bytes());
        sb.extend(5u32.to_be_bytes());
        sb.extend(((start + cd.len()) as u32).to_be_bytes());
        sb.extend(&cd);
        sb.extend(&eb);
        // thin x86_64 header with one load command, LC_CODE_SIGNATURE pointing at the blob
        let mut m = vec![0u8; 32];
        m[0..4].copy_from_slice(&0xFEED_FACFu32.to_le_bytes());
        m[4..8].copy_from_slice(&0x0100_0007u32.to_le_bytes());
        m[12..16].copy_from_slice(&MH_EXECUTE.to_le_bytes());
        m[16..20].copy_from_slice(&1u32.to_le_bytes());
        m[20..24].copy_from_slice(&16u32.to_le_bytes());
        let dataoff = 32 + 16;
        for w in [0x1du32, 16, dataoff as u32, sb.len() as u32] {
            m.extend(w.to_le_bytes());
        }
        m.extend(&sb);
        let (i, e) = signature_of(&m).unwrap();
        assert_eq!(i.as_deref(), Some("com.apple.logind"));
        assert_eq!(e.as_deref(), Some(&ents[..]));
        // an unsigned file: nothing, no error
        let mut u = m[..32].to_vec();
        u[16..20].copy_from_slice(&0u32.to_le_bytes());
        u[20..24].copy_from_slice(&0u32.to_le_bytes());
        assert_eq!(signature_of(&u).unwrap(), (None, None));
        // a real build, when given: IC_SIG_FILE=path cargo test signature_of -- --nocapture
        if let Ok(f) = std::env::var("IC_SIG_FILE") {
            let (i, e) = signature_of(&std::fs::read(f).unwrap()).unwrap();
            println!("ident {i:?}, entitlements {} bytes", e.map(|x| x.len()).unwrap_or(0));
        }
    }
}
