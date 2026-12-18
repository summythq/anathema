//! Real-patch test, ignored by default. Needs the macOS 27.3 beta 26C5056a rosetta patch:
//!
//! ```text
//! M27_RIDIFF=/path/cryptex-system-rosetta.ridiff M27_RIDIFF_OUT=/path/rosetta.img \
//! [M27_CACHE_BUILT=/path/cache-26C5056a-built] [M27_RIDIFF_ENCODER=portable] \
//!   cargo test --release -p anathema-media --test ridiff_rosetta -- --ignored --nocapture
//! ```
//!
//! It applies the patch, then runs the oracles: the image has to parse as APFS (every metadata
//! object reachable from the container has a valid Fletcher-64 checksum, the volume opens, every
//! directory entry is visited and every file decodes to its recorded size) and, when
//! `M27_CACHE_BUILT` is given, the Rosetta dyld caches in it match the caches built from the real
//! cryptex outside the patch sites and the code signature.

use anathema_media::apfs::Container;
use anathema_media::readat::{FileAt, ReadAt};
use anathema_media::ridiff::{self, Encoder, Options};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::time::Instant;

fn hex(d: &[u8]) -> String {
    d.iter().map(|b| format!("{b:02x}")).collect()
}

// ---------------------------------------------------------------------------------------
// Fletcher-64 over every metadata object we can reach
// ---------------------------------------------------------------------------------------

fn le16(b: &[u8], o: usize) -> u16 {
    u16::from_le_bytes(b[o..o + 2].try_into().unwrap())
}
fn le32(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes(b[o..o + 4].try_into().unwrap())
}
fn le64(b: &[u8], o: usize) -> u64 {
    u64::from_le_bytes(b[o..o + 8].try_into().unwrap())
}

/// APFS object checksum: Fletcher-64 over everything after the first 8 bytes.
fn fletcher64(d: &[u8]) -> u64 {
    const M: u64 = 0xffff_ffff;
    let (mut s1, mut s2) = (0u64, 0u64);
    for w in d[8..].chunks_exact(4) {
        s1 = (s1 + u32::from_le_bytes(w.try_into().unwrap()) as u64) % M;
        s2 = (s2 + s1) % M;
    }
    let c1 = M - ((s1 + s2) % M);
    let c2 = M - ((s1 + c1) % M);
    (c2 << 32) | c1
}

#[derive(Default, Debug)]
struct Counts {
    /// Objects whose Fletcher-64 was checked.
    objects: u64,
    bad: u64,
    nodes: u64,
    tree_entries: u64,
    omap_entries: u64,
    /// Sealed (hashed) fs tree nodes, checked against the SHA-256 their parent records.
    hashed_nodes: u64,
    hashed_bad: u64,
    root_hash_ok: Option<bool>,
    /// File data hash records (`j_file_info`) found in the sealed fs tree.
    data_hashes: u64,
    /// fs tree records by type (0..15) and file info records by info type.
    fs_types: [u64; 16],
    info_types: [u64; 4],
    by_kind: Vec<(String, u64)>,
}

struct Checker<'a> {
    img: &'a FileAt,
    bs: usize,
    seen: HashSet<(u64, usize)>,
    counts: Counts,
    bad_list: Vec<String>,
}

type OmapMap = HashMap<u64, Vec<(u64, u64)>>;

enum Resolve<'o> {
    Phys,
    /// Virtual: through an omap (oid -> [(xid, paddr)]), newest at or below `xid`; hashed nodes
    /// store child ids relative to `base`.
    Omap(&'o OmapMap, u64, u64),
}

fn newest(map: &OmapMap, oid: u64, xid: u64) -> Option<u64> {
    map.get(&oid).and_then(|l| l.iter().rev().find(|e| e.0 <= xid)).map(|e| e.1)
}

impl<'a> Checker<'a> {
    fn kind(&mut self, k: &str) {
        match self.counts.by_kind.iter_mut().find(|(n, _)| n == k) {
            Some(e) => e.1 += 1,
            None => self.counts.by_kind.push((k.to_string(), 1)),
        }
    }

