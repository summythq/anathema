//! Copy-on-write B-trees (Apple File System Reference, "B-Trees").
//!
//! A tree is opened from its root; nodes are read on demand and kept as decoded records once touched. Edits work on
//! the decoded records only (nodes may grow beyond a block in memory); `commit` re-encodes every touched node into a
//! newly allocated block, splitting nodes that no longer fit, and frees the old copies. Untouched subtrees keep their
//! blocks. Separator keys of index nodes are kept equal to the first key of their child at all times.

use super::obj::{cksum_ok, seal};
use anyhow::{bail, ensure, Context, Result};
use std::cmp::Ordering;
use std::collections::HashMap;

pub type KeyCmp = fn(&[u8], &[u8]) -> Ordering;

pub const BTREE_EPHEMERAL: u32 = 0x8;
pub const BTREE_PHYSICAL: u32 = 0x10;
pub const BTREE_KV_NONALIGNED: u32 = 0x40;
pub const BTREE_HASHED: u32 = 0x80;
pub const BTREE_NOHEADER: u32 = 0x100;
const BTNODE_ROOT: u16 = 1;
const BTNODE_LEAF: u16 = 2;
const BTNODE_FIXED: u16 = 4;
const BTNODE_HASHED: u16 = 8;
const BTNODE_NOHEADER: u16 = 0x10;
pub const OBJ_PHYSICAL: u32 = 0x4000_0000;
pub const OBJ_EPHEMERAL: u32 = 0x8000_0000;
pub const OBJECT_TYPE_BTREE: u32 = 2;
pub const OBJECT_TYPE_BTREE_NODE: u32 = 3;
const HDR: usize = 56;
const INFO: usize = 40;
const OFF_INVALID: u16 = 0xFFFF;

/// `btree_info_t` of the root.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Info {
    pub flags: u32,
    pub node_size: u32,
    pub key_size: u32,
    pub val_size: u32,
    pub longest_key: u32,
    pub longest_val: u32,
    pub key_count: u64,
    pub node_count: u64,
}

impl Info {
    fn parse(b: &[u8]) -> Info {
        let i = b.len() - INFO;
        let r32 = |o| u32::from_le_bytes(b[i + o..i + o + 4].try_into().unwrap());
        let r64 = |o| u64::from_le_bytes(b[i + o..i + o + 8].try_into().unwrap());
        Info { flags: r32(0), node_size: r32(4), key_size: r32(8), val_size: r32(12), longest_key: r32(16), longest_val: r32(20), key_count: r64(24), node_count: r64(32) }
    }
    fn aligned(&self) -> bool {
        self.flags & BTREE_KV_NONALIGNED == 0
    }
    /// Leaf and index nodes of a tree with fixed key and value sizes use `kvoff_t`; index nodes need only fixed keys
    /// (their values are child object ids).
    fn fixed(&self, leaf: bool) -> bool {
        self.key_size != 0 && (!leaf || self.val_size != 0)
    }
    fn vsize(&self, leaf: bool) -> usize {
        if leaf { self.val_size as usize } else { 8 }
    }
    /// Table-of-contents bytes. Fixed-size nodes preallocate room for every entry that can fit (as Apple's nodes
    /// do: 448 bytes for 16/16 leaves, 576 for 16/8 index nodes); variable nodes round up to 8 entries.
    fn toc_len(&self, leaf: bool, n: usize) -> usize {
        if self.fixed(leaf) {
            4 * ((self.node_size as usize - HDR) / (self.key_size as usize + self.vsize(leaf) + 4))
        } else {
            8 * n.max(1).div_ceil(8) * 8
        }
    }
    fn slot(&self, n: usize) -> usize {
        if self.aligned() { n.div_ceil(8) * 8 } else { n }
    }
    /// Bytes a node with these records needs.
    pub fn node_bytes(&self, leaf: bool, root: bool, recs: &[(&[u8], usize)]) -> usize {
        let kv: usize = recs.iter().map(|(k, v)| self.slot(k.len()) + self.slot(*v)).sum();
        HDR + self.toc_len(leaf, recs.len()) + kv + if root { INFO } else { 0 }
    }
}

/// A decoded node.
pub struct Raw {
    pub flags: u16,
    pub level: u16,
    pub oid: u64,
    pub xid: u64,
    pub otype: u32,
    pub subtype: u32,
    pub recs: Vec<(Vec<u8>, Vec<u8>)>,
    pub info: Option<Info>,
}

