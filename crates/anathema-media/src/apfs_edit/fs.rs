//! File-system records and the edit operations (Apple File System Reference, "File-System Objects",
//! "Data Streams", "Extended Fields", "Extended Attributes").

use super::*;
use crate::apfs_write::{fold_key, name_hash};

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
const INODE_HAS_SECURITY_EA: u64 = 0x40;
const INODE_IS_SPARSE: u64 = 0x200;
const INODE_HAS_RSRC_FORK: u64 = 0x4000;
const INODE_NO_RSRC_FORK: u64 = 0x8000;
const INODE_HAS_UNCOMPRESSED_SIZE: u64 = 0x40000;
const INODE_SNAPSHOT_COW_EXEMPTION: u64 = 0x400000;
const UF_COMPRESSED: u32 = 0x20;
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

/// Parsed `[--mode OCTAL] [--owner U:G]` of a create.
#[derive(Clone, Copy, Debug, Default)]
pub struct Attrs {
    pub mode: Option<u16>,
    pub owner: Option<(u32, u32)>,
}

impl Editor {
    fn v(&mut self) -> Result<&mut Vol> {
        self.vol.as_mut().context("no volume selected")
    }

    pub fn get(&mut self, k: &[u8]) -> Result<Option<Vec<u8>>> {
        let v = self.vol.as_mut().context("no volume selected")?;
        v.fs.get(&mut Virt { dev: &self.dev, omap: &mut v.omap, xid: self.ck.xid }, k)
    }

    fn put(&mut self, k: &[u8], val: Vec<u8>) -> Result<()> {
        let v = self.vol.as_mut().context("no volume selected")?;
        v.fs.insert(&mut Virt { dev: &self.dev, omap: &mut v.omap, xid: self.ck.xid }, k, val)?;
        Ok(())
    }

