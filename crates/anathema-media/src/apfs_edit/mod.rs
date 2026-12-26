//! Offline editor for existing APFS containers (`anathema-media apfs-edit`): small changes to one unencrypted,
//! unsealed volume without snapshots, written as one copy-on-write transaction.
//!
//! The transaction follows Apple's File System Reference: changed B-tree nodes go to newly allocated blocks up to the
//! roots, the volume's object map gets entries for the new transaction id (the old ones are dropped, as in Apple's
//! containers without snapshots), the volume superblock and both object maps are copied, the space manager's chunk
//! bitmaps, CIBs and internal-pool bitmap are copied, and a new checkpoint (ephemeral objects, checkpoint map,
//! container superblock with xid + 1) is written behind the latest one. Nothing the latest checkpoint uses is
//! overwritten, and the new superblock is written last (after a flush), so an interrupted edit leaves the container
//! at its previous state. Freed blocks are released in the new checkpoint's bitmaps directly instead of through the
//! free queues, which are carried over unchanged.
//!
//! File data is streamed to free blocks while the operations run; [`transaction`] rehearses them first, so that
//! anything refused (and a lack of space) is reported before the first write.

pub mod btree;
pub mod cli;
pub mod ckpt;
pub mod dev;
pub mod fs;
pub mod obj;
pub mod spaceman;

use btree::{OmapEdit, Src, Store, Tree, OBJ_PHYSICAL};
use ckpt::Ckpt;
use dev::{Dev, Fault};
use obj::*;
use spaceman::Spaceman;
use anyhow::{bail, ensure, Context, Result};
use std::cmp::Ordering;
use std::collections::HashMap;
use std::path::Path;

/// Most file data the editor holds in memory at once, whatever the size of the files.
pub const DATA_IN_FLIGHT_MAX: usize = 64 << 20;
/// The one buffer file data passes through.
const DATA_CHUNK: usize = 8 << 20;
const _: () = assert!(DATA_CHUNK <= DATA_IN_FLIGHT_MAX);

const NX_INCOMPAT_VERSION2: u64 = 2;
const OMAP_MANUALLY_MANAGED: u32 = 1;
const OMAP_VAL_DELETED: u32 = 1;
const OMAP_VAL_ENCRYPTED: u32 = 4;
const OMAP_VAL_NOHEADER: u32 = 8;
const APFS_FS_UNENCRYPTED: u64 = 1;
const APFS_INCOMPAT_CASE_INSENSITIVE: u64 = 1;
const APFS_INCOMPAT_NORMALIZATION_INSENSITIVE: u64 = 8;
const MODIFIED_BY: &[u8] = b"anathema-media apfs-edit";

/// Volume roles by name (Apple File System Reference, "Volume Roles").
pub const ROLES: &[(&str, u16)] = &[
    ("none", 0),
    ("system", 1),
    ("user", 2),
    ("recovery", 4),
    ("vm", 8),
    ("preboot", 0x10),
    ("installer", 0x20),
    ("data", 1 << 6),
    ("baseband", 2 << 6),
    ("update", 3 << 6),
    ("xart", 4 << 6),
    ("hardware", 5 << 6),
    ("backup", 6 << 6),
    ("enterprise", 9 << 6),
    ("prelogin", 11 << 6),
];

pub fn role_name(r: u16) -> String {
    ROLES.iter().find(|x| x.1 == r).map(|x| x.0.to_string()).unwrap_or_else(|| format!("{r:#x}"))
}

fn omap_key(oid: u64, xid: u64) -> Vec<u8> {
    let mut k = oid.to_le_bytes().to_vec();
    k.extend_from_slice(&xid.to_le_bytes());
    k
}

fn omap_val(bs: usize, paddr: u64) -> Vec<u8> {
    let mut v = vec![0u8; 16];
    w32(&mut v, 4, bs as u32);
    w64(&mut v, 8, paddr);
    v
}

pub fn cmp_omap(a: &[u8], b: &[u8]) -> Ordering {
    (r64(a, 0), r64(a, 8)).cmp(&(r64(b, 0), r64(b, 8)))
}

pub fn cmp_u64(a: &[u8], b: &[u8]) -> Ordering {
    r64(a, 0).cmp(&r64(b, 0))
}

