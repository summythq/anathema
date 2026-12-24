//! The build-time trust cache: the cdhashes of the programs this build put on the system volume, for AnathemaAMFI
//! to answer AMFI call 95 ("is this cdhash in a trust cache?") with, so that `anchor apple` requirements pass for
//! exactly these binaries (clean-room spec 04-design.md, owner decisions D1, D6 and Q1).
//!
//! What goes in, each slice by the cdhash it has in the finished tree:
//!   - every x86_64 slice m27aot produced: recognised by its cdhash, which must be one of the payload's aot outputs
//!     (aot/list.tsv and its files; ad hoc, pages verify), wherever the install step put it,
//!   - every x86_64 slice Apple ships that we install unchanged (Apple's CMS signature, page hashes still matching),
//!   - every x86_64 slice of an Apple binary our build patched and re-signed ad hoc (importcheck's weakened imports,
//!     m27-apply's patches, ...): the source tree (`orig_root`, the extracted 27.3 system) has an Apple-signed original
//!     at the same path, under the same signing identifier (owner decision Q1).
//! Nothing else: our own helpers (no Apple original at their path), unsigned files and third-party code stay out.
//!
//! File format (ours, little-endian; mirrors the published v1 trust cache entry):
//!   header  32 bytes: "ANTC", version u32 = 1, build UUID (16 bytes, RFC 4122 byte order: the hex digits of the
//!           text form in order), entry count u32, reserved u32 = 0
//!   entries count x 22 bytes: cdhash (20), hash type (1: 1 SHA-1, 2 SHA-256, 3 SHA-256 truncated, 4 SHA-384,
//!           5 SHA-512),
//!           flags (1: bit 0 m27aot output, bit 1 Apple original shipped unchanged, bit 2 do not mark platform at
//!           exec, bit 3 Apple binary our build patched and re-signed); sorted ascending by cdhash, no duplicates
//!   trailer SHA-256 of everything before it (a corruption check, not a signature)
//! The same bytes are compiled into AnathemaAMFI (tools/m27/kext/AnathemaAMFI/trustcache.c reads them).

use anyhow::{bail, ensure, Context, Result};
use sha1::Digest;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

pub const MAGIC: &[u8; 4] = b"ANTC";
pub const VERSION: u32 = 1;
pub const HEADER_LEN: usize = 32;
pub const ENTRY_LEN: usize = 22;
pub const TRAILER_LEN: usize = 32;
/// more than any system volume has Mach-O slices; the kext refuses bigger tables too
pub const MAX_ENTRIES: usize = 1 << 20;

pub const FLAG_M27AOT: u8 = 1;
pub const FLAG_APPLE: u8 = 2;
pub const FLAG_NO_PLATFORM: u8 = 4;
pub const FLAG_APPLE_PATCHED: u8 = 8;

pub const HASH_SHA1: u8 = 1;
pub const HASH_SHA256: u8 = 2;
pub const HASH_SHA256_TRUNCATED: u8 = 3;
pub const HASH_SHA384: u8 = 4;
/// 27.3's Security.framework ranks it first, the kernel does not use it (spec 05-answers Q2); listed so the userland
/// answer is right for any Apple signature that has one
pub const HASH_SHA512: u8 = 5;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Entry {
    pub cdhash: [u8; 20],
    pub hash_type: u8,
    pub flags: u8,
}

/// "11111111-2222-3333-4444-555555555555" -> its 16 bytes in text order
pub fn parse_uuid(s: &str) -> Result<[u8; 16]> {
    let h: String = s.trim().chars().filter(|&c| c != '-').collect();
    ensure!(h.len() == 32 && s.trim().len() == 36 && h.chars().all(|c| c.is_ascii_hexdigit()), "not a uuid: {s:?}");
    let mut u = [0u8; 16];
    for (i, b) in u.iter_mut().enumerate() {
        *b = u8::from_str_radix(&h[2 * i..2 * i + 2], 16)?;
    }
    Ok(u)
}

pub fn uuid_text(u: &[u8; 16]) -> String {
    let h = crate::hash::hex(u).to_uppercase();
    format!("{}-{}-{}-{}-{}", &h[0..8], &h[8..12], &h[12..16], &h[16..20], &h[20..32])
}

/// The file for these entries: sorted, the flags of a cdhash seen more than once (the same binary at two paths)
/// merged. Two hash types for one cdhash would be a 160-bit collision: refused.
pub fn encode(uuid: &[u8; 16], entries: &[Entry]) -> Result<Vec<u8>> {
    let mut by: BTreeMap<[u8; 20], Entry> = BTreeMap::new();
    for e in entries {
        ensure!((HASH_SHA1..=HASH_SHA512).contains(&e.hash_type), "hash type {} unknown", e.hash_type);
        match by.get_mut(&e.cdhash) {
            Some(old) => {
                ensure!(old.hash_type == e.hash_type, "cdhash {} listed with hash types {} and {}", crate::hash::hex(&e.cdhash), old.hash_type, e.hash_type);
                old.flags |= e.flags;
            }
            None => {
                by.insert(e.cdhash, *e);
            }
        }
    }
    ensure!(by.len() <= MAX_ENTRIES, "{} entries, more than {MAX_ENTRIES}", by.len());
    let mut out = Vec::with_capacity(HEADER_LEN + by.len() * ENTRY_LEN + TRAILER_LEN);
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&VERSION.to_le_bytes());
    out.extend_from_slice(uuid);
    out.extend_from_slice(&(by.len() as u32).to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    for e in by.values() {
        out.extend_from_slice(&e.cdhash);
        out.push(e.hash_type);
        out.push(e.flags);
    }
    let t = sha2::Sha256::digest(&out);
    out.extend_from_slice(&t);
    Ok(out)
}

