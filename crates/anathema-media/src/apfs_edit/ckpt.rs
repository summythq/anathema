//! Checkpoints (Apple File System Reference, "Mounting an Apple File System Partition", nx_superblock_t,
//! checkpoint_map_phys_t): finding the latest valid one, and placing a new one in the descriptor and data rings
//! without touching any block the latest one uses.

use super::dev::Dev;
use super::obj::*;
use super::btree::{OBJ_EPHEMERAL, OBJ_PHYSICAL};
use anyhow::{bail, ensure, Context, Result};

pub const NX_MAGIC: &[u8; 4] = b"NXSB";
const CPM_LAST: u32 = 1;
const SECTOR: usize = 512;
const MAP_SIZE: usize = 40;
const CPM_HDR: usize = 0x28;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mapping {
    pub otype: u32,
    pub subtype: u32,
    pub size: u32,
    pub pad: u32,
    pub fs_oid: u64,
    pub oid: u64,
    pub paddr: u64,
}

pub struct Ckpt {
    pub sb: Vec<u8>,
    pub xid: u64,
    pub desc_base: u64,
    pub desc_blocks: u64,
    pub data_base: u64,
    pub data_blocks: u64,
    pub objs: Vec<(Mapping, Vec<u8>)>,
    /// Block 0 holds the same superblock as the latest checkpoint.
    pub block0_current: bool,
    pub block0_xid: u64,
    /// Newer superblocks that were found but are damaged or incomplete.
    pub skipped: Vec<u64>,
}

/// Block 0 equals the checkpoint superblock apart from the checksum, `nx_counters` and `nx_flags`, which Apple's
/// containers may let differ there.
fn same_sb(a: &[u8], b: &[u8]) -> bool {
    let skip = |i: usize| i < 8 || (0x3D8..0x4D8).contains(&i) || (0x4F0..0x4F8).contains(&i);
    a.len() == b.len() && a.iter().zip(b).enumerate().all(|(i, (x, y))| skip(i) || x == y)
}

/// The block 0 to write for the new superblock: everything that changes is in its first 512 bytes, so a disk that
/// writes sectors whole cannot leave it half old. macOS refuses to mount a container whose block 0 fails its
/// checksum, even with a complete new checkpoint behind it. The bytes after the first sector stay as they were; they
/// may differ from the superblock only where Apple's containers let block 0 differ.
pub fn block_zero(old: &[u8], sb: &[u8]) -> Result<Vec<u8>> {
    let mut b = sb.to_vec();
    b[SECTOR..].copy_from_slice(&old[SECTOR..]);
    ensure!(same_sb(&b, sb), "internal: the new superblock changes block 0 beyond its first sector");
    reseal(&mut b);
    Ok(b)
}

fn is_nxsb(b: &[u8]) -> bool {
    &b[32..36] == NX_MAGIC && otype(b) == OBJ_EPHEMERAL | OBJECT_TYPE_NX_SUPERBLOCK && oid(b) == 1 && cksum_ok(b)
}

impl Ckpt {
    pub fn load(dev: &Dev) -> Result<Ckpt> {
        let b0 = dev.read(0)?;
        ensure!(&b0[32..36] == NX_MAGIC, "no APFS container superblock (NXSB) at the start");
        ensure!(r32(&b0, 36) as usize == dev.bs, "block size {} is not supported (only 4096 is tested)", r32(&b0, 36));
        let (db, dd) = (r32(&b0, 0x68), r32(&b0, 0x6C));
        ensure!(db >> 31 == 0 && dd >> 31 == 0, "non-contiguous checkpoint areas are not supported");
        let (desc_base, desc_blocks) = (r64(&b0, 0x70), db as u64);
        let (data_base, data_blocks) = (r64(&b0, 0x78), dd as u64);
        ensure!(desc_blocks >= 2 && data_blocks >= 1 && desc_base + desc_blocks <= dev.blocks() && data_base + data_blocks <= dev.blocks(), "checkpoint areas outside the image");
        let mut cands = vec![];
        for i in 0..desc_blocks {
            let b = dev.read(desc_base + i)?;
            if is_nxsb(&b) {
                cands.push((xid(&b), i, b));
            }
        }
        cands.sort_by(|a, b| b.0.cmp(&a.0));
        let mut skipped = vec![];
        for (x, i, sb) in cands {
            match Self::objects(dev, &sb, i, desc_base, desc_blocks) {
                Ok(objs) => {
                    return Ok(Ckpt {
                        block0_current: is_nxsb(&b0) && same_sb(&b0, &sb),
                        block0_xid: xid(&b0),
                        sb,
                        xid: x,
                        desc_base,
                        desc_blocks,
                        data_base,
                        data_blocks,
                        objs,
                        skipped,
                    })
                }
                Err(_) => skipped.push(x),
            }
        }
        bail!("no valid checkpoint in the descriptor area")
    }