struct Phys<'a>(&'a Dev);
impl Src for Phys<'_> {
    fn node(&mut self, id: u64) -> Result<(Vec<u8>, Option<(u64, u64)>)> {
        Ok((self.0.read(id)?, None))
    }
}

/// Resolves virtual oids through an object map, as of transaction `xid`.
struct Virt<'a> {
    dev: &'a Dev,
    omap: &'a mut Tree,
    xid: u64,
}
impl Src for Virt<'_> {
    fn node(&mut self, id: u64) -> Result<(Vec<u8>, Option<(u64, u64)>)> {
        let (k, v) = omap_lookup(self.dev, self.omap, id, self.xid)?.with_context(|| format!("virtual object {id} is not in the object map"))?;
        Ok((self.dev.read(r64(&v, 8))?, Some((r64(&k, 8), r64(&v, 8)))))
    }
}

fn omap_lookup(dev: &Dev, omap: &mut Tree, oid_: u64, xid_: u64) -> Result<Option<(Vec<u8>, Vec<u8>)>> {
    let Some((k, v)) = omap.find_le(&mut Phys(dev), &omap_key(oid_, xid_))? else { return Ok(None) };
    if r64(&k, 0) != oid_ {
        return Ok(None);
    }
    let f = r32(&v, 0);
    ensure!(f & OMAP_VAL_DELETED == 0, "object {oid_} is marked deleted in its object map");
    ensure!(f & (OMAP_VAL_ENCRYPTED | OMAP_VAL_NOHEADER) == 0, "object {oid_} is encrypted or headerless (not supported)");
    Ok(Some((k, v)))
}

/// Block accounting of one owner (a volume's `apfs_fs_alloc_count`).
#[derive(Default, Debug, Clone, Copy)]
pub struct Acct {
    pub alloc: u64,
    pub freed: u64,
    /// The file/xattr-stream data part of the above (apfs_total_blocks_alloced/freed count only data).
    pub data_alloc: u64,
    pub data_freed: u64,
}

struct Tx<'a> {
    dev: &'a mut Dev,
    sm: &'a mut Spaceman,
    xid: u64,
    next_oid: &'a mut u64,
    acct: Option<&'a mut Acct>,
}

impl Store for Tx<'_> {
    fn alloc(&mut self) -> Result<u64> {
        let b = self.sm.alloc(self.dev)?;
        if let Some(a) = self.acct.as_deref_mut() {
            a.alloc += 1;
        }
        Ok(b)
    }
    fn free(&mut self, b: u64) -> Result<()> {
        self.sm.free(b, 1)?;
        if let Some(a) = self.acct.as_deref_mut() {
            a.freed += 1;
        }
        Ok(())
    }
    fn stage(&mut self, b: u64, data: Vec<u8>) -> Result<()> {
        self.dev.stage(b, data)
    }
    fn new_oid(&mut self) -> u64 {
        *self.next_oid += 1;
        *self.next_oid - 1
    }
    fn xid(&self) -> u64 {
        self.xid
    }
}

#[derive(Debug, Clone)]
pub struct VolInfo {
    pub index: usize,
    pub oid: u64,
    pub name: String,
    pub role: u16,
    pub incompat: u64,
    pub fs_flags: u64,
    pub snapshots: u64,
    pub sealed: bool,
    /// Why the editor refuses this volume, if it does.
    pub refusal: Option<String>,
}

/// The volume being edited.
pub struct Vol {
    pub info: VolInfo,
    sb: Vec<u8>,
    sb_paddr: u64,
    sb_key_xid: u64,
    omap_phys: Vec<u8>,
    omap_paddr: u64,
    omap: Tree,
    pub fs: Tree,
    extref: Tree,
    pub case_insensitive: bool,
    pub hashed: bool,
    acct: Acct,
    /// The entries of the directories looked into so far, by name as the volume compares names.
    dirs: HashMap<u64, HashMap<Vec<u32>, Vec<fs::Entry>>>,
    pub counts: [i64; 4],
    next_obj: u64,
    snapmeta_nodes: u64,
    /// An inode with a document id was removed: the doc-id index may be stale.
    pub docid_dirty: bool,
    /// An inode with clone or purgeable state was changed: Apple's background fixups must run again.
    pub fixup_dirty: bool,
}