/// Read a file back with every check the kext makes (fail closed: any error means no table at all).
pub fn decode(b: &[u8]) -> Result<([u8; 16], Vec<Entry>)> {
    ensure!(b.len() >= HEADER_LEN + TRAILER_LEN, "too short ({} bytes)", b.len());
    ensure!(&b[0..4] == MAGIC, "bad magic");
    let le = |o: usize| u32::from_le_bytes(b[o..o + 4].try_into().unwrap());
    ensure!(le(4) == VERSION, "version {} (want {VERSION})", le(4));
    let n = le(24) as usize;
    ensure!(le(28) == 0, "reserved field is not 0");
    ensure!(n <= MAX_ENTRIES, "{n} entries, more than {MAX_ENTRIES}");
    ensure!(b.len() == HEADER_LEN + n * ENTRY_LEN + TRAILER_LEN, "size {} does not fit {n} entries", b.len());
    let body = &b[..b.len() - TRAILER_LEN];
    ensure!(sha2::Sha256::digest(body)[..] == b[body.len()..], "trailer checksum does not match");
    let uuid: [u8; 16] = b[8..24].try_into().unwrap();
    let mut v: Vec<Entry> = Vec::with_capacity(n);
    for i in 0..n {
        let e = &b[HEADER_LEN + i * ENTRY_LEN..][..ENTRY_LEN];
        let ent = Entry { cdhash: e[..20].try_into().unwrap(), hash_type: e[20], flags: e[21] };
        if let Some(p) = v.last() {
            ensure!(p.cdhash < ent.cdhash, "entries not sorted or duplicated at {i}");
        }
        v.push(ent);
    }
    Ok((uuid, v))
}

// ------------------------------------------------------------------------------------------------ Mach-O signatures

const CPU_X86_64: u32 = 0x0100_0007;
const LC_CODE_SIGNATURE: u32 = 0x1d;
const CS_ADHOC: u32 = 0x2;

fn be32(b: &[u8], o: usize) -> Option<u32> {
    Some(u32::from_be_bytes(b.get(o..o.checked_add(4)?)?.try_into().ok()?))
}
fn le32(b: &[u8], o: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(o..o.checked_add(4)?)?.try_into().ok()?))
}

/// The x86_64 slices of a thin or fat Mach-O (empty for anything else).
pub fn x86_64_slices(d: &[u8]) -> Vec<&[u8]> {
    slices(d, Some(CPU_X86_64))
}

/// The 64-bit slices of a thin or fat Mach-O, of one cputype or (None) of any.
pub fn slices(d: &[u8], cpu: Option<u32>) -> Vec<&[u8]> {
    let want = |ct: u32| cpu.is_none_or(|c| c == ct);
    match be32(d, 0) {
        Some(m @ (0xcafe_babe | 0xcafe_babf)) => {
            let n = be32(d, 4).unwrap_or(0) as usize;
            // a Java class file starts with the same magic; its "count" is a class file version (>= 45)
            if n == 0 || n > 16 {
                return vec![];
            }
            let wide = m == 0xcafe_babf;
            let esz = if wide { 32 } else { 20 };
            (0..n)
                .filter_map(|i| {
                    let e = 8 + i * esz;
                    let ct = be32(d, e)?;
                    let (off, size) = if wide {
                        (u64::from_be_bytes(d.get(e + 8..e + 16)?.try_into().ok()?) as usize, u64::from_be_bytes(d.get(e + 16..e + 24)?.try_into().ok()?) as usize)
                    } else {
                        (be32(d, e + 8)? as usize, be32(d, e + 12)? as usize)
                    };
                    let s = d.get(off..off.checked_add(size)?)?;
                    (want(ct) && le32(s, 0) == Some(0xfeed_facf)).then_some(s)
                })
                .collect()
        }
        _ if le32(d, 0) == Some(0xfeed_facf) && le32(d, 4).is_some_and(want) => vec![d],
        _ => vec![],
    }
}

/// One CodeDirectory of a signature.
#[derive(Clone, Debug)]
pub struct CodeDir {
    pub hash_type: u8,
    /// the first 20 bytes of the hash of the CodeDirectory blob as stored (magic included)
    pub cdhash: [u8; 20],
    pub flags: u32,
    pub platform: u8,
    /// the signing identifier
    pub ident: String,
    /// every code page hash matches the slice's bytes
    pub pages_ok: bool,
}

