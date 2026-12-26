//! File-system records and the edit operations (Apple File System Reference, "File-System Objects",
//! "Data Streams", "Extended Fields", "Extended Attributes").

use super::*;
use crate::apfs_write::{fold_key, name_hash};
use std::io::Read;

pub const T_EXTENT: u64 = 2;
pub const T_INODE: u64 = 3;
pub const T_XATTR: u64 = 4;
pub const T_SIBLING_LINK: u64 = 5;
pub const T_DSTREAM_ID: u64 = 6;
pub const T_FILE_EXTENT: u64 = 8;
pub const T_DIR_REC: u64 = 9;
pub const T_SNAP_NAME: u64 = 11;
pub const T_FILE_INFO: u64 = 13;
const ID_MASK: u64 = (1 << 60) - 1;
pub const ROOT_DIR: u64 = 2;
const MIN_USER_INO: u64 = 16;
const MAX_LINKS: usize = 40;

const INODE_IS_APFS_PRIVATE: u64 = 0x1;
const INODE_MAINTAIN_DIR_STATS: u64 = 0x2;
const INODE_DIR_STATS_ORIGIN: u64 = 0x4;
const INODE_BEING_TRUNCATED: u64 = 0x80;
const INODE_IS_SYNC_ROOT: u64 = 0x200000;
/// Every `j_inode_flags` value of the reference.
const INODE_KNOWN_FLAGS: u64 = 0x7FFFFF;
const INODE_HAS_SECURITY_EA: u64 = 0x40;
const INODE_IS_SPARSE: u64 = 0x200;
const INODE_HAS_RSRC_FORK: u64 = 0x4000;
const INODE_NO_RSRC_FORK: u64 = 0x8000;
const INODE_HAS_UNCOMPRESSED_SIZE: u64 = 0x40000;
const INODE_SNAPSHOT_COW_EXEMPTION: u64 = 0x400000;
const UF_COMPRESSED: u32 = 0x20;
const UF_TRACKED: u32 = 0x40;
const SF_FIRMLINK: u32 = 0x0080_0000;
const SF_DATALESS: u32 = 0x4000_0000;
/// nodump, immutable, append, opaque, nounlink, compressed, tracked, datavault, hidden; archived, immutable, append,
/// restricted, nounlink, firmlink, dataless.
const BSD_KNOWN_FLAGS: u32 = 0x0000_80FF | 0x009F_0000 | SF_DATALESS;
/// The flags `chflags` may change: the others describe state kept elsewhere (compression, document ids, firmlinks).
const BSD_SETTABLE: u32 = BSD_KNOWN_FLAGS & !(UF_COMPRESSED | UF_TRACKED | SF_FIRMLINK | SF_DATALESS);
/// xfield types of an inode this editor knows: document id, name, previous size, Finder info, data stream, fs uuid,
/// sparse bytes, device number, purgeable flags.
const KNOWN_XFIELDS: [u8; 9] = [3, 4, 5, 7, 8, 11, 13, 14, 15];
const INODE_WAS_CLONED: u64 = 0x10;
const INODE_WAS_EVER_CLONED: u64 = 0x400;
const INODE_IS_PURGEABLE: u64 = 0x80000;
const INODE_WANTS_TO_BE_PURGEABLE: u64 = 0x100000;
const XF_DOCUMENT_ID: u8 = 3;
const XF_PURGEABLE_FLAGS: u8 = 15;
const XF_NAME: u8 = 4;
const XF_DSTREAM: u8 = 8;
const XF_SPARSE_BYTES: u8 = 13;
const XF_DO_NOT_COPY: u8 = 2;
const XF_SYSTEM_FIELD: u8 = 0x20;
const XATTR_DATA_STREAM: u16 = 1;
const XATTR_DATA_EMBEDDED: u16 = 2;
pub const XATTR_MAX_EMBEDDED: usize = 3804;
const XATTR_FILE_SYSTEM_OWNED: u16 = 4;
const DREC_EXT_TYPE_SIBLING_ID: u8 = 1;
const MAX_TARGET: usize = 1023;
const T_SIBLING_MAP: u64 = 12;
const SYMLINK_EA: &str = "com.apple.fs.symlink";
const DECMPFS_EA: &str = "com.apple.decmpfs";
const RSRC_EA: &str = "com.apple.ResourceFork";
const SECURITY_EA: &str = "com.apple.system.Security";
const FINDER_INFO_EA: &str = "com.apple.FinderInfo";
const INODE_HAS_FINDER_INFO: u64 = 0x100;
const XF_FINDER_INFO: u8 = 7;
const S_IFMT: u16 = 0o170000;
const S_IFDIR: u16 = 0o040000;
const S_IFREG: u16 = 0o100000;
const S_IFLNK: u16 = 0o120000;
const DT_DIR: u16 = 4;
const DT_REG: u16 = 8;
const DT_LNK: u16 = 10;

pub fn hdr(id: u64, ty: u64) -> u64 {
    (ty << 60) | id
}
pub fn key_id(k: &[u8]) -> (u64, u64) {
    let h = r64(k, 0);
    (h & ID_MASK, h >> 60)
}

fn cmp_fs(a: &[u8], b: &[u8], hashed: bool) -> Ordering {
    let (ia, ta) = key_id(a);
    let (ib, tb) = key_id(b);
    (ia, ta).cmp(&(ib, tb)).then_with(|| {
        let need = match ta {
            T_DIR_REC if hashed => 12,
            T_DIR_REC | T_XATTR | T_SNAP_NAME => 10,
            T_FILE_EXTENT | T_SIBLING_LINK | T_FILE_INFO => 16,
            _ => return Ordering::Equal,
        };
        if a.len() < need || b.len() < need {
            return a.len().cmp(&b.len());
        }
        match ta {
            T_DIR_REC if hashed => (r32(a, 8) & !0x3FF).cmp(&(r32(b, 8) & !0x3FF)).then_with(|| a[12..].cmp(&b[12..])),
            T_DIR_REC | T_XATTR | T_SNAP_NAME => a[10..].cmp(&b[10..]),
            _ => r64(a, 8).cmp(&r64(b, 8)),
        }
    })
}

/// FS-tree key order on volumes with hashed directory records (case- or normalization-insensitive).
pub fn cmp_fs_hashed(a: &[u8], b: &[u8]) -> Ordering {
    cmp_fs(a, b, true)
}
pub fn cmp_fs_plain(a: &[u8], b: &[u8]) -> Ordering {
    cmp_fs(a, b, false)
}

