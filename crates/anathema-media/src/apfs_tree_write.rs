//! Pure-Rust APFS image writer: one fresh, unencrypted container holding a
//! single volume, built in one transaction (xid 1) from an in-memory model of
//! the tree. Layout and field values follow Apple's APFS reference and what
//! newfs_apfs writes; see crates/anathema-media/APFS-WRITER.md.
//!
//! Everything is laid out with a bump allocator, so the used blocks are
//! exactly `[0, end)`: container header, checkpoint areas, container omap,
//! space-manager internal pool, then the volume (superblock, omap, snapshot
//! tree, file data, fs tree, extent-ref tree, omap tree).

use crate::apfs_place::{Placed, Plan, Src};
use anyhow::{bail, ensure, Context, Result};
use std::cmp::Ordering;
use std::collections::HashMap;
use std::fs::File;
use std::io::Read;
use std::path::PathBuf;

pub const BS: usize = 4096;
const BSU: u64 = BS as u64;
const XID: u64 = 1;
const BPC: u64 = (BS * 8) as u64; // blocks per chunk

const OBJ_PHYS: u32 = 0x4000_0000;
const OBJ_EPH: u32 = 0x8000_0000;
const T_NXSB: u32 = 1;
const T_BTREE: u32 = 2;
const T_BTNODE: u32 = 3;
const T_SPACEMAN: u32 = 5;
const T_CAB: u32 = 6;
const T_CIB: u32 = 7;
const T_FQ: u32 = 9;
const T_OMAP: u32 = 0xb;
const T_CPM: u32 = 0xc;
const T_FS: u32 = 0xd;
const T_FSTREE: u32 = 0xe;
const T_BLOCKREF: u32 = 0xf;
const T_SNAPMETA: u32 = 0x10;
const T_REAPER: u32 = 0x11;

const OID_SPACEMAN: u64 = 1024;
const OID_REAPER: u64 = 1025;
const OID_VOL: u64 = 1026;
const OID_IPFQ: u64 = 1027;
const OID_MAINFQ: u64 = 1028;
const OID_FIRST_FREE: u64 = 1029;

// j_obj_types
const J_EXTENT: u64 = 2;
const J_INODE: u64 = 3;
const J_XATTR: u64 = 4;
const J_SIBLING_LINK: u64 = 5;
const J_DSTREAM_ID: u64 = 6;
const J_FILE_EXTENT: u64 = 8;
const J_DREC: u64 = 9;
const J_SIBLING_MAP: u64 = 12;

const ROOT_PARENT: u64 = 1;
const ROOT_INO: u64 = 2;
const PRIV_INO: u64 = 3;
const MIN_USER_INO: u64 = 16;

const XATTR_MAX_EMBEDDED: usize = 3804;
const UF_COMPRESSED: u32 = 0x20;
/// Runs of zero blocks at least this long become holes.
pub(crate) const HOLE_MIN_BLOCKS: u64 = 16;

pub const APFS_GPT_TYPE: [u8; 16] = [0xEF, 0x57, 0x34, 0x7C, 0x00, 0x00, 0xAA, 0x11, 0xAA, 0x11, 0x00, 0x30, 0x65, 0x43, 0xEC, 0xAC];

// ---------------------------------------------------------------- model

#[derive(Debug, Clone)]
pub enum Kind {
    Dir,
    File,
    Symlink(String),
    Chr(u32),
    Blk(u32),
    Fifo,
    Sock,
}

#[derive(Debug, Clone)]
pub enum Data {
    None,
    Path(PathBuf),
    /// `Ino::size` bytes of a host file from this offset (the x86_64 slice of a fat file, without copying it out;
    /// or a resource fork in compress.rs's spill file)
    Slice(PathBuf, u64),
    Bytes(Vec<u8>),
    /// a host file with a few byte ranges replaced on the fly (a patched dyld cache, never copied)
    Patched(std::sync::Arc<anathema_rootapply::tree::Patched>),
}

#[derive(Debug, Clone)]
pub struct Ino {
    pub kind: Kind,
    pub uid: u32,
    pub gid: u32,
    pub perm: u16,
    pub flags: u32,
    pub mtime: u64,
    pub ctime: u64,
    pub btime: u64,
    pub atime: u64,
    pub xattrs: Vec<(String, Vec<u8>)>,
    pub data: Data,
    pub size: u64,
    /// A decmpfs-compressed file (see compress.rs): its uncompressed size, and the resource fork that holds the
    /// compressed chunks (written as the com.apple.ResourceFork xattr's stream) when they did not fit inline. The
    /// com.apple.decmpfs xattr is in `xattrs`; `data` is None and `size` 0.
    pub compressed: Option<Compressed>,
}

#[derive(Debug, Clone)]
pub struct Compressed {
    pub size: u64,
    /// (source, length) of the resource fork
    pub rsrc: Option<(Data, u64)>,
}

impl Ino {
    pub fn new(kind: Kind) -> Self {
        Ino { kind, uid: 0, gid: 0, perm: 0o755, flags: 0, mtime: 0, ctime: 0, btime: 0, atime: 0, xattrs: vec![], data: Data::None, size: 0, compressed: None }
    }
    fn type_bits(&self) -> u16 {
        match self.kind {
            Kind::Dir => 0x4000,
            Kind::File => 0x8000,
            Kind::Symlink(_) => 0xa000,
            Kind::Chr(_) => 0x2000,
            Kind::Blk(_) => 0x6000,
            Kind::Fifo => 0x1000,
            Kind::Sock => 0xc000,
        }
    }
    fn is_dir(&self) -> bool {
        matches!(self.kind, Kind::Dir)
    }
}

/// A directory entry: `name` inside directory inode `parent`, pointing at inode `ino`.
#[derive(Debug, Clone)]
pub struct Ent {
    pub parent: usize,
    pub name: String,
    pub ino: usize,
}

/// The tree to write. `inodes[0]` is the volume root directory.
#[derive(Default)]
pub struct Tree {
    pub inodes: Vec<Ino>,
    pub ents: Vec<Ent>,
}

pub struct Opts {
    /// Container size in bytes (rounded down to the block size). None = fit the content.
    pub size: Option<u64>,
    pub vol_uuid: [u8; 16],
    pub nx_uuid: [u8; 16],
    pub volname: String,
    pub case_sensitive: bool,
    pub role: u16,
    /// UUID of a second, empty volume with the Preboot role (why: see `apfs_write::Params::preboot`; without it
    /// init_featureflags aborts at every boot). Needs a container of more than 512 MiB (one volume per 512 MiB).
    pub preboot: Option<[u8; 16]>,
    /// Wrap the container in a GPT disk image (1 MiB header, APFS partition).
    pub gpt: bool,
    /// The volume's own time stamps (formatted, modified, the root's records), ns since 1970; None = now. Fixed, the
    /// same tree gives the same bytes.
    pub time: Option<u64>,
}

#[derive(Debug, Default)]
pub struct Report {
    pub files: u64,
    pub dirs: u64,
    pub symlinks: u64,
    pub other: u64,
    pub data_bytes: u64,
    pub sparse_bytes: u64,
    pub container_blocks: u64,
    pub used_blocks: u64,
    pub part_offset: u64,
}

// ---------------------------------------------------------------- helpers

fn p16(b: &mut [u8], o: usize, v: u16) {
    b[o..o + 2].copy_from_slice(&v.to_le_bytes());
}
fn p32(b: &mut [u8], o: usize, v: u32) {
    b[o..o + 4].copy_from_slice(&v.to_le_bytes());
}
fn p64(b: &mut [u8], o: usize, v: u64) {
    b[o..o + 8].copy_from_slice(&v.to_le_bytes());
}
fn g64(b: &[u8], o: usize) -> u64 {
    u64::from_le_bytes(b[o..o + 8].try_into().unwrap())
}
fn g32(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes(b[o..o + 4].try_into().unwrap())
}

pub fn fletcher64(b: &[u8]) -> u64 {
    let (mut s1, mut s2) = (0u64, 0u64);
    for w in b[8..].chunks_exact(4) {
        s1 = (s1 + u32::from_le_bytes(w.try_into().unwrap()) as u64) % 0xffff_ffff;
        s2 = (s2 + s1) % 0xffff_ffff;
    }
    let c1 = 0xffff_ffff - (s1 + s2) % 0xffff_ffff;
    let c2 = 0xffff_ffff - (s1 + c1) % 0xffff_ffff;
    (c2 << 32) | c1
}

fn seal(b: &mut [u8], oid: u64, typ: u32, sub: u32) {
    p64(b, 8, oid);
    p64(b, 16, XID);
    p32(b, 24, typ);
    p32(b, 28, sub);
    let c = fletcher64(b);
    p64(b, 0, c);
}

static CRC32C: std::sync::OnceLock<[u32; 256]> = std::sync::OnceLock::new();
static CRC32: std::sync::OnceLock<[u32; 256]> = std::sync::OnceLock::new();

fn table(poly: u32) -> [u32; 256] {
    let mut t = [0u32; 256];
    for (i, e) in t.iter_mut().enumerate() {
        let mut c = i as u32;
        for _ in 0..8 {
            c = if c & 1 != 0 { (c >> 1) ^ poly } else { c >> 1 };
        }
        *e = c;
    }
    t
}

/// Raw CRC-32C (no final inversion), as APFS uses for name hashes.
fn crc32c_raw(mut crc: u32, data: &[u8]) -> u32 {
    let t = CRC32C.get_or_init(|| table(0x82F6_3B78));
    for &b in data {
        crc = t[((crc ^ b as u32) & 0xff) as usize] ^ (crc >> 8);
    }
    crc
}

pub fn crc32(data: &[u8]) -> u32 {
    let t = CRC32.get_or_init(|| table(0xEDB8_8320));
    let mut c = !0u32;
    for &b in data {
        c = t[((c ^ b as u32) & 0xff) as usize] ^ (c >> 8);
    }
    !c
}

/// Normalized form used for the directory-record hash: NFD, plus case folding
/// on case-insensitive volumes.
fn hash_chars(name: &str, case_fold: bool) -> Vec<char> {
    use unicode_normalization::UnicodeNormalization;
    if case_fold {
        let folded = caseless::default_case_fold_str(&name.nfd().collect::<String>());
        folded.nfd().collect()
    } else {
        name.nfd().collect()
    }
}

/// `name_len_and_hash` of a hashed directory-record key.
pub fn drec_hash(name: &str, case_fold: bool) -> u32 {
    let mut h = 0xffff_ffffu32;
    for c in hash_chars(name, case_fold) {
        h = crc32c_raw(h, &(c as u32).to_le_bytes());
    }
    (h & 0x3f_ffff) << 10
}

fn jkey(id: u64, ty: u64) -> Vec<u8> {
    ((ty << 60) | id).to_le_bytes().to_vec()
}

/// Order of fs-tree keys: object id, record type, then a type-specific number
/// (hash, logical offset, sibling id), then the name bytes.
fn fs_key_cmp(a: &[u8], b: &[u8]) -> Ordering {
    fn parts(k: &[u8]) -> (u64, u64, u64, &[u8]) {
        let h = g64(k, 0);
        let (id, ty) = (h & 0x0fff_ffff_ffff_ffff, h >> 60);
        let (num, name): (u64, &[u8]) = match ty {
            J_DREC => ((g32(k, 8) & !0x3ff) as u64, &k[12..]),
            J_XATTR => (0, &k[10..]),
            J_FILE_EXTENT | J_SIBLING_LINK => (g64(k, 8), &[][..]),
            _ => (0, &[][..]),
        };
        (id, ty, num, name)
    }
    parts(a).cmp(&parts(b))
}

pub fn random_uuid(salt: &[u8]) -> [u8; 16] {
    use sha2::Digest;
    let mut h = sha2::Sha256::new();
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    h.update(t.as_nanos().to_le_bytes());
    h.update(std::process::id().to_le_bytes());
    h.update(salt);
    let d = h.finalize();
    let mut u = [0u8; 16];
    u.copy_from_slice(&d[..16]);
    u[6] = (u[6] & 0x0f) | 0x40;
    u[8] = (u[8] & 0x3f) | 0x80;
    u
}

pub fn parse_uuid(s: &str) -> Result<[u8; 16]> {
    let hex: String = s.chars().filter(|c| *c != '-').collect();
    ensure!(hex.len() == 32 && s.len() == 36, "bad uuid {s}");
    let mut u = [0u8; 16];
    for i in 0..16 {
        u[i] = u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).with_context(|| format!("bad uuid {s}"))?;
    }
    Ok(u)
}

pub fn fmt_uuid(u: &[u8; 16]) -> String {
    let h: String = u.iter().map(|b| format!("{b:02X}")).collect();
    format!("{}-{}-{}-{}-{}", &h[0..8], &h[8..12], &h[12..16], &h[16..20], &h[20..32])
}

fn now_ns() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(0)
}

// ---------------------------------------------------------------- output

struct Out {
    f: File,
    base: u64,
    /// Writing straight onto a disk partition (or any file that is not empty): what was written, for the gaps and
    /// the sampled read-back.
    track: Option<std::sync::Mutex<Track>>,
}