#[derive(Clone, Debug, Default)]
pub struct SigInfo {
    pub cds: Vec<CodeDir>,
    /// a CMS blob with content (ad-hoc signatures have an empty one or none)
    pub cms: bool,
    /// the CMS carries the macOS Software Signing marker OID of Apple's leaf certificates (1.2.840.113635.100.6.22)
    pub apple_cms: bool,
    /// a CodeDirectory we could not read (unknown hash type, bad offsets)
    pub unreadable: bool,
}

impl SigInfo {
    pub fn ident(&self) -> Option<&str> {
        self.cds.first().map(|c| c.ident.as_str())
    }
    pub fn adhoc(&self) -> bool {
        self.cds.iter().any(|c| c.flags & CS_ADHOC != 0)
    }
    pub fn verified(&self) -> bool {
        !self.unreadable && !self.cds.is_empty() && self.cds.iter().all(|c| c.pages_ok)
    }
}

fn digest(t: u8, data: &[u8]) -> Option<Vec<u8>> {
    Some(match t {
        HASH_SHA1 => sha1::Sha1::digest(data).to_vec(),
        HASH_SHA256 | HASH_SHA256_TRUNCATED => sha2::Sha256::digest(data).to_vec(),
        HASH_SHA384 => sha2::Sha384::digest(data).to_vec(),
        HASH_SHA512 => sha2::Sha512::digest(data).to_vec(),
        _ => return None,
    })
}

/// DER of OID 1.2.840.113635.100.6.22 (tag, length, content)
fn apple_software_signing_oid() -> Vec<u8> {
    let mut c = vec![40 + 2];
    for arc in [840u32, 113635, 100, 6, 22] {
        let mut b = vec![(arc & 0x7f) as u8];
        let mut v = arc >> 7;
        while v > 0 {
            b.push(0x80 | (v & 0x7f) as u8);
            v >>= 7;
        }
        b.reverse();
        c.extend(b);
    }
    let mut o = vec![0x06, c.len() as u8];
    o.extend(c);
    o
}

fn code_dir(slice: &[u8], cd: &[u8]) -> Option<CodeDir> {
    let hash_off = be32(cd, 16)? as usize;
    let ncode = be32(cd, 28)? as usize;
    let mut limit = be32(cd, 32)? as usize;
    let (hsize, htype, platform, pshift) = (*cd.get(36)? as usize, *cd.get(37)?, *cd.get(38)?, *cd.get(39)?);
    if be32(cd, 8)? >= 0x20300 {
        // codeLimit64 is for files past 4 GiB; none of ours are, and we do not guess at its rules
        if cd.get(56..64)?.iter().any(|&x| x != 0) {
            limit = usize::MAX;
        }
    }
    let full = digest(htype, cd)?;
    let cdhash: [u8; 20] = full.get(..20)?.try_into().ok()?;
    let page = if pshift == 0 { usize::MAX } else { 1usize.checked_shl(pshift as u32)? };
    let pages_ok = (|| {
        if limit > slice.len() || hsize == 0 || hsize > full.len() {
            return None;
        }
        let want = if limit == 0 { 0 } else if page == usize::MAX { 1 } else { limit.div_ceil(page) };
        if want != ncode || hash_off.checked_add(ncode.checked_mul(hsize)?)? > cd.len() {
            return None;
        }
        for i in 0..ncode {
            let st = i.checked_mul(page).unwrap_or(0);
            let en = if page == usize::MAX { limit } else { (st + page).min(limit) };
            let h = digest(htype, &slice[st..en])?;
            if h[..hsize] != cd[hash_off + i * hsize..hash_off + (i + 1) * hsize] {
                return None;
            }
        }
        Some(())
    })()
    .is_some();
    let io = be32(cd, 20)? as usize;
    let id = cd.get(io..)?;
    let ident = String::from_utf8_lossy(&id[..id.iter().position(|&c| c == 0)?]).into_owned();
    Some(CodeDir { hash_type: htype, cdhash, flags: be32(cd, 12)?, platform, ident, pages_ok })
}

/// The embedded signature of one thin slice: None when it has no LC_CODE_SIGNATURE (or one we cannot read).
pub fn signature(slice: &[u8]) -> Option<SigInfo> {
    let ncmds = le32(slice, 16)? as usize;
    let mut off = 32usize;
    let mut sig = None;
    for _ in 0..ncmds {
        let (cmd, sz) = (le32(slice, off)?, le32(slice, off + 4)? as usize);
        if cmd == LC_CODE_SIGNATURE {
            let (o, n) = (le32(slice, off + 8)? as usize, le32(slice, off + 12)? as usize);
            sig = Some(slice.get(o..o.checked_add(n)?)?);
        }
        if sz < 8 {
            return None;
        }
        off = off.checked_add(sz)?;
    }
    let sb = sig?;
    if be32(sb, 0)? != 0xfade_0cc0 {
        return None;
    }
    let mut info = SigInfo::default();
    let oid = apple_software_signing_oid();
    for i in 0..be32(sb, 8)? as usize {
        let (t, o) = (be32(sb, 12 + 8 * i)?, be32(sb, 16 + 8 * i)? as usize);
        let (m, l) = (be32(sb, o)?, be32(sb, o + 4)? as usize);
        let blob = sb.get(o..o.checked_add(l)?)?;
        match (t, m) {
            // the CodeDirectory and its alternates (0x1000..0x1004)
            (0 | 0x1000..=0x1004, 0xfade_0c02) => match code_dir(slice, blob) {
                Some(c) => info.cds.push(c),
                None => info.unreadable = true,
            },
            (0x10000, 0xfade_0b01) if l > 8 => {
                info.cms = true;
                info.apple_cms = blob.windows(oid.len()).any(|w| w == oid);
            }
            _ => {}
        }
    }
    Some(info)
}