pub struct Editor {
    pub dev: Dev,
    pub ck: Ckpt,
    sm: Spaceman,
    pub xid: u64,
    next_oid: u64,
    comap_phys: Vec<u8>,
    comap_paddr: u64,
    comap: Tree,
    pub vols: Vec<VolInfo>,
    pub vol: Option<Vol>,
    pub now: u64,
    pub log: Vec<String>,
    committed: bool,
    /// An operation failed part way: its half-made changes must never be committed.
    failed: bool,
    /// Buffer for streamed file data.
    buf: Vec<u8>,
}

/// Run `ops` as one transaction on one volume. `ops` is called twice: first as a rehearsal on the read-only image,
/// which writes nothing and reads no file data, and only if every operation and the commit succeed there (so nothing
/// is refused and there is room for everything) a second time for real. It must do the same thing both times.
pub fn transaction(spec: &str, volume: &str, dry_run: bool, fault: Fault, ops: &mut dyn FnMut(&mut Editor) -> Result<()>) -> Result<(Report, Editor)> {
    let now = now_ns();
    let mut run = |write: bool| -> Result<(Report, Editor)> {
        let mut ed = Editor::open(spec, write)?;
        ed.now = now;
        if write {
            ed.dev.fault = fault;
        }
        ed.select(volume)?;
        ops(&mut ed)?;
        let r = ed.commit(!write, Fault::default())?;
        Ok((r, ed))
    };
    let rehearsal = run(false)?;
    if dry_run {
        return Ok(rehearsal);
    }
    drop(rehearsal);
    run(true)
}

/// Summary of a commit.
#[derive(Debug, Clone)]
pub struct Report {
    pub old_xid: u64,
    pub new_xid: u64,
    pub blocks_allocated: u64,
    pub blocks_freed: u64,
    pub staged_blocks: usize,
    pub written: bool,
}

pub fn now_ns() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(0)
}

impl Editor {
    /// Open the container in `spec` (`IMAGE`, `IMAGE@BYTES`, `IMAGE@pN`). Refuses containers this editor cannot
    /// change safely; `writable` false opens the image read-only (dry runs and inspection).
    pub fn open(spec: &str, writable: bool) -> Result<Editor> {
        let (path, base, len) = dev::locate(spec)?;
        Self::open_at(&path, base, len, writable)
    }

    pub fn open_at(path: &Path, base: u64, len: u64, writable: bool) -> Result<Editor> {
        let dev = Dev::open(path, base, len, writable)?;
        let ck = Ckpt::load(&dev)?;
        let sb = &ck.sb;
        let nx_blocks = r64(sb, 0x28);
        ensure!(nx_blocks <= dev.blocks(), "container claims {nx_blocks} blocks, the image holds {}", dev.blocks());
        let incompat = r64(sb, 0x40);
        ensure!(incompat == NX_INCOMPAT_VERSION2, "container incompatible features {incompat:#x} are not supported (only version 2, no Fusion)");
        ensure!(r64(sb, 0x38) == 0, "container has read-only compatible features {:#x}", r64(sb, 0x38));
        ensure!(r64(sb, 0x4E0) == 0, "container is shrinking (blocked-out range) - not supported");
        ensure!(r64(sb, 0x4E8) == 0, "container has an evict-mapping tree (shrink in progress) - not supported");
        let xid_ = r64(sb, 0x60);
        ensure!(xid_ == ck.xid + 1, "next transaction id {xid_} does not follow the checkpoint's {}", ck.xid);
        let sm_oid = r64(sb, 0x98);
        let sm = Spaceman::open(&dev, ck.obj(sm_oid)?.clone(), nx_blocks)?;
        let comap_paddr = r64(sb, 0xA0);
        let comap_phys = dev.read(comap_paddr)?;
        ensure!(cksum_ok(&comap_phys) && otype(&comap_phys) == OBJ_PHYSICAL | OBJECT_TYPE_OMAP, "container object map damaged");
        ensure!(r32(&comap_phys, 0x20) & !OMAP_MANUALLY_MANAGED == 0, "container object map flags {:#x}", r32(&comap_phys, 0x20));
        let comap = Tree::open(&mut Phys(&dev), r64(&comap_phys, 0x30), false, OBJECT_TYPE_OMAP, cmp_omap)?;
        let mut ed = Editor {
            next_oid: r64(sb, 0x58),
            dev,
            sm,
            xid: xid_,
            comap_phys,
            comap_paddr,
            comap,
            vols: vec![],
            vol: None,
            now: now_ns(),
            log: vec![],
            committed: false,
            failed: false,
            buf: vec![],
            ck,
        };
        ed.vols = ed.scan_volumes()?;
        Ok(ed)
    }