/// `j_inode_val_t`: the fixed 92 bytes plus extended fields.
#[derive(Clone, Debug)]
pub struct Inode {
    pub id: u64,
    pub base: Vec<u8>,
    pub xf: Vec<(u8, u8, Vec<u8>)>,
    /// Whether `xf_used_data` counted the x_field_t headers too (kept as found).
    used_incl_hdrs: bool,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Dstream {
    pub size: u64,
    pub alloced: u64,
    pub crypto: u64,
    pub written: u64,
    pub read: u64,
}

impl Inode {
    pub fn parse(id: u64, v: &[u8]) -> Result<Inode> {
        ensure!(v.len() >= 92, "inode {id}: record too short");
        let mut xf = vec![];
        let mut used_incl_hdrs = false;
        if v.len() > 92 {
            ensure!(v.len() >= 96, "inode {id}: truncated extended fields");
            let n = r16(v, 92) as usize;
            let used = r16(v, 94) as usize;
            let mut dp = 96 + 4 * n;
            let mut total = 0;
            for i in 0..n {
                let h = 96 + 4 * i;
                ensure!(h + 4 <= v.len(), "inode {id}: extended field table overflows");
                let (t, f, sz) = (v[h], v[h + 1], r16(v, h + 2) as usize);
                ensure!(dp + sz <= v.len(), "inode {id}: extended field {t} overflows");
                xf.push((t, f, v[dp..dp + sz].to_vec()));
                dp += sz.div_ceil(8) * 8;
                total += sz.div_ceil(8) * 8;
            }
            ensure!(used == total || used == total + 4 * n, "inode {id}: xf_used_data {used} does not match its fields ({total})");
            used_incl_hdrs = used != total || n == 0 && used != 0;
        }
        Ok(Inode { id, base: v[..92].to_vec(), xf, used_incl_hdrs })
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut v = self.base.clone();
        if self.xf.is_empty() {
            return v;
        }
        let data: usize = self.xf.iter().map(|x| x.2.len().div_ceil(8) * 8).sum();
        let used = data + if self.used_incl_hdrs { 4 * self.xf.len() } else { 0 };
        v.extend_from_slice(&(self.xf.len() as u16).to_le_bytes());
        v.extend_from_slice(&(used as u16).to_le_bytes());
        for (t, f, d) in &self.xf {
            v.extend_from_slice(&[*t, *f]);
            v.extend_from_slice(&(d.len() as u16).to_le_bytes());
        }
        for (_, _, d) in &self.xf {
            v.extend_from_slice(d);
            v.resize(v.len() + d.len().div_ceil(8) * 8 - d.len(), 0);
        }
        v
    }

    pub fn parent(&self) -> u64 {
        r64(&self.base, 0)
    }
    pub fn private_id(&self) -> u64 {
        r64(&self.base, 8)
    }
    pub fn flags(&self) -> u64 {
        r64(&self.base, 48)
    }
    pub fn set_flags(&mut self, f: u64) {
        w64(&mut self.base, 48, f);
    }
    pub fn nlink(&self) -> i32 {
        r32(&self.base, 56) as i32
    }
    pub fn set_nlink(&mut self, n: i32) {
        w32(&mut self.base, 56, n as u32);
    }
    pub fn bsd(&self) -> u32 {
        r32(&self.base, 68)
    }
    pub fn uid(&self) -> u32 {
        r32(&self.base, 72)
    }
    pub fn gid(&self) -> u32 {
        r32(&self.base, 76)
    }
    pub fn mode(&self) -> u16 {
        r16(&self.base, 80)
    }
    pub fn is_dir(&self) -> bool {
        self.mode() & S_IFMT == S_IFDIR
    }
    pub fn is_file(&self) -> bool {
        self.mode() & S_IFMT == S_IFREG
    }
    pub fn is_symlink(&self) -> bool {
        self.mode() & S_IFMT == S_IFLNK
    }
    fn apply(&mut self, a: Attrs) -> Result<()> {
        if let Some(m) = a.mode {
            let kind = self.mode() & S_IFMT;
            w16(&mut self.base, 80, kind | (m & 0o7777));
        }
        if let Some((u, g)) = a.owner {
            w32(&mut self.base, 72, u);
            w32(&mut self.base, 76, g);
        }
        if let Some(f) = a.flags {
            let changed = f ^ self.bsd();
            ensure!(changed & !BSD_SETTABLE == 0, "flags {:#x} cannot be changed (compression, tracking, firmlink or dataless state, or unknown)", changed & !BSD_SETTABLE);
            w32(&mut self.base, 68, f);
        }
        if let Some(t) = a.crtime {
            w64(&mut self.base, 16, t);
        }
        if let Some(t) = a.mtime {
            w64(&mut self.base, 24, t);
        }
        Ok(())
    }
    fn set_name(&mut self, name: &str) {
        let mut n = name.as_bytes().to_vec();
        n.push(0);
        self.set_xfield(XF_NAME, XF_DO_NOT_COPY, n);
    }
    /// mod_time and change_time to `now`, one more write generation.
    fn touch(&mut self, now: u64, data: bool) {
        if data {
            w64(&mut self.base, 24, now);
        }
        w64(&mut self.base, 32, now);
        let g = r32(&self.base, 64).wrapping_add(1);
        w32(&mut self.base, 64, g);
    }
    pub fn xfield(&self, t: u8) -> Option<&Vec<u8>> {
        self.xf.iter().find(|x| x.0 == t).map(|x| &x.2)
    }
    fn set_xfield(&mut self, t: u8, f: u8, d: Vec<u8>) {
        match self.xf.iter_mut().find(|x| x.0 == t) {
            Some(x) => x.2 = d,
            None => {
                self.xf.push((t, f, d));
                self.xf.sort_by_key(|x| x.0);
            }
        }
    }
    fn drop_xfield(&mut self, t: u8) {
        self.xf.retain(|x| x.0 != t);
    }
    pub fn dstream(&self) -> Option<Dstream> {
        let d = self.xfield(XF_DSTREAM)?;
        (d.len() >= 40).then(|| Dstream { size: r64(d, 0), alloced: r64(d, 8), crypto: r64(d, 16), written: r64(d, 24), read: r64(d, 32) })
    }
    fn set_dstream(&mut self, s: Dstream) {
        let mut d = vec![0u8; 40];
        for (i, x) in [s.size, s.alloced, s.crypto, s.written, s.read].into_iter().enumerate() {
            w64(&mut d, 8 * i, x);
        }
        self.set_xfield(XF_DSTREAM, XF_SYSTEM_FIELD, d);
    }
}

/// A directory entry as found.
#[derive(Clone, Debug)]
pub struct Entry {
    pub key: Vec<u8>,
    pub name: String,
    pub id: u64,
    pub kind: u16,
}

impl Entry {
    fn new(key: Vec<u8>, val: &[u8], hashed: bool) -> Entry {
        let name = nul_str(&key[if hashed { 12 } else { 10 }..]);
        Entry { name, id: r64(val, 0), kind: r16(val, 16) & 0xF, key }
    }
}

fn name_key(name: &str, case_insensitive: bool) -> Vec<u32> {
    if case_insensitive {
        fold_key(name)
    } else {
        name.chars().map(u32::from).collect()
    }
}

fn xattr_key(id: u64, name: &str) -> Vec<u8> {
    let mut k = hdr(id, T_XATTR).to_le_bytes().to_vec();
    k.extend_from_slice(&(name.len() as u16 + 1).to_le_bytes());
    k.extend_from_slice(name.as_bytes());
    k.push(0);
    k
}

fn nul_str(b: &[u8]) -> String {
    String::from_utf8_lossy(b.split(|&c| c == 0).next().unwrap_or(&[])).into_owned()
}

/// Metadata to set on a created or replaced entry. `None` leaves what is there (or the default of a new entry).
#[derive(Clone, Copy, Debug, Default)]
pub struct Attrs {
    pub mode: Option<u16>,
    pub owner: Option<(u32, u32)>,
    /// BSD flags (`chflags`).
    pub flags: Option<u32>,
    /// Nanoseconds since 1970.
    pub mtime: Option<u64>,
    pub crtime: Option<u64>,
}

fn sibling_link_key(id: u64, sibling: u64) -> Vec<u8> {
    let mut k = hdr(id, T_SIBLING_LINK).to_le_bytes().to_vec();
    k.extend_from_slice(&sibling.to_le_bytes());
    k
}

fn sibling_link_val(parent: u64, name: &str) -> Vec<u8> {
    let mut v = parent.to_le_bytes().to_vec();
    v.extend_from_slice(&(name.len() as u16 + 1).to_le_bytes());
    v.extend_from_slice(name.as_bytes());
    v.push(0);
    v
}

/// The sibling id in the extended fields of a directory record.
fn drec_sibling(val: &[u8]) -> Result<Option<u64>> {
    if val.len() <= 18 {
        return Ok(None);
    }
    ensure!(val.len() >= 22, "directory record: truncated extended fields");
    let n = r16(val, 18) as usize;
    let (mut dp, mut out) = (22 + 4 * n, None);
    for i in 0..n {
        let h = 22 + 4 * i;
        ensure!(h + 4 <= val.len(), "directory record: extended field table overflows");
        let (t, sz) = (val[h], r16(val, h + 2) as usize);
        ensure!(dp + sz <= val.len(), "directory record: extended field overflows");
        ensure!(t == DREC_EXT_TYPE_SIBLING_ID && sz == 8, "directory record: unknown extended field {t} ({sz} bytes)");
        out = Some(r64(val, dp));
        dp += sz.div_ceil(8) * 8;
    }
    Ok(out)
}

impl Editor {
    /// Every operation that changes something goes through this: after a failure the transaction is dead.
    fn op<T>(&mut self, f: impl FnOnce(&mut Self) -> Result<T>) -> Result<T> {
        let r = f(self);
        self.failed |= r.is_err();
        r
    }