// ------------------------------------------------------------------------------------------------ the build list

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Class {
    M27aot,
    Apple,
    ApplePatched,
    Out(&'static str),
}

/// What Apple's original at a patched path says about it.
#[derive(Clone, Copy, Debug)]
pub enum Original<'a> {
    /// no source tree to compare with
    Unknown,
    /// nothing Apple-signed at that path in the source tree
    None,
    /// an Apple-signed original with this signing identifier
    Apple(&'a str),
}

/// What one slice is, by D1 and Q1. `aot` says the slice's cdhash is one of the payload's m27aot outputs; `orig` is what
/// the source tree has at the same path (looked at only for ad-hoc slices that are not m27aot's).
pub fn classify(aot: bool, sig: Option<&SigInfo>, orig: Original) -> Class {
    let Some(s) = sig else { return Class::Out("unsigned") };
    if !s.verified() {
        return Class::Out("signature does not match the file");
    }
    if aot {
        return if s.adhoc() && !s.cms { Class::M27aot } else { Class::Out("m27aot path but not our ad-hoc signature") };
    }
    if s.adhoc() {
        // an Apple program our build changed and re-signed keeps the original's identifier; our helpers have no
        // Apple original at their path
        return match orig {
            Original::Apple(id) if Some(id) == s.ident() => Class::ApplePatched,
            Original::Apple(_) => Class::Out("ad hoc, its Apple original has another identifier"),
            Original::None => Class::Out("ad hoc, no Apple original at this path (our own)"),
            Original::Unknown => Class::Out("ad hoc, not an m27aot output (no source tree to compare)"),
        };
    }
    if s.cms && s.apple_cms {
        Class::Apple
    } else {
        Class::Out("signed, but not by Apple")
    }
}

/// One row of the report.
#[derive(Debug)]
pub struct Row {
    pub path: String,
    pub slice: usize,
    pub class: Class,
    pub cds: Vec<CodeDir>,
}

fn is_macho_magic(m: &[u8]) -> bool {
    matches!(m, [0xcf, 0xfa, 0xed, 0xfe] | [0xca, 0xfe, 0xba, 0xbe] | [0xca, 0xfe, 0xba, 0xbf])
}

/// Every regular file under `root` (symlinks are not followed), relative with '/' on every host, sorted.
fn walk(root: &Path) -> Result<Vec<String>> {
    let mut out = vec![];
    let mut st = vec![String::new()];
    while let Some(rel) = st.pop() {
        let dir = root.join(&rel);
        for e in std::fs::read_dir(&dir).with_context(|| format!("{}", dir.display()))? {
            let e = e?;
            let ft = e.file_type()?;
            let name = e.file_name().to_string_lossy().into_owned();
            let r = if rel.is_empty() { name } else { format!("{rel}/{name}") };
            if ft.is_dir() {
                st.push(r);
            } else if ft.is_file() {
                out.push(r);
            }
        }
    }
    out.sort();
    Ok(out)
}

/// Where build_root.py takes a path of the finished tree from, latest layer first: the Rosetta cryptex, the system,
/// the Data template.
const ORIGINAL_LAYERS: [&str; 3] = ["System/Volumes/Preboot/Cryptexes/Rosetta/", "", "System/Library/Templates/Data/"];

/// The signing identifier of an Apple-signed Mach-O (any architecture), None for anything else.
pub fn apple_ident(d: &[u8]) -> Option<String> {
    slices(d, None).into_iter().filter_map(signature).filter(|s| s.apple_cms && !s.adhoc()).find_map(|s| s.ident().map(str::to_string))
}

/// Apple's own files, that patched binaries are compared with.
pub trait Originals: Sync {
    /// The signing identifier of the Apple-signed original of `rel`, a path of the finished system.
    fn ident(&self, rel: &str) -> Result<Option<String>>;
}

/// An extracted 27.3 system (regular files only, so a symlink in it never leads outside it).
impl Originals for Path {
    fn ident(&self, rel: &str) -> Result<Option<String>> {
        for layer in ORIGINAL_LAYERS {
            let p = self.join(format!("{layer}{rel}"));
            let Ok(md) = std::fs::symlink_metadata(&p) else { continue };
            if !md.is_file() {
                continue;
            }
            if let Some(id) = apple_ident(&std::fs::read(&p).with_context(|| format!("{}", p.display()))?) {
                return Ok(Some(id));
            }
        }
        Ok(None)
    }
}

/// A finished system: a folder, the tree the APFS writer is given, or a volume that was written.
pub trait System: Sync {
    /// Every regular file (symlinks are not followed), relative with '/' on every host, sorted.
    fn paths(&self) -> Result<Vec<String>>;
    /// Calls `each` with the content of every one of `rels` that is a Mach-O.
    fn machos(&self, rels: &mut dyn Iterator<Item = &String>, each: &mut dyn FnMut(&str, Vec<u8>) -> Result<()>) -> Result<()>;
}

/// The content of `len` bytes (None: the rest) of a host file from `off`, when it starts like a Mach-O.
fn read_macho(p: &Path, off: u64, len: Option<u64>) -> Result<Option<Vec<u8>>> {
    use std::io::{Read, Seek, SeekFrom};
    let read = || {
        let mut f = std::fs::File::open(p)?;
        f.seek(SeekFrom::Start(off))?;
        macho_in(f.take(len.unwrap_or(u64::MAX)))
    };
    read().with_context(|| format!("{}", p.display()))
}

fn macho_in(mut f: impl std::io::Read) -> std::io::Result<Option<Vec<u8>>> {
    use std::io::Read;
    let mut d = vec![];
    (&mut f).take(4).read_to_end(&mut d)?;
    if !is_macho_magic(&d) {
        return Ok(None);
    }
    f.read_to_end(&mut d)?;
    Ok(Some(d))
}

impl System for Path {
    fn paths(&self) -> Result<Vec<String>> {
        walk(self)
    }
    fn machos(&self, rels: &mut dyn Iterator<Item = &String>, each: &mut dyn FnMut(&str, Vec<u8>) -> Result<()>) -> Result<()> {
        for rel in rels {
            if let Some(d) = read_macho(&self.join(rel), 0, None)? {
                each(rel, d)?;
            }
        }
        Ok(())
    }
}

/// The tree the volume is written from (anathema-core has no folder to look at). Ask before the files are compressed.
pub struct ImageTree<'a> {
    tree: &'a crate::apfs_tree_write::Tree,
    files: BTreeMap<String, usize>,
}