/// Every range an in-place write covered, and the hashes of a sample of them (the latest bytes at each place).
#[derive(Default)]
struct Track {
    written: Vec<(u64, u64)>,
    samples: std::collections::BTreeMap<u64, (u64, [u8; 32])>,
    writes: u64,
}

/// Writes up to this size are all metadata objects and small files: every one is read back.
const SAMPLE_SMALL: usize = 64 << 10;
/// Of the bigger (file data) writes, one in this many is read back.
const SAMPLE_EVERY: u64 = 32;

impl Track {
    fn note(&mut self, off: u64, buf: &[u8]) {
        let end = off + buf.len() as u64;
        self.written.push((off, end));
        // a sample that this write changes no longer says what is on the disk
        // (samples never overlap each other: going back from `end`, the overlapping ones come first)
        let stale: Vec<u64> = self.samples.range(..end).rev().take_while(|(o, (l, _))| **o + *l > off).map(|(o, _)| *o).collect();
        for o in stale {
            self.samples.remove(&o);
        }
        self.writes += 1;
        if buf.len() <= SAMPLE_SMALL || self.writes % SAMPLE_EVERY == 0 {
            use sha2::Digest;
            self.samples.insert(off, (buf.len() as u64, sha2::Sha256::digest(buf).into()));
        }
    }
}

impl Out {
    fn write_at(&self, off: u64, buf: &[u8]) -> Result<()> {
        let off = self.base + off;
        if let Some(t) = &self.track {
            t.lock().unwrap().note(off, buf);
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::FileExt;
            self.f.write_all_at(buf, off)?;
        }
        Ok(())
    }
    fn block(&self, addr: u64, buf: &[u8]) -> Result<()> {
        self.write_at(addr * BSU, buf)
    }
}

struct Alloc {
    next: u64,
    limit: u64,
}

impl Alloc {
    fn take(&mut self, n: u64) -> Result<u64> {
        let a = self.next;
        self.next += n;
        ensure!(self.next <= self.limit, "image too small: needs more than {} blocks ({} MiB); pass a bigger --size", self.limit, self.limit * BSU >> 20);
        Ok(a)
    }
}

// ---------------------------------------------------------------- b-trees

#[derive(Clone, Copy)]
struct TreeKind {
    /// Fixed (key, value) sizes of leaf records, for fixed-size trees.
    fixed: Option<(usize, usize)>,
    bt_flags: u32,
    /// Storage bits for node objects (OBJ_PHYS or 0 for virtual).
    storage: u32,
    subtype: u32,
}

/// Fixed-size nodes get a table of contents sized for a full node:
/// (block - header) / (key + value + toc entry), with 8-byte values in
/// index nodes (newfs_apfs: 112 entries in omap leaves, 144 in index nodes).
fn fixed_toc_entries(kind: &TreeKind, leaf: bool) -> usize {
    let (k, v) = kind.fixed.unwrap();
    (BS - 56) / (k + if leaf { v } else { 8 } + 4)
}

/// How many records fit in a fixed-size node, leaving room for the btree_info.
fn fixed_max(kind: &TreeKind, leaf: bool) -> usize {
    let (k, v) = kind.fixed.unwrap();
    let v = if leaf { v } else { 8 };
    (BS - 56 - 40 - fixed_toc_entries(kind, leaf) * 4) / (k + v)
}
const VAR_SPACE: usize = BS - 56 - 40;

/// A node waiting to be serialized: its records, level and where it goes.
struct PNode {
    recs: Vec<(Vec<u8>, Vec<u8>)>,
    level: u16,
    oid: u64,
    paddr: u64,
}

fn toc_len(kind: &TreeKind, n: usize, leaf: bool) -> usize {
    match kind.fixed {
        Some(_) => fixed_toc_entries(kind, leaf) * 4,
        None => n.div_ceil(8).max(1) * 8 * 8,
    }
}

fn pack(kind: &TreeKind, recs: Vec<(Vec<u8>, Vec<u8>)>, leaf: bool) -> Vec<Vec<(Vec<u8>, Vec<u8>)>> {
    let mut out = Vec::new();
    let mut cur: Vec<(Vec<u8>, Vec<u8>)> = Vec::new();
    let mut bytes = 0usize;
    for (k, v) in recs {
        let fits = match kind.fixed {
            Some(_) => cur.len() < fixed_max(kind, leaf),
            None => toc_len(kind, cur.len() + 1, leaf) + bytes + k.len() + v.len() <= VAR_SPACE,
        };
        if !fits && !cur.is_empty() {
            out.push(std::mem::take(&mut cur));
            bytes = 0;
        }
        bytes += k.len() + v.len();
        cur.push((k, v));
    }
    if !cur.is_empty() || out.is_empty() {
        out.push(cur);
    }
    out
}

/// Builds a whole b-tree bottom-up from sorted records. `place` gives each
/// node its (oid, paddr). Returns (root oid, root paddr, all nodes as
/// (oid, paddr)) after writing every node.
fn build_tree(
    out: &Out,
    kind: TreeKind,
    recs: Vec<(Vec<u8>, Vec<u8>)>,
    place: &mut dyn FnMut() -> Result<(u64, u64)>,
) -> Result<(u64, u64, Vec<(u64, u64)>)> {
    let key_count = recs.len() as u64;
    let longest_key = recs.iter().map(|r| r.0.len()).max().unwrap_or(0) as u32;
    let longest_val = recs.iter().map(|r| r.1.len()).max().unwrap_or(0) as u32;
    let mut all: Vec<(u64, u64)> = Vec::new();
    let mut level_nodes: Vec<PNode> = Vec::new();
    let mut level = 0u16;
    let mut cur = recs;
    loop {
        let groups = pack(&kind, cur, level == 0);
        let single = groups.len() == 1;
        let mut nodes = Vec::with_capacity(groups.len());
        for g in groups {
            let (oid, paddr) = place()?;
            all.push((oid, paddr));
            nodes.push(PNode { recs: g, level, oid, paddr });
        }
        if single {
            let root = nodes.pop().unwrap();
            for n in level_nodes.drain(..) {
                write_node(out, &kind, &n, false, None)?;
            }
            let info = (key_count, all.len() as u64, longest_key, longest_val);
            write_node(out, &kind, &root, true, Some(info))?;
            return Ok((root.oid, root.paddr, all));
        }
        cur = nodes
            .iter()
            .map(|n| {
                let child = if kind.storage == OBJ_PHYS { n.paddr } else { n.oid };
                (n.recs[0].0.clone(), child.to_le_bytes().to_vec())
            })
            .collect();
        for n in level_nodes.drain(..) {
            write_node(out, &kind, &n, false, None)?;
        }
        level_nodes = nodes;
        level += 1;
    }
}

fn write_node(out: &Out, kind: &TreeKind, n: &PNode, root: bool, info: Option<(u64, u64, u32, u32)>) -> Result<()> {
    let mut b = vec![0u8; BS];
    let leaf = n.level == 0;
    let mut flags = 0u16;
    if root {
        flags |= 1;
    }
    if leaf {
        flags |= 2;
    }
    if kind.fixed.is_some() {
        flags |= 4;
    }
    p16(&mut b, 32, flags);
    p16(&mut b, 34, n.level);
    p32(&mut b, 36, n.recs.len() as u32);
    let tl = toc_len(kind, n.recs.len(), leaf);
    p16(&mut b, 40, 0);
    p16(&mut b, 42, tl as u16);
    let kstart = 56 + tl;
    let vend = BS - if root { 40 } else { 0 };
    let (mut kpos, mut vpos) = (0usize, 0usize);
    for (i, (k, v)) in n.recs.iter().enumerate() {
        ensure!(kstart + kpos + k.len() <= vend - vpos - v.len(), "b-tree node overflow");
        b[kstart + kpos..kstart + kpos + k.len()].copy_from_slice(k);
        vpos += v.len();
        b[vend - vpos..vend - vpos + v.len()].copy_from_slice(v);
        match kind.fixed {
            Some(_) => {
                p16(&mut b, 56 + i * 4, kpos as u16);
                p16(&mut b, 56 + i * 4 + 2, vpos as u16);
            }
            None => {
                let t = 56 + i * 8;
                p16(&mut b, t, kpos as u16);
                p16(&mut b, t + 2, k.len() as u16);
                p16(&mut b, t + 4, vpos as u16);
                p16(&mut b, t + 6, v.len() as u16);
            }
        }
        kpos += k.len();
    }
    p16(&mut b, 44, kpos as u16);
    p16(&mut b, 46, (vend - vpos - kstart - kpos) as u16);
    p16(&mut b, 48, 0xffff);
    p16(&mut b, 52, 0xffff);
    if let Some((keys, nodes, lk, lv)) = info {
        let o = BS - 40;
        p32(&mut b, o, kind.bt_flags);
        p32(&mut b, o + 4, BS as u32);
        let (ks, vs) = kind.fixed.unwrap_or((0, 0));
        p32(&mut b, o + 8, ks as u32);
        p32(&mut b, o + 12, vs as u32);
        let (lk, lv) = if kind.fixed.is_some() { (ks as u32, vs as u32) } else { (lk, lv) };
        p32(&mut b, o + 16, lk);
        p32(&mut b, o + 20, lv);
        p64(&mut b, o + 24, keys);
        p64(&mut b, o + 32, nodes);
    }
    let typ = kind.storage | if root { T_BTREE } else { T_BTNODE };
    let hdr_oid = if kind.storage == OBJ_PHYS { n.paddr } else { n.oid };
    seal(&mut b, hdr_oid, typ, kind.subtype);
    out.block(n.paddr, &b)
}

const OMAP_KIND: TreeKind = TreeKind { fixed: Some((16, 16)), bt_flags: 0x12, storage: OBJ_PHYS, subtype: T_OMAP };
const FS_KIND: TreeKind = TreeKind { fixed: None, bt_flags: 0x42, storage: 0, subtype: T_FSTREE };
const EXTREF_KIND: TreeKind = TreeKind { fixed: None, bt_flags: 0x52, storage: OBJ_PHYS, subtype: T_BLOCKREF };
const SNAP_KIND: TreeKind = TreeKind { fixed: None, bt_flags: 0x52, storage: OBJ_PHYS, subtype: T_SNAPMETA };

fn omap_recs(map: &[(u64, u64)]) -> Vec<(Vec<u8>, Vec<u8>)> {
    map.iter()
        .map(|&(oid, paddr)| {
            let mut k = vec![0u8; 16];
            p64(&mut k, 0, oid);
            p64(&mut k, 8, XID);
            let mut v = vec![0u8; 16];
            p32(&mut v, 4, BS as u32);
            p64(&mut v, 8, paddr);
            (k, v)
        })
        .collect()
}

/// omap_phys_t plus its tree. Returns the omap object's paddr.
fn write_omap(out: &Out, at: u64, manual: bool, map: &[(u64, u64)], place: &mut dyn FnMut() -> Result<(u64, u64)>) -> Result<Vec<(u64, u64)>> {
    let (_, root, nodes) = build_tree(out, OMAP_KIND, omap_recs(map), place)?;
    let mut b = vec![0u8; BS];
    p32(&mut b, 32, if manual { 1 } else { 0 });
    p32(&mut b, 40, OBJ_PHYS | T_BTREE);
    p32(&mut b, 44, OBJ_PHYS | T_BTREE);
    p64(&mut b, 48, root);
    seal(&mut b, at, OBJ_PHYS | T_OMAP, 0);
    out.block(at, &b)?;
    Ok(nodes)
}

// ---------------------------------------------------------------- container geometry

fn cpoint_desc_blocks(n: u64) -> u64 {
    if n < 128 * 1024 {
        8
    } else if n < 256 * 1024 {
        12
    } else if n < 50 * 1024 * 256 {
        20 + 60 * ((n - 256 * 1024) / (128 * 1024)) / 23
    } else {
        280
    }
}

fn cpoint_data_blocks(n: u64) -> u64 {
    match n {
        n if n < 4545 => 52,
        n if n < 13633 => 124,
        n if n < 36353 => 160 + 36 * ((n - 13633) / 4544),
        n if n < 131777 => 308 + 4 * ((n - 36353) / 4544),
        n if n < 262144 => 648 + 4 * ((n - 131777) / 4544),
        262144 => 992,
        n if n < 1048576 => {
            let k = (n - 262144) / 131072;
            1248 + 488 * k + 4 * ((n as i64 - (261280 + k as i64 * 131776)) / 2272) as u64
        }
        n if n < 4063232 => 4112 + 256 * ((n - 1048576) / 131072),
        n if n < 13107200 => 10000 + 256 * ((n - 4063232) / 131072),
        _ => 27672,
    }
}

fn ip_fq_node_limit(chunks: u64) -> u16 {
    let r = (3 * (chunks + 751) / 1127 - 1) as u16;
    if r == 2 {
        3
    } else {
        r
    }
}

fn main_fq_node_limit(blocks: u64) -> u16 {
    let r = if blocks < 0x40000 {
        1 + (blocks - 1) / 4544
    } else if blocks < 0x100000 {
        116 + (blocks - 261281) / 2272
    } else {
        512
    } as u16;
    if r == 2 {
        3
    } else {
        r
    }
}