    fn del(&mut self, k: &[u8]) -> Result<Vec<u8>> {
        let v = self.vol.as_mut().context("no volume selected")?;
        v.fs.remove(&mut Virt { dev: &self.dev, omap: &mut v.omap, xid: self.ck.xid }, k)?.with_context(|| format!("internal: record {:02x?} vanished", &k[..k.len().min(16)]))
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
            .map(|(k, v)| {
                let name = nul_str(&k[if hashed { 12 } else { 10 }..]);
                Entry { name, id: r64(&v, 0), kind: r16(&v, 16) & 0xF, key: k }
            })
            .collect())
    }

    fn find(&mut self, dir: u64, name: &str) -> Result<Option<Entry>> {
        let ci = self.v()?.case_insensitive;
        let es = self.entries(dir)?;
        if let Some(e) = es.iter().find(|e| e.name == name) {
            return Ok(Some(e.clone()));
        }
        if ci {
            let f = fold_key(name);
            return Ok(es.into_iter().find(|e| fold_key(&e.name) == f));
        }
        Ok(None)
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

    fn existing(&mut self, path: &str) -> Result<(u64, Entry, Inode)> {
        let (parent, _, e) = self.resolve(path)?;
        let e = e.with_context(|| format!("{path}: not found"))?;
        let ino = self.inode(e.id)?;
        ensure!(e.id >= MIN_USER_INO && ino.flags() & INODE_IS_APFS_PRIVATE == 0, "{path}: special or private inode {}", e.id);
        Ok((parent, e, ino))
    }

    fn check_parent(&mut self, parent: u64, path: &str) -> Result<Inode> {
        let p = self.inode(parent)?;
        ensure!(p.is_dir(), "{path}: parent is not a directory");
        ensure!(p.flags() & INODE_MAINTAIN_DIR_STATS == 0, "{path}: the parent directory keeps directory statistics (not supported)");
        Ok(p)
    }

    /// Write `data` to new blocks owned by stream `owner`: file-extent and extent-reference records.
    fn write_stream(&mut self, owner: u64, data: &[u8]) -> Result<u64> {
        let bs = self.dev.bs as u64;
        let mut left = (data.len() as u64).div_ceil(bs);
        let total = left;
        let mut logical = 0u64;
        while left > 0 {
            let (s, n) = self.sm.alloc_run(&self.dev, left)?;
            let lo = (logical * bs) as usize;
            let hi = (((logical + n) * bs) as usize).min(data.len());
            let mut buf = data[lo..hi].to_vec();
            buf.resize((n * bs) as usize, 0);
            self.dev.stage(s, buf)?;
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

    /// Remove the file extents of stream `owner` and release their blocks (only unshared extents).
    fn free_stream(&mut self, owner: u64) -> Result<u64> {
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
            ensure!(refcnt == 1 && r64(&rv, 8) == owner, "stream {owner}: extent at {p} is shared (refcount {refcnt}, owner {}); cloned files are not supported", r64(&rv, 8));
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

    /// Drop an xattr record, releasing its stream if it has one.
    fn drop_xattr(&mut self, id: u64, name: &str) -> Result<bool> {
        let Some(v) = self.xattr_val(id, name)? else { return Ok(false) };
        if r16(&v, 0) & XATTR_DATA_STREAM != 0 {
            let sid = r64(&v, 4);
            self.free_stream(sid)?;
            for (k, _) in self.records(sid)? {
                self.del(&k)?;
            }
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
        let (u, g) = attrs.owner.unwrap_or((0, parent.gid()));
        w32(&mut b, 72, u);
        w32(&mut b, 76, g);
        w16(&mut b, 80, mode);
        let mut nm = name.as_bytes().to_vec();
        nm.push(0);
        Ok(Inode { id, base: b, xf: vec![(XF_NAME, XF_DO_NOT_COPY, nm)], used_incl_hdrs: false })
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
        let (parent, name, e) = self.resolve(path)?;
        let mut pino = self.check_parent(parent, path)?;
        let bs = self.dev.bs as u64;
        match e {
            Some(e) => {
                let mut ino = self.inode(e.id)?;
                ensure!(ino.is_file() && e.id >= MIN_USER_INO && ino.flags() & INODE_IS_APFS_PRIVATE == 0, "{path}: exists and is not a regular file");
                self.note_touch(&ino, false)?;
                let private = ino.private_id();
                let old = ino.dstream();
                let mut freed = 0;
                if old.is_some() || self.dstream_refs(private)?.is_some() {
                    let refs = self.dstream_refs(private)?;
                    ensure!(refs.unwrap_or(1) == 1, "{path}: its data stream is shared ({refs:?} references)");
                    freed += self.free_stream(private)?;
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
                let nb = if data.is_empty() { 0 } else { self.write_stream(private, data)? };
                if nb > 0 {
                    let o = old.unwrap_or_default();
                    ino.set_dstream(Dstream { size: data.len() as u64, alloced: nb * bs, crypto: o.crypto, written: o.written + data.len() as u64, read: o.read });
                    self.put(&hdr(private, T_DSTREAM_ID).to_le_bytes(), 1u32.to_le_bytes().to_vec())?;
                } else {
                    ino.drop_xfield(XF_DSTREAM);
                    if self.dstream_refs(private)?.is_some() {
                        self.del(&hdr(private, T_DSTREAM_ID).to_le_bytes())?;
                    }
                }
                if let Some(m) = attrs.mode {
                    w16(&mut ino.base, 80, S_IFREG | (m & 0o7777));
                }
                if let Some((u, g)) = attrs.owner {
                    w32(&mut ino.base, 72, u);
                    w32(&mut ino.base, 76, g);
                }
                ino.touch(self.now, true);
                self.save_inode(&ino)?;
                self.log.push(format!("put {path}: replaced inode {} ({} -> {} bytes, {freed} block(s) freed, {nb} written)", e.id, old.map_or(0, |d| d.size), data.len()));
            }
            None => {
                let mode = S_IFREG | attrs.mode.unwrap_or(0o644) & 0o7777;
                let mut ino = self.new_inode(&pino, &name, mode, attrs)?;
                let nb = if data.is_empty() { 0 } else { self.write_stream(ino.id, data)? };
                if nb > 0 {
                    ino.set_dstream(Dstream { size: data.len() as u64, alloced: nb * bs, written: data.len() as u64, ..Default::default() });
                    self.put(&hdr(ino.id, T_DSTREAM_ID).to_le_bytes(), 1u32.to_le_bytes().to_vec())?;
                }
                self.save_inode(&ino)?;
                self.link_child(&mut pino, &name, ino.id, DT_REG)?;
                self.v()?.counts[0] += 1;
                self.log.push(format!("put {path}: new inode {} ({} bytes, {nb} block(s))", ino.id, data.len()));
            }
        }
        Ok(())
    }

    pub fn mkdir(&mut self, path: &str, attrs: Attrs) -> Result<()> {
        let (parent, name, e) = self.resolve(path)?;
        ensure!(e.is_none(), "{path}: already exists");
        let mut pino = self.check_parent(parent, path)?;
        let ino = self.new_inode(&pino, &name, S_IFDIR | attrs.mode.unwrap_or(0o755) & 0o7777, attrs)?;
        self.save_inode(&ino)?;
        self.link_child(&mut pino, &name, ino.id, DT_DIR)?;
        self.v()?.counts[1] += 1;
        self.log.push(format!("mkdir {path}: new inode {}", ino.id));
        Ok(())
    }

    /// Remove a file, symlink or empty directory.
    pub fn rm(&mut self, path: &str) -> Result<()> {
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
            freed += self.free_stream(private)?;
            if refs.is_some() {
                self.del(&hdr(private, T_DSTREAM_ID).to_le_bytes())?;
            }
        }
        for (k, v) in &recs {
            if key_id(k).1 == T_XATTR && r16(v, 0) & XATTR_DATA_STREAM != 0 {
                let sid = r64(v, 4);
                freed += self.free_stream(sid)?;
                for (sk, _) in self.records(sid)? {
                    self.del(&sk)?;
                }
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
        let (_, e, mut ino) = self.existing(path)?;
        let old = ino.mode();
        w16(&mut ino.base, 80, old & S_IFMT | mode & 0o7777);
        ino.touch(self.now, false);
        self.save_inode(&ino)?;
        self.log.push(format!("chmod {path}: {:o} -> {:o} (inode {})", old & 0o7777, mode & 0o7777, e.id));
        Ok(())
    }

    pub fn chown(&mut self, path: &str, uid: u32, gid: u32) -> Result<()> {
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