    fn v(&mut self) -> Result<&mut Vol> {
        self.vol.as_mut().context("no volume selected")
    }

    pub fn get(&mut self, k: &[u8]) -> Result<Option<Vec<u8>>> {
        let v = self.vol.as_mut().context("no volume selected")?;
        v.fs.get(&mut Virt { dev: &self.dev, omap: &mut v.omap, xid: self.ck.xid }, k)
    }

    fn put(&mut self, k: &[u8], val: Vec<u8>) -> Result<()> {
        let v = self.vol.as_mut().context("no volume selected")?;
        let entry = (key_id(k).1 == T_DIR_REC).then(|| Entry::new(k.to_vec(), &val, v.hashed));
        v.fs.insert(&mut Virt { dev: &self.dev, omap: &mut v.omap, xid: self.ck.xid }, k, val)?;
        if let Some(e) = entry {
            let name = name_key(&e.name, v.case_insensitive);
            if let Some(dir) = v.dirs.get_mut(&key_id(k).0) {
                let same = dir.entry(name).or_default();
                same.retain(|x| x.key != e.key);
                same.push(e);
            }
        }
        Ok(())
    }

    fn del(&mut self, k: &[u8]) -> Result<Vec<u8>> {
        let v = self.vol.as_mut().context("no volume selected")?;
        let old = v.fs.remove(&mut Virt { dev: &self.dev, omap: &mut v.omap, xid: self.ck.xid }, k)?.with_context(|| format!("internal: record {:02x?} vanished", &k[..k.len().min(16)]))?;
        if key_id(k).1 == T_DIR_REC {
            if let Some(dir) = v.dirs.get_mut(&key_id(k).0) {
                dir.values_mut().for_each(|same| same.retain(|x| x.key != k));
            }
        }
        Ok(old)
    }

    /// Every FS record of object `id`, in key order.
    pub fn records(&mut self, id: u64) -> Result<Vec<(Vec<u8>, Vec<u8>)>> {
        let v = self.vol.as_mut().context("no volume selected")?;
        let mut out = vec![];
        v.fs.scan(&mut Virt { dev: &self.dev, omap: &mut v.omap, xid: self.ck.xid }, Some(&hdr(id, 0).to_le_bytes()), &mut |k, val| {
            if key_id(k).0 != id {
                return Ok(false);
            }
            out.push((k.to_vec(), val.to_vec()));
            Ok(true)
        })?;
        Ok(out)
    }

    pub fn inode(&mut self, id: u64) -> Result<Inode> {
        let v = self.get(&hdr(id, T_INODE).to_le_bytes())?.with_context(|| format!("inode {id} not found"))?;
        Inode::parse(id, &v)
    }

    fn save_inode(&mut self, ino: &Inode) -> Result<()> {
        self.put(&hdr(ino.id, T_INODE).to_le_bytes(), ino.encode())
    }

    pub fn entries(&mut self, dir: u64) -> Result<Vec<Entry>> {
        let hashed = self.v()?.hashed;
        Ok(self
            .records(dir)?
            .into_iter()
            .filter(|(k, _)| key_id(k).1 == T_DIR_REC)
            .map(|(k, v)| Entry::new(k, &v, hashed))
            .collect())
    }

    /// The entry called `name`: the exact one, or in a case-insensitive volume one that differs only in case.
    fn find(&mut self, dir: u64, name: &str) -> Result<Option<Entry>> {
        let ci = self.v()?.case_insensitive;
        if !self.v()?.dirs.contains_key(&dir) {
            let mut map: HashMap<Vec<u32>, Vec<Entry>> = HashMap::new();
            for e in self.entries(dir)? {
                map.entry(name_key(&e.name, ci)).or_default().push(e);
            }
            self.v()?.dirs.insert(dir, map);
        }
        let same = self.v()?.dirs[&dir].get(&name_key(name, ci));
        Ok(same.and_then(|s| s.iter().find(|e| e.name == name).or_else(|| s.first())).cloned())
    }

    fn xattr_val(&mut self, id: u64, name: &str) -> Result<Option<Vec<u8>>> {
        self.get(&xattr_key(id, name))
    }

    pub fn readlink(&mut self, id: u64) -> Result<String> {
        let v = self.xattr_val(id, SYMLINK_EA)?.with_context(|| format!("symlink {id} has no target"))?;
        ensure!(r16(&v, 0) & XATTR_DATA_EMBEDDED != 0, "symlink {id}: stream targets are not supported");
        Ok(nul_str(&v[4..4 + r16(&v, 2) as usize]))
    }