    /// Reasons that block any edit of this container (as opposed to one volume).
    pub fn container_refusal(&self) -> Option<String> {
        if !self.ck.skipped.is_empty() {
            return Some(format!("newer checkpoint(s) {:?} are damaged; the container was not cleanly unmounted", self.ck.skipped));
        }
        if !self.ck.block0_current {
            return Some(format!(
                "the container was not cleanly unmounted (block 0 holds transaction {}, the latest checkpoint is {}); boot it and shut it down cleanly first",
                self.ck.block0_xid, self.ck.xid
            ));
        }
        let rp = match self.ck.obj(r64(&self.ck.sb, 0xA8)) {
            Ok(r) => r,
            Err(e) => return Some(format!("{e}")),
        };
        if r32(rp, 0x44) != 0 || r64(rp, 0x30) != 0 || r64(rp, 0x38) != 0 {
            return Some("the reaper has pending work (a large deletion is in progress)".into());
        }
        None
    }

    fn vol_sb(&mut self, oid_: u64) -> Result<(Vec<u8>, u64, u64)> {
        let (k, v) = omap_lookup(&self.dev, &mut self.comap, oid_, self.ck.xid)?.with_context(|| format!("volume {oid_} is not in the container object map"))?;
        let paddr = r64(&v, 8);
        let b = self.dev.read(paddr)?;
        ensure!(cksum_ok(&b) && &b[32..36] == b"APSB" && oid(&b) == oid_ && otype(&b) == OBJECT_TYPE_FS, "volume superblock {oid_} damaged");
        Ok((b, paddr, r64(&k, 8)))
    }

    fn scan_volumes(&mut self) -> Result<Vec<VolInfo>> {
        let max = (r32(&self.ck.sb, 0xB4) as usize).min(100);
        let mut out = vec![];
        for i in 0..max {
            let oid_ = r64(&self.ck.sb, 0xB8 + 8 * i);
            if oid_ == 0 {
                continue;
            }
            let (b, ..) = self.vol_sb(oid_)?;
            let name = String::from_utf8_lossy(b[0x2C0..0x3C0].split(|&c| c == 0).next().unwrap_or(&[])).into_owned();
            let incompat = r64(&b, 0x38);
            let ro_compat = r64(&b, 0x30);
            let fs_flags = r64(&b, 0x108);
            let snapshots = r64(&b, 0xD8);
            let sealed = incompat & 0x20 != 0 || r64(&b, 0x400) != 0 || r64(&b, 0x408) != 0;
            let refusal = if fs_flags & APFS_FS_UNENCRYPTED == 0 {
                Some("the volume is encrypted".to_string())
            } else if ro_compat != 0 {
                Some(format!("the volume has read-only compatible features {ro_compat:#x} this editor does not know"))
            } else if sealed {
                Some("the volume is sealed (signed system volume)".into())
            } else if snapshots != 0 || r64(&b, 0x98) == 0 {
                Some(format!("the volume has {snapshots} snapshot(s)"))
            } else if incompat & !(APFS_INCOMPAT_CASE_INSENSITIVE | APFS_INCOMPAT_NORMALIZATION_INSENSITIVE) != 0 {
                Some(format!("the volume has incompatible features {incompat:#x} this editor does not handle"))
            } else if r64(&b, 0xA0) != 0 || r64(&b, 0xA8) != 0 || r64(&b, 0x3D0) != 0 {
                Some("the volume has a pending revert or encryption change".into())
            } else if r64(&b, 0x3C8) != 0 {
                Some("the volume is set to root from a snapshot".into())
            } else {
                None
            };
            out.push(VolInfo { index: i, oid: oid_, name, role: r16(&b, 0x3C4), incompat, fs_flags, snapshots, sealed, refusal });
        }
        Ok(out)
    }

    /// Test hook: allocate from here on, e.g. to make a transaction cross two chunk-info blocks.
    pub fn set_alloc_cursor(&mut self, block: u64) {
        self.sm.set_cursor(block);
    }