impl<'a> ImageTree<'a> {
    pub fn new(tree: &'a crate::apfs_tree_write::Tree) -> Result<Self> {
        use crate::apfs_tree_write::Kind;
        let dirs: BTreeMap<usize, (usize, &str)> = tree.ents.iter().filter(|e| matches!(tree.inodes[e.ino].kind, Kind::Dir)).map(|e| (e.ino, (e.parent, e.name.as_str()))).collect();
        let mut files = BTreeMap::new();
        for e in tree.ents.iter().filter(|e| matches!(tree.inodes[e.ino].kind, Kind::File)) {
            let (mut names, mut at) = (vec![e.name.as_str()], e.parent);
            while at != 0 {
                let (up, name) = dirs.get(&at).with_context(|| format!("{} is in a folder without a name", e.name))?;
                ensure!(names.len() < 1024, "{} is in a folder loop", e.name);
                names.push(name);
                at = *up;
            }
            names.reverse();
            files.insert(names.join("/"), e.ino);
        }
        Ok(ImageTree { tree, files })
    }
}

impl System for ImageTree<'_> {
    fn paths(&self) -> Result<Vec<String>> {
        Ok(self.files.keys().cloned().collect())
    }
    fn machos(&self, rels: &mut dyn Iterator<Item = &String>, each: &mut dyn FnMut(&str, Vec<u8>) -> Result<()>) -> Result<()> {
        use crate::apfs_tree_write::Data;
        for rel in rels {
            let ino = &self.tree.inodes[self.files[rel]];
            let d = match &ino.data {
                Data::None => None,
                Data::Path(p) => read_macho(p, 0, Some(ino.size))?,
                Data::Slice(p, off) => read_macho(p, *off, Some(ino.size))?,
                Data::Bytes(b) => b.get(..4).is_some_and(is_macho_magic).then(|| b.clone()),
                Data::Patched(p) => macho_in(p.reader()?).with_context(|| p.base.display().to_string())?,
            };
            if let Some(d) = d {
                each(rel, d)?;
            }
        }
        Ok(())
    }
}

/// A volume named M27 that something else wrote (the install guest): `open` opens its container, once per thread.
pub struct Written<F>(pub F);

impl<F: Fn() -> Result<crate::apfs::Container> + Sync> Written<F> {
    fn volume<T>(&self, f: impl FnOnce(&crate::apfs::Volume) -> Result<T>) -> Result<T> {
        let c = (self.0)()?;
        let n = c.volumes()?.iter().position(|v| v.name == VOLUME).with_context(|| format!("no volume named {VOLUME}"))?;
        f(&c.open_volume(n)?)
    }
}

const VOLUME: &str = "M27";