struct Geo {
    n: u64,
    desc_blocks: u64,
    data_base: u64,
    data_blocks: u64,
    sm_blocks: u64,
    chunks: u64,
    cibs: u64,
    cabs: u64,
    ip_blocks: u64,
    ip_bm_size: u64,
    ip_bm_blocks: u64,
    ip_bm_base: u64,
    ip_base: u64,
    nx_omap: u64,
    xid_off: usize,
    bm_off: usize,
    free_next_off: usize,
    addr_off: usize,
    vol_start: u64,
}

impl Geo {
    fn new(n: u64) -> Result<Geo> {
        ensure!(n >= 8192, "container too small ({n} blocks)");
        let chunks = n.div_ceil(BPC);
        let cpc = ((BS - 40) / 32) as u64;
        let cpcab = ((BS - 40) / 8) as u64;
        let cibs = chunks.div_ceil(cpc);
        let mut cabs = cibs.div_ceil(cpcab);
        if cabs == 1 {
            cabs = 0;
        }
        ensure!(cabs <= 1000, "container too big");
        let ip_blocks = (chunks + cibs + cabs) * 3;
        let ip_bm_size = ip_blocks.div_ceil(BPC);
        let ip_bm_blocks = 16 * ip_bm_size;
        let desc_blocks = cpoint_desc_blocks(n);
        let data_base = 1 + desc_blocks;
        let data_blocks = cpoint_data_blocks(n);
        let xid_off = 2520usize;
        let bm_off = xid_off + 8 * ip_bm_size as usize;
        let free_next_off = bm_off + (2 * ip_bm_size as usize).div_ceil(8) * 8;
        let addr_off = free_next_off + 2 * ip_bm_blocks as usize;
        let entries = if cabs > 0 { cabs } else { cibs } as usize;
        let sm_blocks = (addr_off + 8 * entries).div_ceil(BS) as u64;
        ensure!(4 + sm_blocks < data_blocks / 4, "space manager too big");
        let nx_omap = data_base + data_blocks;
        let ip_bm_base = nx_omap + 2;
        let ip_base = ip_bm_base + ip_bm_blocks;
        let vol_start = ip_base + ip_blocks;
        Ok(Geo {
            n,
            desc_blocks,
            data_base,
            data_blocks,
            sm_blocks,
            chunks,
            cibs,
            cabs,
            ip_blocks,
            ip_bm_size,
            ip_bm_blocks,
            ip_bm_base,
            ip_base,
            nx_omap,
            xid_off,
            bm_off,
            free_next_off,
            addr_off,
            vol_start,
        })
    }
    fn reaper(&self) -> u64 {
        self.data_base
    }
    fn spaceman(&self) -> u64 {
        self.data_base + 1
    }
    fn ipfq(&self) -> u64 {
        self.spaceman() + self.sm_blocks
    }
    fn mainfq(&self) -> u64 {
        self.ipfq() + 1
    }
    fn data_len(&self) -> u64 {
        self.sm_blocks + 3
    }
}

// ---------------------------------------------------------------- data copy

/// File data on its way out. Blocks are allocated one after another, within a file and from one file to the next,
/// so runs of them go out as one write instead of one per block.
struct Coalesce {
    /// block address of the first byte of `buf`
    at: u64,
    buf: Vec<u8>,
}

impl Coalesce {
    const BYTES: usize = 1 << 20;

    fn new() -> Coalesce {
        Coalesce { at: 0, buf: Vec::with_capacity(Self::BYTES) }
    }

    fn block(&mut self, out: &Out, addr: u64, blk: &[u8]) -> Result<()> {
        if self.buf.len() + blk.len() > Self::BYTES || self.at + self.buf.len() as u64 / BSU != addr {
            self.flush(out)?;
            self.at = addr;
        }
        self.buf.extend_from_slice(blk);
        Ok(())
    }

    fn flush(&mut self, out: &Out) -> Result<()> {
        if !self.buf.is_empty() {
            out.block(self.at, &self.buf)?;
            self.buf.clear();
        }
        Ok(())
    }
}

struct Extent {
    logical: u64,
    bytes: u64,
    /// 0 = hole
    phys: u64,
}

struct Stream {
    size: u64,
    extents: Vec<Extent>,
    sparse: u64,
}

impl Stream {
    fn alloced(&self) -> u64 {
        self.extents.iter().map(|e| e.bytes).sum()
    }
}

/// Files up to this size are read ahead of the writer.
const AHEAD_MAX: u64 = 1 << 20;
/// Files opened and read at once.
const READERS: usize = 8;
/// A batch of read-ahead files is closed at this many files or bytes.
const BATCH_FILES: usize = 256;
const BATCH_BYTES: u64 = 16 << 20;

/// Reads `files` (path, expected size) on several threads and sends their contents to `tx` in the order given.
/// Stops early when the receiver is gone.
fn read_ahead(files: &[(&std::path::Path, u64)], tx: std::sync::mpsc::SyncSender<Vec<std::io::Result<Vec<u8>>>>) {
    let mut rest = files;
    while !rest.is_empty() {
        let mut bytes = 0;
        let n = rest.iter().take(BATCH_FILES).take_while(|f| {
            let fits = bytes < BATCH_BYTES;
            bytes += f.1;
            fits
        });
        let (batch, later) = rest.split_at(n.count().max(1));
        rest = later;
        let per_thread = batch.len().div_ceil(READERS);
        let read: Vec<std::io::Result<Vec<u8>>> = std::thread::scope(|s| {
            let handles: Vec<_> = batch.chunks(per_thread).map(|c| s.spawn(move || c.iter().map(|f| std::fs::read(f.0)).collect::<Vec<_>>())).collect();
            // a reader that panicked leaves the batch short, which the writer reports
            handles.into_iter().flat_map(|h| h.join().unwrap_or_default()).collect()
        });
        if tx.send(read).is_err() {
            return;
        }
    }
}

/// Copies `size` bytes into freshly allocated blocks; zero runs of at least
/// HOLE_MIN_BLOCKS blocks become holes when `holes` is set.
fn copy_stream(out: &Out, pending: &mut Coalesce, alloc: &mut Alloc, src: &mut dyn Read, size: u64, holes: bool, phys: &mut Vec<(u64, u64)>) -> Result<Stream> {
    let mut st = Stream { size, extents: vec![], sparse: 0 };
    if size == 0 {
        return Ok(st);
    }
    let total_blocks = size.div_ceil(BSU);
    const CHUNK: u64 = 256; // blocks per read
    let mut buf = vec![0u8; (CHUNK * BSU) as usize];
    let mut done_blocks = 0u64;
    // pending run: (is_hole, start_block_logical, blocks, phys_start)
    let mut run: Option<(bool, u64, u64, u64)> = None;
    let mut zero_pending: u64 = 0; // zero blocks seen but not yet decided
    let mut zero_buf_start = 0u64;
    let flush = |st: &mut Stream, phys: &mut Vec<(u64, u64)>, r: (bool, u64, u64, u64)| {
        let (hole, start, n, p) = r;
        if n == 0 {
            return;
        }
        st.extents.push(Extent { logical: start * BSU, bytes: n * BSU, phys: if hole { 0 } else { p } });
        if hole {
            st.sparse += n * BSU;
        } else {
            phys.push((p, n));
        }
    };
    let zero_block = vec![0u8; BS];
    while done_blocks < total_blocks {
        let nb = (total_blocks - done_blocks).min(CHUNK);
        let want = ((size - done_blocks * BSU).min(nb * BSU)) as usize;
        src.read_exact(&mut buf[..want]).context("reading file data")?;
        buf[want..(nb * BSU) as usize].fill(0);
        for i in 0..nb {
            let blk = &buf[(i * BSU) as usize..((i + 1) * BSU) as usize];
            let lb = done_blocks + i;
            let is_zero = holes && blk.iter().all(|&x| x == 0);
            if is_zero {
                if zero_pending == 0 {
                    zero_buf_start = lb;
                }
                zero_pending += 1;
                continue;
            }
            // a data block: decide what the pending zero blocks become
            if zero_pending > 0 {
                if zero_pending >= HOLE_MIN_BLOCKS {
                    if let Some(r) = run.take() {
                        flush(&mut st, phys, r);
                    }
                    flush(&mut st, phys, (true, zero_buf_start, zero_pending, 0));
                } else {
                    for z in 0..zero_pending {
                        data_block(out, pending, alloc, &mut run, &mut st, phys, zero_buf_start + z, &zero_block, &flush)?;
                    }
                }
                zero_pending = 0;
            }
            data_block(out, pending, alloc, &mut run, &mut st, phys, lb, blk, &flush)?;
        }
        done_blocks += nb;
    }
    if zero_pending > 0 {
        if zero_pending >= HOLE_MIN_BLOCKS {
            if let Some(r) = run.take() {
                flush(&mut st, phys, r);
            }
            flush(&mut st, phys, (true, zero_buf_start, zero_pending, 0));
        } else {
            for z in 0..zero_pending {
                data_block(out, pending, alloc, &mut run, &mut st, phys, zero_buf_start + z, &zero_block, &flush)?;
            }
        }
    }
    if let Some(r) = run.take() {
        flush(&mut st, phys, r);
    }
    Ok(st)
}

#[allow(clippy::too_many_arguments)]
fn data_block(
    out: &Out,
    pending: &mut Coalesce,
    alloc: &mut Alloc,
    run: &mut Option<(bool, u64, u64, u64)>,
    st: &mut Stream,
    phys: &mut Vec<(u64, u64)>,
    lb: u64,
    blk: &[u8],
    flush: &dyn Fn(&mut Stream, &mut Vec<(u64, u64)>, (bool, u64, u64, u64)),
) -> Result<()> {
    let p = alloc.take(1)?;
    pending.block(out, p, blk)?;
    match run {
        Some((false, start, n, ps)) if *ps + *n == p && *start + *n == lb => *n += 1,
        _ => {
            if let Some(r) = run.take() {
                flush(st, phys, r);
            }
            *run = Some((false, lb, 1, p));
        }
    }
    Ok(())
}

fn dstream_bytes(st: &Stream) -> Vec<u8> {
    let mut d = vec![0u8; 40];
    p64(&mut d, 0, st.size);
    p64(&mut d, 8, st.alloced());
    p64(&mut d, 24, st.size);
    d
}

// ---------------------------------------------------------------- the writer

struct XField {
    ty: u8,
    flags: u8,
    data: Vec<u8>,
}

fn xf_blob(mut fields: Vec<XField>) -> Vec<u8> {
    fields.sort_by_key(|f| f.ty);
    let mut hdr = Vec::new();
    let mut data = Vec::new();
    hdr.extend_from_slice(&(fields.len() as u16).to_le_bytes());
    let used: usize = fields.iter().map(|f| f.data.len().div_ceil(8) * 8).sum();
    hdr.extend_from_slice(&(used as u16).to_le_bytes());
    for f in &fields {
        hdr.push(f.ty);
        hdr.push(f.flags);
        hdr.extend_from_slice(&(f.data.len() as u16).to_le_bytes());
        data.extend_from_slice(&f.data);
        data.resize(data.len().div_ceil(8) * 8, 0);
    }
    hdr.extend(data);
    hdr
}

fn cstr(s: &str) -> Vec<u8> {
    let mut v = s.as_bytes().to_vec();
    v.push(0);
    v
}

/// Rough block estimate for --size defaults.
pub fn estimate_blocks(tree: &Tree) -> u64 {
    let mut b = 0u64;
    let mut meta = 0u64;
    for i in &tree.inodes {
        b += i.size.div_ceil(BSU);
        if let Some(Compressed { rsrc: Some((_, n)), .. }) = &i.compressed {
            b += n.div_ceil(BSU);
        }
        meta += 200;
        for (n, v) in &i.xattrs {
            meta += 16 + n.len() as u64;
            if v.len() > XATTR_MAX_EMBEDDED {
                b += (v.len() as u64).div_ceil(BSU);
            } else {
                meta += v.len() as u64;
            }
        }
    }
    meta += tree.ents.len() as u64 * 80;
    b + meta.div_ceil(2000) * 2
}

pub fn write(tree: &Tree, out_path: &std::path::Path, o: &Opts) -> Result<Report> {
    let f = File::options().read(true).write(true).create(true).truncate(true).open(out_path).with_context(|| format!("creating {}", out_path.display()))?;
    crate::sparse::mark(&f).with_context(|| format!("marking {} sparse", out_path.display()))?;
    Ok(write_to(tree, f, o, false, 0, None, None)?.0)
}

/// What an in-place write checked after it was done.
#[derive(Debug, Default, Clone)]
pub struct InPlace {
    /// bytes of zeros written where the image would have had holes (inside the used part)
    pub zeroed: u64,
    /// ranges read back and compared with what was written, and their bytes
    pub samples: u64,
    pub sampled_bytes: u64,
    pub used_bytes: u64,
    /// bytes of file data taken over where extraction had placed them (see apfs_place), and what the placed area
    /// leaves as free space
    pub placed_bytes: u64,
    pub placed_free: u64,
}