/// Decode a node; `info` is the tree's (from its root) unless the node is the root itself.
pub fn decode(b: &[u8], info: Option<&Info>) -> Result<Raw> {
    ensure!(b.len() >= HDR + INFO, "short B-tree node");
    let flags = u16::from_le_bytes([b[32], b[33]]);
    ensure!(flags & (BTNODE_NOHEADER | BTNODE_HASHED) == 0, "hashed or headerless B-tree nodes are not supported");
    ensure!(cksum_ok(b), "B-tree node has a bad checksum");
    let r16 = |o: usize| u16::from_le_bytes([b[o], b[o + 1]]) as usize;
    let root = flags & BTNODE_ROOT != 0;
    let leaf = flags & BTNODE_LEAF != 0;
    let own = root.then(|| Info::parse(b));
    let info = own.as_ref().or(info).context("internal: non-root node decoded without tree info")?;
    let n = u32::from_le_bytes(b[36..40].try_into()?) as usize;
    let toc = HDR + r16(40);
    let kstart = toc + r16(42);
    let vend = b.len() - if root { INFO } else { 0 };
    let fixed = flags & BTNODE_FIXED != 0;
    ensure!(fixed == info.fixed(leaf), "B-tree node fixed-size flag disagrees with the tree");
    let mut recs = Vec::with_capacity(n);
    for i in 0..n {
        let (ko, kl, vo, vl) = if fixed {
            let p = toc + 4 * i;
            (r16(p), info.key_size as usize, r16(p + 2), info.vsize(leaf))
        } else {
            let p = toc + 8 * i;
            (r16(p), r16(p + 2), r16(p + 4), r16(p + 6))
        };
        ensure!(toc + 8 * (i + 1) <= kstart || fixed, "B-tree table of contents overflows");
        if vo == OFF_INVALID as usize {
            bail!("B-tree node has a ghost record (not supported for editing)");
        }
        let k = kstart + ko;
        ensure!(k + kl <= vend && vo <= vend - kstart && vo >= vl, "B-tree record outside its node");
        let v = vend - vo;
        recs.push((b[k..k + kl].to_vec(), b[v..v + vl].to_vec()));
    }
    Ok(Raw {
        flags,
        level: u16::from_le_bytes([b[34], b[35]]),
        oid: u64::from_le_bytes(b[8..16].try_into()?),
        xid: u64::from_le_bytes(b[16..24].try_into()?),
        otype: u32::from_le_bytes(b[24..28].try_into()?),
        subtype: u32::from_le_bytes(b[28..32].try_into()?),
        recs,
        info: own,
    })
}

/// Encode a node into a fresh, sealed block. Free space is one contiguous gap, the free lists are empty.
#[allow(clippy::too_many_arguments)]
pub fn encode(info: &Info, level: u16, root: Option<&Info>, recs: &[(&[u8], &[u8])], oid: u64, xid: u64, otype: u32, subtype: u32) -> Result<Vec<u8>> {
    let ns = info.node_size as usize;
    let leaf = level == 0;
    let fixed = info.fixed(leaf);
    let toc_len = info.toc_len(leaf, recs.len());
    let mut b = vec![0u8; ns];
    let p16 = |b: &mut [u8], o: usize, v: usize| b[o..o + 2].copy_from_slice(&(v as u16).to_le_bytes());
    let flags = if root.is_some() { BTNODE_ROOT } else { 0 } | if leaf { BTNODE_LEAF } else { 0 } | if fixed { BTNODE_FIXED } else { 0 };
    p16(&mut b, 32, flags as usize);
    p16(&mut b, 34, level as usize);
    b[36..40].copy_from_slice(&(recs.len() as u32).to_le_bytes());
    let kstart = HDR + toc_len;
    let vend = ns - if root.is_some() { INFO } else { 0 };
    ensure!(kstart <= vend, "internal: table of contents does not fit");
    let (mut kp, mut vp) = (0usize, 0usize);
    for (i, (k, v)) in recs.iter().enumerate() {
        if fixed {
            ensure!(k.len() == info.key_size as usize && v.len() == info.vsize(leaf), "internal: record size does not match the fixed-size tree");
            ensure!(i < toc_len / 4, "internal: too many records for a fixed-size node");
        }
        let (ks, vs) = (info.slot(k.len()), info.slot(v.len()));
        ensure!(kstart + kp + ks + vp + vs <= vend, "internal: node overflow ({} records)", recs.len());
        b[kstart + kp..kstart + kp + k.len()].copy_from_slice(k);
        vp += vs;
        b[vend - vp..vend - vp + v.len()].copy_from_slice(v);
        if fixed {
            p16(&mut b, HDR + 4 * i, kp);
            p16(&mut b, HDR + 4 * i + 2, vp);
        } else {
            p16(&mut b, HDR + 8 * i, kp);
            p16(&mut b, HDR + 8 * i + 2, k.len());
            p16(&mut b, HDR + 8 * i + 4, vp);
            p16(&mut b, HDR + 8 * i + 6, v.len());
        }
        kp += ks;
    }
    p16(&mut b, 40, 0);
    p16(&mut b, 42, toc_len);
    p16(&mut b, 44, kp);
    p16(&mut b, 46, vend - kstart - kp - vp);
    p16(&mut b, 48, OFF_INVALID as usize);
    p16(&mut b, 50, 0);
    p16(&mut b, 52, OFF_INVALID as usize);
    p16(&mut b, 54, 0);
    if let Some(r) = root {
        let i = ns - INFO;
        for (o, v) in [(0, r.flags), (4, r.node_size), (8, r.key_size), (12, r.val_size), (16, r.longest_key), (20, r.longest_val)] {
            b[i + o..i + o + 4].copy_from_slice(&v.to_le_bytes());
        }
        b[i + 24..i + 32].copy_from_slice(&r.key_count.to_le_bytes());
        b[i + 32..i + 40].copy_from_slice(&r.node_count.to_le_bytes());
    }
    seal(&mut b, oid, xid, otype, subtype);
    Ok(b)
}

