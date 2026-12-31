//! Space manager (Apple File System Reference, "Space Manager"): chunk bitmaps behind chunk-info blocks (CIBs) for
//! the main device, and the internal pool (IP) that holds those bitmaps and CIBs, with its own bitmap kept in a ring
//! of `sm_ip_bm_block_count` blocks.
//!
//! Every change is copy-on-write: a changed chunk bitmap or CIB goes to a newly allocated IP block, a changed IP
//! bitmap block to a free ring block (free list head; the replaced one goes to the tail, as Apple's containers show),
//! so the previous checkpoint's space-manager state stays readable. Blocks freed in this transaction are only marked
//! free at commit and are never handed out again by the same transaction.

use super::dev::Dev;
use super::obj::*;
use super::btree::OBJ_PHYSICAL;
use anyhow::{bail, ensure, Context, Result};
use std::collections::{BTreeMap, BTreeSet};

const CI_SIZE: usize = 32;
const CIB_HDR: usize = 0x28;
const CI_COUNT_MASK: u32 = 0x000F_FFFF;
const IP_INVALID: u16 = 0xFFFF;
const SM_FLAG_VERSIONED: u32 = 1;

pub struct Spaceman {
    pub raw: Vec<u8>,
    bs: u64,
    bpc: u64,
    cpc: u64,
    blocks: u64,
    chunks: u64,
    cib_addr: Vec<u64>,
    cib: Vec<Vec<u8>>,
    cib_dirty: Vec<bool>,
    bm: BTreeMap<u64, Vec<u8>>,
    bm_dirty: BTreeSet<u64>,
    pending: Vec<(u64, u64)>,
    cursor: u64,
    ip_base: u64,
    ip_blocks: u64,
    ip_bm_base: u64,
    ip_bm_size: usize,
    ip_bm_ring: usize,
    ipbm: Vec<u8>,
    ip_dirty: Vec<bool>,
    ip_pending: Vec<u64>,
    ip_cursor: u64,
    /// Main-device blocks handed out / released by this transaction.
    pub allocated: u64,
    pub freed: u64,
    pub ip_allocated: u64,
}