/// [`write`] straight onto `target` (a disk partition, or a file standing in for one) instead of into a new image
/// file that is copied there later. Nothing of the target is assumed to be zero: every byte of the used part that the
/// writer does not write itself is written as zeros, so the used part is byte for byte what [`write`] makes (the
/// rest is free space, as the copy of an image's used part left it). Afterwards the target is synced, its cached
/// pages dropped, and a sample read back and compared: every metadata object and small file (writes of up to 64
/// KiB, what the volume's structure depends on) and one in 32 of the file data writes, about 3 % of the data. A full
/// read-back would be another pass over the whole volume; what it adds over the sample is catching a disk that
/// silently loses a scattered few writes, which the drive's own ECC is there for.
///
/// `reserve` bytes at the end of the container are left alone: the container spans them (they are its free space)
/// but nothing is written there, so the build's scratch space can live in that tail of the same partition until the
/// volume is written, and no partition or container has to be grown afterwards. A volume that would need them is an
/// error before anything is written past its own used part.
pub fn write_in_place(tree: &Tree, target: &std::path::Path, o: &Opts, reserve: u64) -> Result<(Report, InPlace)> {
    ensure!(!o.gpt, "an in-place volume goes onto a partition: no GPT of its own");
    let f = File::options().read(true).write(true).open(target).with_context(|| format!("opening {}", target.display()))?;
    let (rep, ip, _) = write_to(tree, f, o, true, reserve, None, None)?;
    Ok((rep, ip.unwrap_or_default()))
}

/// [`write_in_place`] of a tree that has not been through [`crate::compress::compress`]: the files are compressed on
/// `threads` threads while the volume is written, ahead of the writer in inode order, so there is no spill file (9.3
/// GB for 26C62, written and read back once more) and compressing overlaps writing. The volume is byte for byte the
/// one `compress` then `write_in_place` make.
pub fn write_in_place_compressing(tree: &Tree, target: &std::path::Path, o: &Opts, reserve: u64, threads: usize) -> Result<(Report, InPlace, crate::compress::Stats)> {
    ensure!(!o.gpt, "an in-place volume goes onto a partition: no GPT of its own");
    let f = File::options().read(true).write(true).open(target).with_context(|| format!("opening {}", target.display()))?;
    let (rep, ip, st) = write_to(tree, f, o, true, reserve, Some(threads.max(1)), None)?;
    Ok((rep, ip.unwrap_or_default(), st))
}

/// [`write_in_place_compressing`] for a target that already holds file contents (see [`crate::apfs_place`]): a file
/// whose bytes are there keeps those blocks, and only the rest is written, behind the placed area. The files,
/// their metadata and their holes are the ones a copy gives; the block addresses differ, and the parts of the placed
/// area no file uses are free space. That free space keeps its old bytes: it is the extracted input of this build.
pub fn write_in_place_placed(tree: &Tree, target: &std::path::Path, o: &Opts, reserve: u64, threads: usize, placed: &Placed) -> Result<(Report, InPlace, crate::compress::Stats)> {
    ensure!(!o.gpt, "an in-place volume goes onto a partition: no GPT of its own");
    ensure!(placed.target == target, "the extracted files are on {}, not on {}", placed.target.display(), target.display());
    let f = File::options().read(true).write(true).open(target).with_context(|| format!("opening {}", target.display()))?;
    let (rep, ip, st) = write_to(tree, f, o, true, reserve, Some(threads.max(1)), Some(placed))?;
    Ok((rep, ip.unwrap_or_default(), st))
}

/// Where the placed area of a container of `size` bytes begins: after its fixed structures and the volume's first
/// three blocks (superblock, object map, snapshot tree).
pub fn place_start(size: u64) -> Result<u64> {
    Ok((Geo::new(size / BSU)?.vol_start + 3) * BSU)
}

/// Where a file's bytes are placed: offset, length, and the edits over them.
fn placed_at<'a>(placed: Option<&Placed>, ino: &'a Ino) -> Option<(u64, u64, &'a [(u64, Vec<u8>)])> {
    let p = placed?;
    match &ino.data {
        Data::Slice(path, off) if p.holds(path, *off, ino.size) => Some((*off, ino.size, &[])),
        Data::Patched(f) if p.holds(&f.base, f.base_off, f.base_len) => Some((f.base_off, f.base_len, &f.edits)),
        _ => None,
    }
}

/// Reads a placed file's bytes (with its edits) through `f`, the open target.
fn read_placed(ino: &Ino, f: &File, at: u64, buf: &mut [u8]) -> Result<()> {
    match &ino.data {
        Data::Slice(_, off) => crate::apfs_place::read_at(f, buf, off + at),
        Data::Patched(p) => p.read_at(f, at, buf),
        _ => bail!("not a placed file"),
    }
}

fn plan_placed(placed: Option<&Placed>, ino: &Ino, f: &File) -> Result<Option<Plan>> {
    let (Some(p), Some((off, len, edits))) = (placed, placed_at(placed, ino)) else { return Ok(None) };
    p.plan(off, len, ino.size, edits, f, &|at, buf| read_placed(ino, f, at, buf)).map(Some)
}

/// The placed blocks files have taken, by address: a block belongs to one file (several programs thinned out of one
/// hard-linked fat file name the same bytes; the first takes them, the others get copies).
#[derive(Default)]
struct Claims(std::collections::BTreeMap<u64, u64>);

impl Claims {
    fn free(&self, a: u64, n: u64) -> bool {
        self.0.range(..a + n).next_back().is_none_or(|(&s, &l)| s + l <= a)
    }
    /// Takes the plan's placed blocks, or none of them when one is taken already.
    fn take(&mut self, plan: &Plan) -> bool {
        let at = || plan.iter().filter_map(|(n, s)| if let Src::At(b) = s { Some((*b, *n)) } else { None });
        if !at().all(|(b, n)| self.free(b, n)) {
            return false;
        }
        self.0.extend(at());
        true
    }
    /// What is left of `lo..hi`, as (first, end).
    fn gaps(&self, lo: u64, hi: u64) -> Vec<(u64, u64)> {
        let (mut v, mut at) = (Vec::new(), lo);
        for (&a, &n) in self.0.range(lo..hi) {
            if a > at {
                v.push((at, a));
            }
            at = a + n;
        }
        if at < hi {
            v.push((at, hi));
        }
        v
    }
}

/// A placed file's stream: its blocks where they are, new ones written behind the placed area.
fn adopt(plan: Plan, size: u64, out: &Out, pending: &mut Coalesce, alloc: &mut Alloc, phys: &mut Vec<(u64, u64)>) -> Result<Stream> {
    let mut st = Stream { size, extents: vec![], sparse: 0 };
    let mut lb = 0;
    for (n, src) in plan {
        let at = match src {
            Src::At(b) => b,
            Src::Hole => 0,
            Src::New(d) => {
                let at = alloc.take(n)?;
                for (i, blk) in d.chunks_exact(BS).enumerate() {
                    pending.block(out, at + i as u64, blk)?;
                }
                at
            }
        };
        match st.extents.last_mut() {
            Some(e) if at != 0 && e.phys != 0 && e.phys + e.bytes / BSU == at => {
                e.bytes += n * BSU;
                phys.last_mut().expect("an extent before").1 += n;
            }
            _ => {
                st.extents.push(Extent { logical: lb * BSU, bytes: n * BSU, phys: at });
                if at == 0 {
                    st.sparse += n * BSU;
                } else {
                    phys.push((at, n));
                }
            }
        }
        lb += n;
    }
    Ok(st)
}

/// What a compressor leaves for the writer.
enum Made {
    Bytes(crate::compress::Outcome),
    /// the file keeps its placed blocks: not on the allowlist (`plain`), or not smaller compressed
    Stays { plan: Plan, plain: bool },
}

/// [`crate::compress::compress_bytes`] for a file that may be placed: one that stays as it is, which its first bytes
/// tell for nearly all, is not read.
fn make(placed: Option<&Placed>, f: &File, ino: &Ino, path: &str) -> Result<Made> {
    use crate::compress::{compress_bytes, compressible, read_data, Outcome};
    if placed_at(placed, ino).is_none() {
        return Ok(Made::Bytes(compress_bytes(path, read_data(&ino.data, ino.size)?)?));
    }
    let stays = |plain| Ok(Made::Stays { plan: plan_placed(placed, ino, f)?.context("not placed")?, plain });
    let mut head = vec![0u8; ino.size.min(BSU) as usize];
    read_placed(ino, f, 0, &mut head)?;
    if !compressible(path, &head) {
        return stays(true);
    }
    // one block cannot get smaller
    if ino.size <= BSU {
        return stays(false);
    }
    match compress_bytes(path, read_data(&ino.data, ino.size)?)? {
        Outcome::Keep(_) => stays(false),
        o => Ok(Made::Bytes(o)),
    }
}

/// Compressors ahead of the writer: each takes the next eligible inode (while the files in flight stay within the
/// window), compresses it and leaves the outcome for the writer, which takes them in inode order.
struct CompressPipe {
    /// outcomes by inode, files and bytes done but not taken
    done: std::sync::Mutex<(HashMap<usize, Result<Made>>, usize, u64)>,
    ready: std::sync::Condvar,
    /// next job to hand out, and bytes handed out so far
    next: std::sync::Mutex<(usize, u64)>,
    room: std::sync::Condvar,
    /// jobs and bytes the writer has taken
    consumed: std::sync::Mutex<(usize, u64)>,
    stop: std::sync::atomic::AtomicBool,
}

impl CompressPipe {
    fn work(&self, tree: &Tree, jobs: &[usize], paths: &[Option<String>], placed: Option<&Placed>, target: &File) {
        use std::sync::atomic::Ordering::Relaxed;
        loop {
            let k = {
                let mut n = self.next.lock().unwrap();
                loop {
                    if self.stop.load(Relaxed) || n.0 >= jobs.len() {
                        return;
                    }
                    let c = *self.consumed.lock().unwrap();
                    if n.0 - c.0 < COMPRESS_WINDOW_FILES && n.1 - c.1 < COMPRESS_WINDOW_BYTES {
                        break;
                    }
                    n = self.room.wait_timeout(n, std::time::Duration::from_millis(50)).unwrap().0;
                }
                let k = n.0;
                n.0 += 1;
                n.1 += tree.inodes[jobs[k]].size;
                k
            };
            let i = jobs[k];
            let ino = &tree.inodes[i];
            let path = paths[i].as_deref().unwrap_or("");
            let r = make(placed, target, ino, path).with_context(|| format!("compressing {path}"));
            self.done.lock().unwrap().0.insert(i, r);
            self.ready.notify_all();
        }
    }

    /// The outcome for inode `i` (its turn has come), waiting for it.
    fn take(&self, i: usize, size: u64) -> Result<Made> {
        let mut d = self.done.lock().unwrap();
        loop {
            if let Some(r) = d.0.remove(&i) {
                drop(d);
                let mut c = self.consumed.lock().unwrap();
                c.0 += 1;
                c.1 += size;
                drop(c);
                self.room.notify_all();
                return r;
            }
            d = self.ready.wait(d).unwrap();
        }
    }
}

/// Files being compressed ahead of the writer hold at most this many bytes, or this many files.
const COMPRESS_WINDOW_BYTES: u64 = 1 << 30;
const COMPRESS_WINDOW_FILES: usize = 4096;

/// Size of a file or a block device (whose metadata says 0).
fn target_len(f: &File) -> Result<u64> {
    use std::io::{Seek, SeekFrom};
    let mut g = f.try_clone()?;
    let n = g.seek(SeekFrom::End(0))?;
    g.seek(SeekFrom::Start(0))?;
    Ok(n)
}

/// Drops `f`'s cached pages (so a read comes from the device), after a sync.
#[cfg(target_os = "linux")]
fn drop_cache(f: &File, len: u64) {
    use std::os::unix::io::AsRawFd;
    unsafe {
        libc::posix_fadvise(f.as_raw_fd(), 0, len as i64, libc::POSIX_FADV_DONTNEED);
        // a block device keeps its own buffers: BLKFLSBUF (_IO(0x12, 97)) flushes them (ENOTTY on a file)
        libc::ioctl(f.as_raw_fd(), 0x1261 as _);
    }
}
#[cfg(not(target_os = "linux"))]
fn drop_cache(_f: &File, _len: u64) {}

fn read_exact_at(f: &File, buf: &mut [u8], off: u64) -> Result<()> {
    #[cfg(unix)]
    std::os::unix::fs::FileExt::read_exact_at(f, buf, off)?;
    #[cfg(windows)]
    {
        let mut done = 0;
        while done < buf.len() {
            let n = std::os::windows::fs::FileExt::seek_read(f, &mut buf[done..], off + done as u64)?;
            ensure!(n > 0, "short read");
            done += n;
        }
    }
    Ok(())
}