    /// Resolve `path` to (parent dir, last name, entry if it exists). Symlinks in the middle are followed.
    pub fn resolve(&mut self, path: &str) -> Result<(u64, String, Option<Entry>)> {
        self.resolve_ex(path, false)
    }

    /// As `resolve`; `follow_last` also follows a symlink in the last component.
    pub fn resolve_ex(&mut self, path: &str, follow_last: bool) -> Result<(u64, String, Option<Entry>)> {
        let mut parts: Vec<String> = path.split('/').filter(|s| !s.is_empty() && *s != ".").map(str::to_string).collect();
        ensure!(!parts.is_empty(), "{path:?}: the root itself cannot be edited");
        parts.reverse();
        let mut cur = ROOT_DIR;
        let mut links = 0;
        loop {
            let name = parts.pop().unwrap();
            if name == ".." {
                ensure!(!parts.is_empty(), "{path:?} ends in ..");
                cur = if cur == ROOT_DIR { ROOT_DIR } else { self.inode(cur)?.parent() };
                continue;
            }
            let e = self.find(cur, &name)?;
            if parts.is_empty() && !(follow_last && e.as_ref().is_some_and(|e| e.kind == 10)) {
                return Ok((cur, name, e));
            }
            let e = e.with_context(|| format!("{path}: {name} not found"))?;
            let ino = self.inode(e.id)?;
            if ino.is_symlink() {
                links += 1;
                ensure!(links < MAX_LINKS, "{path}: too many symbolic links");
                let t = self.readlink(e.id)?;
                if t.starts_with('/') {
                    cur = ROOT_DIR;
                }
                for p in t.split('/').filter(|s| !s.is_empty() && *s != ".").rev() {
                    parts.push(p.to_string());
                }
                continue;
            }
            ensure!(ino.is_dir(), "{path}: {name} is not a directory");
            cur = e.id;
        }
    }

    /// Note which Apple background state an edit of this inode can make stale.
    fn note_touch(&mut self, ino: &Inode, removed: bool) -> Result<()> {
        let v = self.v()?;
        if ino.flags() & (INODE_WAS_CLONED | INODE_WAS_EVER_CLONED | INODE_IS_PURGEABLE | INODE_WANTS_TO_BE_PURGEABLE) != 0 || ino.xfield(XF_PURGEABLE_FLAGS).is_some() {
            v.fixup_dirty = true;
        }
        if removed && ino.xfield(XF_DOCUMENT_ID).is_some() {
            v.docid_dirty = true;
        }
        Ok(())
    }

    /// Refuse an inode that carries anything this editor does not know how to keep consistent.
    fn understood(path: &str, ino: &Inode) -> Result<()> {
        let f = ino.flags();
        ensure!(f & !INODE_KNOWN_FLAGS == 0, "{path}: inode {} has unknown flags {:#x}", ino.id, f & !INODE_KNOWN_FLAGS);
        ensure!(f & INODE_BEING_TRUNCATED == 0, "{path}: inode {} is in the middle of being truncated", ino.id);
        ensure!(f & INODE_IS_SYNC_ROOT == 0, "{path}: inode {} is a sync root (not supported)", ino.id);
        let bsd = ino.bsd();
        ensure!(bsd & !BSD_KNOWN_FLAGS == 0, "{path}: unknown file flags {:#x}", bsd & !BSD_KNOWN_FLAGS);
        ensure!(bsd & (SF_DATALESS | SF_FIRMLINK) == 0, "{path}: it is a firmlink or a dataless placeholder (flags {bsd:#x})");
        if let Some(x) = ino.xf.iter().find(|x| !KNOWN_XFIELDS.contains(&x.0)) {
            bail!("{path}: inode {} has an extended field of type {} this editor does not handle", ino.id, x.0);
        }
        Ok(())
    }

    fn existing(&mut self, path: &str) -> Result<(u64, Entry, Inode)> {
        let (parent, _, e) = self.resolve(path)?;
        let e = e.with_context(|| format!("{path}: not found"))?;
        let ino = self.inode(e.id)?;
        ensure!(e.id >= MIN_USER_INO && ino.flags() & INODE_IS_APFS_PRIVATE == 0, "{path}: special or private inode {}", e.id);
        Self::understood(path, &ino)?;
        Ok((parent, e, ino))
    }

    fn check_parent(&mut self, parent: u64, path: &str) -> Result<Inode> {
        let p = self.inode(parent)?;
        ensure!(p.is_dir(), "{path}: parent is not a directory");
        ensure!(p.flags() & (INODE_MAINTAIN_DIR_STATS | INODE_DIR_STATS_ORIGIN) == 0, "{path}: the parent directory keeps directory statistics (not supported)");
        Self::understood(path, &p)?;
        Ok(p)
    }

    /// Copy `len` bytes from `src` to new blocks owned by stream `owner`: file-extent and extent-reference records,
    /// the data straight to disk. A rehearsal (read-only image) only allocates and does not read `src`.
    fn write_stream(&mut self, owner: u64, len: u64, src: &mut dyn Read) -> Result<u64> {
        let bs = self.dev.bs as u64;
        let mut left = len.div_ceil(bs);
        let total = left;
        let mut logical = 0u64;
        while left > 0 {
            let (s, n) = self.sm.alloc_run(&self.dev, left)?;
            if self.dev.writable() {
                self.copy_run(s, n, len - logical * bs, src)?;
            }
            let v = self.vol.as_mut().context("no volume selected")?;
            v.acct.alloc += n;
            v.acct.data_alloc += n;
            let mut pv = ((1u64 << 60) | n).to_le_bytes().to_vec(); // kind NEW
            pv.extend_from_slice(&owner.to_le_bytes());
            pv.extend_from_slice(&1i32.to_le_bytes());
            let prev = v.extref.insert(&mut Phys(&self.dev), &hdr(s, T_EXTENT).to_le_bytes(), pv)?;
            ensure!(prev.is_none(), "internal: extent-reference record at {s} already exists");
            let mut k = hdr(owner, T_FILE_EXTENT).to_le_bytes().to_vec();
            k.extend_from_slice(&(logical * bs).to_le_bytes());
            let mut fv = (n * bs).to_le_bytes().to_vec();
            fv.extend_from_slice(&s.to_le_bytes());
            fv.extend_from_slice(&0u64.to_le_bytes());
            self.put(&k, fv)?;
            logical += n;
            left -= n;
        }
        Ok(total)
    }

    /// Fill the `n` blocks at `start` with the next of `src`'s `remaining` bytes, zero-padded to whole blocks.
    fn copy_run(&mut self, start: u64, n: u64, remaining: u64, src: &mut dyn Read) -> Result<()> {
        let bs = self.dev.bs;
        let mut bytes = remaining.min(n * bs as u64);
        let mut at = start;
        self.buf.resize(DATA_CHUNK, 0);
        while bytes > 0 {
            let take = bytes.min(DATA_CHUNK as u64) as usize;
            src.read_exact(&mut self.buf[..take]).context("reading the new contents (shorter than announced?)")?;
            let whole = take.div_ceil(bs) * bs;
            self.buf[take..whole].fill(0);
            self.dev.write_data(at, &self.buf[..whole])?;
            at += (whole / bs) as u64;
            bytes -= take as u64;
        }
        Ok(())
    }