    fn fail(&mut self, msg: String) {
        if self.bad_list.len() < 20 {
            self.bad_list.push(msg);
        }
    }

    fn raw(&mut self, what: &str, addr: u64, n: usize) -> Option<Vec<u8>> {
        match self.img.read_vec(addr * self.bs as u64, n * self.bs) {
            Ok(d) => Some(d),
            Err(_) => {
                self.counts.bad += 1;
                self.fail(format!("{what} at block {addr} is outside the image"));
                None
            }
        }
    }

    /// Reads `n` blocks at `addr` as one object and checks its Fletcher-64.
    fn object(&mut self, what: &str, addr: u64, n: usize) -> Option<Vec<u8>> {
        let d = self.raw(what, addr, n)?;
        if !self.seen.insert((addr, n)) {
            return Some(d);
        }
        self.counts.objects += 1;
        self.kind(what);
        if le64(&d, 0) != fletcher64(&d) {
            self.counts.bad += 1;
            self.fail(format!("{what} at block {addr}"));
        }
        Some(d)
    }

    fn omap(&mut self, what: &str, oid: u64) -> OmapMap {
        let mut map: OmapMap = HashMap::new();
        let Some(om) = self.object(what, oid, 1) else { return map };
        let root = le64(&om, 48);
        let mut entries = Vec::new();
        self.tree(what, root, &Resolve::Phys, None, &mut |k, v| {
            if k.len() >= 16 && v.len() >= 16 {
                entries.push((le64(k, 0), le64(k, 8), le64(v, 8)));
            }
        });
        for (oid, xid, paddr) in entries {
            self.counts.omap_entries += 1;
            map.entry(oid).or_default().push((xid, paddr));
        }
        for v in map.values_mut() {
            v.sort();
        }
        map
    }

    /// Walks a B-tree from `root`, checking every node, calling `leaf` on every key/value. Sealed
    /// (hashed) nodes carry no Fletcher-64: each is checked against its parent's SHA-256 of it
    /// (and the root against `root_hash`).
    fn tree(&mut self, what: &str, root: u64, res: &Resolve, root_hash: Option<&[u8]>, leaf: &mut dyn FnMut(&[u8], &[u8])) {
        let mut stack = vec![(root, None::<(usize, usize)>, root_hash.map(|h| h.to_vec()))];
        while let Some((addr, sizes, want_hash)) = stack.pop() {
            let Some(d) = self.raw(what, addr, 1) else { return };
            self.counts.nodes += 1;
            let flags = le16(&d, 32);
            let (root_node, is_leaf, fixed, hashed) = (flags & 1 != 0, flags & 2 != 0, flags & 4 != 0, flags & 8 != 0);
            if hashed {
                self.counts.hashed_nodes += 1;
                if let Some(h) = &want_hash {
                    if Sha256::digest(&d)[..] != h[..] {
                        self.counts.hashed_bad += 1;
                        self.fail(format!("{what}: sealed node at block {addr} does not hash to what its parent records"));
                    }
                }
                if root_node && want_hash.is_some() && self.counts.root_hash_ok.is_none() {
                    self.counts.root_hash_ok = Some(Sha256::digest(&d)[..] == want_hash.as_ref().unwrap()[..]);
                }
            } else if self.seen.insert((addr, 1)) {
                self.counts.objects += 1;
                self.kind(what);
                if le64(&d, 0) != fletcher64(&d) {
                    self.counts.bad += 1;
                    self.fail(format!("{what} at block {addr}"));
                }
            }
            let (ks, vs) = if root_node {
                let t = d.len() - 40;
                (le32(&d, t + 8) as usize, le32(&d, t + 12) as usize)
            } else {
                sizes.unwrap_or((0, 0))
            };
            let n = le32(&d, 36) as usize;
            let toc = 56 + le16(&d, 40) as usize;
            let kstart = toc + le16(&d, 42) as usize;
            let vend = d.len() - if root_node { 40 } else { 0 };
            for i in 0..n {
                let (k, v): (&[u8], &[u8]) = if fixed {
                    let p = toc + i * 4;
                    let (ko, vo) = (le16(&d, p) as usize, le16(&d, p + 2) as usize);
                    let vl = if is_leaf { vs } else { 8 };
                    if kstart + ko + ks > d.len() || vo > vend || vend - vo + vl > d.len() {
                        self.counts.bad += 1;
                        continue;
                    }
                    (&d[kstart + ko..kstart + ko + ks], &d[vend - vo..vend - vo + vl])
                } else {
                    let p = toc + i * 8;
                    let (ko, kl, vo, vl) = (le16(&d, p) as usize, le16(&d, p + 2) as usize, le16(&d, p + 4) as usize, le16(&d, p + 6) as usize);
                    if kstart + ko + kl > d.len() || vo > vend || vend - vo + vl > d.len() {
                        self.counts.bad += 1;
                        continue;
                    }
                    (&d[kstart + ko..kstart + ko + kl], &d[vend - vo..vend - vo + vl])
                };
                if is_leaf {
                    self.counts.tree_entries += 1;
                    leaf(k, v);
                } else {
                    let child_hash = if hashed && v.len() >= 40 { Some(v[8..40].to_vec()) } else { None };
                    let child = match res {
                        Resolve::Phys => le64(v, 0),
                        Resolve::Omap(map, xid, base) => {
                            let oid = le64(v, 0) + if hashed { *base } else { 0 };
                            match newest(map, oid, *xid) {
                                Some(a) => a,
                                None => {
                                    self.counts.bad += 1;
                                    self.fail(format!("{what}: child {oid} missing from the omap"));
                                    continue;
                                }
                            }
                        }
                    };
                    stack.push((child, Some((ks, vs)), child_hash));
                }
            }
        }
    }
}