/// Reads nodes of one tree: by block (physical trees) or through an object map (virtual trees).
pub trait Src {
    /// The node's block contents and, for virtual nodes, the (xid, block) of the object-map entry used.
    fn node(&mut self, id: u64) -> Result<(Vec<u8>, Option<(u64, u64)>)>;
}

/// What a commit needs from the transaction.
pub trait Store {
    fn alloc(&mut self) -> Result<u64>;
    fn free(&mut self, b: u64) -> Result<()>;
    fn stage(&mut self, b: u64, data: Vec<u8>) -> Result<()>;
    fn new_oid(&mut self) -> u64;
    fn xid(&self) -> u64;
}

/// Changes a virtual tree's commit makes to its object map.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OmapEdit {
    Map { oid: u64, paddr: u64 },
    Unmap { oid: u64, xid: u64 },
}

enum Kid {
    Disk(u64),
    Mem(Box<Node>),
}

struct Node {
    level: u16,
    keys: Vec<Vec<u8>>,
    vals: Vec<Vec<u8>>,
    kids: Vec<Kid>,
    id: Option<u64>,
    dirty: bool,
}

impl Node {
    fn len(&self) -> usize {
        self.keys.len()
    }
    fn leaf(&self) -> bool {
        self.level == 0
    }
}

pub struct Tree {
    pub info: Info,
    pub virt: bool,
    pub subtype: u32,
    pub root_id: u64,
    pub cmp: KeyCmp,
    root: Box<Node>,
    vmeta: HashMap<u64, (u64, u64)>,
    removed: Vec<u64>,
    node_delta: i64,
    key_delta: i64,
    pub nodes_written: usize,
}

struct Cx<'a> {
    src: &'a mut dyn Src,
    info: &'a Info,
    subtype: u32,
    vmeta: &'a mut HashMap<u64, (u64, u64)>,
    cmp: KeyCmp,
}

fn load(cx: &mut Cx, id: u64) -> Result<Node> {
    let (blk, meta) = cx.src.node(id)?;
    let raw = decode(&blk, Some(cx.info)).with_context(|| format!("B-tree node {id}"))?;
    ensure!(raw.oid == id, "B-tree node {id} carries object id {}", raw.oid);
    ensure!(raw.subtype == cx.subtype, "B-tree node {id} has subtype {:#x}, expected {:#x}", raw.subtype, cx.subtype);
    ensure!(raw.flags & BTNODE_ROOT == 0, "B-tree node {id} is marked as a root");
    ensure!(raw.otype & 0xFFFF == OBJECT_TYPE_BTREE_NODE, "B-tree node {id} has type {:#x}", raw.otype);
    if let Some(m) = meta {
        cx.vmeta.insert(id, m);
    }
    Ok(node_from(raw, Some(id)))
}