impl Spaceman {
    pub fn open(dev: &Dev, raw: Vec<u8>, nx_blocks: u64) -> Result<Spaceman> {
        let bs = dev.bs as u64;
        ensure!(r32(&raw, 0x20) as u64 == bs, "space manager block size differs from the container's");
        let bpc = r32(&raw, 0x24) as u64;
        let cpc = r32(&raw, 0x28) as u64;
        ensure!(bpc == 8 * bs && cpc == (bs - CIB_HDR as u64) / CI_SIZE as u64, "unexpected space-manager geometry ({bpc} blocks per chunk, {cpc} chunks per CIB)");
        let blocks = r64(&raw, 0x30);
        let chunks = r64(&raw, 0x38);
        let cibs = r32(&raw, 0x40) as usize;
        ensure!(blocks == nx_blocks, "space manager covers {blocks} blocks, the container has {nx_blocks}");
        ensure!(chunks == blocks.div_ceil(bpc) && cibs as u64 == chunks.div_ceil(cpc), "space-manager chunk/CIB counts do not match its block count");
        ensure!(r32(&raw, 0x44) == 0, "containers with chunk-info address blocks (over ~8 TiB) are not supported");
        ensure!(r64(&raw, 0x60) == 0, "Fusion (tier-2) containers are not supported");
        ensure!(r32(&raw, 0x90) & SM_FLAG_VERSIONED != 0, "unversioned space manager is not supported");
        let addr_off = r32(&raw, 0x50) as usize;
        ensure!(addr_off + 8 * cibs <= raw.len(), "space-manager CIB table outside the object");
        let ip_blocks = r64(&raw, 0x98);
        let ip_bm_size = r32(&raw, 0xA0) as usize;
        let ip_bm_ring = r32(&raw, 0xA4) as usize;
        let ip_bm_base = r64(&raw, 0xA8);
        let ip_base = r64(&raw, 0xB0);
        let (xo, bo, fo) = (r32(&raw, 0x144) as usize, r32(&raw, 0x148) as usize, r32(&raw, 0x14C) as usize);
        ensure!(ip_bm_size >= 1 && ip_bm_ring > ip_bm_size && ip_bm_ring < IP_INVALID as usize, "odd internal-pool bitmap ring");
        ensure!(xo + 8 * ip_bm_size <= raw.len() && bo + 2 * ip_bm_size <= raw.len() && fo + 2 * ip_bm_ring <= raw.len(), "internal-pool arrays outside the space manager");
        ensure!(ip_blocks <= ip_bm_size as u64 * 8 * bs, "internal pool larger than its bitmap");
        let mut cib_addr = vec![];
        let mut cib = vec![];
        let mut sum_free = 0u64;
        for i in 0..cibs {
            let a = r64(&raw, addr_off + 8 * i);
            ensure!(a >= ip_base && a < ip_base + ip_blocks, "CIB {i} at {a} is outside the internal pool");
            let b = dev.read(a)?;
            ensure!(cksum_ok(&b) && otype(&b) == OBJ_PHYSICAL | OBJECT_TYPE_SPACEMAN_CIB && oid(&b) == a, "CIB {i} at block {a} is damaged");
            ensure!(r32(&b, 0x20) as usize == i, "CIB at {a} has index {}, expected {i}", r32(&b, 0x20));
            let cnt = r32(&b, 0x24) as u64;
            ensure!(cnt == (chunks - i as u64 * cpc).min(cpc), "CIB {i} lists {cnt} chunks");
            for j in 0..cnt as usize {
                sum_free += (r32(&b, CIB_HDR + j * CI_SIZE + 0x14) & CI_COUNT_MASK) as u64;
            }
            cib_addr.push(a);
            cib.push(b);
        }
        ensure!(sum_free == r64(&raw, 0x48), "chunk free counts ({sum_free}) disagree with the space manager ({})", r64(&raw, 0x48));
        let mut ipbm = Vec::with_capacity(ip_bm_size * bs as usize);
        for i in 0..ip_bm_size {
            let idx = r16(&raw, bo + 2 * i) as usize;
            ensure!(idx < ip_bm_ring, "internal-pool bitmap {i} points at ring slot {idx}");
            ipbm.extend(dev.read(ip_bm_base + idx as u64)?);
        }
        Ok(Spaceman {
            raw,
            bs,
            bpc,
            cpc,
            blocks,
            chunks,
            cib_dirty: vec![false; cib.len()],
            cib_addr,
            cib,
            bm: BTreeMap::new(),
            bm_dirty: BTreeSet::new(),
            pending: vec![],
            cursor: 0,
            ip_base,
            ip_blocks,
            ip_bm_base,
            ip_bm_size,
            ip_bm_ring,
            ip_dirty: vec![false; ip_bm_size],
            ipbm,
            ip_pending: vec![],
            ip_cursor: 0,
            allocated: 0,
            freed: 0,
            ip_allocated: 0,
        })
    }

    pub fn free_count(&self) -> u64 {
        r64(&self.raw, 0x48)
    }

    /// Free blocks once this transaction's pending frees are applied.
    pub fn free_after_commit(&self) -> u64 {
        self.free_count() + self.pending.iter().map(|p| p.1).sum::<u64>()
    }

    /// Where the next allocation starts looking (tests of large containers).
    pub fn set_cursor(&mut self, block: u64) {
        self.cursor = (block / self.bpc) % self.chunks;
    }

    fn ci(&self, chunk: u64) -> (usize, usize) {
        ((chunk / self.cpc) as usize, CIB_HDR + (chunk % self.cpc) as usize * CI_SIZE)
    }
    fn ci_free(&self, chunk: u64) -> u32 {
        let (c, o) = self.ci(chunk);
        r32(&self.cib[c], o + 0x14) & CI_COUNT_MASK
    }
    fn ci_blocks(&self, chunk: u64) -> u64 {
        let (c, o) = self.ci(chunk);
        r32(&self.cib[c], o + 0x10) as u64
    }
    fn ci_add_free(&mut self, chunk: u64, d: i64) {
        let (c, o) = self.ci(chunk);
        let v = r32(&self.cib[c], o + 0x14);
        let n = ((v & CI_COUNT_MASK) as i64 + d) as u32;
        w32(&mut self.cib[c], o + 0x14, (v & !CI_COUNT_MASK) | n);
        self.cib_dirty[c] = true;
        let f = (r64(&self.raw, 0x48) as i64 + d) as u64;
        w64(&mut self.raw, 0x48, f);
    }