    fn objects(dev: &Dev, sb: &[u8], at: u64, desc_base: u64, desc_blocks: u64) -> Result<Vec<(Mapping, Vec<u8>)>> {
        let x = xid(sb);
        let (index, len) = (r32(sb, 0x88) as u64, r32(sb, 0x8C) as u64);
        ensure!(len >= 2 && index < desc_blocks && (index + len - 1) % desc_blocks == at, "superblock is not the last block of its checkpoint");
        let mut objs = vec![];
        for k in 0..len - 1 {
            let b = dev.read(desc_base + (index + k) % desc_blocks)?;
            ensure!(cksum_ok(&b) && otype(&b) == OBJ_PHYSICAL | OBJECT_TYPE_CHECKPOINT_MAP && xid(&b) == x, "checkpoint map damaged");
            ensure!((r32(&b, 0x20) & CPM_LAST != 0) == (k == len - 2), "checkpoint map LAST flag out of place");
            let n = r32(&b, 0x24) as usize;
            ensure!(CPM_HDR + n * MAP_SIZE <= b.len(), "checkpoint map count too large");
            for j in 0..n {
                let o = CPM_HDR + j * MAP_SIZE;
                let m = Mapping { otype: r32(&b, o), subtype: r32(&b, o + 4), size: r32(&b, o + 8), pad: r32(&b, o + 12), fs_oid: r64(&b, o + 16), oid: r64(&b, o + 24), paddr: r64(&b, o + 32) };
                ensure!(m.size as usize % dev.bs == 0 && m.size > 0, "checkpoint object {} has size {}", m.oid, m.size);
                let data = dev.read_n(m.paddr, m.size as usize / dev.bs)?;
                ensure!(cksum_ok(&data) && oid(&data) == m.oid && otype(&data) == m.otype && xid(&data) <= x, "ephemeral object {} damaged", m.oid);
                objs.push((m, data));
            }
        }
        Ok(objs)
    }

    pub fn obj(&self, oid_: u64) -> Result<&Vec<u8>> {
        self.objs.iter().find(|(m, _)| m.oid == oid_).map(|(_, d)| d).with_context(|| format!("ephemeral object {oid_} is not in the checkpoint"))
    }

    pub fn obj_mut(&mut self, oid_: u64) -> Result<&mut Vec<u8>> {
        self.objs.iter_mut().find(|(m, _)| m.oid == oid_).map(|(_, d)| d).with_context(|| format!("ephemeral object {oid_} is not in the checkpoint"))
    }
}

/// Blocks of a new checkpoint: ephemeral objects for the data ring, map blocks and the superblock for the
/// descriptor ring. Placed right behind the latest checkpoint, never overlapping it.
pub struct NewCkpt {
    pub data: Vec<(u64, Vec<u8>)>,
    pub maps: Vec<(u64, Vec<u8>)>,
    pub sb: (u64, Vec<u8>),
}

fn ring_overlap(start: u64, len: u64, ostart: u64, olen: u64, size: u64) -> bool {
    (0..len).any(|i| {
        let p = (start + i) % size;
        (p + size - ostart) % size < olen
    })
}