    /// Remove the file extents of stream `owner` and release their blocks (only unshared extents). `holder` is the file
    /// the stream belongs to: macOS records a large xattr's blocks as owned by the file, not by the xattr's stream.
    fn free_stream(&mut self, owner: u64, holder: u64) -> Result<u64> {
        let bs = self.dev.bs as u64;
        let exts: Vec<_> = self.records(owner)?.into_iter().filter(|(k, _)| key_id(k).1 == T_FILE_EXTENT).collect();
        let mut by_rec: std::collections::BTreeMap<u64, (u64, u64)> = Default::default();
        for (k, val) in &exts {
            let len = r64(val, 0) & 0x00FF_FFFF_FFFF_FFFF;
            let phys = r64(val, 8);
            self.del(k)?;
            if phys == 0 {
                continue;
            }
            let n = len.div_ceil(bs);
            let v = self.vol.as_mut().context("no volume selected")?;
            let (rk, rv) = v.extref.find_le(&mut Phys(&self.dev), &hdr(phys, T_EXTENT).to_le_bytes())?.with_context(|| format!("stream {owner}: no extent-reference record for block {phys}"))?;
            let p = r64(&rk, 0) & ID_MASK;
            let plen = r64(&rv, 0) & ID_MASK;
            ensure!(key_id(&rk).1 == T_EXTENT && p <= phys && phys + n <= p + plen, "stream {owner}: blocks {phys}+{n} are not covered by an extent-reference record");
            let refcnt = r32(&rv, 16) as i32;
            ensure!(refcnt == 1 && [owner, holder].contains(&r64(&rv, 8)), "stream {owner}: extent at {p} is shared (refcount {refcnt}, owner {}); cloned files are not supported", r64(&rv, 8));
            let e = by_rec.entry(p).or_insert((plen, 0));
            e.1 += n;
        }
        let mut freed = 0;
        for (p, (plen, covered)) in by_rec {
            ensure!(covered == plen, "stream {owner}: extent-reference record {p}+{plen} is only partly used by the stream ({covered} blocks)");
            let v = self.vol.as_mut().context("no volume selected")?;
            v.extref.remove(&mut Phys(&self.dev), &hdr(p, T_EXTENT).to_le_bytes())?;
            v.acct.freed += plen;
            v.acct.data_freed += plen;
            self.sm.free(p, plen)?;
            freed += plen;
        }
        Ok(freed)
    }

    fn dstream_refs(&mut self, private: u64) -> Result<Option<u32>> {
        Ok(self.get(&hdr(private, T_DSTREAM_ID).to_le_bytes())?.map(|v| r32(&v, 0)))
    }

    /// Release a large xattr's stream and all its records.
    fn drop_stream(&mut self, sid: u64, holder: u64) -> Result<u64> {
        let refs = self.dstream_refs(sid)?;
        ensure!(refs.unwrap_or(1) == 1, "inode {holder}: the stream of one of its xattrs is shared ({refs:?} references)");
        let freed = self.free_stream(sid, holder)?;
        for (k, _) in self.records(sid)? {
            self.del(&k)?;
        }
        Ok(freed)
    }

    /// Drop an xattr record, releasing its stream if it has one.
    fn drop_xattr(&mut self, id: u64, name: &str) -> Result<bool> {
        let Some(v) = self.xattr_val(id, name)? else { return Ok(false) };
        if r16(&v, 0) & XATTR_DATA_STREAM != 0 {
            self.drop_stream(r64(&v, 4), id)?;
        }
        self.del(&xattr_key(id, name))?;
        Ok(true)
    }

    fn drec_key(&mut self, parent: u64, name: &str) -> Result<Vec<u8>> {
        let v = self.v()?;
        let mut k = hdr(parent, T_DIR_REC).to_le_bytes().to_vec();
        if v.hashed {
            ensure!(v.case_insensitive, "creating names on a case-sensitive, normalization-insensitive volume is not supported");
            k.extend_from_slice(&name_hash(name)?.to_le_bytes());
        } else {
            ensure!(!name.is_empty() && name.len() < 256 && !name.contains(['/', '\0']), "invalid file name {name:?}");
            k.extend_from_slice(&(name.len() as u16 + 1).to_le_bytes());
        }
        k.extend_from_slice(name.as_bytes());
        k.push(0);
        Ok(k)
    }

    fn new_inode(&mut self, parent: &Inode, name: &str, mode: u16, attrs: Attrs) -> Result<Inode> {
        let v = self.v()?;
        let id = v.next_obj;
        v.next_obj += 1;
        let now = self.now;
        let mut b = vec![0u8; 92];
        w64(&mut b, 0, parent.id);
        w64(&mut b, 8, id);
        for i in 0..4 {
            w64(&mut b, 16 + 8 * i, now);
        }
        w64(&mut b, 48, INODE_NO_RSRC_FORK | parent.flags() & INODE_SNAPSHOT_COW_EXEMPTION);
        w32(&mut b, 56, if mode & S_IFMT == S_IFDIR { 0 } else { 1 });
        w32(&mut b, 76, parent.gid());
        w16(&mut b, 80, mode);
        let mut ino = Inode { id, base: b, xf: vec![], used_incl_hdrs: false };
        ino.set_name(name);
        ino.apply(attrs)?;
        Ok(ino)
    }

    fn link_child(&mut self, parent: &mut Inode, name: &str, id: u64, kind: u16) -> Result<()> {
        let k = self.drec_key(parent.id, name)?;
        let mut dv = vec![0u8; 18];
        w64(&mut dv, 0, id);
        w64(&mut dv, 8, self.now);
        w16(&mut dv, 16, kind);
        self.put(&k, dv)?;
        parent.set_nlink(parent.nlink() + 1);
        parent.touch(self.now, true);
        self.save_inode(parent)
    }

    /// Replace a regular file's contents, or create it.
    pub fn put_file(&mut self, path: &str, data: &[u8], attrs: Attrs) -> Result<()> {
        self.put_from(path, data.len() as u64, &mut &data[..], attrs)
    }

    /// `put_file` with the contents from a host file, streamed.
    pub fn put_path(&mut self, path: &str, from: &std::path::Path, attrs: Attrs) -> Result<()> {
        let f = std::fs::File::open(from).with_context(|| format!("opening {}", from.display()))?;
        let md = f.metadata()?;
        ensure!(md.is_file(), "{} is not a regular file", from.display());
        self.put_from(path, md.len(), &mut { f }, attrs)
    }

    /// Replace a regular file's contents, or create it, with `len` bytes read from `src`. A replaced file stays the
    /// same inode: owner, mode, flags, creation time, xattrs and hard links are kept unless `attrs` says otherwise.
    pub fn put_from(&mut self, path: &str, len: u64, src: &mut dyn Read, attrs: Attrs) -> Result<()> {
        self.op(|ed| ed.put_inner(path, len, src, attrs)).with_context(|| format!("put {path}"))
    }