    fn load_bm(&mut self, dev: &Dev, chunk: u64) -> Result<()> {
        if self.bm.contains_key(&chunk) {
            return Ok(());
        }
        let (c, o) = self.ci(chunk);
        let ci_addr = r64(&self.cib[c], o + 8);
        ensure!(ci_addr == chunk * self.bpc, "chunk {chunk} info points at block {ci_addr}");
        let a = r64(&self.cib[c], o + 0x18);
        let b = if a == 0 {
            ensure!(self.ci_free(chunk) as u64 == self.ci_blocks(chunk), "chunk {chunk} has no bitmap but is not empty");
            vec![0u8; self.bs as usize]
        } else {
            ensure!(a >= self.ip_base && a < self.ip_base + self.ip_blocks, "chunk {chunk} bitmap at {a} is outside the internal pool");
            dev.read(a)?
        };
        let used = (0..self.ci_blocks(chunk) as usize).filter(|&i| b[i / 8] >> (i % 8) & 1 != 0).count() as u64;
        ensure!(used + self.ci_free(chunk) as u64 == self.ci_blocks(chunk), "chunk {chunk}: bitmap and free count disagree");
        self.bm.insert(chunk, b);
        Ok(())
    }

    /// Is the block marked in use (in this transaction's view, before pending frees)?
    pub fn is_used(&mut self, dev: &Dev, b: u64) -> Result<bool> {
        ensure!(b < self.blocks, "block {b} is outside the container");
        let ch = b / self.bpc;
        self.load_bm(dev, ch)?;
        let i = (b % self.bpc) as usize;
        Ok(self.bm[&ch][i / 8] >> (i % 8) & 1 != 0)
    }

    /// A run of up to `max` free contiguous blocks (at least one); first fit from a rolling cursor.
    pub fn alloc_run(&mut self, dev: &Dev, max: u64) -> Result<(u64, u64)> {
        ensure!(max > 0, "internal: empty allocation");
        for step in 0..self.chunks {
            let ch = (self.cursor + step) % self.chunks;
            if self.ci_free(ch) == 0 {
                continue;
            }
            self.load_bm(dev, ch)?;
            let bc = self.ci_blocks(ch) as usize;
            let bm = self.bm.get_mut(&ch).unwrap();
            let Some(s) = (0..bc).find(|&i| bm[i / 8] >> (i % 8) & 1 == 0) else { continue };
            let mut e = s;
            while e < bc && ((e - s) as u64) < max && bm[e / 8] >> (e % 8) & 1 == 0 {
                bm[e / 8] |= 1 << (e % 8);
                e += 1;
            }
            let n = (e - s) as u64;
            self.bm_dirty.insert(ch);
            self.ci_add_free(ch, -(n as i64));
            self.cursor = ch;
            self.allocated += n;
            return Ok((ch * self.bpc + s as u64, n));
        }
        bail!("the container is full")
    }

    pub fn alloc(&mut self, dev: &Dev) -> Result<u64> {
        Ok(self.alloc_run(dev, 1)?.0)
    }

    /// Release blocks at commit (they stay unusable for the rest of this transaction).
    pub fn free(&mut self, start: u64, n: u64) -> Result<()> {
        ensure!(n > 0 && start + n <= self.blocks, "freeing blocks {start}+{n} outside the container");
        self.pending.push((start, n));
        Ok(())
    }

    fn alloc_ip(&mut self) -> Result<u64> {
        for step in 0..self.ip_blocks {
            let i = ((self.ip_cursor + step) % self.ip_blocks) as usize;
            if self.ipbm[i / 8] >> (i % 8) & 1 == 0 {
                self.ipbm[i / 8] |= 1 << (i % 8);
                self.ip_dirty[i / (8 * self.bs as usize)] = true;
                self.ip_cursor = i as u64 + 1;
                self.ip_allocated += 1;
                return Ok(self.ip_base + i as u64);
            }
        }
        bail!("the internal pool is full")
    }

    fn free_ip(&mut self, b: u64) -> Result<()> {
        ensure!(b >= self.ip_base && b < self.ip_base + self.ip_blocks, "internal: IP block {b} outside the pool");
        self.ip_pending.push(b - self.ip_base);
        Ok(())
    }