/// `objs` are the ephemeral objects with their final contents (header xid and checksum are set here); `sb` is the
/// new superblock with every field except the checkpoint ones.
pub fn place(old: &Ckpt, bs: usize, xid_: u64, objs: &[(Mapping, Vec<u8>)], mut sb: Vec<u8>) -> Result<NewCkpt> {
    let old_sb = &old.sb;
    let (o_dindex, o_dlen) = (r32(old_sb, 0x90) as u64, r32(old_sb, 0x94) as u64);
    let (o_xindex, o_xlen) = (r32(old_sb, 0x88) as u64, r32(old_sb, 0x8C) as u64);
    // data ring: contiguous objects from the old checkpoint's "next"
    let start = r32(old_sb, 0x84) as u64 % old.data_blocks;
    let mut pos = start;
    let mut len = 0u64;
    let mut data = vec![];
    let mut maps = vec![];
    for (m, d) in objs {
        let n = (d.len() / bs) as u64;
        ensure!(d.len() == m.size as usize, "internal: ephemeral object size changed");
        let mut d = d.clone();
        w64(&mut d, 16, xid_);
        reseal(&mut d);
        let paddr = old.data_base + pos;
        // an object may wrap around the end of the data area; its blocks continue at the start
        for (i, blk) in d.chunks(bs).enumerate() {
            data.push((old.data_base + (pos + i as u64) % old.data_blocks, blk.to_vec()));
        }
        maps.push(Mapping { paddr, ..m.clone() });
        pos = (pos + n) % old.data_blocks;
        len += n;
    }
    ensure!(len + o_dlen <= old.data_blocks && !ring_overlap(start, len, o_dindex, o_dlen, old.data_blocks), "the checkpoint data area has no room for a new checkpoint");
    // descriptor ring: map blocks, then the superblock
    let per = (bs - CPM_HDR) / MAP_SIZE;
    let nmaps = maps.len().div_ceil(per).max(1);
    let dstart = r32(old_sb, 0x80) as u64 % old.desc_blocks;
    let dlen = nmaps as u64 + 1;
    ensure!(dlen + o_xlen <= old.desc_blocks && !ring_overlap(dstart, dlen, o_xindex, o_xlen, old.desc_blocks), "the checkpoint descriptor area has no room for a new checkpoint");
    let mut mblocks = vec![];
    for (k, chunk) in maps.chunks(per).enumerate().chain(std::iter::once((0, &[][..])).take(if maps.is_empty() { 1 } else { 0 })) {
        let mut b = vec![0u8; bs];
        w32(&mut b, 0x20, if k + 1 == nmaps { CPM_LAST } else { 0 });
        w32(&mut b, 0x24, chunk.len() as u32);
        for (j, m) in chunk.iter().enumerate() {
            let o = CPM_HDR + j * MAP_SIZE;
            w32(&mut b, o, m.otype);
            w32(&mut b, o + 4, m.subtype);
            w32(&mut b, o + 8, m.size);
            w32(&mut b, o + 12, m.pad);
            w64(&mut b, o + 16, m.fs_oid);
            w64(&mut b, o + 24, m.oid);
            w64(&mut b, o + 32, m.paddr);
        }
        let at = old.desc_base + (dstart + k as u64) % old.desc_blocks;
        seal(&mut b, at, xid_, OBJ_PHYSICAL | OBJECT_TYPE_CHECKPOINT_MAP, 0);
        mblocks.push((at, b));
    }
    w32(&mut sb, 0x80, ((dstart + dlen) % old.desc_blocks) as u32);
    w32(&mut sb, 0x84, ((start + len) % old.data_blocks) as u32);
    w32(&mut sb, 0x88, dstart as u32);
    w32(&mut sb, 0x8C, dlen as u32);
    w32(&mut sb, 0x90, start as u32);
    w32(&mut sb, 0x94, len as u32);
    w64(&mut sb, 0x60, xid_ + 1);
    seal(&mut sb, 1, xid_, OBJ_EPHEMERAL | OBJECT_TYPE_NX_SUPERBLOCK, 0);
    let at = old.desc_base + (dstart + nmaps as u64) % old.desc_blocks;
    Ok(NewCkpt { data, maps: mblocks, sb: (at, sb) })
}