fn node_from(raw: Raw, id: Option<u64>) -> Node {
    let leaf = raw.level == 0;
    let (mut keys, mut vals, mut kids) = (vec![], vec![], vec![]);
    for (k, v) in raw.recs {
        keys.push(k);
        if leaf {
            vals.push(v);
        } else {
            kids.push(Kid::Disk(u64::from_le_bytes(v[..8].try_into().unwrap())));
        }
    }
    Node { level: raw.level, keys, vals, kids, id, dirty: false }
}

fn kid<'n>(cx: &mut Cx, n: &'n mut Node, i: usize) -> Result<&'n mut Node> {
    if let Kid::Disk(id) = n.kids[i] {
        let child = load(cx, id)?;
        ensure!(child.level + 1 == n.level, "B-tree node {id} has level {} under a level-{} node", child.level, n.level);
        n.kids[i] = Kid::Mem(Box::new(child));
    }
    match &mut n.kids[i] {
        Kid::Mem(m) => Ok(m),
        Kid::Disk(_) => unreachable!(),
    }
}

/// Last child whose separator is <= k (the first child when k is smaller than all).
fn child_index(n: &Node, k: &[u8], cmp: KeyCmp) -> usize {
    n.keys.partition_point(|x| cmp(x, k) != Ordering::Greater).saturating_sub(1)
}

fn find_le(cx: &mut Cx, n: &mut Node, k: &[u8]) -> Result<Option<(Vec<u8>, Vec<u8>)>> {
    if n.leaf() {
        let p = n.keys.partition_point(|x| (cx.cmp)(x, k) != Ordering::Greater);
        return Ok((p > 0).then(|| (n.keys[p - 1].clone(), n.vals[p - 1].clone())));
    }
    let i = child_index(n, k, cx.cmp);
    for j in (0..=i).rev() {
        let c = kid(cx, n, j)?;
        if let Some(r) = find_le(cx, c, k)? {
            return Ok(Some(r));
        }
    }
    Ok(None)
}

fn scan(cx: &mut Cx, n: &mut Node, lo: Option<&[u8]>, f: &mut dyn FnMut(&[u8], &[u8]) -> Result<bool>) -> Result<bool> {
    if n.leaf() {
        let p = lo.map_or(0, |lo| n.keys.partition_point(|x| (cx.cmp)(x, lo) == Ordering::Less));
        for i in p..n.len() {
            if !f(&n.keys[i], &n.vals[i])? {
                return Ok(false);
            }
        }
        return Ok(true);
    }
    let start = lo.map_or(0, |lo| child_index(n, lo, cx.cmp));
    for i in start..n.kids.len() {
        let c = kid(cx, n, i)?;
        if !scan(cx, c, lo, f)? {
            return Ok(false);
        }
    }
    Ok(true)
}

fn insert(cx: &mut Cx, n: &mut Node, k: &[u8], v: Vec<u8>) -> Result<Option<Vec<u8>>> {
    n.dirty = true;
    if n.leaf() {
        return Ok(match n.keys.binary_search_by(|x| (cx.cmp)(x, k)) {
            Ok(i) => Some(std::mem::replace(&mut n.vals[i], v)),
            Err(i) => {
                n.keys.insert(i, k.to_vec());
                n.vals.insert(i, v);
                None
            }
        });
    }
    ensure!(!n.kids.is_empty(), "internal: empty index node");
    let i = child_index(n, k, cx.cmp);
    let c = kid(cx, n, i)?;
    let old = insert(cx, c, k, v)?;
    let first = c.keys[0].clone();
    n.keys[i] = first;
    Ok(old)
}

fn remove(cx: &mut Cx, n: &mut Node, k: &[u8], removed: &mut Vec<u64>, nodes_gone: &mut i64) -> Result<Option<Vec<u8>>> {
    if n.leaf() {
        return Ok(match n.keys.binary_search_by(|x| (cx.cmp)(x, k)) {
            Ok(i) => {
                n.dirty = true;
                n.keys.remove(i);
                Some(n.vals.remove(i))
            }
            Err(_) => None,
        });
    }
    if n.keys.is_empty() || (cx.cmp)(k, &n.keys[0]) == Ordering::Less {
        return Ok(None);
    }
    let i = child_index(n, k, cx.cmp);
    let c = kid(cx, n, i)?;
    let Some(old) = remove(cx, c, k, removed, nodes_gone)? else { return Ok(None) };
    let (empty, cid, first) = (c.len() == 0, c.id, c.keys.first().cloned());
    n.dirty = true;
    if empty {
        if let Some(id) = cid {
            removed.push(id);
        }
        *nodes_gone += 1;
        n.kids.remove(i);
        n.keys.remove(i);
    } else {
        n.keys[i] = first.unwrap();
    }
    Ok(Some(old))
}