fn write_to(tree: &Tree, f: File, o: &Opts, in_place: bool, reserve: u64, comp: Option<usize>, placed: Option<&Placed>) -> Result<(Report, Option<InPlace>, crate::compress::Stats)> {
    let out_path = std::path::Path::new("the volume");
    ensure!(!tree.inodes.is_empty() && tree.inodes[0].is_dir(), "tree has no root directory");
    ensure!(o.volname.len() < 256, "volume name too long");
    let case_fold = !o.case_sensitive;

    // ---- ids, links, children
    let ni = tree.inodes.len();
    let mut ino_id = vec![0u64; ni];
    ino_id[0] = ROOT_INO;
    let mut next_obj = MIN_USER_INO;
    for id in ino_id.iter_mut().skip(1) {
        *id = next_obj;
        next_obj += 1;
    }
    let mut links: Vec<Vec<usize>> = vec![vec![]; ni];
    let mut children: Vec<Vec<usize>> = vec![vec![]; ni];
    for (e, ent) in tree.ents.iter().enumerate() {
        ensure!(ent.ino != 0, "{}: the root cannot be linked", ent.name);
        ensure!(tree.inodes[ent.parent].is_dir(), "{}: parent is not a directory", ent.name);
        ensure!(!ent.name.is_empty() && ent.name.len() <= 255 && !ent.name.contains('/') && !ent.name.contains('\0'), "bad file name {:?}", ent.name);
        links[ent.ino].push(e);
        children[ent.parent].push(e);
    }
    for (i, l) in links.iter().enumerate().skip(1) {
        ensure!(!l.is_empty(), "inode {i} has no directory entry");
        ensure!(l.len() == 1 || !tree.inodes[i].is_dir(), "directory {} has hard links", tree.ents[l[0]].name);
    }
    // sibling ids for hard links, primary = lowest sibling id = first entry
    let mut sib_id: HashMap<usize, u64> = HashMap::new();
    for l in links.iter().filter(|l| l.len() > 1) {
        for &e in l {
            sib_id.insert(e, next_obj);
            next_obj += 1;
        }
    }
    // duplicate names in a directory
    for (d, c) in children.iter().enumerate() {
        let mut seen = std::collections::HashSet::new();
        for &e in c {
            let n: String = hash_chars(&tree.ents[e].name, case_fold).into_iter().collect();
            ensure!(seen.insert(n), "duplicate name {:?} in directory inode {}", tree.ents[e].name, d);
        }
    }

    // ---- geometry
    let est = estimate_blocks(tree);
    let n = match o.size {
        Some(s) => s / BSU,
        None => {
            let g0 = Geo::new((est + est / 4 + 65536).max(8192))?;
            let need = g0.vol_start + est;
            (need + need / 5 + 65536).div_ceil(256) * 256
        }
    };
    let g = Geo::new(n)?;
    ensure!(g.vol_start + 16 < n, "container too small");
    ensure!(o.preboot.is_none() || n * BSU > 512 << 20, "a Preboot volume needs a container of more than 512 MiB (one volume per 512 MiB)");

    let part_off = if o.gpt { 1 << 20 } else { 0 };
    let total_len = part_off + n * BSU + if o.gpt { 1 << 20 } else { 0 };
    if in_place {
        let have = target_len(&f)?;
        ensure!(have >= total_len, "the target holds {have} bytes, the container needs {total_len}");
    } else {
        f.set_len(total_len)?;
    }
    let _ = out_path;
    let out = Out { f, base: part_off, track: in_place.then(Default::default) };

    ensure!(reserve / BSU < n, "the reserved tail ({reserve} bytes) is the whole container");
    let mut alloc = Alloc { next: g.vol_start, limit: n - reserve / BSU };
    let vsb_at = alloc.take(1)?;
    let vomap_at = alloc.take(1)?;
    let snap_at = alloc.take(1)?;
    let area = match placed {
        Some(p) => {
            ensure!(p.start == alloc.next * BSU, "the placed area starts at {}, this container's at {}", p.start, alloc.next * BSU);
            alloc.take((p.end - p.start) / BSU)?;
            (p.start / BSU, p.end / BSU)
        }
        None => (alloc.next, alloc.next),
    };
    let mut claims = Claims::default();

    // ---- data
    let mut phys: Vec<(u64, u64, u64)> = Vec::new(); // paddr, blocks, owner
    let mut streams: Vec<Option<Stream>> = (0..ni).map(|_| None).collect();
    let mut xstreams: HashMap<(usize, usize), (u64, Stream)> = HashMap::new();
    let mut rep = Report::default();
    let t0 = std::time::Instant::now();
    let mut last = std::time::Instant::now();
    let mut pending = Coalesce::new();
    // Most files are small, and opening them one at a time is most of this loop: they are read ahead on their own
    // threads, and written here in the order of the inodes.
    // compressing while writing: the files compress() would look at come from the compressors, in inode order
    let elig: Vec<Option<String>> = if comp.is_some() { crate::compress::eligible(tree) } else { vec![None; ni] };
    let jobs: Vec<usize> = (0..ni).filter(|&i| elig[i].is_some()).collect();
    let mut over: HashMap<usize, Ino> = HashMap::new();
    let mut cst = crate::compress::Stats::default();
    let small: Vec<(&std::path::Path, u64)> = tree.inodes.iter().enumerate().filter(|(k, i)| elig[*k].is_none() && matches!(i.kind, Kind::File) && i.size > 0 && i.size <= AHEAD_MAX).filter_map(|(_, i)| match &i.data {
        Data::Path(p) => Some((p.as_path(), i.size)),
        _ => None,
    }).collect();
    let pipe = CompressPipe { done: std::sync::Mutex::new((HashMap::new(), 0, 0u64)), ready: std::sync::Condvar::new(), next: std::sync::Mutex::new((0usize, 0u64)), room: std::sync::Condvar::new(), consumed: std::sync::Mutex::new((0usize, 0u64)), stop: std::sync::atomic::AtomicBool::new(false) };
    std::thread::scope(|s| -> Result<()> {
        let (tx, ahead) = std::sync::mpsc::sync_channel(2);
        let small = &small;
        s.spawn(move || read_ahead(small, tx));
        for _ in 0..comp.unwrap_or(0) {
            let (pipe, jobs, elig, target) = (&pipe, &jobs, &elig, &out.f);
            s.spawn(move || pipe.work(tree, jobs, elig, placed, target));
        }
        // the compressors stop when the writer does, whatever happens to it
        struct Stop<'a>(&'a CompressPipe);
        impl Drop for Stop<'_> {
            fn drop(&mut self) {
                self.0.stop.store(true, std::sync::atomic::Ordering::Relaxed);
                self.0.room.notify_all();
            }
        }
        let _stop = Stop(&pipe);
        let mut ready = std::collections::VecDeque::new();
        let mut kept: Option<Vec<u8>> = None;
        let mut plan: Option<Plan> = None;
        // progress: file bytes (as they are before compression) gone through, of all of them
        let total_bytes: u64 = tree.inodes.iter().map(|i| i.size + i.compressed.as_ref().map_or(0, |c| c.size)).sum();
        let mut through = 0u64;
        for i in 0..ni {
            through += tree.inodes[i].size + tree.inodes[i].compressed.as_ref().map_or(0, |c| c.size);
            if elig[i].is_some() {
                match pipe.take(i, tree.inodes[i].size)? {
                    Made::Stays { plan: p, plain } => {
                        if plain {
                            cst.plain += 1;
                            cst.plain_blocks += tree.inodes[i].size.div_ceil(BSU);
                        } else {
                            cst.kept += 1;
                        }
                        plan = Some(p);
                    }
                    Made::Bytes(crate::compress::Outcome::Plain(data)) => {
                        cst.plain += 1;
                        cst.plain_blocks += tree.inodes[i].size.div_ceil(BSU);
                        kept = Some(data);
                    }
                    Made::Bytes(crate::compress::Outcome::Keep(data)) => {
                        cst.kept += 1;
                        kept = Some(data);
                    }
                    Made::Bytes(crate::compress::Outcome::Fork { header, fork }) => {
                        let mut c = tree.inodes[i].clone();
                        let len = fork.len() as u64;
                        crate::compress::apply(&mut c, header, Data::Bytes(fork), len, &mut cst);
                        over.insert(i, c);
                    }
                }
            }
            let ino = over.get(&i).unwrap_or(&tree.inodes[i]);
            if elig[i].is_none() && matches!(ino.kind, Kind::File) && ino.size > 0 {
                plan = plan_placed(placed, ino, &out.f).with_context(|| format!("inode {i}"))?;
            }
            if let Some(plan) = plan.take().filter(|p| claims.take(p)) {
                let mut p = Vec::new();
                let st = adopt(plan, ino.size, &out, &mut pending, &mut alloc, &mut p)?;
                phys.extend(p.into_iter().map(|(a, b)| (a, b, ino_id[i])));
                rep.data_bytes += ino.size;
                rep.sparse_bytes += st.sparse;
                streams[i] = Some(st);
            } else if let (Some(data), true) = (kept.take(), matches!(ino.kind, Kind::File) && ino.size > 0) {
                // a file compression did not make smaller: as it is, from the bytes the compressor read
                let mut p = Vec::new();
                ensure!(data.len() as u64 == ino.size, "inode {i}: size changed while compressing");
                let st = copy_stream(&out, &mut pending, &mut alloc, &mut &data[..], ino.size, true, &mut p)?;
                phys.extend(p.into_iter().map(|(a, b)| (a, b, ino_id[i])));
                rep.data_bytes += ino.size;
                rep.sparse_bytes += st.sparse;
                streams[i] = Some(st);
            } else if matches!(ino.kind, Kind::File) && ino.size > 0 {
                let mut p = Vec::new();
                let st = match &ino.data {
                    Data::Path(path) if ino.size <= AHEAD_MAX => {
                        if ready.is_empty() {
                            ready.extend(ahead.recv().context("the file readers stopped")?);
                        }
                        let b = ready.pop_front().context("a file reader failed")?.with_context(|| format!("reading {}", path.display()))?;
                        ensure!(b.len() as u64 == ino.size, "{}: size changed ({} != {})", path.display(), b.len(), ino.size);
                        copy_stream(&out, &mut pending, &mut alloc, &mut &b[..], ino.size, true, &mut p)?
                    }
                    Data::Path(path) => {
                        let mut fh = File::open(path).with_context(|| format!("opening {}", path.display()))?;
                        let len = fh.metadata()?.len();
                        ensure!(len == ino.size, "{}: size changed ({} != {})", path.display(), len, ino.size);
                        copy_stream(&out, &mut pending, &mut alloc, &mut fh, ino.size, true, &mut p)?
                    }
                    Data::Slice(path, off) => {
                        use std::io::{Seek, SeekFrom};
                        let mut fh = File::open(path).with_context(|| format!("opening {}", path.display()))?;
                        // not the metadata's length: a file placed on the target is a slice of a partition, whose is 0
                        let len = target_len(&fh)?;
                        ensure!(off.checked_add(ino.size).is_some_and(|e| e <= len), "{}: {} bytes at {off} run past its end ({len})", path.display(), ino.size);
                        fh.seek(SeekFrom::Start(*off))?;
                        copy_stream(&out, &mut pending, &mut alloc, &mut (&mut fh).take(ino.size), ino.size, true, &mut p)?
                    }
                    Data::Bytes(b) => {
                        ensure!(b.len() as u64 == ino.size, "inode {i}: data size mismatch");
                        copy_stream(&out, &mut pending, &mut alloc, &mut &b[..], ino.size, true, &mut p)?
                    }
                    Data::Patched(pf) => {
                        ensure!(pf.len == ino.size, "inode {i}: patched file size mismatch");
                        copy_stream(&out, &mut pending, &mut alloc, &mut pf.reader()?, ino.size, true, &mut p)?
                    }
                    Data::None => bail!("inode {i}: regular file of {} bytes without data", ino.size),
                };
                phys.extend(p.into_iter().map(|(a, b)| (a, b, ino_id[i])));
                rep.data_bytes += ino.size;
                rep.sparse_bytes += st.sparse;
                streams[i] = Some(st);
            }
            if let Some(Compressed { rsrc: Some((src, len)), .. }) = &ino.compressed {
                let id = next_obj;
                next_obj += 1;
                let mut p = Vec::new();
                let st = match src {
                    Data::Slice(path, off) => {
                        use std::io::{Seek, SeekFrom};
                        let mut fh = File::open(path).with_context(|| format!("opening {}", path.display()))?;
                        fh.seek(SeekFrom::Start(*off))?;
                        copy_stream(&out, &mut pending, &mut alloc, &mut (&mut fh).take(*len), *len, false, &mut p)?
                    }
                    Data::Bytes(b) => copy_stream(&out, &mut pending, &mut alloc, &mut &b[..], *len, false, &mut p)?,
                    Data::Path(path) => copy_stream(&out, &mut pending, &mut alloc, &mut File::open(path)?, *len, false, &mut p)?,
                    Data::Patched(pf) => copy_stream(&out, &mut pending, &mut alloc, &mut pf.reader()?, *len, false, &mut p)?,
                    Data::None => bail!("inode {i}: resource fork without data"),
                };
                // owned by the inode, as macOS writes a compressed file's fork (its extents are keyed by the stream id)
                phys.extend(p.into_iter().map(|(a, b)| (a, b, ino_id[i])));
                // keyed after the ordinary xattrs, as the record loop numbers them
                xstreams.insert((i, ino.xattrs.len()), (id, st));
            }
            if let Some(Compressed { rsrc: Some((d @ Data::Bytes(_), _)), .. }) = over.get_mut(&i).map(|c| &mut c.compressed).and_then(|c| c.as_mut()) {
                // written: only its length is needed from here on
                *d = Data::None;
            }
            let ino = over.get(&i).unwrap_or(&tree.inodes[i]);
            for (xi, (_, v)) in ino.xattrs.iter().enumerate() {
                if v.len() > XATTR_MAX_EMBEDDED {
                    let id = next_obj;
                    next_obj += 1;
                    let mut p = Vec::new();
                    let st = copy_stream(&out, &mut pending, &mut alloc, &mut &v[..], v.len() as u64, false, &mut p)?;
                    phys.extend(p.into_iter().map(|(a, b)| (a, b, id)));
                    xstreams.insert((i, xi), (id, st));
                }
            }
            if last.elapsed().as_millis() >= 500 {
                eprint!("\rdata {:.2} GB  ", rep.data_bytes as f64 / 1e9);
                crate::progress::report("apfs/volume", through, total_bytes, "bytes");
                last = std::time::Instant::now();
            }
        }
        Ok(())
    })?;
    pending.flush(&out)?;
    if rep.data_bytes > 1 << 30 {
        eprintln!("\rdata {:.2} GB in {:.0}s", rep.data_bytes as f64 / 1e9, t0.elapsed().as_secs_f64());
    }

    // ---- fs records
    let mut recs: Vec<(Vec<u8>, Vec<u8>)> = Vec::new();
    // special entries: "root" and "private-dir" under parent 1
    let special = |name: &str, id: u64| -> (Vec<u8>, Vec<u8>) {
        let mut k = jkey(ROOT_PARENT, J_DREC);
        let nm = cstr(name);
        k.extend_from_slice(&(drec_hash(name, case_fold) | nm.len() as u32).to_le_bytes());
        k.extend(nm);
        let mut v = vec![0u8; 18];
        p64(&mut v, 0, id);
        p64(&mut v, 8, o.time.unwrap_or_else(now_ns));
        p16(&mut v, 16, 4);
        (k, v)
    };
    recs.push(special("root", ROOT_INO));
    recs.push(special("private-dir", PRIV_INO));
    let inode_val = |parent: u64, private: u64, ino: &Ino, nlink: u32, iflags: u64, mode: u16, xf: Vec<XField>| -> Vec<u8> {
        let mut v = vec![0u8; 92];
        p64(&mut v, 0, parent);
        p64(&mut v, 8, private);
        p64(&mut v, 16, ino.btime);
        p64(&mut v, 24, ino.mtime);
        p64(&mut v, 32, ino.ctime);
        p64(&mut v, 40, ino.atime);
        p64(&mut v, 48, iflags);
        p32(&mut v, 56, nlink);
        match &ino.compressed {
            Some(c) => {
                p32(&mut v, 68, ino.flags | UF_COMPRESSED);
                p64(&mut v, 84, c.size);
            }
            None => p32(&mut v, 68, ino.flags & !UF_COMPRESSED),
        }
        p32(&mut v, 72, ino.uid);
        p32(&mut v, 76, ino.gid);
        p16(&mut v, 80, mode);
        v.extend(xf_blob(xf));
        v
    };
    {
        let mut pd = Ino::new(Kind::Dir);
        pd.perm = 0o644;
        let t = tree.inodes[0].mtime;
        (pd.mtime, pd.ctime, pd.btime, pd.atime) = (t, t, t, t);
        let xf = vec![XField { ty: 4, flags: 2, data: cstr("private-dir") }];
        recs.push((jkey(PRIV_INO, J_INODE), inode_val(ROOT_PARENT, PRIV_INO, &pd, 0, 0x8000, 0x4000 | 0o644, xf)));
    }
    for i in 0..ni {
        let ino = over.get(&i).unwrap_or(&tree.inodes[i]);
        let id = ino_id[i];
        match ino.kind {
            Kind::Dir => rep.dirs += (i != 0) as u64,
            Kind::File => rep.files += 1,
            Kind::Symlink(_) => rep.symlinks += 1,
            _ => rep.other += 1,
        }
        let (parent, name) = if i == 0 { (ROOT_PARENT, "root".to_string()) } else {
            let e = &tree.ents[links[i][0]];
            (ino_id[e.parent], e.name.clone())
        };
        // xattrs (the symlink target is one too)
        let mut xs: Vec<(String, Vec<u8>)> = Vec::new();
        // a compressed file's resource fork comes last, as a stream (its value is never in memory)
        let mut all_x: Vec<(String, Vec<u8>)> = ino.xattrs.clone();
        if matches!(&ino.compressed, Some(Compressed { rsrc: Some(_), .. })) {
            all_x.push(("com.apple.ResourceFork".into(), Vec::new()));
        }
        let has = |n: &str| all_x.iter().any(|(x, _)| x == n);
        let mut iflags = if has("com.apple.ResourceFork") { 0x4000 } else { 0x8000 };
        if ino.compressed.is_some() {
            // INODE_HAS_UNCOMPRESSED_SIZE: the size the file reads as
            iflags |= 0x40000;
        }
        if has("com.apple.system.Security") {
            iflags |= 0x40;
        }
        if has("com.apple.FinderInfo") {
            iflags |= 0x100;
        }
        for (xi, (xn, xv)) in all_x.iter().enumerate() {
            ensure!(!xn.is_empty() && xn.len() < 256 && !xn.contains('\0'), "bad xattr name {xn:?}");
            ensure!(xn != "com.apple.fs.symlink", "xattr com.apple.fs.symlink is reserved");
            let mut v = Vec::new();
            if let Some((xid, st)) = xstreams.get(&(i, xi)) {
                v.extend_from_slice(&1u16.to_le_bytes());
                v.extend_from_slice(&48u16.to_le_bytes());
                v.extend_from_slice(&xid.to_le_bytes());
                v.extend(dstream_bytes(st));
                for e in &st.extents {
                    let mut k = jkey(*xid, J_FILE_EXTENT);
                    k.extend_from_slice(&e.logical.to_le_bytes());
                    let mut ev = vec![0u8; 24];
                    p64(&mut ev, 0, e.bytes);
                    p64(&mut ev, 8, e.phys);
                    recs.push((k, ev));
                }
            } else {
                v.extend_from_slice(&2u16.to_le_bytes());
                v.extend_from_slice(&(xv.len() as u16).to_le_bytes());
                v.extend_from_slice(xv);
            }
            xs.push((xn.clone(), v));
        }
        if let Kind::Symlink(t) = &ino.kind {
            ensure!(!t.is_empty() && t.len() < 1024, "bad symlink target {t:?}");
            let d = cstr(t);
            let mut v = Vec::new();
            v.extend_from_slice(&6u16.to_le_bytes());
            v.extend_from_slice(&(d.len() as u16).to_le_bytes());
            v.extend(d);
            xs.push(("com.apple.fs.symlink".into(), v));
        }
        for (xn, v) in xs {
            let mut k = jkey(id, J_XATTR);
            let nm = cstr(&xn);
            k.extend_from_slice(&(nm.len() as u16).to_le_bytes());
            k.extend(nm);
            recs.push((k, v));
        }
        // inode
        let mut xf = vec![XField { ty: 4, flags: 2, data: cstr(&name) }];
        if let Some(st) = &streams[i] {
            xf.push(XField { ty: 8, flags: 0x20, data: dstream_bytes(st) });
            if st.sparse > 0 {
                iflags |= 0x200;
                xf.push(XField { ty: 0xd, flags: 0x28, data: st.sparse.to_le_bytes().to_vec() });
            }
            recs.push((jkey(id, J_DSTREAM_ID), 1u32.to_le_bytes().to_vec()));
            for e in &st.extents {
                let mut k = jkey(id, J_FILE_EXTENT);
                k.extend_from_slice(&e.logical.to_le_bytes());
                let mut ev = vec![0u8; 24];
                p64(&mut ev, 0, e.bytes);
                p64(&mut ev, 8, e.phys);
                recs.push((k, ev));
            }
        }
        if let Kind::Chr(r) | Kind::Blk(r) = ino.kind {
            xf.push(XField { ty: 0xe, flags: 0x20, data: r.to_le_bytes().to_vec() });
        }
        let nlink = if ino.is_dir() { children[i].len() as u32 } else { links[i].len() as u32 };
        recs.push((jkey(id, J_INODE), inode_val(parent, id, ino, nlink, iflags, ino.type_bits() | (ino.perm & 0o7777), xf)));
        // hard link records
        if links[i].len() > 1 {
            for &e in &links[i] {
                let s = sib_id[&e];
                let mut k = jkey(id, J_SIBLING_LINK);
                k.extend_from_slice(&s.to_le_bytes());
                let nm = cstr(&tree.ents[e].name);
                let mut v = ino_id[tree.ents[e].parent].to_le_bytes().to_vec();
                v.extend_from_slice(&(nm.len() as u16).to_le_bytes());
                v.extend(nm);
                recs.push((k, v));
                recs.push((jkey(s, J_SIBLING_MAP), id.to_le_bytes().to_vec()));
            }
        }
        // directory entries
        for &e in &children[i] {
            let ent = &tree.ents[e];
            let child = &tree.inodes[ent.ino];
            let mut k = jkey(id, J_DREC);
            let nm = cstr(&ent.name);
            k.extend_from_slice(&(drec_hash(&ent.name, case_fold) | nm.len() as u32).to_le_bytes());
            k.extend(nm);
            let mut v = vec![0u8; 18];
            p64(&mut v, 0, ino_id[ent.ino]);
            p64(&mut v, 8, child.btime);
            p16(&mut v, 16, child.type_bits() >> 12);
            if let Some(s) = sib_id.get(&e) {
                v.extend(xf_blob(vec![XField { ty: 1, flags: 2, data: s.to_le_bytes().to_vec() }]));
            }
            recs.push((k, v));
        }
    }
    recs.sort_by(|a, b| fs_key_cmp(&a.0, &b.0));
    for w in recs.windows(2) {
        ensure!(fs_key_cmp(&w[0].0, &w[1].0) != Ordering::Equal, "duplicate fs-tree key {:02x?}", &w[0].0);
    }

    // ---- fs tree (virtual nodes)
    let mut next_oid = OID_FIRST_FREE;
    let mut fs_map: Vec<(u64, u64)> = Vec::new();
    let (fs_root_oid, _, _) = build_tree(&out, FS_KIND, recs, &mut || {
        let oid = next_oid;
        next_oid += 1;
        let p = alloc.take(1)?;
        fs_map.push((oid, p));
        Ok((oid, p))
    })?;

    // ---- extent-ref tree
    phys.sort_by_key(|p| p.0);
    let er: Vec<(Vec<u8>, Vec<u8>)> = phys
        .iter()
        .map(|&(p, n, owner)| {
            let k = jkey(p, J_EXTENT);
            let mut v = vec![0u8; 20];
            p64(&mut v, 0, (1u64 << 60) | n);
            p64(&mut v, 8, owner);
            p32(&mut v, 16, 1);
            (k, v)
        })
        .collect();
    let (_, er_root, _) = build_tree(&out, EXTREF_KIND, er, &mut || {
        let p = alloc.take(1)?;
        Ok((p, p))
    })?;

    // ---- snapshot metadata tree (empty)
    build_tree(&out, SNAP_KIND, vec![], &mut || Ok((snap_at, snap_at)))?;

    // ---- volume omap
    write_omap(&out, vomap_at, false, &fs_map, &mut || {
        let p = alloc.take(1)?;
        Ok((p, p))
    })?;
    let mut end = alloc.next;
    // the placed blocks no file took are free space
    let gaps = claims.gaps(area.0, area.1);
    let gap_blocks: u64 = gaps.iter().map(|g| g.1 - g.0).sum();
    let vol_blocks = end - vsb_at - 1 - gap_blocks;

    // ---- volume superblock
    let vsb = {
        let mut b = vec![0u8; BS];
        b[32..36].copy_from_slice(b"APSB");
        p32(&mut b, 36, 0);
        p64(&mut b, 40, 2); // HARDLINK_MAP_RECORDS
        p64(&mut b, 56, if o.case_sensitive { 8 } else { 1 });
        p64(&mut b, 88, vol_blocks);
        // wrapped_meta_crypto_state
        p16(&mut b, 96, 5);
        p32(&mut b, 104, 6);
        p16(&mut b, 112, 1);
        p32(&mut b, 116, T_BTREE);
        p32(&mut b, 120, OBJ_PHYS | T_BTREE);
        p32(&mut b, 124, OBJ_PHYS | T_BTREE);
        p64(&mut b, 128, vomap_at);
        p64(&mut b, 136, fs_root_oid);
        p64(&mut b, 144, er_root);
        p64(&mut b, 152, snap_at);
        p64(&mut b, 176, next_obj);
        p64(&mut b, 184, rep.files);
        p64(&mut b, 192, rep.dirs);
        p64(&mut b, 200, rep.symlinks);
        p64(&mut b, 208, rep.other);
        p64(&mut b, 224, vol_blocks);
        b[240..256].copy_from_slice(&o.vol_uuid);
        let now = o.time.unwrap_or_else(now_ns);
        p64(&mut b, 256, now);
        p64(&mut b, 264, 1); // APFS_FS_UNENCRYPTED
        let by = b"anathema apfs-mkimage";
        b[272..272 + by.len()].copy_from_slice(by);
        p64(&mut b, 304, now);
        p64(&mut b, 312, XID);
        b[704..704 + o.volname.len()].copy_from_slice(o.volname.as_bytes());
        p32(&mut b, 960, 3);
        p16(&mut b, 964, o.role);
        seal(&mut b, OID_VOL, T_FS, 0);
        out.block(vsb_at, &b)?;
        b
    };

    // ---- the Preboot volume: empty, so its fs tree holds the two special directories and nothing else
    let mut vols = vec![(OID_VOL, vsb_at)]; // (oid, superblock address), in oid order
    if let Some(uuid) = o.preboot {
        let at = alloc.take(1)?;
        let vomap = alloc.take(1)?;
        let snap = alloc.take(1)?;
        let oid = next_oid;
        next_oid += 1;
        let empty_dir = |id: u64, name: &str, perm: u16| {
            let mut d = Ino::new(Kind::Dir);
            let t = tree.inodes[0].mtime;
            (d.mtime, d.ctime, d.btime, d.atime) = (t, t, t, t);
            let xf = vec![XField { ty: 4, flags: 2, data: cstr(name) }];
            (jkey(id, J_INODE), inode_val(ROOT_PARENT, id, &d, 0, 0x8000, 0x4000 | perm, xf))
        };
        let mut recs = vec![special("root", ROOT_INO), special("private-dir", PRIV_INO), empty_dir(ROOT_INO, "root", 0o755), empty_dir(PRIV_INO, "private-dir", 0o644)];
        recs.sort_by(|a, b| fs_key_cmp(&a.0, &b.0));
        let mut map: Vec<(u64, u64)> = Vec::new();
        let (fs_root, _, _) = build_tree(&out, FS_KIND, recs, &mut || {
            let node = next_oid;
            next_oid += 1;
            let p = alloc.take(1)?;
            map.push((node, p));
            Ok((node, p))
        })?;
        let (_, extref, _) = build_tree(&out, EXTREF_KIND, vec![], &mut || {
            let p = alloc.take(1)?;
            Ok((p, p))
        })?;
        build_tree(&out, SNAP_KIND, vec![], &mut || Ok((snap, snap)))?;
        write_omap(&out, vomap, false, &map, &mut || {
            let p = alloc.take(1)?;
            Ok((p, p))
        })?;
        // the system volume's superblock with this volume's identity, trees and counts
        let mut b = vsb.clone();
        let blocks = alloc.next - at - 1;
        p32(&mut b, 36, 1); // apfs_fs_index
        p64(&mut b, 88, blocks);
        p64(&mut b, 128, vomap);
        p64(&mut b, 136, fs_root);
        p64(&mut b, 144, extref);
        p64(&mut b, 152, snap);
        p64(&mut b, 176, MIN_USER_INO);
        b[184..216].fill(0); // files, directories, symlinks, others
        p64(&mut b, 224, blocks);
        b[240..256].copy_from_slice(&uuid);
        b[704..960].fill(0);
        b[704..711].copy_from_slice(b"Preboot");
        p16(&mut b, 964, crate::apfs_write::ROLE_PREBOOT);
        seal(&mut b, oid, T_FS, 0);
        out.block(at, &b)?;
        vols.push((oid, at));
        end = alloc.next;
    }

    // ---- container omap
    write_omap(&out, g.nx_omap, true, &vols, &mut || Ok((g.nx_omap + 1, g.nx_omap + 1)))?;

    // ---- space manager
    let used_chunks = end.div_ceil(BPC);
    let bm_first = g.ip_base;
    let cib_first = bm_first + used_chunks;
    let cab_first = cib_first + g.cibs;
    let ip_used = used_chunks + g.cibs + g.cabs;
    ensure!(ip_used <= g.ip_blocks, "internal pool overflow");
    // main bitmap: blocks [0, end) are in use, but for the gaps
    let mut gap_at = 0;
    let mut gap_in = vec![0u64; used_chunks as usize];
    for c in 0..used_chunks {
        let mut b = vec![0u8; BS];
        let lo = c * BPC;
        let hi = (lo + BPC).min(end);
        for blk in lo..hi {
            let r = (blk - lo) as usize;
            b[r / 8] |= 1 << (r % 8);
        }
        while let Some(&(a, z)) = gaps.get(gap_at).filter(|g| g.0 < hi) {
            for blk in a.max(lo)..z.min(hi) {
                let r = (blk - lo) as usize;
                b[r / 8] &= !(1 << (r % 8));
                gap_in[c as usize] += 1;
            }
            if z > hi {
                break;
            }
            gap_at += 1;
        }
        out.block(bm_first + c, &b)?;
    }
    let cpc = ((BS - 40) / 32) as u64;
    for ci in 0..g.cibs {
        let mut b = vec![0u8; BS];
        p32(&mut b, 32, ci as u32);
        let first = ci * cpc;
        let count = (g.chunks - first).min(cpc);
        p32(&mut b, 36, count as u32);
        for j in 0..count {
            let c = first + j;
            let o = 40 + j as usize * 32;
            let addr = c * BPC;
            let bc = (g.n - addr).min(BPC);
            let used = end.saturating_sub(addr).min(bc) - gap_in.get(c as usize).copied().unwrap_or(0);
            p64(&mut b, o, XID);
            p64(&mut b, o + 8, addr);
            p32(&mut b, o + 16, bc as u32);
            p32(&mut b, o + 20, (bc - used) as u32);
            if c < used_chunks {
                p64(&mut b, o + 24, bm_first + c);
            }
        }
        seal(&mut b, cib_first + ci, OBJ_PHYS | T_CIB, 0);
        out.block(cib_first + ci, &b)?;
    }
    let cpcab = ((BS - 40) / 8) as u64;
    for ai in 0..g.cabs {
        let mut b = vec![0u8; BS];
        p32(&mut b, 32, ai as u32);
        let first = ai * cpcab;
        let count = (g.cibs - first).min(cpcab);
        p32(&mut b, 36, count as u32);
        for j in 0..count {
            p64(&mut b, 40 + j as usize * 8, cib_first + first + j);
        }
        seal(&mut b, cab_first + ai, OBJ_PHYS | T_CAB, 0);
        out.block(cab_first + ai, &b)?;
    }
    // internal-pool bitmap (copy 0) and the spare copies
    for i in 0..g.ip_bm_blocks {
        let mut b = vec![0u8; BS];
        if i < g.ip_bm_size {
            for r in (i * BPC)..((i + 1) * BPC).min(ip_used) {
                let r = (r - i * BPC) as usize;
                b[r / 8] |= 1 << (r % 8);
            }
        }
        out.block(g.ip_bm_base + i, &b)?;
    }
    {
        let mut b = vec![0u8; g.sm_blocks as usize * BS];
        p32(&mut b, 32, BS as u32);
        p32(&mut b, 36, BPC as u32);
        p32(&mut b, 40, cpc as u32);
        p32(&mut b, 44, cpcab as u32);
        // main device
        p64(&mut b, 48, g.n);
        p64(&mut b, 56, g.chunks);
        p32(&mut b, 64, g.cibs as u32);
        p32(&mut b, 68, g.cabs as u32);
        p64(&mut b, 72, g.n - end + gap_blocks);
        p32(&mut b, 80, g.addr_off as u32);
        // tier2 device: empty, address array right after main's
        let entries = if g.cabs > 0 { g.cabs } else { g.cibs } as usize;
        p32(&mut b, 96 + 32, (g.addr_off + 8 * entries) as u32);
        p32(&mut b, 144, 1); // SM_FLAG_VERSIONED
        p32(&mut b, 148, 16);
        p64(&mut b, 152, g.ip_blocks);
        p32(&mut b, 160, g.ip_bm_size as u32);
        p32(&mut b, 164, g.ip_bm_blocks as u32);
        p64(&mut b, 168, g.ip_bm_base);
        p64(&mut b, 176, g.ip_base);
        // free queues
        p64(&mut b, 200 + 8, OID_IPFQ);
        p16(&mut b, 200 + 24, ip_fq_node_limit(g.chunks));
        p64(&mut b, 240 + 8, OID_MAINFQ);
        p16(&mut b, 240 + 24, main_fq_node_limit(g.n));
        p16(&mut b, 320, g.ip_bm_size as u16);
        p16(&mut b, 322, (g.ip_bm_blocks - 1) as u16);
        p32(&mut b, 324, g.xid_off as u32);
        p32(&mut b, 328, g.bm_off as u32);
        p32(&mut b, 332, g.free_next_off as u32);
        p32(&mut b, 336, 1);
        p32(&mut b, 340, 2520);
        for i in 0..g.ip_bm_size as usize {
            p64(&mut b, g.xid_off + 8 * i, XID);
            p16(&mut b, g.bm_off + 2 * i, i as u16);
        }
        for i in 0..g.ip_bm_blocks as usize {
            let v = if i < g.ip_bm_size as usize || i + 1 == g.ip_bm_blocks as usize { 0xffff } else { (i + 1) as u16 };
            p16(&mut b, g.free_next_off + 2 * i, v);
        }
        for j in 0..entries {
            let a = if g.cabs > 0 { cab_first + j as u64 } else { cib_first + j as u64 };
            p64(&mut b, g.addr_off + 8 * j, a);
        }
        seal(&mut b, OID_SPACEMAN, OBJ_EPH | T_SPACEMAN, 0);
        for (i, c) in b.chunks(BS).enumerate() {
            out.block(g.spaceman() + i as u64, c)?;
        }
    }
    // free queues (empty ephemeral trees)
    for (oid, at) in [(OID_IPFQ, g.ipfq()), (OID_MAINFQ, g.mainfq())] {
        let mut b = vec![0u8; BS];
        p16(&mut b, 32, 7);
        p16(&mut b, 42, 576);
        p16(&mut b, 46, (BS - 56 - 576 - 40) as u16);
        p16(&mut b, 48, 0xffff);
        p16(&mut b, 52, 0xffff);
        let i = BS - 40;
        p32(&mut b, i, 0xe);
        p32(&mut b, i + 4, BS as u32);
        p32(&mut b, i + 8, 16);
        p32(&mut b, i + 12, 8);
        p32(&mut b, i + 16, 16);
        p32(&mut b, i + 20, 8);
        p64(&mut b, i + 32, 1);
        seal(&mut b, oid, OBJ_EPH | T_BTREE, T_FQ);
        out.block(at, &b)?;
    }
    // reaper
    {
        let mut b = vec![0u8; BS];
        p64(&mut b, 32, 1);
        p32(&mut b, 64, 1);
        p32(&mut b, 108, (BS - 112) as u32);
        seal(&mut b, OID_REAPER, OBJ_EPH | T_REAPER, 0);
        out.block(g.reaper(), &b)?;
    }
    // checkpoint map
    {
        let mut b = vec![0u8; BS];
        p32(&mut b, 32, 1);
        let maps = [
            (OBJ_EPH | T_REAPER, 0, BS as u64, OID_REAPER, g.reaper()),
            (OBJ_EPH | T_SPACEMAN, 0, g.sm_blocks * BSU, OID_SPACEMAN, g.spaceman()),
            (OBJ_EPH | T_BTREE, T_FQ, BSU, OID_IPFQ, g.ipfq()),
            (OBJ_EPH | T_BTREE, T_FQ, BSU, OID_MAINFQ, g.mainfq()),
        ];
        p32(&mut b, 36, maps.len() as u32);
        for (j, (ty, sub, sz, oid, pa)) in maps.iter().enumerate() {
            let o = 40 + 40 * j;
            p32(&mut b, o, *ty);
            p32(&mut b, o + 4, *sub);
            p32(&mut b, o + 8, *sz as u32);
            p64(&mut b, o + 24, *oid);
            p64(&mut b, o + 32, *pa);
        }
        seal(&mut b, 1, OBJ_PHYS | T_CPM, 0);
        out.block(1, &b)?;
    }
    // container superblock
    {
        let mut b = vec![0u8; BS];
        b[32..36].copy_from_slice(b"NXSB");
        p32(&mut b, 36, BS as u32);
        p64(&mut b, 40, g.n);
        p64(&mut b, 64, 2); // NX_INCOMPAT_VERSION2
        b[72..88].copy_from_slice(&o.nx_uuid);
        p64(&mut b, 88, next_oid);
        p64(&mut b, 96, XID + 1);
        p32(&mut b, 104, g.desc_blocks as u32);
        p32(&mut b, 108, g.data_blocks as u32);
        p64(&mut b, 112, 1);
        p64(&mut b, 120, g.data_base);
        p32(&mut b, 128, 2);
        p32(&mut b, 132, g.data_len() as u32);
        p32(&mut b, 140, 2);
        p32(&mut b, 148, g.data_len() as u32);
        p64(&mut b, 152, OID_SPACEMAN);
        p64(&mut b, 160, g.nx_omap);
        p64(&mut b, 168, OID_REAPER);
        p32(&mut b, 180, (g.n * BSU).div_ceil(512 << 20).min(100) as u32);
        for (i, &(oid, _)) in vols.iter().enumerate() {
            p64(&mut b, 184 + 8 * i, oid); // nx_fs_oid
        }
        let min_blocks = if g.n * BSU < 128 << 20 { main_fq_node_limit(g.n) as u64 } else { 8 };
        p64(&mut b, 1312, (min_blocks << 32) | (4 << 16) | 1);
        seal(&mut b, 1, OBJ_EPH | T_NXSB, 0);
        out.block(2, &b)?;
        out.block(0, &b)?;
    }
    if o.gpt {
        write_gpt(&out.f, total_len, part_off, g.n * BSU, &o.vol_uuid, &o.volname)?;
    }
    let mut ip = None;
    if let Some(t) = &out.track {
        // the image's holes inside the used part are zeros on the target too
        let used = part_off + end * BSU;
        let mut w = std::mem::take(&mut t.lock().unwrap().written);
        // the placed area is written already; what is free in it stays as it is (see write_in_place_placed)
        w.push((part_off + area.0 * BSU, part_off + area.1 * BSU));
        w.sort_unstable();
        let (mut at, mut zeroed) = (part_off, 0u64);
        let zeros = vec![0u8; 1 << 20];
        let mut fill = |a: u64, b: u64| -> Result<()> {
            let mut p = a;
            while p < b {
                let n = (b - p).min(zeros.len() as u64);
                out.write_at(p - out.base, &zeros[..n as usize])?;
                p += n;
            }
            zeroed += b - a;
            Ok(())
        };
        for (a, b) in w {
            if a > at && at < used {
                fill(at, a.min(used))?;
            }
            at = at.max(b);
        }
        if at < used {
            fill(at, used)?;
        }
        out.f.sync_all()?;
        drop_cache(&out.f, total_len);
        let samples = std::mem::take(&mut t.lock().unwrap().samples);
        let mut buf = Vec::new();
        let mut sampled = 0u64;
        for (&off, &(len, want)) in &samples {
            buf.resize(len as usize, 0);
            read_exact_at(&out.f, &mut buf, off)?;
            use sha2::Digest;
            ensure!(sha2::Sha256::digest(&buf)[..] == want[..], "read-back: the {len} bytes written at {off} are not on the target");
            sampled += len;
        }
        let placed_samples = placed.map_or(&[][..], |p| &p.samples);
        for (off, len, want) in placed_samples {
            buf.resize(*len as usize, 0);
            read_exact_at(&out.f, &mut buf, *off)?;
            ensure!(crate::hash::hex(&<sha2::Sha256 as sha2::Digest>::digest(&buf)) == *want, "read-back: the {len} bytes extracted to {off} are not on the target");
            sampled += len;
        }
        let placed_bytes = claims.0.values().sum::<u64>() * BSU;
        ip = Some(InPlace { zeroed, samples: (samples.len() + placed_samples.len()) as u64, sampled_bytes: sampled, used_bytes: used, placed_bytes, placed_free: gap_blocks * BSU });
    } else {
        out.f.sync_all()?;
    }
    rep.container_blocks = g.n;
    rep.used_blocks = end;
    rep.part_offset = part_off;
    Ok((rep, ip, cst))
}