    pub fn free_blocks(&self) -> u64 {
        self.sm.free_count()
    }

    /// Pick the volume to edit by name (exact) or role name.
    pub fn select(&mut self, which: &str) -> Result<()> {
        if let Some(r) = self.container_refusal() {
            bail!("refusing to edit: {r}");
        }
        self.pick(which, true)
    }

    /// Pick a volume for reading only (no editability checks).
    pub fn select_read(&mut self, which: &str) -> Result<()> {
        self.pick(which, false)
    }

    fn pick(&mut self, which: &str, edit: bool) -> Result<()> {
        let hits: Vec<VolInfo> = match self.vols.iter().filter(|v| v.name == which).cloned().collect::<Vec<_>>() {
            v if !v.is_empty() => v,
            _ => {
                let role = ROLES.iter().find(|r| r.0.eq_ignore_ascii_case(which)).map(|r| r.1).with_context(|| format!("no volume named {which:?} and no such role"))?;
                self.vols.iter().filter(|v| v.role == role).cloned().collect()
            }
        };
        let info = match hits.as_slice() {
            [v] => v.clone(),
            [] => bail!("no volume matches {which:?}"),
            _ => bail!("{} volumes match {which:?}; use the volume name", hits.len()),
        };
        if let (true, Some(r)) = (edit, &info.refusal) {
            bail!("refusing to edit volume {:?}: {r}", info.name);
        }
        let (sb, sb_paddr, sb_key_xid) = self.vol_sb(info.oid)?;
        ensure!(r32(&sb, 0x74) == 2 && r32(&sb, 0x78) == OBJ_PHYSICAL | 2, "volume tree types {:#x}/{:#x} are not the usual virtual FS tree and physical extent-reference tree", r32(&sb, 0x74), r32(&sb, 0x78));
        let omap_paddr = r64(&sb, 0x80);
        let omap_phys = self.dev.read(omap_paddr)?;
        ensure!(cksum_ok(&omap_phys) && otype(&omap_phys) == OBJ_PHYSICAL | OBJECT_TYPE_OMAP, "volume object map damaged");
        ensure!(r32(&omap_phys, 0x20) == 0, "volume object map flags {:#x} (encryption change or manual management) are not supported", r32(&omap_phys, 0x20));
        ensure!(r32(&omap_phys, 0x24) == 0, "volume object map has snapshots");
        let mut omap = Tree::open(&mut Phys(&self.dev), r64(&omap_phys, 0x30), false, OBJECT_TYPE_OMAP, cmp_omap)?;
        let hashed = info.incompat & (APFS_INCOMPAT_CASE_INSENSITIVE | APFS_INCOMPAT_NORMALIZATION_INSENSITIVE) != 0;
        let cmp = if hashed { fs::cmp_fs_hashed } else { fs::cmp_fs_plain };
        let fs = Tree::open(&mut Virt { dev: &self.dev, omap: &mut omap, xid: self.ck.xid }, r64(&sb, 0x88), true, OBJECT_TYPE_FSTREE, cmp)?;
        let extref = Tree::open(&mut Phys(&self.dev), r64(&sb, 0x90), false, OBJECT_TYPE_BLOCKREFTREE, cmp_u64)?;
        ensure!(r32(&sb, 0x7C) == OBJ_PHYSICAL | 2, "snapshot-metadata tree type {:#x} is not a physical B-tree", r32(&sb, 0x7C));
        let snapmeta = Tree::open(&mut Phys(&self.dev), r64(&sb, 0x98), false, 0x10, cmp_u64)?;
        ensure!(snapmeta.info.key_count == 0, "the volume's snapshot metadata tree is not empty");
        self.log.push(format!("volume {:?} (role {}, oid {}, superblock at {sb_paddr})", info.name, role_name(info.role), info.oid));
        self.vol = Some(Vol {
            case_insensitive: info.incompat & APFS_INCOMPAT_CASE_INSENSITIVE != 0,
            hashed,
            next_obj: r64(&sb, 0xB0),
            info,
            sb,
            sb_paddr,
            sb_key_xid,
            omap_phys,
            omap_paddr,
            omap,
            fs,
            extref,
            acct: Acct::default(),
            dirs: HashMap::new(),
            counts: [0; 4],
            snapmeta_nodes: snapmeta.info.node_count,
            docid_dirty: false,
            fixup_dirty: false,
        });
        Ok(())
    }