    fn put_inner(&mut self, path: &str, len: u64, src: &mut dyn Read, attrs: Attrs) -> Result<()> {
        let (parent, name, e) = self.resolve(path)?;
        let mut pino = self.check_parent(parent, path)?;
        let bs = self.dev.bs as u64;
        match e {
            Some(e) => {
                let mut ino = self.inode(e.id)?;
                ensure!(ino.is_file() && e.id >= MIN_USER_INO && ino.flags() & INODE_IS_APFS_PRIVATE == 0, "{path}: exists and is not a regular file");
                Self::understood(path, &ino)?;
                self.note_touch(&ino, false)?;
                let private = ino.private_id();
                let old = ino.dstream();
                let mut freed = 0;
                if old.is_some() || self.dstream_refs(private)?.is_some() {
                    let refs = self.dstream_refs(private)?;
                    ensure!(refs.unwrap_or(1) == 1, "{path}: its data stream is shared ({refs:?} references)");
                    freed += self.free_stream(private, e.id)?;
                }
                let mut f = ino.flags();
                if ino.bsd() & UF_COMPRESSED != 0 || f & INODE_HAS_UNCOMPRESSED_SIZE != 0 {
                    self.drop_xattr(e.id, DECMPFS_EA)?;
                    self.drop_xattr(e.id, RSRC_EA)?;
                    let bsd = ino.bsd() & !UF_COMPRESSED;
                    w32(&mut ino.base, 68, bsd);
                    w64(&mut ino.base, 84, 0);
                    f &= !INODE_HAS_UNCOMPRESSED_SIZE;
                    if f & INODE_HAS_RSRC_FORK != 0 {
                        f = f & !INODE_HAS_RSRC_FORK | INODE_NO_RSRC_FORK;
                    }
                }
                if f & INODE_IS_SPARSE != 0 {
                    f &= !INODE_IS_SPARSE;
                    ino.drop_xfield(XF_SPARSE_BYTES);
                }
                ino.set_flags(f);
                let nb = if len == 0 { 0 } else { self.write_stream(private, len, src)? };
                if nb > 0 {
                    let o = old.unwrap_or_default();
                    ino.set_dstream(Dstream { size: len, alloced: nb * bs, crypto: o.crypto, written: o.written + len, read: o.read });
                    self.put(&hdr(private, T_DSTREAM_ID).to_le_bytes(), 1u32.to_le_bytes().to_vec())?;
                } else {
                    ino.drop_xfield(XF_DSTREAM);
                    if self.dstream_refs(private)?.is_some() {
                        self.del(&hdr(private, T_DSTREAM_ID).to_le_bytes())?;
                    }
                }
                ino.touch(self.now, true);
                // after the compression bit is gone, so that `attrs.flags` cannot bring it back
                ino.apply(attrs)?;
                self.save_inode(&ino)?;
                self.log.push(format!("put {path}: replaced inode {} ({} -> {len} bytes, {freed} block(s) freed, {nb} written)", e.id, old.map_or(0, |d| d.size)));
            }
            None => {
                let mut ino = self.new_inode(&pino, &name, S_IFREG | 0o644, attrs)?;
                let nb = if len == 0 { 0 } else { self.write_stream(ino.id, len, src)? };
                if nb > 0 {
                    ino.set_dstream(Dstream { size: len, alloced: nb * bs, written: len, ..Default::default() });
                    self.put(&hdr(ino.id, T_DSTREAM_ID).to_le_bytes(), 1u32.to_le_bytes().to_vec())?;
                }
                self.save_inode(&ino)?;
                self.link_child(&mut pino, &name, ino.id, DT_REG)?;
                self.v()?.counts[0] += 1;
                self.log.push(format!("put {path}: new inode {} ({len} bytes, {nb} block(s))", ino.id));
            }
        }
        // the source must be at its end, or the file changed since its length was taken
        if self.dev.writable() {
            ensure!(src.read(&mut [0u8])? == 0, "{path}: the new contents are longer than announced");
        }
        Ok(())
    }

    /// Create a symbolic link to `target`.
    pub fn symlink(&mut self, path: &str, target: &str, attrs: Attrs) -> Result<()> {
        self.op(|ed| ed.symlink_inner(path, target, attrs))
    }

    fn symlink_inner(&mut self, path: &str, target: &str, attrs: Attrs) -> Result<()> {
        ensure!(!target.is_empty() && target.len() <= MAX_TARGET && !target.contains('\0'), "{path}: link target of {} bytes (1..{MAX_TARGET}, no NUL)", target.len());
        let (parent, name, e) = self.resolve(path)?;
        ensure!(e.is_none(), "{path}: already exists");
        let mut pino = self.check_parent(parent, path)?;
        let ino = self.new_inode(&pino, &name, S_IFLNK | 0o755, attrs)?;
        let mut v = (XATTR_DATA_EMBEDDED | XATTR_FILE_SYSTEM_OWNED).to_le_bytes().to_vec();
        v.extend_from_slice(&(target.len() as u16 + 1).to_le_bytes());
        v.extend_from_slice(target.as_bytes());
        v.push(0);
        self.put(&xattr_key(ino.id, SYMLINK_EA), v)?;
        self.save_inode(&ino)?;
        self.link_child(&mut pino, &name, ino.id, DT_LNK)?;
        self.v()?.counts[2] += 1;
        self.log.push(format!("symlink {path} -> {target}: new inode {}", ino.id));
        Ok(())
    }

    /// Change the BSD flags (`chflags`).
    pub fn chflags(&mut self, path: &str, flags: u32) -> Result<()> {
        self.op(|ed| ed.chflags_inner(path, flags))
    }

    fn chflags_inner(&mut self, path: &str, flags: u32) -> Result<()> {
        let (_, e, mut ino) = self.existing(path)?;
        let old = ino.bsd();
        ino.apply(Attrs { flags: Some(flags), ..Default::default() }).with_context(|| format!("chflags {path}"))?;
        ino.touch(self.now, false);
        self.save_inode(&ino)?;
        self.log.push(format!("chflags {path}: {old:#x} -> {flags:#x} (inode {})", e.id));
        Ok(())
    }

    /// Rename or move a file, symlink or directory within the volume. No data is copied and nothing is replaced:
    /// `to` must not exist, except as `from` itself in another case.
    pub fn rename(&mut self, from: &str, to: &str) -> Result<()> {
        self.op(|ed| ed.rename_inner(from, to)).with_context(|| format!("mv {from} {to}"))
    }