// ---------------------------------------------------------------- GPT

fn guid_disk_bytes(u: &[u8; 16]) -> [u8; 16] {
    let mut g = *u;
    g[0..4].reverse();
    g[4..6].reverse();
    g[6..8].reverse();
    g
}

fn write_gpt(f: &File, total: u64, part_off: u64, part_len: u64, salt: &[u8; 16], name: &str) -> Result<()> {
    let out = Out { f: f.try_clone()?, base: 0, track: None };
    let sectors = total / 512;
    let first = part_off / 512;
    let last = first + part_len / 512 - 1;
    // protective MBR
    let mut mbr = vec![0u8; 512];
    mbr[446 + 1] = 0;
    mbr[446 + 2] = 2;
    mbr[446 + 4] = 0xee;
    mbr[446 + 5] = 0xff;
    mbr[446 + 6] = 0xff;
    mbr[446 + 7] = 0xff;
    p32(&mut mbr, 446 + 8, 1);
    p32(&mut mbr, 446 + 12, (sectors - 1).min(0xffff_ffff) as u32);
    mbr[510] = 0x55;
    mbr[511] = 0xaa;
    out.write_at(0, &mbr)?;
    // one partition entry array (128 entries of 128 bytes = 32 sectors)
    let mut ents = vec![0u8; 128 * 128];
    ents[0..16].copy_from_slice(&APFS_GPT_TYPE);
    let mut pu = random_uuid(salt);
    pu[0] ^= 0x5a;
    ents[16..32].copy_from_slice(&guid_disk_bytes(&pu));
    p64(&mut ents, 32, first);
    p64(&mut ents, 40, last);
    for (i, c) in name.encode_utf16().take(36).enumerate() {
        p16(&mut ents, 56 + 2 * i, c);
    }
    let ents_crc = crc32(&ents);
    let disk_guid = guid_disk_bytes(&random_uuid(&pu));
    let hdr = |primary: bool| -> Vec<u8> {
        let mut h = vec![0u8; 512];
        h[0..8].copy_from_slice(b"EFI PART");
        p32(&mut h, 8, 0x0001_0000);
        p32(&mut h, 12, 92);
        let (me, alt, ent_lba) = if primary { (1, sectors - 1, 2) } else { (sectors - 1, 1, sectors - 33) };
        p64(&mut h, 24, me);
        p64(&mut h, 32, alt);
        p64(&mut h, 40, 34);
        p64(&mut h, 48, sectors - 34);
        h[56..72].copy_from_slice(&disk_guid);
        p64(&mut h, 72, ent_lba);
        p32(&mut h, 80, 128);
        p32(&mut h, 84, 128);
        p32(&mut h, 88, ents_crc);
        let c = crc32(&h[..92]);
        p32(&mut h, 16, c);
        h
    };
    out.write_at(512, &hdr(true))?;
    out.write_at(1024, &ents)?;
    out.write_at((sectors - 33) * 512, &ents)?;
    out.write_at((sectors - 1) * 512, &hdr(false))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hashes_match_newfs() {
        // name_len_and_hash values from a volume made by newfs_apfs (case-insensitive)
        assert_eq!(drec_hash("private-dir", true) | 12, u32::from_le_bytes([0x0c, 0x8c, 0xa6, 0xac]));
        assert_eq!(drec_hash("root", true) | 5, u32::from_le_bytes([0x05, 0xe4, 0x71, 0xb6]));
        assert_eq!(drec_hash("sl", true) | 3, u32::from_le_bytes([0x03, 0xe8, 0xd1, 0x01]));
    }

    #[test]
    fn fletcher_roundtrip() {
        let mut b = vec![7u8; BS];
        seal(&mut b, 5, 1, 0);
        assert_eq!(fletcher64(&b), g64(&b, 0));
    }

    /// A volume written onto a target full of old bytes is, in its used part, exactly the image file.
    #[test]
    fn in_place_matches_the_image() {
        let dir = std::env::temp_dir().join(format!("anathema-inplace-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut t = Tree::default();
        t.inodes.push(Ino::new(Kind::Dir));
        for i in 0..300usize {
            let mut n = Ino::new(Kind::File);
            // small files, a big one, and one with a run of zeros the writer turns into a hole
            let data: Vec<u8> = match i {
                7 => vec![0x5a; 3 << 20],
                9 => [vec![1u8; 8192], vec![0u8; 1 << 20], vec![2u8; 100]].concat(),
                _ => (0..(i * 37 % 9000)).map(|k| (k * i % 251) as u8).collect(),
            };
            n.size = data.len() as u64;
            n.data = Data::Bytes(data);
            t.inodes.push(n);
            t.ents.push(Ent { parent: 0, name: format!("f{i}"), ino: i + 1 });
        }
        let o = Opts { size: Some(64 << 20), vol_uuid: [3; 16], nx_uuid: [4; 16], volname: "v".into(), case_sensitive: false, role: 0, preboot: None, gpt: false, time: Some(0) };
        let img = dir.join("a.img");
        let r = write(&t, &img, &o).unwrap();
        // the target: bigger than the container and full of something else (an older volume, say)
        let target = dir.join("part");
        std::fs::write(&target, vec![0xa5u8; 80 << 20]).unwrap();
        let (r2, ip) = write_in_place(&t, &target, &o, 0).unwrap();
        assert_eq!(r.used_blocks, r2.used_blocks);
        let used = (r.used_blocks * BSU) as usize;
        let a = std::fs::read(&img).unwrap();
        let b = std::fs::read(&target).unwrap();
        assert!(a[..used] == b[..used], "the used part differs");
        assert!(b[used..].iter().all(|&x| x == 0xa5), "nothing past the used part is touched");
        assert!(ip.zeroed > 0 && ip.samples > 0 && ip.sampled_bytes > 0);
        // a reserved tail is never written: the container spans it, the writer stays below it
        let tail = 16u64 << 20;
        std::fs::write(&target, vec![0xa5u8; 80 << 20]).unwrap();
        let (r3, _) = write_in_place(&t, &target, &o, tail).unwrap();
        assert_eq!(r3.container_blocks, r.container_blocks);
        let b = std::fs::read(&target).unwrap();
        assert!(b[..used] == a[..used]);
        assert!(b[(64 << 20) - tail as usize..].iter().all(|&x| x == 0xa5), "the reserved tail is untouched");
        // a tail that leaves too little room is refused
        assert!(write_in_place(&t, &target, &o, 60 << 20).is_err());
        // a target too small is refused before anything is written
        let small = dir.join("small");
        std::fs::write(&small, vec![0u8; 1 << 20]).unwrap();
        assert!(write_in_place(&t, &small, &o, 0).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }


    /// Compressing while writing gives the volume compress() and then write_in_place give, byte for byte.
    #[test]
    fn compressing_writer_matches_compress_then_write() {
        let dir = std::env::temp_dir().join(format!("anathema-fused-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let make = || {
            let mut t = Tree::default();
            t.inodes.push(Ino::new(Kind::Dir));
            for i in 0..200usize {
                let mut n = Ino::new(Kind::File);
                // text compresses, noise does not (kept), tiny files are not worth it, one excluded path
                let data: Vec<u8> = match i % 4 {
                    0 => b"the quick brown fox jumps over the lazy dog ".iter().cycle().take(5000 + i * 900).copied().collect(),
                    1 => (0..20_000u32).map(|k| (k.wrapping_mul(2654435761).wrapping_add(i as u32) >> 13) as u8).collect(),
                    2 => vec![7u8; 30],
                    _ => [vec![1u8; 70_000], b"abcabcabc".repeat(9000)].concat(),
                };
                let p = dir.join(format!("src{i}"));
                std::fs::write(&p, &data).unwrap();
                n.size = data.len() as u64;
                n.data = Data::Path(p);
                t.inodes.push(n);
                // the allowlist decides by name too: text kinds compress, a .bin stays plain (#328)
                let ext = ["txt", "json", "txt", "bin"][i % 4];
                t.ents.push(Ent { parent: 0, name: format!("f{i}.{ext}"), ino: i + 1 });
            }
            t
        };
        let o = Opts { size: Some(64 << 20), vol_uuid: [5; 16], nx_uuid: [6; 16], volname: "v".into(), case_sensitive: false, role: 0, preboot: None, gpt: false, time: Some(0) };
        let a = dir.join("a");
        let b = dir.join("b");
        std::fs::write(&a, vec![0x11u8; 64 << 20]).unwrap();
        std::fs::write(&b, vec![0x22u8; 64 << 20]).unwrap();
        let mut t1 = make();
        let st1 = crate::compress::compress(&mut t1, &dir.join("spill"), 3).unwrap();
        let (r1, _) = write_in_place(&t1, &a, &o, 0).unwrap();
        let t2 = make();
        let (r2, _, st2) = write_in_place_compressing(&t2, &b, &o, 0, 3).unwrap();
        assert!(st1.files > 0 && st1.kept > 0 && st1.plain > 0, "compressed, kept and plain files all present");
        assert_eq!((st1.files, st1.kept, st1.plain, st1.plain_blocks, st1.blocks_after), (st2.files, st2.kept, st2.plain, st2.plain_blocks, st2.blocks_after));
        assert_eq!(r1.used_blocks, r2.used_blocks);
        let used = (r1.used_blocks * BSU) as usize;
        assert!(std::fs::read(&a).unwrap()[..used] == std::fs::read(&b).unwrap()[..used]);
        let _ = std::fs::remove_dir_all(&dir);
    }

}