/// Sealed hashes of one file's content: (offset, blocks of 4 KiB, SHA-256).
type FileHashes = HashMap<u64, Vec<(u64, u16, Vec<u8>)>>;

/// What the fs tree says about file content: the hash records by stream id, and, for compressed
/// files, which stream id (the resource fork's `xattr_obj_id`) their records are filed under.
#[derive(Default)]
struct Sealed {
    hashes: FileHashes,
    fork_stream: HashMap<u64, u64>,
}

/// Checks the metadata objects reachable from the container superblock: Fletcher-64 on every
/// ordinary object and the SHA-256 chain on the sealed fs tree. Returns the sealed hashes of file
/// contents (those cover the decompressed data), keyed by the file's private id.
fn verify_metadata(path: &Path) -> (Counts, Sealed) {
    let img = FileAt::open(path).unwrap();
    let b0 = img.read_vec(0, 4096).unwrap();
    assert_eq!(&b0[32..36], b"NXSB");
    let bs = le32(&b0, 36) as usize;
    let blocks = le64(&b0, 40);
    assert_eq!(blocks * bs as u64, img.len(), "container block count x block size vs image size");
    let mut c = Checker { img: &img, bs, seen: HashSet::new(), counts: Counts::default(), bad_list: Vec::new() };

    // Checkpoint descriptor area: the newest valid superblock and every map of that checkpoint.
    let (desc_blocks, desc_base) = (le32(&b0, 104) as u64, le64(&b0, 112));
    let mut best: Option<(u64, Vec<u8>)> = None;
    let mut maps = Vec::new();
    for i in 0..desc_blocks {
        let d = img.read_vec((desc_base + i) * bs as u64, bs).unwrap();
        if d.iter().all(|&b| b == 0) {
            continue;
        }
        let ty = le32(&d, 24) & 0xffff;
        if le64(&d, 0) != fletcher64(&d) {
            c.counts.bad += 1;
            c.fail(format!("checkpoint area block {}", desc_base + i));
            continue;
        }
        c.counts.objects += 1;
        c.kind("checkpoint area");
        if ty == 1 && &d[32..36] == b"NXSB" {
            let xid = le64(&d, 16);
            if best.as_ref().is_none_or(|b| xid > b.0) {
                best = Some((xid, d));
            }
        } else if ty == 0xc {
            maps.push(d);
        }
    }
    let (xid, sb) = best.expect("no valid checkpoint superblock");
    let _ = c.object("container superblock", 0, 1);

    // Ephemeral objects (space manager, reaper, ...) through the checkpoint maps of that xid.
    let mut eph: HashMap<u64, u64> = HashMap::new();
    for m in maps.iter().filter(|m| le64(m, 16) == xid) {
        for i in 0..le32(m, 36) as usize {
            let e = &m[40 + i * 40..80 + i * 40];
            let (size, oid, paddr) = (le32(e, 8) as usize, le64(e, 24), le64(e, 32));
            eph.insert(oid, paddr);
            if size >= bs && size % bs == 0 {
                c.object("ephemeral object", paddr, size / bs);
            }
        }
    }

    // Container omap, then everything it maps (volume superblocks).
    let cmap = c.omap("container omap", le64(&sb, 160));
    let mut vol_oids = Vec::new();
    for i in 0..le32(&sb, 180).min(100) as usize {
        let o = le64(&sb, 184 + i * 8);
        if o != 0 {
            vol_oids.push(o);
        }
    }
    for list in cmap.values() {
        for &(_, paddr) in list {
            c.object("container omap object", paddr, 1);
        }
    }
    let mut all_infos = Sealed::default();
    for oid in vol_oids {
        let Some(paddr) = newest(&cmap, oid, xid) else {
            c.counts.bad += 1;
            c.fail(format!("volume {oid} missing from the container omap"));
            continue;
        };
        let vsb = c.object("volume superblock", paddr, 1).unwrap();
        assert_eq!(&vsb[32..36], b"APSB");
        let vxid = le64(&vsb, 16);
        let vmap = c.omap("volume omap", le64(&vsb, 128));
        // Integrity metadata: the root hash of the sealed fs tree.
        let integ = le64(&vsb, 1024);
        let root_hash = (integ != 0).then(|| {
            let addr = newest(&vmap, integ, vxid).unwrap_or(integ);
            let d = c.object("integrity meta", addr, 1).unwrap();
            let off = le32(&d, 44) as usize;
            assert_eq!(le32(&d, 40), 1, "hash type SHA-256 expected");
            d[off..off + 32].to_vec()
        });
        let root_oid = le64(&vsb, 136);
        let Some(root) = newest(&vmap, root_oid, vxid) else {
            c.counts.bad += 1;
            c.fail("fs root tree missing from the volume omap".into());
            continue;
        };
        let mut infos: FileHashes = HashMap::new();
        let mut fork_stream: HashMap<u64, u64> = HashMap::new();
        let (mut fs_types, mut info_types) = ([0u64; 16], [0u64; 4]);
        c.tree("fs tree", root, &Resolve::Omap(&vmap, vxid, root_oid), root_hash.as_deref(), &mut |k, v| {
            fs_types[(le64(k, 0) >> 60) as usize] += 1;
            // j_xattr, type 4: the resource fork stream of a compressed file
            if le64(k, 0) >> 60 == 4 && k.len() > 10 && &k[10..] == b"com.apple.ResourceFork\0" && v.len() >= 12 && le16(v, 0) & 1 != 0 {
                fork_stream.insert(le64(k, 0) & 0x0fff_ffff_ffff_ffff, le64(v, 4));
            }
            if k.len() >= 16 && le64(k, 0) >> 60 == 13 {
                info_types[((le64(k, 8) >> 56) as usize).min(3)] += 1;
            }
            // j_file_info: record type 13, info type 1 = data hash
            if k.len() >= 16 && le64(k, 0) >> 60 == 13 && le64(k, 8) >> 56 == 1 && v.len() >= 4 {
                let (hlen, hsz) = (le16(v, 0), v[2] as usize);
                if v.len() >= 3 + hsz && hsz == 32 {
                    infos.entry(le64(k, 0) & 0x0fff_ffff_ffff_ffff).or_default().push((le64(k, 8) & 0x00ff_ffff_ffff_ffff, hlen, v[3..3 + hsz].to_vec()));
                }
            }
        });
        c.counts.fs_types = fs_types;
        c.counts.info_types = info_types;
        // The other trees, by their storage class.
        for (name, oid_off, ty_off) in [("extent ref tree", 144usize, 120usize), ("snapshot tree", 152, 124), ("file extent tree", 1032, 1040)] {
            let (oid, ty) = (le64(&vsb, oid_off), le32(&vsb, ty_off));
            if oid == 0 {
                continue;
            }
            let addr = if ty & 0x4000_0000 != 0 {
                Some(oid)
            } else if ty & 0x8000_0000 != 0 {
                eph.get(&oid).copied()
            } else {
                newest(&vmap, oid, vxid)
            };
            match addr {
                Some(a) => c.tree(name, a, &Resolve::Phys, None, &mut |_, _| {}),
                None => {
                    c.counts.bad += 1;
                    c.fail(format!("{name} {oid} (type {ty:#x}) cannot be resolved"));
                }
            }
        }
        // Mapped objects that are not sealed tree nodes (those are covered by the hash chain).
        for list in vmap.values() {
            for &(_, paddr) in list {
                if let Some(d) = c.raw("volume omap object", paddr, 1) {
                    if le16(&d, 32) & 0x18 == 0x18 && le64(&d, 0) == 0 {
                        continue;
                    }
                    c.object("volume omap object", paddr, 1);
                }
            }
        }
        c.counts.data_hashes = infos.values().map(|v| v.len() as u64).sum();
        all_infos = Sealed { hashes: infos, fork_stream };
    }
    if !c.bad_list.is_empty() {
        eprintln!("failures (first {}): {:?}", c.bad_list.len(), c.bad_list);
    }
    (c.counts, all_infos)
}