    /// Write the transaction. `dry_run` builds everything in memory and writes nothing.
    pub fn commit(&mut self, dry_run: bool, fault: Fault) -> Result<Report> {
        ensure!(!self.committed, "internal: commit twice");
        ensure!(!self.failed, "an operation of this transaction failed; nothing can be committed");
        self.committed = true;
        let xid_ = self.xid;
        let old_xid = self.ck.xid;
        let bs = self.dev.bs;
        let now = self.now;
        // other trees the volume's allocation count includes: doc-id trees, clone-group tree, snap-meta-ext object
        let extra = match self.vol.as_ref().map(|v| v.sb.clone()) {
            Some(s) => self.vtree_nodes_for(r64(&s, 0x430))? + self.vtree_nodes_for(r64(&s, 0x438))? + self.vtree_nodes_for(r64(&s, 0x458))? + (r64(&s, 0x3E8) != 0) as u64,
            None => 0,
        };
        if let Some(v) = self.vol.as_mut() {
            // 1. FS tree (virtual): new node copies and their object-map changes
            let edits = {
                let mut tx = Tx { dev: &mut self.dev, sm: &mut self.sm, xid: xid_, next_oid: &mut self.next_oid, acct: Some(&mut v.acct) };
                v.fs.commit(&mut tx)?
            };
            // 2. object-map entries for them (old xid keys dropped)
            for e in &edits {
                match *e {
                    OmapEdit::Unmap { oid, xid } => {
                        v.omap.remove(&mut Phys(&self.dev), &omap_key(oid, xid))?.with_context(|| format!("internal: object-map entry {oid}/{xid} missing"))?;
                    }
                    OmapEdit::Map { oid, paddr } => {
                        v.omap.insert(&mut Phys(&self.dev), &omap_key(oid, xid_), omap_val(bs, paddr))?;
                    }
                }
            }
            let mut tx = Tx { dev: &mut self.dev, sm: &mut self.sm, xid: xid_, next_oid: &mut self.next_oid, acct: Some(&mut v.acct) };
            v.extref.commit(&mut tx)?;
            v.omap.commit(&mut tx)?;
            // 3. volume object map object
            if v.omap.root_id != r64(&v.omap_phys, 0x30) {
                let mut o = v.omap_phys.clone();
                w64(&mut o, 0x30, v.omap.root_id);
                let at = tx.alloc()?;
                seal(&mut o, at, xid_, OBJ_PHYSICAL | OBJECT_TYPE_OMAP, 0);
                tx.stage(at, o.clone())?;
                tx.free(v.omap_paddr)?;
                v.omap_phys = o;
                v.omap_paddr = at;
            }
            // 4. volume superblock (not counted in the volume's own allocation count)
            let acct = v.acct;
            let mut s = v.sb.clone();
            w64(&mut s, 0x80, v.omap_paddr);
            w64(&mut s, 0x88, v.fs.root_id);
            w64(&mut s, 0x90, v.extref.root_id);
            w64(&mut s, 0xB0, v.next_obj);
            for (i, d) in v.counts.iter().enumerate() {
                let o = 0xB8 + 8 * i;
                let n = r64(&s, o) as i64 + d;
                ensure!(n >= 0, "internal: negative object count");
                w64(&mut s, o, n as u64);
            }
            let alloc = (r64(&s, 0x58) + acct.alloc).checked_sub(acct.freed).context("internal: volume allocation count would go negative")?;
            w64(&mut s, 0x58, alloc);
            let (reserve, quota) = (r64(&s, 0x48), r64(&s, 0x50));
            ensure!(quota == 0 || alloc <= quota, "the volume's quota ({quota} blocks) would be exceeded");
            if reserve != 0 {
                // the space manager tracks how much of the volumes' reserves is in use
                let old = r64(&v.sb, 0x58).min(reserve);
                let ra = (r64(&self.sm.raw, 0xC0) + alloc.min(reserve)).checked_sub(old).context("internal: reserve accounting")?;
                w64(&mut self.sm.raw, 0xC0, ra);
            }
            // Lifetime totals count data blocks only. On Apple-written volumes
            //   fs_alloc_count == sum of the trees' node counts + 1 (omap object) + (total_alloced - total_freed)
            // holds exactly (checked on 27.3 volumes), and the kernel checks it at mount. Volumes whose totals do not
            // fit (our older writer left total_alloced at 0) get total_alloced re-based so the sum holds again.
            let nodes = v.fs.info.node_count + v.extref.info.node_count + v.omap.info.node_count + v.snapmeta_nodes + extra + 1;
            let freed_total = r64(&s, 0xE8) + acct.data_freed;
            let simple = r64(&s, 0xE0) + acct.data_alloc;
            let alloced_total = match alloc.checked_sub(nodes) {
                Some(data) if simple.checked_sub(freed_total) != Some(data) => {
                    self.log.push(format!("volume totals re-based: total_blocks_alloced {} -> {} so that the allocation count adds up", simple, freed_total + data));
                    freed_total + data
                }
                _ => simple,
            };
            w64(&mut s, 0xE0, alloced_total);
            w64(&mut s, 0xE8, freed_total);
            // 0x420 (doc-id index xid) and 0x460 (fixup xid): Apple stamps both with every superblock write and
            // re-checks them at mount; a stale one makes it rebuild the doc-id index / rerun its fixups. Stamp them
            // only when they were current and this edit cannot have made that state stale.
            let old_xid = r64(&v.sb, 0x10);
            if r64(&s, 0x420) == old_xid && !v.docid_dirty {
                w64(&mut s, 0x420, xid_);
            }
            if r64(&s, 0x460) == old_xid && !v.fixup_dirty {
                w64(&mut s, 0x460, xid_);
            }
            w64(&mut s, 0x100, now);
            w64(&mut s, 0x40, now); // apfs_unmount_time: this edit is a complete mount-modify-unmount cycle
            // apfs_cloneinfo_xid stays trusted only if it was current (equal to the newest modified_by/formatted_by
            // xid) and this edit creates no clones, which it never does
            let newest = if s[0x140] != 0 { r64(&s, 0x168) } else { r64(&s, 0x138) };
            if r64(&s, 0x3E0) != 0 && r64(&s, 0x3E0) == newest {
                w64(&mut s, 0x3E0, xid_);
            }
            // apfs_modified_by: newest first
            s.copy_within(0x140..0x140 + 7 * 48, 0x170);
            s[0x140..0x170].fill(0);
            s[0x140..0x140 + MODIFIED_BY.len()].copy_from_slice(MODIFIED_BY);
            w64(&mut s, 0x160, now);
            w64(&mut s, 0x168, xid_);
            let at = {
                let mut tx = Tx { dev: &mut self.dev, sm: &mut self.sm, xid: xid_, next_oid: &mut self.next_oid, acct: None };
                let at = tx.alloc()?;
                seal(&mut s, v.info.oid, xid_, OBJECT_TYPE_FS, 0);
                tx.stage(at, s.clone())?;
                tx.free(v.sb_paddr)?;
                at
            };
            // 5. container object map
            let src = &mut Phys(&self.dev);
            self.comap.remove(src, &omap_key(v.info.oid, v.sb_key_xid))?.context("internal: volume superblock entry missing")?;
            self.comap.insert(src, &omap_key(v.info.oid, xid_), omap_val(bs, at))?;
            self.log.push(format!(
                "volume superblock -> block {at}; FS tree {} node(s), extent-ref tree {}, object map {} written; {} block(s) allocated, {} freed for the volume",
                v.fs.nodes_written, v.extref.nodes_written, v.omap.nodes_written, acct.alloc, acct.freed
            ));
            v.sb = s;
            v.sb_paddr = at;
        }
        let mut tx = Tx { dev: &mut self.dev, sm: &mut self.sm, xid: xid_, next_oid: &mut self.next_oid, acct: None };
        self.comap.commit(&mut tx)?;
        let mut nx = self.ck.sb.clone();
        if self.comap.root_id != r64(&self.comap_phys, 0x30) {
            let mut o = self.comap_phys.clone();
            w64(&mut o, 0x30, self.comap.root_id);
            let at = tx.alloc()?;
            seal(&mut o, at, xid_, OBJ_PHYSICAL | OBJECT_TYPE_OMAP, 0);
            tx.stage(at, o.clone())?;
            tx.free(self.comap_paddr)?;
            self.comap_phys = o;
            self.comap_paddr = at;
        }
        self.check_reserves()?;
        // 6. space manager: bitmaps, CIBs, IP bitmap (no more main-device allocations after this)
        self.sm.commit(&mut self.dev, xid_)?;
        let (allocated, freed) = (self.sm.allocated, self.sm.freed);
        // 7. checkpoint
        w64(&mut nx, 0xA0, self.comap_paddr);
        w64(&mut nx, 0x58, self.next_oid);
        let sm_oid = r64(&nx, 0x98);
        let sm_raw = self.sm.raw.clone();
        *self.ck.obj_mut(sm_oid)? = sm_raw;
        let newck = ckpt::place(&self.ck, bs, xid_, &self.ck.objs, nx)?;
        let block0 = ckpt::block_zero(&self.dev.read(0)?, &newck.sb.1)?;
        let staged = self.dev.staged_count();
        self.log.push(format!("transaction {old_xid} -> {xid_}: {staged} new block(s), {allocated} allocated, {freed} freed; checkpoint map at {}, superblock at {}", newck.maps[0].0, newck.sb.0));
        if dry_run {
            return Ok(Report { old_xid, new_xid: xid_, blocks_allocated: allocated, blocks_freed: freed, staged_blocks: staged, written: false });
        }
        if fault.after_writes.is_some() {
            self.dev.fault = fault;
        }
        // new blocks first, then the checkpoint's ephemeral objects and map, then the superblock, then block 0;
        // each step is flushed before the next, so the superblock never names blocks that are not on disk
        self.dev.flush_staged()?;
        self.dev.sync()?;
        for (b, d) in newck.data.iter().chain(newck.maps.iter()) {
            self.dev.write_now(*b, d)?;
        }
        self.dev.sync()?;
        self.dev.write_now(newck.sb.0, &newck.sb.1)?;
        self.dev.sync()?;
        self.dev.write_now(0, &block0)?;
        self.dev.sync()?;
        Ok(Report { old_xid, new_xid: xid_, blocks_allocated: allocated, blocks_freed: freed, staged_blocks: staged, written: true })
    }