impl Tree {
    /// Open a tree whose root is `root_id` (a block, or a virtual oid resolved by `src`).
    pub fn open(src: &mut dyn Src, root_id: u64, virt: bool, subtype: u32, cmp: KeyCmp) -> Result<Tree> {
        let (blk, meta) = src.node(root_id)?;
        let raw = decode(&blk, None).with_context(|| format!("B-tree root {root_id}"))?;
        ensure!(raw.flags & BTNODE_ROOT != 0, "B-tree root {root_id} is not marked as a root");
        ensure!(raw.oid == root_id, "B-tree root {root_id} carries object id {}", raw.oid);
        ensure!(raw.otype & 0xFFFF == OBJECT_TYPE_BTREE, "B-tree root {root_id} has type {:#x}", raw.otype);
        ensure!(raw.subtype == subtype, "B-tree root {root_id} has subtype {:#x}, expected {:#x}", raw.subtype, subtype);
        let info = raw.info.unwrap();
        ensure!(info.node_size as usize == blk.len(), "B-tree node size {} differs from the block size", info.node_size);
        ensure!(info.flags & (BTREE_HASHED | BTREE_NOHEADER | BTREE_EPHEMERAL) == 0, "B-tree flags {:#x} are not supported for editing", info.flags);
        ensure!((info.flags & BTREE_PHYSICAL != 0) == !virt, "B-tree {root_id}: physical flag does not match its use");
        let mut vmeta = HashMap::new();
        if let Some(m) = meta {
            vmeta.insert(root_id, m);
        }
        let root = Box::new(node_from(raw, Some(root_id)));
        Ok(Tree { info, virt, subtype, root_id, cmp, root, vmeta, removed: vec![], node_delta: 0, key_delta: 0, nodes_written: 0 })
    }