// ---------------------------------------------------------------------------------------
// APFS walk
// ---------------------------------------------------------------------------------------

#[derive(Default, Debug)]
struct WalkStats {
    dirs: u64,
    files: u64,
    symlinks: u64,
    other: u64,
    file_bytes: u64,
    decode_errors: Vec<String>,
    size_mismatches: u64,
    /// Files whose decoded content was checked against the sealed per-16-KiB hashes, and the
    /// hash records that covered.
    sealed_files: u64,
    sealed_records: u64,
    sealed_bad: Vec<String>,
    files_without_hashes: u64,
}

/// Counts bytes and checks them against a file's sealed hash records as they stream by. A record
/// covers `blocks` x 4 KiB from `offset`; the file is zero padded to a whole block at its end.
struct SealSink<'a> {
    recs: &'a [(u64, u16, Vec<u8>)],
    idx: usize,
    pos: u64,
    h: Sha256,
    total: u64,
    checked: u64,
    bad: u64,
}

impl<'a> SealSink<'a> {
    fn new(recs: &'a [(u64, u16, Vec<u8>)]) -> Self {
        SealSink { recs, idx: 0, pos: 0, h: Sha256::new(), total: 0, checked: 0, bad: 0 }
    }
    fn feed(&mut self, mut b: &[u8]) {
        while !b.is_empty() && self.idx < self.recs.len() {
            let (off, blocks, ref hash) = self.recs[self.idx];
            let end = off + blocks as u64 * 4096;
            if self.pos < off {
                let skip = ((off - self.pos) as usize).min(b.len());
                self.pos += skip as u64;
                b = &b[skip..];
                continue;
            }
            let n = ((end - self.pos) as usize).min(b.len());
            self.h.update(&b[..n]);
            self.pos += n as u64;
            b = &b[n..];
            if self.pos == end {
                let got = std::mem::replace(&mut self.h, Sha256::new()).finalize();
                self.checked += 1;
                if got[..] != hash[..] {
                    self.bad += 1;
                }
                self.idx += 1;
            }
        }
    }
}