impl<F: Fn() -> Result<crate::apfs::Container> + Sync> System for Written<F> {
    fn paths(&self) -> Result<Vec<String>> {
        self.volume(|v| {
            let mut out = vec![];
            let mut st = vec![(v.lookup("/", true)?.id, String::new())];
            while let Some((id, dir)) = st.pop() {
                for e in v.list_dir(id)? {
                    let rel = if dir.is_empty() { e.name.clone() } else { format!("{dir}/{}", e.name) };
                    match e.kind_char() {
                        'd' => st.push((e.id, rel)),
                        '-' => out.push(rel),
                        _ => {}
                    }
                }
            }
            out.sort();
            Ok(out)
        })
    }
    fn machos(&self, rels: &mut dyn Iterator<Item = &String>, each: &mut dyn FnMut(&str, Vec<u8>) -> Result<()>) -> Result<()> {
        self.volume(|v| {
            for rel in rels {
                let ino = v.lookup(rel, false)?;
                let mut head = Head::default();
                // a big file that is no Mach-O (a cache) is not read past its start
                let r = v.write_file(&ino, &mut head, &mut |_| {});
                if head.other {
                    continue;
                }
                r.with_context(|| rel.clone())?;
                if head.data.len() >= 4 {
                    each(rel, head.data)?;
                }
            }
            Ok(())
        })
    }
}

/// Keeps what is written to it, and refuses more once the start is not a Mach-O's.
#[derive(Default)]
struct Head {
    data: Vec<u8>,
    other: bool,
}