    fn cx<'a>(&'a mut self, src: &'a mut dyn Src) -> (Cx<'a>, &'a mut Node, &'a mut Vec<u64>, &'a mut i64, &'a mut i64) {
        (Cx { src, info: &self.info, subtype: self.subtype, vmeta: &mut self.vmeta, cmp: self.cmp }, &mut self.root, &mut self.removed, &mut self.node_delta, &mut self.key_delta)
    }

    pub fn dirty(&self) -> bool {
        self.root.dirty
    }

    pub fn get(&mut self, src: &mut dyn Src, k: &[u8]) -> Result<Option<Vec<u8>>> {
        let cmp = self.cmp;
        Ok(self.find_le(src, k)?.filter(|(x, _)| cmp(x, k) == Ordering::Equal).map(|(_, v)| v))
    }

    /// The record with the greatest key <= k.
    pub fn find_le(&mut self, src: &mut dyn Src, k: &[u8]) -> Result<Option<(Vec<u8>, Vec<u8>)>> {
        let (mut cx, root, ..) = self.cx(src);
        find_le(&mut cx, root, k)
    }

    /// Visit records with key >= lo in order until `f` returns false.
    pub fn scan(&mut self, src: &mut dyn Src, lo: Option<&[u8]>, f: &mut dyn FnMut(&[u8], &[u8]) -> Result<bool>) -> Result<()> {
        let (mut cx, root, ..) = self.cx(src);
        scan(&mut cx, root, lo, f)?;
        Ok(())
    }

    /// Insert or replace; returns the previous value.
    pub fn insert(&mut self, src: &mut dyn Src, k: &[u8], v: Vec<u8>) -> Result<Option<Vec<u8>>> {
        if self.info.key_size != 0 {
            ensure!(k.len() == self.info.key_size as usize, "internal: key size {} in a fixed-size tree", k.len());
        }
        if self.info.val_size != 0 {
            ensure!(v.len() == self.info.val_size as usize, "internal: value size {} in a fixed-size tree", v.len());
        }
        let (kl, vl) = (k.len() as u32, v.len() as u32);
        let (mut cx, root, _, _, keys) = self.cx(src);
        let old = insert(&mut cx, root, k, v)?;
        if old.is_none() {
            *keys += 1;
        }
        self.info.longest_key = self.info.longest_key.max(kl);
        self.info.longest_val = self.info.longest_val.max(vl);
        Ok(old)
    }

    pub fn remove(&mut self, src: &mut dyn Src, k: &[u8]) -> Result<Option<Vec<u8>>> {
        let (mut cx, root, removed, nodes, keys) = self.cx(src);
        let mut gone = 0;
        let old = remove(&mut cx, root, k, removed, &mut gone)?;
        *nodes -= gone;
        if old.is_some() {
            *keys -= 1;
        }
        if !root.leaf() && root.kids.is_empty() {
            root.level = 0;
            root.keys.clear();
            root.vals.clear();
        }
        Ok(old)
    }

    pub fn key_count(&self) -> u64 {
        (self.info.key_count as i64 + self.key_delta) as u64
    }

    /// Write every touched node to a new block (splitting what no longer fits) and free the replaced blocks.
    /// Returns the object-map changes of a virtual tree.
    pub fn commit(&mut self, st: &mut dyn Store) -> Result<Vec<OmapEdit>> {
        let mut edits = vec![];
        if !self.root.dirty {
            ensure!(self.removed.is_empty(), "internal: removed nodes in an untouched tree");
            return Ok(edits);
        }
        for id in std::mem::take(&mut self.removed) {
            self.release(st, id, &mut edits)?;
        }
        let mut root = std::mem::replace(&mut self.root, Box::new(Node { level: 0, keys: vec![], vals: vec![], kids: vec![], id: None, dirty: false }));
        // children first; the root keeps its records in memory until it fits
        let mut recs: Vec<(Vec<u8>, Vec<u8>)> = if root.leaf() {
            root.keys.drain(..).zip(root.vals.drain(..)).collect()
        } else {
            let mut out = vec![];
            for (k, c) in root.keys.drain(..).zip(root.kids.drain(..)) {
                out.extend(self.flush(st, k, c, &mut edits)?.into_iter().map(|(k, id)| (k, id.to_le_bytes().to_vec())));
            }
            out
        };
        let mut level = root.level;
        loop {
            let sizes: Vec<(&[u8], usize)> = recs.iter().map(|(k, v)| (k.as_slice(), v.len())).collect();
            if self.info.node_bytes(level == 0, true, &sizes) <= self.info.node_size as usize {
                break;
            }
            // the root's records move into new children; the root (and its oid) stays on top
            let groups = self.split(level == 0, false, &recs)?;
            let mut up = vec![];
            for g in groups {
                let part: Vec<(Vec<u8>, Vec<u8>)> = recs.drain(..g).collect();
                let first = part[0].0.clone();
                let id = self.write(st, level, false, None, &part, &mut edits)?;
                self.node_delta += 1;
                up.push((first, id.to_le_bytes().to_vec()));
            }
            recs = up;
            level += 1;
        }
        let old = self.root_id;
        self.info.key_count = self.key_count();
        self.info.node_count = (self.info.node_count as i64 + self.node_delta) as u64;
        self.key_delta = 0;
        self.node_delta = 0;
        let keep = self.virt.then_some(old);
        let new = self.write(st, level, true, keep, &recs, &mut edits)?;
        self.release(st, old, &mut edits)?;
        self.root_id = new;
        Ok(edits)
    }

    /// Free an old node copy (and drop its object-map entry).
    fn release(&mut self, st: &mut dyn Store, id: u64, edits: &mut Vec<OmapEdit>) -> Result<()> {
        if self.virt {
            let (xid, paddr) = self.vmeta.remove(&id).with_context(|| format!("internal: no object-map entry recorded for node {id}"))?;
            st.free(paddr)?;
            edits.push(OmapEdit::Unmap { oid: id, xid });
        } else {
            st.free(id)?;
        }
        Ok(())
    }

    fn write(&mut self, st: &mut dyn Store, level: u16, root: bool, keep_oid: Option<u64>, recs: &[(Vec<u8>, Vec<u8>)], edits: &mut Vec<OmapEdit>) -> Result<u64> {
        let blk = st.alloc()?;
        let id = if self.virt { keep_oid.unwrap_or_else(|| st.new_oid()) } else { blk };
        let storage = if self.virt { 0 } else { OBJ_PHYSICAL };
        let ty = storage | if root { OBJECT_TYPE_BTREE } else { OBJECT_TYPE_BTREE_NODE };
        let refs: Vec<(&[u8], &[u8])> = recs.iter().map(|(k, v)| (k.as_slice(), v.as_slice())).collect();
        let info = self.info;
        let data = encode(&self.info, level, root.then_some(&info), &refs, id, st.xid(), ty, self.subtype)?;
        st.stage(blk, data)?;
        if self.virt {
            edits.push(OmapEdit::Map { oid: id, paddr: blk });
        }
        self.nodes_written += 1;
        Ok(id)
    }

    /// Group boundaries (record counts) so that every group fits a node; groups are balanced by bytes.
    fn split(&self, leaf: bool, root: bool, recs: &[(Vec<u8>, Vec<u8>)]) -> Result<Vec<usize>> {
        let cost: Vec<usize> = recs.iter().map(|(k, v)| self.info.slot(k.len()) + self.info.slot(v.len()) + if self.info.fixed(leaf) { 0 } else { 8 }).collect();
        let total: usize = cost.iter().sum();
        let toc = if self.info.fixed(leaf) { self.info.toc_len(leaf, 0) } else { 64 };
        let room = self.info.node_size as usize - HDR - toc - if root { INFO } else { 0 };
        let pieces = total.div_ceil(room).max(1);
        let target = total.div_ceil(pieces);
        let mut out = vec![];
        let (mut start, mut acc) = (0usize, 0usize);
        for i in 0..recs.len() {
            let next: Vec<(&[u8], usize)> = recs[start..=i].iter().map(|(k, v)| (k.as_slice(), v.len())).collect();
            let fits = self.info.node_bytes(leaf, root, &next) <= self.info.node_size as usize;
            if i > start && (!fits || acc + cost[i] > target) {
                out.push(i - start);
                start = i;
                acc = 0;
            }
            let one: Vec<(&[u8], usize)> = vec![(recs[i].0.as_slice(), recs[i].1.len())];
            ensure!(self.info.node_bytes(leaf, root, &one) <= self.info.node_size as usize, "a record of {} + {} bytes does not fit a node", recs[i].0.len(), recs[i].1.len());
            acc += cost[i];
        }
        if start < recs.len() {
            out.push(recs.len() - start);
        }
        Ok(out)
    }

    /// Write a non-root subtree; returns the (first key, id) of the node(s) that replace it.
    fn flush(&mut self, st: &mut dyn Store, key: Vec<u8>, kid: Kid, edits: &mut Vec<OmapEdit>) -> Result<Vec<(Vec<u8>, u64)>> {
        let mut n = match kid {
            Kid::Disk(id) => return Ok(vec![(key, id)]),
            Kid::Mem(n) if !n.dirty => return Ok(vec![(key, n.id.context("internal: clean node without id")?)]),
            Kid::Mem(n) => n,
        };
        let mut recs: Vec<(Vec<u8>, Vec<u8>)> = if n.leaf() {
            n.keys.drain(..).zip(n.vals.drain(..)).collect()
        } else {
            let mut out = vec![];
            for (k, c) in n.keys.drain(..).zip(n.kids.drain(..)) {
                out.extend(self.flush(st, k, c, edits)?.into_iter().map(|(k, id)| (k, id.to_le_bytes().to_vec())));
            }
            out
        };
        ensure!(!recs.is_empty(), "internal: empty non-root node at commit");
        let groups = self.split(n.leaf(), false, &recs)?;
        let mut out = vec![];
        for (j, g) in groups.into_iter().enumerate() {
            let part: Vec<(Vec<u8>, Vec<u8>)> = recs.drain(..g).collect();
            let keep = if j == 0 && self.virt { n.id } else { None };
            let id = self.write(st, n.level, false, keep, &part, edits)?;
            out.push((part[0].0.clone(), id));
        }
        self.node_delta += out.len() as i64;
        if let Some(old) = n.id {
            self.node_delta -= 1;
            self.release(st, old, edits)?;
        }
        Ok(out)
    }
}

/// Every record of a tree in key order (tests and checks).
pub fn all_records(t: &mut Tree, src: &mut dyn Src) -> Result<Vec<(Vec<u8>, Vec<u8>)>> {
    let mut out = vec![];
    t.scan(src, None, &mut |k, v| {
        out.push((k.to_vec(), v.to_vec()));
        Ok(true)
    })?;
    Ok(out)
}