    /// Blocks other volumes have reserved and not used yet must stay free (counted after this transaction's frees).
    fn check_reserves(&self) -> Result<()> {
        let unused = r64(&self.sm.raw, 0xB8).saturating_sub(r64(&self.sm.raw, 0xC0));
        let own = self.vol.as_ref().map_or(0, |v| r64(&v.sb, 0x48).saturating_sub(r64(&v.sb, 0x58)));
        let left = self.sm.free_after_commit();
        ensure!(
            self.sm.allocated == 0 || left >= unused.saturating_sub(own),
            "not enough free space: {left} block(s) would stay free, {} are reserved for other volumes",
            unused.saturating_sub(own)
        );
        Ok(())
    }

    /// Node count of a virtual tree of the selected volume (0 for oid 0), from its root's btree_info.
    fn vtree_nodes_for(&mut self, oid_: u64) -> Result<u64> {
        if oid_ == 0 {
            return Ok(0);
        }
        let v = self.vol.as_mut().context("no volume selected")?;
        let (blk, _) = Virt { dev: &self.dev, omap: &mut v.omap, xid: self.ck.xid }.node(oid_)?;
        Ok(btree::decode(&blk, None)?.info.context("tree root without btree_info")?.node_count)
    }

    /// The selected volume's apfs_fs_alloc_count and what the trees' node counts plus its data totals add up to
    /// (equal on volumes Apple wrote; see commit).
    pub fn alloc_balance(&mut self) -> Result<(u64, u64)> {
        let s = self.vol.as_ref().context("no volume selected")?.sb.clone();
        let extra = self.vtree_nodes_for(r64(&s, 0x430))? + self.vtree_nodes_for(r64(&s, 0x438))? + self.vtree_nodes_for(r64(&s, 0x458))? + (r64(&s, 0x3E8) != 0) as u64;
        let v = self.vol.as_ref().unwrap();
        let sum = v.fs.info.node_count + v.extref.info.node_count + v.omap.info.node_count + v.snapmeta_nodes + extra + 1 + r64(&s, 0xE0) - r64(&s, 0xE8);
        Ok((r64(&s, 0x58), sum))
    }

    /// Consistency check of the space manager (tests).
    pub fn verify_spaceman(&mut self) -> Result<()> {
        self.sm.verify(&self.dev)
    }
}