impl std::io::Write for Head {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.data.extend_from_slice(b);
        if self.data.len() >= 4 && !is_macho_magic(&self.data[..4]) {
            self.other = true;
            return Err(std::io::Error::other("not a Mach-O"));
        }
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// The payload's m27aot outputs: the tree paths aot/list.tsv installs them at, and the cdhashes of their slices.
#[derive(Default)]
pub struct Aot {
    pub paths: BTreeSet<String>,
    /// every CodeDirectory's cdhash of every x86_64 slice -> the payload file
    pub hashes: BTreeMap<[u8; 20], String>,
}

/// Read aot/list.tsv and the outputs beside it. Each must be an ad-hoc signed x86_64 Mach-O whose pages verify.
pub fn read_aot(list_tsv: &Path) -> Result<Aot> {
    read_aot_except(list_tsv, |_| false)
}

/// The same without the outputs for the paths `ours` names: programs of our own that m27aot also built. They are
/// not Apple's, so they stay out of the list.
pub fn read_aot_except(list_tsv: &Path, ours: impl Fn(&str) -> bool) -> Result<Aot> {
    let text = std::fs::read_to_string(list_tsv).with_context(|| format!("{}", list_tsv.display()))?;
    let text: String = text.lines().filter(|l| !ours(l.split('\t').next().unwrap_or(l))).map(|l| format!("{l}\n")).collect();
    let dir = list_tsv.parent().unwrap_or(Path::new("."));
    let mut aot = Aot { paths: read_aot_list(&text)?, ..Default::default() };
    for l in text.lines().filter(|l| !l.trim().is_empty()) {
        let (_, f) = l.split_once('\t').unwrap();
        ensure!(!f.is_empty() && !f.contains('/'), "bad file name in list.tsv: {f:?}");
        let d = std::fs::read(dir.join(f)).with_context(|| format!("m27aot output {f}"))?;
        let sl = x86_64_slices(&d);
        ensure!(!sl.is_empty(), "m27aot output {f} has no x86_64 slice");
        for s in sl {
            let sig = signature(s).with_context(|| format!("m27aot output {f} is not signed"))?;
            ensure!(sig.verified() && sig.adhoc() && !sig.cms, "m27aot output {f} is not an intact ad-hoc signature");
            for cd in sig.cds {
                aot.hashes.insert(cd.cdhash, f.to_string());
            }
        }
    }
    Ok(aot)
}

fn scan_file(rel: &str, d: &[u8], aot: &Aot, orig_root: Option<&(impl Originals + ?Sized)>) -> Result<Vec<Row>> {
    let mut orig: Option<Option<String>> = None; // read once per file, and only when a slice needs it
    let mut rows = vec![];
    for (i, s) in x86_64_slices(d).into_iter().enumerate() {
        let sig = signature(s);
        let aot = sig.as_ref().is_some_and(|s| s.cds.iter().any(|c| aot.hashes.contains_key(&c.cdhash)));
        let needs = !aot && sig.as_ref().is_some_and(|s| s.verified() && s.adhoc());
        let o = match (needs, orig_root) {
            (true, Some(r)) => {
                if orig.is_none() {
                    orig = Some(r.ident(rel)?);
                }
                match orig.as_ref().unwrap() {
                    Some(id) => Original::Apple(id),
                    None => Original::None,
                }
            }
            _ => Original::Unknown,
        };
        let class = classify(aot, sig.as_ref(), o);
        rows.push(Row { path: rel.to_string(), slice: i, class, cds: sig.map(|s| s.cds).unwrap_or_default() });
    }
    Ok(rows)
}

/// The trust cache of a finished system tree, and the per-slice report. `aot` is the payload's m27aot outputs, found
/// in the tree by cdhash wherever the install step put them (m27-apply moves some aside, e.g. KeyboardSetupAssistant,
/// and puts a wrapper script at others, e.g. init_featureflags); `orig_root` is the source tree (the extracted 27.3
/// system) that patched Apple binaries are compared with. A Mach-O at an m27aot path that is not that output, or
/// a dyld that is not listed, means the build is not what this list claims: an error, not a quiet omission.
/// Each CodeDirectory of a listed slice contributes its cdhash (a signature with SHA-1 and SHA-256 directories has
/// two), so the answer does not depend on which directory a caller ranks first (Security.framework and the kernel rank
/// them differently: spec 05-answers Q2).
pub fn build<O: Originals + ?Sized>(root: &(impl System + ?Sized), aot: &Aot, orig_root: Option<&O>, jobs: usize) -> Result<(Vec<Entry>, Vec<Row>)> {
    let files = root.paths()?;
    let have: BTreeSet<&str> = files.iter().map(String::as_str).collect();
    let jobs = jobs.max(1);
    let mut rows: Vec<Row> = vec![];
    let results: Vec<Result<Vec<Row>>> = std::thread::scope(|sc| {
        let hs: Vec<_> = (0..jobs)
            .map(|k| {
                let files = &files;
                sc.spawn(move || {
                    let mut rows = vec![];
                    root.machos(&mut files.iter().skip(k).step_by(jobs), &mut |rel, d| {
                        rows.extend(scan_file(rel, &d, aot, orig_root)?);
                        Ok(())
                    })?;
                    Ok(rows)
                })
            })
            .collect();
        hs.into_iter().map(|h| h.join().unwrap()).collect()
    });
    for r in results {
        rows.extend(r?);
    }
    let mut bad = vec![];
    let mut notes = vec![];
    for p in &aot.paths {
        let got: Vec<&Row> = rows.iter().filter(|r| &r.path == p).collect();
        if !have.contains(p.as_str()) {
            notes.push((p.clone(), "m27aot path not in the tree (moved or removed by the install step)"));
        } else if got.is_empty() {
            notes.push((p.clone(), "m27aot path holds no Mach-O (replaced by the install step)"));
        } else if got.iter().any(|r| r.class != Class::M27aot) {
            bad.push(format!("{p}: {:?}", got.iter().map(|r| &r.class).collect::<Vec<_>>()));
        }
    }
    let seen: BTreeSet<&[u8; 20]> = rows.iter().filter(|r| r.class == Class::M27aot).flat_map(|r| r.cds.iter().map(|c| &c.cdhash)).collect();
    let unseen: BTreeSet<&String> = aot.hashes.iter().filter(|(h, _)| !seen.contains(h)).map(|(_, f)| f).collect();
    for f in unseen {
        notes.push((format!("(payload) {f}"), "m27aot output not found in the tree"));
    }
    for (p, why) in notes {
        rows.push(Row { path: p, slice: 0, class: Class::Out(why), cds: vec![] });
    }
    rows.sort_by(|a, b| (&a.path, a.slice).cmp(&(&b.path, b.slice)));
    ensure!(bad.is_empty(), "m27aot outputs that do not verify as ours: {bad:?}");
    if have.contains("usr/lib/dyld") && !rows.iter().any(|r| r.path == "usr/lib/dyld" && matches!(r.class, Class::Apple | Class::ApplePatched)) {
        bail!("usr/lib/dyld is in the tree but not an Apple binary we can list: it must be listed (D1)");
    }
    let mut entries = vec![];
    for r in &rows {
        let flags = match r.class {
            Class::M27aot => FLAG_M27AOT,
            Class::Apple => FLAG_APPLE,
            Class::ApplePatched => FLAG_APPLE_PATCHED,
            Class::Out(_) => continue,
        };
        for cd in &r.cds {
            entries.push(Entry { cdhash: cd.cdhash, hash_type: cd.hash_type, flags });
        }
    }
    Ok((entries, rows))
}

/// The start of the room a prebuilt AnathemaAMFI has for a list (tools/m27/kext/AnathemaAMFI/build.sh makes it).
const SLOT_MARK: &[u8; 16] = b"AnathemaTCSlot1\0";

/// Puts a list into a prebuilt AnathemaAMFI, or into a kernel collection linked with one, for installs that have no
/// compiler. The room is the mark, its capacity u32, the list's length u32 (0: no list) and the bytes. Everything is
/// checked before a byte changes.
pub fn embed(image: &mut [u8], list: &[u8]) -> Result<()> {
    decode(list).context("the trust cache")?;
    let mut at = image.windows(SLOT_MARK.len()).enumerate().filter(|(_, w)| w == SLOT_MARK).map(|(i, _)| i);
    let start = at.next().context("no room for a trust cache in this AnathemaAMFI (built before it had one)")?;
    ensure!(at.next().is_none(), "more than one place for a trust cache");
    let head = start + SLOT_MARK.len();
    let cap = le32(image, head).context("cut short")? as usize;
    ensure!(list.len() <= cap, "the trust cache has {} bytes, AnathemaAMFI has room for {cap}", list.len());
    let room = image.get_mut(head + 8..head + 8 + cap).context("the room for the trust cache is cut short")?;
    room.fill(0);
    room[..list.len()].copy_from_slice(list);
    image[head + 4..head + 8].copy_from_slice(&(list.len() as u32).to_le_bytes());
    Ok(())
}

/// The list inside a kernel collection (or an AnathemaAMFI), checked. None: it has no place for one (a system from before
/// 0.1.3). An empty or damaged one is an error: a collection made with it would not start.
pub fn embedded(image: &[u8]) -> Result<Option<Vec<u8>>> {
    let mut at = image.windows(SLOT_MARK.len()).enumerate().filter(|(_, w)| w == SLOT_MARK).map(|(i, _)| i);
    let Some(start) = at.next() else { return Ok(None) };
    ensure!(at.next().is_none(), "more than one place for a trust cache");
    let head = start + SLOT_MARK.len();
    let (cap, len) = (le32(image, head).context("cut short")? as usize, le32(image, head + 4).context("cut short")? as usize);
    ensure!(len > 0 && len <= cap, "the trust cache is empty or its length is wrong");
    let list = image.get(head + 8..head + 8 + len).context("the trust cache is cut short")?;
    decode(list).context("the trust cache")?;
    Ok(Some(list.to_vec()))
}

/// The tree-relative paths of the payload's aot/list.tsv (first column).
pub fn read_aot_list(text: &str) -> Result<BTreeSet<String>> {
    let mut s = BTreeSet::new();
    for l in text.lines().filter(|l| !l.trim().is_empty()) {
        let (r, _) = l.split_once('\t').with_context(|| format!("bad list.tsv line {l:?}"))?;
        ensure!(!r.starts_with('/') && !r.split('/').any(|c| c == ".." || c.is_empty()), "bad path in list.tsv: {r:?}");
        s.insert(r.to_string());
    }
    Ok(s)
}

/// path, slice, class, then hash type:cdhash for each CodeDirectory
pub fn report(rows: &[Row]) -> String {
    let mut o = String::new();
    for r in rows {
        let class = match r.class {
            Class::M27aot => "m27aot".to_string(),
            Class::Apple => "apple".to_string(),
            Class::ApplePatched => "apple-patched".to_string(),
            Class::Out(why) => format!("out: {why}"),
        };
        let cds: Vec<String> = r.cds.iter().map(|c| format!("{}:{}", c.hash_type, crate::hash::hex(&c.cdhash))).collect();
        o.push_str(&format!("{}\t{}\t{}\t{}\n", r.path, r.slice, class, cds.join(",")));
    }
    o
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uuid_round_trip_and_rejects() {
        let u = parse_uuid("0123abcd-4567-89ef-0011-223344556677").unwrap();
        assert_eq!(u[0], 0x01);
        assert_eq!(u[15], 0x77);
        assert_eq!(uuid_text(&u), "0123ABCD-4567-89EF-0011-223344556677");
        assert!(parse_uuid("0123abcd456789ef0011223344556677").is_err());
        assert!(parse_uuid("0123abcd-4567-89ef-0011-22334455667g").is_err());
    }

    #[test]
    fn oid_bytes() {
        assert_eq!(apple_software_signing_oid(), [0x06, 0x09, 0x2a, 0x86, 0x48, 0x86, 0xf7, 0x63, 0x64, 0x06, 0x16]);
    }

    fn e(b: u8, t: u8, f: u8) -> Entry {
        let mut h = [b; 20];
        h[19] = b.wrapping_mul(7);
        Entry { cdhash: h, hash_type: t, flags: f }
    }

    #[test]
    fn encode_sorts_merges_and_decodes() {
        let u = [9u8; 16];
        let f = encode(&u, &[e(3, 2, 1), e(1, 2, 2), e(3, 2, 2), e(2, 1, 2)]).unwrap();
        assert_eq!(f.len(), HEADER_LEN + 3 * ENTRY_LEN + TRAILER_LEN);
        let (u2, v) = decode(&f).unwrap();
        assert_eq!(u2, u);
        assert_eq!(v, vec![e(1, 2, 2), e(2, 1, 2), e(3, 2, 3)]);
        // deterministic: same input in another order, same bytes
        assert_eq!(f, encode(&u, &[e(2, 1, 2), e(3, 2, 2), e(1, 2, 2), e(3, 2, 1)]).unwrap());
        assert!(encode(&u, &[e(1, 2, 0), e(1, 1, 0)]).is_err());
        assert!(encode(&u, &[e(9, HASH_SHA512, 1)]).is_ok());
        assert!(encode(&u, &[e(9, 6, 1)]).is_err());
    }

    #[test]
    fn decode_fails_closed() {
        let good = encode(&[1; 16], &[e(1, 2, 1), e(2, 2, 1)]).unwrap();
        assert!(decode(&good).is_ok());
        for i in 0..good.len() {
            let mut b = good.clone();
            b[i] ^= 0x40;
            assert!(decode(&b).is_err(), "byte {i} flipped was accepted");
        }
        assert!(decode(&good[..good.len() - 1]).is_err());
        // unsorted body with a correct trailer
        let mut b = good[..good.len() - TRAILER_LEN].to_vec();
        let (x, y) = (HEADER_LEN, HEADER_LEN + ENTRY_LEN);
        let first = b[x..y].to_vec();
        b.copy_within(y..y + ENTRY_LEN, x);
        b[y..y + ENTRY_LEN].copy_from_slice(&first);
        let t = sha2::Sha256::digest(&b);
        b.extend_from_slice(&t);
        assert!(decode(&b).unwrap_err().to_string().contains("sorted"));
        // the empty table is a valid table
        assert_eq!(decode(&encode(&[0; 16], &[]).unwrap()).unwrap().1.len(), 0);
    }
}