    /// Write the new chunk bitmaps, CIBs and IP bitmap (all to fresh blocks) and update the in-memory spaceman object.
    pub fn commit(&mut self, dev: &mut Dev, xid: u64) -> Result<()> {
        for (s, n) in std::mem::take(&mut self.pending) {
            for b in s..s + n {
                let ch = b / self.bpc;
                self.load_bm(dev, ch)?;
                let i = (b % self.bpc) as usize;
                let bm = self.bm.get_mut(&ch).unwrap();
                ensure!(bm[i / 8] >> (i % 8) & 1 != 0, "internal: freeing block {b}, which is already free");
                bm[i / 8] &= !(1 << (i % 8));
                self.bm_dirty.insert(ch);
                self.ci_add_free(ch, 1);
            }
            self.freed += n;
        }
        for ch in std::mem::take(&mut self.bm_dirty) {
            let (c, o) = self.ci(ch);
            let old = r64(&self.cib[c], o + 0x18);
            let new = if self.ci_free(ch) as u64 == self.ci_blocks(ch) {
                0
            } else {
                let a = self.alloc_ip()?;
                dev.stage(a, self.bm[&ch].clone())?;
                a
            };
            if old != 0 {
                self.free_ip(old)?;
            }
            w64(&mut self.cib[c], o, xid);
            w64(&mut self.cib[c], o + 0x18, new);
            self.cib_dirty[c] = true;
        }
        let addr_off = r32(&self.raw, 0x50) as usize;
        for c in 0..self.cib.len() {
            if !self.cib_dirty[c] {
                continue;
            }
            let a = self.alloc_ip()?;
            let mut b = self.cib[c].clone();
            seal(&mut b, a, xid, OBJ_PHYSICAL | OBJECT_TYPE_SPACEMAN_CIB, 0);
            dev.stage(a, b.clone())?;
            self.free_ip(self.cib_addr[c])?;
            self.cib_addr[c] = a;
            self.cib[c] = b;
            self.cib_dirty[c] = false;
            w64(&mut self.raw, addr_off + 8 * c, a);
        }
        for i in std::mem::take(&mut self.ip_pending) {
            let i = i as usize;
            ensure!(self.ipbm[i / 8] >> (i % 8) & 1 != 0, "internal: freeing IP block {}, which is already free", self.ip_base + i as u64);
            self.ipbm[i / 8] &= !(1 << (i % 8));
            self.ip_dirty[i / (8 * self.bs as usize)] = true;
        }
        let (xo, bo, fo) = (r32(&self.raw, 0x144) as usize, r32(&self.raw, 0x148) as usize, r32(&self.raw, 0x14C) as usize);
        for i in 0..self.ip_bm_size {
            if !self.ip_dirty[i] {
                continue;
            }
            let head = r16(&self.raw, 0x140);
            ensure!(head != IP_INVALID && (head as usize) < self.ip_bm_ring, "no free block in the internal-pool bitmap ring");
            let next = r16(&self.raw, fo + 2 * head as usize);
            w16(&mut self.raw, 0x140, next);
            if next == IP_INVALID {
                w16(&mut self.raw, 0x142, IP_INVALID);
            }
            w16(&mut self.raw, fo + 2 * head as usize, IP_INVALID);
            let bsz = self.bs as usize;
            dev.stage(self.ip_bm_base + head as u64, self.ipbm[i * bsz..(i + 1) * bsz].to_vec())?;
            let old = r16(&self.raw, bo + 2 * i);
            let tail = r16(&self.raw, 0x142);
            if tail == IP_INVALID {
                w16(&mut self.raw, 0x140, old);
            } else {
                w16(&mut self.raw, fo + 2 * tail as usize, old);
            }
            w16(&mut self.raw, fo + 2 * old as usize, IP_INVALID);
            w16(&mut self.raw, 0x142, old);
            w16(&mut self.raw, bo + 2 * i, head);
            w64(&mut self.raw, xo + 8 * i, xid);
            self.ip_dirty[i] = false;
        }
        Ok(())
    }

    /// Bitmap self-check used by tests: free counts match the bitmaps.
    pub fn verify(&mut self, dev: &Dev) -> Result<()> {
        let mut total = 0u64;
        for ch in 0..self.chunks {
            self.load_bm(dev, ch).with_context(|| format!("chunk {ch}"))?;
            total += self.ci_free(ch) as u64;
        }
        ensure!(total == self.free_count(), "free counts: chunks {total}, space manager {}", self.free_count());
        Ok(())
    }
}