    fn rename_inner(&mut self, from: &str, to: &str) -> Result<()> {
        let (op, e, mut ino) = self.existing(from)?;
        let (np, name, target) = self.resolve(to)?;
        if let Some(t) = &target {
            ensure!(t.key == e.key && name != e.name, "{to}: already exists");
        }
        let mut opi = self.check_parent(op, from)?;
        let mut npi = self.check_parent(np, to)?;
        ensure!(ino.flags() & (INODE_MAINTAIN_DIR_STATS | INODE_DIR_STATS_ORIGIN) == 0, "{from}: it keeps directory statistics (not supported)");
        if ino.is_dir() {
            let (mut p, mut steps) = (np, 0);
            while p != ROOT_DIR {
                ensure!(p != e.id, "{to}: a directory cannot move into itself");
                p = self.inode(p)?.parent();
                steps += 1;
                ensure!(steps < 1024 && p >= ROOT_DIR, "{to}: the chain of parent directories does not reach the root");
            }
        }
        self.note_touch(&ino, false)?;
        let mut val = self.get(&e.key)?.context("internal: directory record vanished")?;
        let sibling = drec_sibling(&val).with_context(|| from.to_string())?;
        let mut primary = true;
        match sibling {
            Some(s) => {
                let k = sibling_link_key(e.id, s);
                let link = self.get(&k)?.with_context(|| format!("{from}: its hard-link record {s} is missing"))?;
                ensure!(link.len() > 10 && r64(&link, 0) == op && nul_str(&link[10..]) == e.name, "{from}: its hard-link record does not match the directory entry");
                primary = ino.parent() == op && ino.xfield(XF_NAME).is_some_and(|n| nul_str(n) == e.name);
                self.put(&k, sibling_link_val(np, &name))?;
            }
            None => {
                ensure!(ino.is_dir() || ino.nlink() == 1, "{from}: has {} hard links but no hard-link record", ino.nlink());
                ensure!(ino.parent() == op, "{from}: its parent is {} but it is listed in {op}", ino.parent());
            }
        }
        let key = self.drec_key(np, &name)?;
        self.del(&e.key)?;
        w64(&mut val, 8, self.now);
        self.put(&key, val)?;
        if primary {
            w64(&mut ino.base, 0, np);
            ino.set_name(&name);
        }
        ino.touch(self.now, false);
        self.save_inode(&ino)?;
        if op == np {
            opi.touch(self.now, true);
            self.save_inode(&opi)?;
        } else {
            opi.set_nlink(opi.nlink() - 1);
            opi.touch(self.now, true);
            self.save_inode(&opi)?;
            npi.set_nlink(npi.nlink() + 1);
            npi.touch(self.now, true);
            self.save_inode(&npi)?;
        }
        self.log.push(format!("mv {from} {to}: inode {}", e.id));
        Ok(())
    }

    /// Make `to` a second name of the file `from`. Only the tests use it, to build volumes with hard links.
    #[doc(hidden)]
    pub fn hard_link(&mut self, from: &str, to: &str) -> Result<()> {
        self.op(|ed| ed.hard_link_inner(from, to))
    }

    fn hard_link_inner(&mut self, from: &str, to: &str) -> Result<()> {
        let (op, e, mut ino) = self.existing(from)?;
        ensure!(ino.is_file(), "{from}: not a regular file");
        let (np, name, target) = self.resolve(to)?;
        ensure!(target.is_none(), "{to}: already exists");
        let mut npi = self.check_parent(np, to)?;
        let mut val = self.get(&e.key)?.context("internal: directory record vanished")?;
        let mut next = || -> Result<u64> {
            let v = self.v()?;
            v.next_obj += 1;
            Ok(v.next_obj - 1)
        };
        let first = if drec_sibling(&val)?.is_none() { Some(next()?) } else { None };
        let second = next()?;
        let with_sibling = |val: &mut Vec<u8>, s: u64| {
            val.truncate(18);
            val.extend_from_slice(&[1, 0, 8, 0, DREC_EXT_TYPE_SIBLING_ID, 0, 8, 0]);
            val.extend_from_slice(&s.to_le_bytes());
        };
        if let Some(s) = first {
            with_sibling(&mut val, s);
            self.put(&e.key, val.clone())?;
            self.put(&sibling_link_key(e.id, s), sibling_link_val(op, &e.name))?;
            self.put(&hdr(s, T_SIBLING_MAP).to_le_bytes(), e.id.to_le_bytes().to_vec())?;
        }
        with_sibling(&mut val, second);
        let key = self.drec_key(np, &name)?;
        self.put(&key, val)?;
        self.put(&sibling_link_key(e.id, second), sibling_link_val(np, &name))?;
        self.put(&hdr(second, T_SIBLING_MAP).to_le_bytes(), e.id.to_le_bytes().to_vec())?;
        ino.set_nlink(ino.nlink() + 1);
        ino.touch(self.now, false);
        self.save_inode(&ino)?;
        npi.set_nlink(npi.nlink() + 1);
        npi.touch(self.now, true);
        self.save_inode(&npi)?;
        self.log.push(format!("ln {from} {to}: inode {}", e.id));
        Ok(())
    }

    pub fn mkdir(&mut self, path: &str, attrs: Attrs) -> Result<()> {
        self.op(|ed| ed.mkdir_inner(path, attrs))
    }

    fn mkdir_inner(&mut self, path: &str, attrs: Attrs) -> Result<()> {
        let (parent, name, e) = self.resolve(path)?;
        ensure!(e.is_none(), "{path}: already exists");
        let mut pino = self.check_parent(parent, path)?;
        let ino = self.new_inode(&pino, &name, S_IFDIR | 0o755, attrs)?;
        self.save_inode(&ino)?;
        self.link_child(&mut pino, &name, ino.id, DT_DIR)?;
        self.v()?.counts[1] += 1;
        self.log.push(format!("mkdir {path}: new inode {}", ino.id));
        Ok(())
    }

    /// Remove a file, symlink or empty directory.
    pub fn rm(&mut self, path: &str) -> Result<()> {
        self.op(|ed| ed.rm_inner(path))
    }

    fn rm_inner(&mut self, path: &str) -> Result<()> {
        let (parent, e, ino) = self.existing(path)?;
        let mut pino = self.check_parent(parent, path)?;
        self.note_touch(&ino, true)?;
        let recs = self.records(e.id)?;
        for (k, _) in &recs {
            let t = key_id(k).1;
            ensure!(matches!(t, T_INODE | T_XATTR | T_DSTREAM_ID | T_FILE_EXTENT), "{path}: has records of type {t} (hard links, directory entries or other features this editor does not remove)");
        }
        if !ino.is_dir() {
            ensure!(ino.nlink() == 1, "{path}: has {} hard links (not supported)", ino.nlink());
        }
        let private = ino.private_id();
        let mut freed = 0;
        if ino.dstream().is_some() || self.dstream_refs(private)?.is_some() {
            let refs = self.dstream_refs(private)?;
            ensure!(refs.unwrap_or(1) == 1, "{path}: its data stream is shared ({refs:?} references)");
            freed += self.free_stream(private, e.id)?;
            if refs.is_some() {
                self.del(&hdr(private, T_DSTREAM_ID).to_le_bytes())?;
            }
        }
        for (k, v) in &recs {
            if key_id(k).1 == T_XATTR && r16(v, 0) & XATTR_DATA_STREAM != 0 {
                freed += self.drop_stream(r64(v, 4), e.id)?;
            }
        }
        for (k, _) in self.records(e.id)? {
            self.del(&k)?;
        }
        self.del(&e.key)?;
        pino.set_nlink(pino.nlink() - 1);
        pino.touch(self.now, true);
        self.save_inode(&pino)?;
        let slot = match ino.mode() & S_IFMT {
            S_IFREG => 0,
            S_IFDIR => 1,
            S_IFLNK => 2,
            _ => 3,
        };
        self.v()?.counts[slot] -= 1;
        self.log.push(format!("rm {path}: inode {} removed, {freed} block(s) freed", e.id));
        Ok(())
    }