impl Write for SealSink<'_> {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        self.total += b.len() as u64;
        self.feed(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn walk(path: &Path, sealed: &Sealed) -> WalkStats {
    let c = Container::open(Box::new(FileAt::open(path).unwrap())).unwrap();
    assert_eq!(c.volume_count(), 1, "one volume expected");
    let v = c.open_volume(0).unwrap();
    eprintln!("volume {:?} role {:#x} sealed {} snapshots {:?}", v.info.name, v.info.role, v.info.sealed, v.snapshot_names());
    let mut st = WalkStats::default();
    let mut stack = vec![(String::new(), 2u64)];
    while let Some((dir, id)) = stack.pop() {
        for d in v.list_dir(id).unwrap_or_else(|e| panic!("list {dir}: {e:#}")) {
            let p = format!("{dir}/{}", d.name);
            let i = v.inode(d.id).unwrap_or_else(|e| panic!("inode {p}: {e:#}"));
            if i.is_dir() {
                st.dirs += 1;
                stack.push((p, d.id));
            } else if i.is_symlink() {
                st.symlinks += 1;
                if let Err(e) = v.readlink(&i) {
                    st.decode_errors.push(format!("{p}: {e:#}"));
                }
            } else if i.is_file() {
                st.files += 1;
                let key = if i.compressed() { sealed.fork_stream.get(&d.id).copied().unwrap_or(0) } else { i.private_id };
                let mut recs = sealed.hashes.get(&key).cloned().unwrap_or_default();
                recs.sort_by_key(|r| r.0);
                let mut sink = SealSink::new(&recs);
                match v.write_file(&i, &mut sink, &mut |_| {}) {
                    Ok(n) => {
                        st.file_bytes += n;
                        if n != i.logical_size() || sink.total != n {
                            st.size_mismatches += 1;
                        }
                        // zero padding of the last block, then the verdict
                        let tail = (4096 - n % 4096) % 4096;
                        sink.feed(&vec![0u8; tail as usize]);
                        if recs.is_empty() {
                            if n > 0 {
                                st.files_without_hashes += 1;
                            }
                        } else {
                            st.sealed_files += 1;
                            st.sealed_records += sink.checked;
                            if sink.bad > 0 || sink.checked != recs.len() as u64 {
                                st.sealed_bad.push(format!("{p}: {} of {} records checked, {} bad", sink.checked, recs.len(), sink.bad));
                            }
                        }
                    }
                    Err(e) => st.decode_errors.push(format!("{p}: {e:#}")),
                }
            } else {
                st.other += 1;
            }
        }
    }
    st
}

// ---------------------------------------------------------------------------------------
// dyld cache comparison
// ---------------------------------------------------------------------------------------

const MAIN: &str = "System/Library/dyld/dyld_shared_cache_x86_64";
const DK: &str = "System/DriverKit/System/Library/dyld/dyld_shared_cache_x86_64";

/// (file, offset, original bytes hex), from tools/m27/r273/pipeline/gen_cache.py. The patched
/// bytes themselves are not needed: the decoded file must hold the originals.
fn patch_sites() -> Vec<(String, u64, &'static str)> {
    vec![
        (MAIN.into(), 127250272, "803d16"),
        (MAIN.into(), 127477335, "740a"),
        (MAIN.into(), 96363027, "e8c030faff"),
        (MAIN.into(), 96365144, "05"),
        (MAIN.into(), 96366544, "04"),
        (MAIN.into(), 287514501, "0f847b0f0000"),
        (format!("{MAIN}.06"), 545962601, "741c"),
        (MAIN.into(), 355387396, "554889e5"),
        (MAIN.into(), 355398258, "554889e5"),
        (MAIN.into(), 239446580, "55"),
        (MAIN.into(), 133792766, "7510"),
        (MAIN.into(), 99416983, "742e"),
    ]
}

fn cache_files() -> Vec<String> {
    let mut v = vec![MAIN.to_string()];
    v.extend((1..=6).map(|i| format!("{MAIN}.0{i}")));
    v.push(DK.to_string());
    v.push(format!("{DK}.symbols"));
    v
}

/// Compares the decoded file with the built one as it streams by.
struct CompareSink {
    built: std::fs::File,
    pos: u64,
    /// Regions of the built file that are expected to differ.
    allowed: Vec<(u64, u64)>,
    diffs: u64,
    first_diffs: Vec<u64>,
    /// (offset, expected original hex) -> bytes seen
    sites: Vec<(u64, Vec<u8>, Vec<u8>)>,
    header: Vec<u8>,
    sig_off: Option<u64>,
}

impl Write for CompareSink {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let end = self.pos + buf.len() as u64;
        if self.header.len() < 0x38 {
            let take = (0x38 - self.header.len()).min(buf.len());
            self.header.extend_from_slice(&buf[..take]);
            if self.header.len() == 0x38 && self.sig_off.is_none() {
                let so = u64::from_le_bytes(self.header[0x28..0x30].try_into().unwrap());
                self.sig_off = Some(so);
                self.allowed.push((so, u64::MAX));
            }
        }
        let mut theirs = vec![0u8; buf.len()];
        let mut got = 0;
        while got < theirs.len() {
            let n = self.built.read(&mut theirs[got..])?;
            if n == 0 {
                break;
            }
            got += n;
        }
        for (so, want, seen) in self.sites.iter_mut() {
            let (a, b) = ((*so).max(self.pos), (*so + want.len() as u64).min(end));
            if a < b {
                seen.extend_from_slice(&buf[(a - self.pos) as usize..(b - self.pos) as usize]);
            }
        }
        if got < buf.len() || theirs != buf {
            for (i, &b) in buf.iter().enumerate() {
                let p = self.pos + i as u64;
                if i < got && theirs[i] == b {
                    continue;
                }
                if self.allowed.iter().any(|&(s, e)| p >= s && p < e) {
                    continue;
                }
                self.diffs += 1;
                if self.first_diffs.len() < 8 {
                    self.first_diffs.push(p);
                }
            }
        }
        self.pos = end;
        Ok(buf.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn compare_caches(image: &Path, built_dir: &Path) {
    let c = Container::open(Box::new(FileAt::open(image).unwrap())).unwrap();
    let v = c.open_volume(0).unwrap();
    let mut total_diffs = 0;
    for rel in cache_files() {
        let ino = v.lookup(&format!("/{rel}"), true).unwrap_or_else(|e| panic!("{rel}: {e:#}"));
        let built_path = built_dir.join(&rel);
        let built = std::fs::File::open(&built_path).unwrap_or_else(|e| panic!("{}: {e}", built_path.display()));
        let built_len = built.metadata().unwrap().len();
        let mut allowed = vec![(0x30u64, 0x38u64)];
        let mut sites = Vec::new();
        for (f, off, old) in patch_sites() {
            if f == rel {
                let want: Vec<u8> = (0..old.len() / 2).map(|i| u8::from_str_radix(&old[i * 2..i * 2 + 2], 16).unwrap()).collect();
                allowed.push((off, off + want.len() as u64));
                sites.push((off, want, Vec::new()));
            }
        }
        let mut sink = CompareSink { built, pos: 0, allowed, diffs: 0, first_diffs: Vec::new(), sites, header: Vec::new(), sig_off: None };
        let n = v.write_file(&ino, &mut sink, &mut |_| {}).unwrap_or_else(|e| panic!("{rel}: {e:#}"));
        let mut site_ok = 0;
        for (off, want, seen) in &sink.sites {
            assert_eq!(seen, want, "{rel}: patch site {off} does not hold the original bytes");
            site_ok += 1;
        }
        eprintln!(
            "  {rel}: decoded {n} B, built {built_len} B, signature at {:#x}, differing bytes outside expected regions {} {:?}, patch sites with the original bytes {site_ok}",
            sink.sig_off.unwrap_or(0),
            sink.diffs,
            sink.first_diffs
        );
        total_diffs += sink.diffs;
    }
    assert_eq!(total_diffs, 0, "dyld caches differ from the built ones");
}

// ---------------------------------------------------------------------------------------

#[test]
#[ignore]
fn apply_real_patch() {
    let patch = PathBuf::from(std::env::var("M27_RIDIFF").expect("M27_RIDIFF"));
    let outp = PathBuf::from(std::env::var("M27_RIDIFF_OUT").expect("M27_RIDIFF_OUT"));
    let encoder = match std::env::var("M27_RIDIFF_ENCODER").as_deref() {
        Ok("portable") => Encoder::Portable,
        Ok("system") => Encoder::System,
        _ => Encoder::Auto,
    };
    let src = FileAt::open(&patch).unwrap();
    let layout = ridiff::read_layout(&src).unwrap();
    eprintln!("patch layout: {} forks, {} extents, {} gaps, {} literal bytes", layout.forks.len(), layout.extents.len(), layout.gaps.len(), layout.literal_len());
    if std::env::var_os("M27_RIDIFF_SKIP_APPLY").is_none() {
        let mut out = std::fs::OpenOptions::new().read(true).write(true).create(true).truncate(true).open(&outp).unwrap();
        let t = Instant::now();
        let mut last = 0u64;
        let opts = Options { encoder, ..Options::default() };
        let rep = ridiff::apply_with(
            &src,
            None,
            &mut out,
            &mut |a, b| {
                let pct = a * 100 / b.max(1);
                if pct != last && pct % 10 == 0 {
                    last = pct;
                    eprintln!("  {pct}% ({a}/{b}) {:.0}s", t.elapsed().as_secs_f64());
                }
            },
            &opts,
        )
        .unwrap();
        drop(out);
        eprintln!("applied in {:.1}s", t.elapsed().as_secs_f64());
        eprintln!(
            "image {} B, {} forks, {} extents, {} chunks, literal {} B, plain {} B, fork bytes {}, sparse {} B, encoder {}",
            rep.image_size, rep.forks, rep.extents, rep.chunks, rep.literal_bytes, rep.plain_bytes, rep.fork_bytes, rep.sparse_bytes, rep.encoder
        );
        eprintln!("size mismatches {}: {:?}", rep.size_mismatches, rep.mismatch_samples);
        eprintln!("digest in patch {}", hex(&rep.digest));
        eprintln!("digest of image {:?} ok={:?}", rep.actual_digest.map(|d| hex(&d)), rep.digest_ok);
        assert_eq!(rep.image_size, std::fs::metadata(&outp).unwrap().len());
    }

    let t = Instant::now();
    let (counts, hashes) = verify_metadata(&outp);
    eprintln!("oracle 1a, metadata ({:.1}s): {counts:#?}", t.elapsed().as_secs_f64());
    assert_eq!(counts.bad, 0, "metadata objects with a bad Fletcher-64");
    assert_eq!(counts.hashed_bad, 0, "sealed fs tree nodes that do not hash to their parent's record");
    assert_eq!(counts.root_hash_ok, Some(true), "fs tree root hash vs integrity metadata");
    assert!(counts.objects > 100);

    let t = Instant::now();
    let w = walk(&outp, &hashes);
    eprintln!("oracle 1b, walk and sealed content hashes ({:.1}s): {w:#?}", t.elapsed().as_secs_f64());
    assert!(w.decode_errors.is_empty(), "files that do not decode: {:?}", &w.decode_errors[..w.decode_errors.len().min(10)]);
    assert_eq!(w.size_mismatches, 0);
    assert!(w.sealed_bad.is_empty(), "files whose content fails its sealed hash: {:?}", &w.sealed_bad[..w.sealed_bad.len().min(10)]);
    assert!(w.files > 1000);

    if let Ok(dir) = std::env::var("M27_CACHE_BUILT") {
        eprintln!("oracle 2, dyld caches against {dir}");
        compare_caches(&outp, Path::new(&dir));
    }
}