    pub fn chmod(&mut self, path: &str, mode: u16) -> Result<()> {
        self.op(|ed| ed.chmod_inner(path, mode))
    }

    fn chmod_inner(&mut self, path: &str, mode: u16) -> Result<()> {
        let (_, e, mut ino) = self.existing(path)?;
        let old = ino.mode();
        w16(&mut ino.base, 80, old & S_IFMT | mode & 0o7777);
        ino.touch(self.now, false);
        self.save_inode(&ino)?;
        self.log.push(format!("chmod {path}: {:o} -> {:o} (inode {})", old & 0o7777, mode & 0o7777, e.id));
        Ok(())
    }

    pub fn chown(&mut self, path: &str, uid: u32, gid: u32) -> Result<()> {
        self.op(|ed| ed.chown_inner(path, uid, gid))
    }

    fn chown_inner(&mut self, path: &str, uid: u32, gid: u32) -> Result<()> {
        let (_, e, mut ino) = self.existing(path)?;
        let old = (ino.uid(), ino.gid());
        w32(&mut ino.base, 72, uid);
        w32(&mut ino.base, 76, gid);
        ino.touch(self.now, false);
        self.save_inode(&ino)?;
        self.log.push(format!("chown {path}: {}:{} -> {uid}:{gid} (inode {})", old.0, old.1, e.id));
        Ok(())
    }

    fn check_xattr_name(name: &str) -> Result<()> {
        ensure!(!name.is_empty() && name.len() < 255 && !name.contains('\0'), "xattr name {name:?}: 1..254 bytes, no NUL");
        ensure!(![SYMLINK_EA, DECMPFS_EA, RSRC_EA].contains(&name) && !name.starts_with("com.apple.fs."), "xattr {name}: owned by the file system (compression, symlinks, resource forks); not editable");
        Ok(())
    }

    pub fn xattr_set(&mut self, path: &str, name: &str, data: &[u8]) -> Result<()> {
        self.op(|ed| ed.xattr_set_inner(path, name, data))
    }

    fn xattr_set_inner(&mut self, path: &str, name: &str, data: &[u8]) -> Result<()> {
        Self::check_xattr_name(name)?;
        ensure!(data.len() <= XATTR_MAX_EMBEDDED, "xattr {name}: {} bytes; values over {XATTR_MAX_EMBEDDED} bytes (stream xattrs) are not supported", data.len());
        let (_, e, mut ino) = self.existing(path)?;
        let replaced = self.drop_xattr(e.id, name)?;
        let mut v = XATTR_DATA_EMBEDDED.to_le_bytes().to_vec();
        v.extend_from_slice(&(data.len() as u16).to_le_bytes());
        v.extend_from_slice(data);
        self.put(&xattr_key(e.id, name), v)?;
        if name == SECURITY_EA {
            ino.set_flags(ino.flags() | INODE_HAS_SECURITY_EA);
        }
        if name == FINDER_INFO_EA {
            ino.set_flags(ino.flags() | INODE_HAS_FINDER_INFO);
        }
        ino.touch(self.now, false);
        self.save_inode(&ino)?;
        self.log.push(format!("xattr set {path} {name}: {} bytes{}", data.len(), if replaced { " (replaced)" } else { "" }));
        Ok(())
    }

    pub fn xattr_rm(&mut self, path: &str, name: &str) -> Result<()> {
        self.op(|ed| ed.xattr_rm_inner(path, name))
    }

    fn xattr_rm_inner(&mut self, path: &str, name: &str) -> Result<()> {
        Self::check_xattr_name(name)?;
        let (_, e, mut ino) = self.existing(path)?;
        ensure!(self.drop_xattr(e.id, name)?, "{path}: no xattr {name}");
        if name == SECURITY_EA {
            ino.set_flags(ino.flags() & !INODE_HAS_SECURITY_EA);
        }
        if name == FINDER_INFO_EA && ino.xfield(XF_FINDER_INFO).is_none() {
            ino.set_flags(ino.flags() & !INODE_HAS_FINDER_INFO);
        }
        ino.touch(self.now, false);
        self.save_inode(&ino)?;
        self.log.push(format!("xattr rm {path} {name}"));
        Ok(())
    }

    /// Entries of a directory: (name, inode, kind letter).
    pub fn ls(&mut self, path: &str) -> Result<Vec<(String, u64, char)>> {
        let id = if path.trim_matches('/').is_empty() {
            ROOT_DIR
        } else {
            let (_, _, e) = self.resolve_ex(path, true)?;
            e.with_context(|| format!("{path}: not found"))?.id
        };
        let mut out: Vec<_> = self.entries(id)?.into_iter().map(|e| (e.name, e.id, match e.kind { 4 => 'd', 8 => '-', 10 => 'l', _ => '?' })).collect();
        out.sort();
        Ok(out)
    }

    /// Human-readable description of a path (read-only).
    pub fn stat(&mut self, path: &str) -> Result<String> {
        let (_, _, e) = self.resolve(path)?;
        let e = e.with_context(|| format!("{path}: not found"))?;
        let ino = self.inode(e.id)?;
        let mut s = format!(
            "{path}: inode {} parent {} private {} mode {:o} uid {} gid {} nlink {} flags {:#x} bsd {:#x} prot {} wgen {}",
            e.id,
            ino.parent(),
            ino.private_id(),
            ino.mode(),
            ino.uid(),
            ino.gid(),
            ino.nlink(),
            ino.flags(),
            ino.bsd(),
            r32(&ino.base, 60),
            r32(&ino.base, 64)
        );
        for (t, f, d) in &ino.xf {
            s += &format!("\n  xfield type {t} flags {f:#x} {} bytes", d.len());
        }
        if let Some(d) = ino.dstream() {
            s += &format!("\n  dstream size {} alloced {} crypto {}", d.size, d.alloced, d.crypto);
        }
        for (k, v) in self.records(e.id)? {
            let t = key_id(&k).1;
            if t == T_XATTR {
                s += &format!("\n  xattr {} flags {:#x} {} bytes", nul_str(&k[10..]), r16(&v, 0), r16(&v, 2));
            } else if t == T_FILE_EXTENT {
                s += &format!("\n  extent @{} len {} block {}", r64(&k, 8), r64(&v, 0) & 0x00FF_FFFF_FFFF_FFFF, r64(&v, 8));
            } else if t != T_INODE {
                s += &format!("\n  record type {t}, {} bytes", v.len());
            }
        }
        Ok(s)
    }
}
