//! A macOS root being edited, plus the ownership table that a root-run script would have left in the filesystem.
//! Paths handed to the methods are absolute-in-tree ("/System/Library/..."); table keys are the symlink-resolved form
//! of the same.
//!
//! The root lives in one of two places. `Backend::Host` is a host directory (the original way: symlinks, hard links
//! and renames are the host's). `Backend::Mem` is an in-memory tree of names whose file contents stay in host files
//! (or in memory once edited): nothing of Apple's naming has to exist on the host, which is what a Windows host
//! needs. Every query and edit below goes through the same small set of backend operations, so both give the same
//! result for the same script.

use anyhow::{bail, Context, Result};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Meta {
    pub uid: u32,
    pub gid: u32,
    pub mode: u32,
    pub flags: u32,
}

/// What a new file is made of.
pub enum Content {
    /// a host file with a few byte ranges replaced (made on the fly, never copied: a patched dyld cache)
    Patched(Arc<Patched>),
    /// a copy of this host file
    Copy(PathBuf),
    /// this host file itself (moved into a host tree; referenced from a memory tree)
    Move(PathBuf),
    Bytes(Vec<u8>),
}

/// Where the bytes of a file in a memory tree are.
/// `len` bytes made of `base` (from `base_off`) with `edits` laid over them: a file that differs from one already on
/// disk in a few places (the patched and re-signed dyld caches) is described, not copied. Bytes past the base's end
/// that no edit covers are zeros.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Patched {
    pub base: PathBuf,
    pub base_off: u64,
    pub base_len: u64,
    pub len: u64,
    /// (offset, bytes), sorted, not overlapping
    pub edits: Vec<(u64, Vec<u8>)>,
}

impl Patched {
    /// Fills `buf` with the bytes at `off`.
    pub fn read_at(&self, f: &fs::File, off: u64, buf: &mut [u8]) -> Result<()> {
        let end = off + buf.len() as u64;
        anyhow::ensure!(end <= self.len, "read past the end of a patched file");
        buf.fill(0);
        if off < self.base_len {
            let n = (self.base_len - off).min(buf.len() as u64) as usize;
            read_exact_at(f, &mut buf[..n], self.base_off + off)?;
        }
        let i = self.edits.partition_point(|(o, b)| o + b.len() as u64 <= off);
        for (o, b) in &self.edits[i..] {
            if *o >= end {
                break;
            }
            let (a, z) = ((*o).max(off), (o + b.len() as u64).min(end));
            buf[(a - off) as usize..(z - off) as usize].copy_from_slice(&b[(a - o) as usize..(z - o) as usize]);
        }
        Ok(())
    }

    /// The suffix of a file that describes a patched file in a payload folder (root-apply places the patched file at
    /// the name without it).
    pub const SUFFIX: &'static str = ".anathema-patched";

    /// `ANAPATCH1`, then little-endian: base path length and bytes, base_off, base_len, len, edit count, and per edit
    /// offset, length and bytes.
    pub fn encode(&self) -> Vec<u8> {
        let mut v = b"ANAPATCH1".to_vec();
        let base = self.base.to_string_lossy();
        for n in [base.len() as u64] {
            v.extend(n.to_le_bytes());
        }
        v.extend(base.as_bytes());
        for n in [self.base_off, self.base_len, self.len, self.edits.len() as u64] {
            v.extend(n.to_le_bytes());
        }
        for (o, b) in &self.edits {
            v.extend(o.to_le_bytes());
            v.extend((b.len() as u64).to_le_bytes());
            v.extend(b);
        }
        v
    }

    pub fn decode(d: &[u8]) -> Result<Patched> {
        anyhow::ensure!(d.starts_with(b"ANAPATCH1"), "not a patched-file description");
        fn take<'a>(d: &'a [u8], at: &mut usize, n: usize) -> Result<&'a [u8]> {
            let b = d.get(*at..*at + n).context("patched-file description cut short")?;
            *at += n;
            Ok(b)
        }
        fn u(d: &[u8], at: &mut usize) -> Result<u64> {
            Ok(u64::from_le_bytes(take(d, at, 8)?.try_into().unwrap()))
        }
        let mut at = 9usize;
        let n = u(d, &mut at)? as usize;
        let base = PathBuf::from(String::from_utf8(take(d, &mut at, n)?.to_vec())?);
        let (base_off, base_len, len, count) = (u(d, &mut at)?, u(d, &mut at)?, u(d, &mut at)?, u(d, &mut at)?);
        let mut edits = Vec::new();
        for _ in 0..count {
            let o = u(d, &mut at)?;
            let l = u(d, &mut at)? as usize;
            edits.push((o, take(d, &mut at, l)?.to_vec()));
        }
        anyhow::ensure!(at == d.len(), "trailing bytes in a patched-file description");
        Ok(Patched { base, base_off, base_len, len, edits })
    }

    /// A reader over the whole file.
    pub fn reader(self: &Arc<Self>) -> Result<PatchedReader> {
        let f = fs::File::open(&self.base).with_context(|| format!("opening {}", self.base.display()))?;
        Ok(PatchedReader { p: self.clone(), f, pos: 0 })
    }
}

fn read_exact_at(f: &fs::File, buf: &mut [u8], off: u64) -> Result<()> {
    #[cfg(unix)]
    std::os::unix::fs::FileExt::read_exact_at(f, buf, off)?;
    #[cfg(windows)]
    {
        let mut done = 0;
        while done < buf.len() {
            let n = std::os::windows::fs::FileExt::seek_read(f, &mut buf[done..], off + done as u64)?;
            anyhow::ensure!(n > 0, "short read");
            done += n;
        }
    }
    Ok(())
}

pub struct PatchedReader {
    p: Arc<Patched>,
    f: fs::File,
    pos: u64,
}

impl std::io::Read for PatchedReader {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = (self.p.len - self.pos).min(buf.len() as u64) as usize;
        if n == 0 {
            return Ok(0);
        }
        self.p.read_at(&self.f, self.pos, &mut buf[..n]).map_err(|e| std::io::Error::other(format!("{e:#}")))?;
        self.pos += n as u64;
        Ok(n)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Data {
    /// a host file with edits laid over it (see [`Patched`])
    Patched(Arc<Patched>),
    /// the whole host file
    Path(PathBuf),
    /// `len` bytes of the host file from `off` (the x86_64 slice of a fat file)
    Slice(PathBuf, u64, u64),
    Bytes(Arc<[u8]>),
}

impl Data {
    pub fn read(&self) -> Result<Vec<u8>> {
        match self {
            Data::Path(p) => fs::read(p).with_context(|| format!("reading {}", p.display())),
            Data::Slice(p, off, len) => {
                use std::io::{Read, Seek, SeekFrom};
                let mut f = fs::File::open(p).with_context(|| format!("opening {}", p.display()))?;
                f.seek(SeekFrom::Start(*off))?;
                let mut v = vec![0u8; *len as usize];
                f.read_exact(&mut v).with_context(|| format!("reading {} bytes at {off} of {}", len, p.display()))?;
                Ok(v)
            }
            Data::Bytes(b) => Ok(b.to_vec()),
            Data::Patched(p) => {
                let mut v = Vec::with_capacity(p.len as usize);
                std::io::Read::read_to_end(&mut p.reader()?, &mut v)?;
                Ok(v)
            }
        }
    }

    pub fn len(&self) -> Result<u64> {
        Ok(match self {
            Data::Path(p) => fs::metadata(p).with_context(|| format!("reading {}", p.display()))?.len(),
            Data::Slice(_, _, len) => *len,
            Data::Bytes(b) => b.len() as u64,
            Data::Patched(p) => p.len,
        })
    }

    pub fn is_empty(&self) -> Result<bool> {
        Ok(self.len()? == 0)
    }
}

/// One file's content. Several names share an inode when they are hard links.
#[derive(Clone, Debug)]
pub struct Inode {
    pub data: Data,
    /// nanoseconds since 1970 when the content came with a time (the installer's); None for content made here
    pub mtime: Option<u64>,
}

#[derive(Clone, Debug)]
pub enum Node {
    Dir(BTreeSet<String>),
    File(usize),
    Link(String),
}

/// A root held in memory: names in `nodes` (keys "/", "/System", ...), file contents in `inodes`.
#[derive(Default, Clone, Debug)]
pub struct MemFs {
    nodes: HashMap<String, Node>,
    inodes: Vec<Inode>,
    /// extended attributes by name (only when a build carries them): they go with a rename, and a name that is
    /// removed or replaced by a new file loses them, as on a real file system
    xattrs: HashMap<String, Vec<(String, Vec<u8>)>>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Ty {
    Dir,
    File,
    Link,
    Other,
}

fn parent_and_name(key: &str) -> (String, String) {
    (dirname(key), basename(key))
}

impl MemFs {
    pub fn new() -> MemFs {
        let mut nodes = HashMap::new();
        nodes.insert("/".to_string(), Node::Dir(BTreeSet::new()));
        MemFs { nodes, inodes: Vec::new(), xattrs: HashMap::new() }
    }

    pub fn node(&self, key: &str) -> Option<&Node> {
        self.nodes.get(key)
    }

    pub fn inode(&self, i: usize) -> &Inode {
        &self.inodes[i]
    }

    pub fn inode_count(&self) -> usize {
        self.inodes.len()
    }

    pub fn add_inode(&mut self, data: Data, mtime: Option<u64>) -> usize {
        self.inodes.push(Inode { data, mtime });
        self.inodes.len() - 1
    }

    fn attach(&mut self, key: &str, n: Node) -> Result<()> {
        if self.nodes.contains_key(key) {
            bail!("{key} exists");
        }
        let (parent, name) = parent_and_name(key);
        match self.nodes.get_mut(&parent) {
            Some(Node::Dir(c)) => {
                c.insert(name);
            }
            Some(_) => bail!("{parent} is not a directory"),
            None => bail!("{parent} does not exist"),
        }
        self.nodes.insert(key.to_string(), n);
        Ok(())
    }

    /// Adds a name; its parent must be a directory already.
    pub fn add(&mut self, key: &str, n: Node) -> Result<()> {
        self.attach(key, n)
    }

    pub fn set_xattrs(&mut self, key: &str, x: Vec<(String, Vec<u8>)>) {
        if x.is_empty() {
            self.xattrs.remove(key);
        } else {
            self.xattrs.insert(key.to_string(), x);
        }
    }

    pub fn xattrs(&self, key: &str) -> &[(String, Vec<u8>)] {
        self.xattrs.get(key).map(Vec::as_slice).unwrap_or(&[])
    }

    fn detach(&mut self, key: &str) -> Option<Node> {
        let n = self.nodes.remove(key)?;
        self.xattrs.remove(key);
        let (parent, name) = parent_and_name(key);
        if let Some(Node::Dir(c)) = self.nodes.get_mut(&parent) {
            c.remove(&name);
        }
        Some(n)
    }

    fn ty(&self, key: &str) -> Option<Ty> {
        self.nodes.get(key).map(|n| match n {
            Node::Dir(_) => Ty::Dir,
            Node::File(_) => Ty::File,
            Node::Link(_) => Ty::Link,
        })
    }

    /// Every key at or below `key` (pre-order).
    fn keys_under(&self, key: &str) -> Vec<String> {
        let mut out = vec![key.to_string()];
        if let Some(Node::Dir(c)) = self.nodes.get(key) {
            for n in c {
                out.extend(self.keys_under(&join(key, n)));
            }
        }
        out
    }
}

enum Backend {
    Host(PathBuf),
    Mem(MemFs),
}

pub struct Tree {
    be: Backend,
    base: HashMap<String, Meta>,
    table: HashMap<String, Meta>,
    touched: BTreeSet<String>,
}

pub fn join(dir: &str, name: &str) -> String {
    if dir.ends_with('/') {
        format!("{dir}{name}")
    } else {
        format!("{dir}/{name}")
    }
}

pub fn dirname(key: &str) -> String {
    match key.rfind('/') {
        Some(0) | None => "/".to_string(),
        Some(i) => key[..i].to_string(),
    }
}

pub fn basename(key: &str) -> String {
    key.trim_end_matches('/').rsplit('/').next().unwrap_or("").to_string()
}

fn comps(p: &str) -> Vec<String> {
    p.split('/').filter(|c| !c.is_empty()).map(str::to_string).collect()
}

fn key_of(cur: &[String]) -> String {
    if cur.is_empty() {
        "/".to_string()
    } else {
        format!("/{}", cur.join("/"))
    }
}

fn under(k: &str, prefix: &str) -> bool {
    prefix == "/" || k == prefix || (k.starts_with(prefix) && k.as_bytes().get(prefix.len()) == Some(&b'/'))
}

#[cfg(unix)]
fn host_mode(md: &fs::Metadata) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    md.permissions().mode() & 0o7777
}

#[cfg(not(unix))]
fn host_mode(md: &fs::Metadata) -> u32 {
    if md.is_dir() {
        0o755
    } else {
        0o644
    }
}

/// Symlink resolution as the kernel does it: absolute targets restart at the root, `..` never climbs above it, at
/// most 40 links (past that the key reached so far comes back, with `true`). `link` says whether a key (whose
/// parents are already resolved) is a symlink, and its target.
fn resolve_in(p: &str, follow_last: bool, link: &dyn Fn(&str) -> Option<String>) -> (String, bool) {
    let mut work: Vec<String> = comps(p).into_iter().rev().collect();
    let mut cur: Vec<String> = Vec::new();
    let mut hops = 0;
    while let Some(c) = work.pop() {
        if c == "." {
            continue;
        }
        if c == ".." {
            cur.pop();
            continue;
        }
        cur.push(c);
        if work.is_empty() && !follow_last {
            break;
        }
        if let Some(t) = link(&key_of(&cur)) {
            hops += 1;
            if hops > 40 {
                return (key_of(&cur), true);
            }
            cur.pop();
            if t.starts_with('/') {
                cur.clear();
            }
            for x in comps(&t).into_iter().rev() {
                work.push(x);
            }
        }
    }
    (key_of(&cur), false)
}

impl MemFs {
    fn raw_link(&self, key: &str) -> Option<String> {
        match self.nodes.get(key) {
            Some(Node::Link(t)) => Some(t.clone()),
            _ => None,
        }
    }

    /// The node a host path lookup of `key` reaches: symlinks in the parent components are followed, as the host
    /// does for every path it is handed.
    fn lookup(&self, key: &str) -> Option<(String, &Node)> {
        let (real, looped) = resolve_in(key, false, &|k| self.raw_link(k));
        if looped {
            // the host says ELOOP
            return None;
        }
        let n = self.nodes.get(&real)?;
        Some((real, n))
    }
}

impl Tree {
    /// A tree on the host, under `root`.
    pub fn new(root: &Path, base: HashMap<String, Meta>) -> Tree {
        Tree { be: Backend::Host(root.to_path_buf()), base, table: HashMap::new(), touched: BTreeSet::new() }
    }

    /// A tree in memory.
    pub fn in_memory(fs: MemFs, base: HashMap<String, Meta>) -> Tree {
        Tree { be: Backend::Mem(fs), base, table: HashMap::new(), touched: BTreeSet::new() }
    }

    pub fn mem(&self) -> Option<&MemFs> {
        match &self.be {
            Backend::Mem(m) => Some(m),
            Backend::Host(_) => None,
        }
    }

    pub fn into_mem(self) -> Option<MemFs> {
        match self.be {
            Backend::Mem(m) => Some(m),
            Backend::Host(_) => None,
        }
    }

    pub fn host(&self, key: &str) -> PathBuf {
        let Backend::Host(root) = &self.be else { return PathBuf::from(key) };
        let rel = key.trim_start_matches('/');
        if rel.is_empty() {
            root.clone()
        } else {
            root.join(rel)
        }
    }

    // ---- the backend operations (keys, never following a symlink in the last component)

    fn lty(&self, key: &str) -> Option<Ty> {
        match &self.be {
            Backend::Host(_) => fs::symlink_metadata(self.host(key)).ok().map(|m| {
                let ft = m.file_type();
                if ft.is_symlink() {
                    Ty::Link
                } else if ft.is_dir() {
                    Ty::Dir
                } else if ft.is_file() {
                    Ty::File
                } else {
                    Ty::Other
                }
            }),
            Backend::Mem(m) => m.lookup(key).map(|(_, n)| match n {
                Node::Dir(_) => Ty::Dir,
                Node::File(_) => Ty::File,
                Node::Link(_) => Ty::Link,
            }),
        }
    }

    /// The type after following symlinks all the way (what `fs::metadata` says).
    fn ty_follow(&self, key: &str) -> Option<Ty> {
        match &self.be {
            Backend::Host(_) => fs::metadata(self.host(key)).ok().map(|m| if m.is_dir() { Ty::Dir } else if m.is_file() { Ty::File } else { Ty::Other }),
            Backend::Mem(m) => {
                let k = self.resolve(key, true);
                m.ty(&k).filter(|t| *t != Ty::Link)
            }
        }
    }

    fn read_link_key(&self, key: &str) -> Option<String> {
        match &self.be {
            Backend::Host(_) => fs::read_link(self.host(key)).ok().map(|t| t.to_string_lossy().replace('\\', "/")),
            Backend::Mem(m) => match m.lookup(key) {
                Some((_, Node::Link(t))) => Some(t.clone()),
                _ => None,
            },
        }
    }

    fn names(&self, key: &str) -> Vec<String> {
        let mut v: Vec<String> = match &self.be {
            Backend::Host(_) => match fs::read_dir(self.host(key)) {
                Ok(rd) => rd.filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().into_owned()).collect(),
                Err(_) => Vec::new(),
            },
            Backend::Mem(m) => match m.nodes.get(key) {
                Some(Node::Dir(c)) => c.iter().cloned().collect(),
                _ => Vec::new(),
            },
        };
        v.sort();
        v
    }

    fn create_dir(&mut self, key: &str) -> Result<()> {
        match &mut self.be {
            Backend::Host(_) => fs::create_dir(self.host(key)).with_context(|| format!("mkdir {key}")),
            Backend::Mem(m) => m.attach(key, Node::Dir(BTreeSet::new())).with_context(|| format!("mkdir {key}")),
        }
    }

    /// `unlink`: a file or a symlink, never a directory.
    fn remove_file(&mut self, key: &str) -> Result<()> {
        match self.lty(key) {
            None => bail!("removing {key}: not there"),
            Some(Ty::Dir) => bail!("removing {key}: is a directory"),
            _ => {}
        }
        match &mut self.be {
            Backend::Host(_) => fs::remove_file(self.host(key)).with_context(|| format!("removing {key}")),
            Backend::Mem(m) => {
                m.detach(key);
                Ok(())
            }
        }
    }

    /// `rmdir`: only an empty directory.
    fn remove_dir(&mut self, key: &str) -> Result<()> {
        match &mut self.be {
            Backend::Host(_) => fs::remove_dir(self.host(key)).with_context(|| format!("rmdir {key}")),
            Backend::Mem(m) => match m.nodes.get(key) {
                Some(Node::Dir(c)) if c.is_empty() && key != "/" => {
                    m.detach(key);
                    Ok(())
                }
                _ => bail!("rmdir {key}: not an empty directory"),
            },
        }
    }

    /// `rename(2)`: replaces a file at `dst`, or an empty directory when `src` is a directory.
    fn rename(&mut self, src: &str, dst: &str) -> Result<()> {
        match &mut self.be {
            Backend::Host(_) => fs::rename(self.host(src), self.host(dst)).with_context(|| format!("mv {src} {dst}")),
            Backend::Mem(m) => {
                let st = m.ty(src).with_context(|| format!("mv {src} {dst}: no such file"))?;
                if src == dst {
                    return Ok(());
                }
                if st == Ty::Dir && under(dst, src) {
                    bail!("mv {src} {dst}: into itself");
                }
                // checked before anything changes: a failed rename leaves both names as they were
                if !matches!(m.nodes.get(&dirname(dst)), Some(Node::Dir(_))) {
                    bail!("mv {src} {dst}: no such directory");
                }
                match (st, m.nodes.get(dst)) {
                    (_, None) => {}
                    (Ty::Dir, Some(Node::Dir(c))) if c.is_empty() => {
                        m.detach(dst);
                    }
                    (Ty::Dir, Some(_)) => bail!("mv {src} {dst}: target exists"),
                    (_, Some(Node::Dir(_))) => bail!("mv {src} {dst}: target is a directory"),
                    (_, Some(_)) => {
                        m.detach(dst);
                    }
                }
                let keys = m.keys_under(src);
                let moved: Vec<(String, Vec<(String, Vec<u8>)>)> = keys.iter().filter_map(|k| m.xattrs.remove(k).map(|x| (format!("{dst}{}", &k[src.len()..]), x))).collect();
                let first = m.detach(src).expect("checked above");
                m.attach(dst, first).with_context(|| format!("mv {src} {dst}"))?;
                for k in keys.into_iter().skip(1) {
                    let n = m.nodes.remove(&k).expect("listed above");
                    m.nodes.insert(format!("{dst}{}", &k[src.len()..]), n);
                }
                m.xattrs.extend(moved);
                Ok(())
            }
        }
    }

    /// A new file at `key` (nothing may be there).
    fn put(&mut self, key: &str, c: Content) -> Result<()> {
        match &mut self.be {
            Backend::Host(_) => {
                let host = self.host(key);
                let tmp = host.with_file_name(format!("{}.m27new", basename(key)));
                let _ = fs::remove_file(&tmp);
                match c {
                    Content::Copy(src) => {
                        fs::copy(&src, &tmp).with_context(|| format!("copying {}", src.display()))?;
                    }
                    Content::Move(src) => {
                        if fs::rename(&src, &tmp).is_err() {
                            fs::copy(&src, &tmp).with_context(|| format!("copying {}", src.display()))?;
                            fs::remove_file(&src)?;
                        }
                    }
                    Content::Bytes(b) => {
                        let mut f = fs::File::create(&tmp).with_context(|| format!("creating {}", tmp.display()))?;
                        f.write_all(&b)?;
                    }
                    // a host tree holds real files: the patched one is written out
                    Content::Patched(p) => {
                        let mut f = fs::File::create(&tmp).with_context(|| format!("creating {}", tmp.display()))?;
                        std::io::copy(&mut p.reader()?, &mut f)?;
                    }
                }
                fs::rename(&tmp, &host).with_context(|| format!("installing {key}")).inspect_err(|_| {
                    let _ = fs::remove_file(&tmp);
                })
            }
            Backend::Mem(m) => {
                let data = match c {
                    Content::Copy(src) | Content::Move(src) => {
                        ensure_file(&src)?;
                        Data::Path(src)
                    }
                    Content::Bytes(b) => Data::Bytes(b.into()),
                    Content::Patched(p) => {
                        // the base may be on a partition, at an offset
                        if fs::metadata(&p.base).with_context(|| format!("reading {}", p.base.display()))?.is_dir() {
                            bail!("{} is a folder", p.base.display());
                        }
                        Data::Patched(p)
                    }
                };
                let i = m.add_inode(data, None);
                m.attach(key, Node::File(i))
            }
        }
    }

    fn make_symlink(&mut self, target: &str, key: &str) -> Result<()> {
        match &mut self.be {
            #[cfg(unix)]
            Backend::Host(_) => std::os::unix::fs::symlink(target, self.host(key)).with_context(|| format!("symlink {key}")),
            #[cfg(not(unix))]
            Backend::Host(_) => {
                let _ = target;
                eprintln!("warning: symlink {key} skipped on this host");
                Ok(())
            }
            Backend::Mem(m) => m.attach(key, Node::Link(target.to_string())).with_context(|| format!("symlink {key}")),
        }
    }

    fn read_key(&self, key: &str) -> Result<Vec<u8>> {
        match &self.be {
            Backend::Host(_) => {
                let h = self.host(key);
                fs::read(&h).with_context(|| format!("reading {}", h.display()))
            }
            Backend::Mem(m) => match m.nodes.get(key) {
                Some(Node::File(i)) => m.inodes[*i].data.read(),
                _ => bail!("reading {key}: not a file"),
            },
        }
    }

    /// Size of the file at `key` (symlinks followed).
    pub fn size(&self, p: &str) -> u64 {
        let key = self.resolve(p, true);
        match &self.be {
            Backend::Host(_) => fs::metadata(self.host(&key)).map(|m| m.len()).unwrap_or(0),
            Backend::Mem(m) => match m.nodes.get(&key) {
                Some(Node::File(i)) => m.inodes[*i].data.len().unwrap_or(0),
                _ => 0,
            },
        }
    }

    /// Resolve `p` to a real in-tree key. Symlinks (absolute targets are re-rooted at the tree) are followed in every
    /// component, and in the last one only when `follow_last`. `..` never climbs above the root.
    pub fn resolve(&self, p: &str, follow_last: bool) -> String {
        resolve_in(p, follow_last, &|k| if self.lty(k) == Some(Ty::Link) { self.read_link_key(k) } else { None }).0
    }

    // ---- queries

    pub fn lexists(&self, p: &str) -> bool {
        self.lty(&self.resolve(p, false)).is_some()
    }
    pub fn exists(&self, p: &str) -> bool {
        self.lty(&self.resolve(p, true)).is_some()
    }
    pub fn is_file(&self, p: &str) -> bool {
        self.ty_follow(&self.resolve(p, true)) == Some(Ty::File)
    }
    pub fn is_dir(&self, p: &str) -> bool {
        self.ty_follow(&self.resolve(p, true)) == Some(Ty::Dir)
    }
    /// Is there anything at this key (no symlink followed)?
    pub fn key_exists(&self, key: &str) -> bool {
        self.lty(key).is_some()
    }
    pub fn key_is_dir(&self, key: &str) -> bool {
        self.lty(key) == Some(Ty::Dir)
    }
    fn key_is_link(&self, key: &str) -> bool {
        self.lty(key) == Some(Ty::Link)
    }

    /// Sorted names inside directory `p`.
    pub fn list(&self, p: &str) -> Vec<String> {
        self.names(&self.resolve(p, true))
    }

    pub fn read(&self, p: &str) -> Result<Vec<u8>> {
        self.read_key(&self.resolve(p, true))
    }

    /// What is at `key` (no symlink followed): kind ('d', 'f', 'l', '?'), the link target, and for a file an id
    /// shared by all names of the same inode (the host's inode number, or the memory tree's inode index).
    pub fn entry(&self, key: &str) -> Option<(char, Option<String>, Option<u64>)> {
        let t = self.lty(key)?;
        Some(match t {
            Ty::Dir => ('d', None, None),
            Ty::Link => ('l', self.read_link_key(key), None),
            Ty::Other => ('?', None, None),
            Ty::File => {
                let id = match &self.be {
                    #[cfg(unix)]
                    Backend::Host(_) => {
                        use std::os::unix::fs::MetadataExt;
                        fs::symlink_metadata(self.host(key)).ok().map(|m| m.ino())
                    }
                    #[cfg(not(unix))]
                    Backend::Host(_) => None,
                    Backend::Mem(m) => match m.nodes.get(key) {
                        Some(Node::File(i)) => Some(*i as u64),
                        _ => None,
                    },
                };
                ('f', None, id)
            }
        })
    }

    /// The content of the file at `key` (no symlink followed).
    pub fn read_at_key(&self, key: &str) -> Result<Vec<u8>> {
        self.read_key(key)
    }

    // ---- the table

    pub fn meta(&self, key: &str) -> Meta {
        if let Some(m) = self.table.get(key) {
            return *m;
        }
        if let Some(m) = self.base.get(key) {
            return *m;
        }
        let mode = match &self.be {
            Backend::Host(_) => match fs::symlink_metadata(self.host(key)) {
                Ok(md) => host_mode(&md),
                Err(_) => 0o644,
            },
            // what a host directory made without a recorded mode gets (umask 022)
            Backend::Mem(m) => match m.ty(key) {
                Some(Ty::Dir) => 0o755,
                _ => 0o644,
            },
        };
        Meta { uid: 0, gid: 0, mode, flags: 0 }
    }

    /// The meta the manifest records for `key`, if any (table, then base): what the image takes.
    pub fn recorded(&self, key: &str) -> Option<Meta> {
        self.table.get(key).or_else(|| self.base.get(key)).copied()
    }

    fn set_key(&mut self, key: &str, m: Meta) {
        self.table.insert(key.to_string(), m);
        self.touched.insert(key.to_string());
        self.host_chmod(key, m.mode);
    }

    #[cfg(unix)]
    fn host_chmod(&self, key: &str, mode: u32) {
        use std::os::unix::fs::PermissionsExt;
        if !matches!(self.be, Backend::Host(_)) {
            return;
        }
        let h = self.host(key);
        if let Ok(md) = fs::symlink_metadata(&h) {
            if md.file_type().is_symlink() {
                return;
            }
            // keep the owner able to work on the tree whatever the recorded mode is
            let keep = if md.is_dir() { 0o700 } else { 0o600 };
            let _ = fs::set_permissions(&h, fs::Permissions::from_mode((mode & 0o7777) | keep));
        }
    }
    #[cfg(not(unix))]
    fn host_chmod(&self, _key: &str, _mode: u32) {}

    /// Make a host tree workable for an unprivileged owner: every directory gets u+rwx and every regular file u+rw
    /// on the host (a root run ignores modes, the host user does not: dslocal's `Default` is 0600 in the root tar,
    /// some binaries are 0111). A path whose real mode is not already in the base manifest gets it recorded first,
    /// so the manifest still carries the true mode. Returns how many paths were opened up. A memory tree has
    /// nothing to open.
    #[cfg(unix)]
    pub fn open_up(&mut self) -> Result<usize> {
        use std::os::unix::fs::PermissionsExt;
        if !matches!(self.be, Backend::Host(_)) {
            return Ok(0);
        }
        let mut n = 0;
        let mut stack = vec!["/".to_string()];
        while let Some(key) = stack.pop() {
            let h = self.host(&key);
            let md = fs::symlink_metadata(&h).with_context(|| format!("lstat {}", h.display()))?;
            if md.file_type().is_symlink() {
                continue;
            }
            let mode = host_mode(&md);
            let keep = if md.is_dir() { 0o700 } else if md.is_file() { 0o600 } else { 0 };
            if mode & keep != keep {
                if !self.base.contains_key(&key) && !self.table.contains_key(&key) {
                    self.table.insert(key.clone(), Meta { uid: 0, gid: 0, mode, flags: 0 });
                    self.touched.insert(key.clone());
                }
                fs::set_permissions(&h, fs::Permissions::from_mode(mode | keep)).with_context(|| format!("chmod u+rw {}", h.display()))?;
                n += 1;
            }
            if md.is_dir() {
                for e in fs::read_dir(&h).with_context(|| format!("reading {}", h.display()))? {
                    let name = e.with_context(|| format!("reading {}", h.display()))?.file_name();
                    stack.push(join(&key, &name.to_string_lossy()));
                }
            }
        }
        Ok(n)
    }
    #[cfg(not(unix))]
    pub fn open_up(&mut self) -> Result<usize> {
        Ok(0)
    }

    pub fn chown(&mut self, p: &str, uid: u32, gid: u32) {
        let k = self.resolve(p, true);
        let mut m = self.meta(&k);
        m.uid = uid;
        m.gid = gid;
        self.set_key(&k, m);
    }

    pub fn chmod(&mut self, p: &str, mode: u32) {
        let k = self.resolve(p, true);
        let mut m = self.meta(&k);
        m.mode = mode & 0o7777;
        self.set_key(&k, m);
    }

    /// Every key at or below `key`, not following symlinks, directories in sorted pre-order.
    pub fn subtree(&self, key: &str) -> Vec<String> {
        let mut out = vec![key.to_string()];
        if self.key_is_dir(key) {
            for n in self.names(key) {
                out.extend(self.subtree(&join(key, &n)));
            }
        }
        out
    }

    pub fn chown_r(&mut self, p: &str, uid: u32, gid: u32) {
        let k = self.resolve(p, true);
        for e in self.subtree(&k) {
            let mut m = self.meta(&e);
            m.uid = uid;
            m.gid = gid;
            self.set_key(&e, m);
        }
    }

    /// `chmod -R` with `f` mapping old mode to new. Symlinks are left alone.
    pub fn chmod_r(&mut self, p: &str, f: impl Fn(u32) -> u32) {
        let k = self.resolve(p, true);
        for e in self.subtree(&k) {
            if self.key_is_link(&e) {
                continue;
            }
            let mut m = self.meta(&e);
            m.mode = f(m.mode) & 0o7777;
            self.set_key(&e, m);
        }
    }

    fn new_meta(&self, key: &str, mode: u32) -> Meta {
        Meta { uid: 0, gid: self.meta(&dirname(key)).gid, mode, flags: 0 }
    }

    // ---- creating, replacing, moving, removing

    pub fn mkdir_p(&mut self, p: &str) -> Result<()> {
        let key = self.resolve(p, true);
        let mut cur = String::from("/");
        for c in comps(&key) {
            let next = join(&cur, &c);
            match self.lty(&next) {
                Some(Ty::Dir) => {}
                Some(_) => bail!("{next} exists and is not a directory"),
                None => {
                    self.create_dir(&next)?;
                    let m = self.new_meta(&next, 0o755);
                    self.set_key(&next, m);
                }
            }
            cur = next;
        }
        Ok(())
    }

    /// Put a brand new inode at `p` (replacing whatever is there). Owner is `uid`, group is the parent's unless `gid`
    /// is given. Returns the key.
    pub fn place(&mut self, p: &str, mode: u32, uid: u32, gid: Option<u32>, content: Content) -> Result<String> {
        let (parent, name) = match p.trim_end_matches('/').rsplit_once('/') {
            Some((d, n)) => (if d.is_empty() { "/".to_string() } else { d.to_string() }, n.to_string()),
            None => ("/".to_string(), p.to_string()),
        };
        self.mkdir_p(&parent)?;
        let key = join(&self.resolve(&parent, true), &name);
        match self.lty(&key) {
            Some(Ty::Dir) => bail!("{key} is a directory"),
            Some(_) => self.remove_file(&key)?,
            None => {}
        }
        self.put(&key, content)?;
        let gid = gid.unwrap_or_else(|| self.meta(&dirname(&key)).gid);
        self.set_key(&key, Meta { uid, gid, mode, flags: 0 });
        Ok(key)
    }

    pub fn write_bytes(&mut self, p: &str, data: &[u8], mode: u32, uid: u32, gid: Option<u32>) -> Result<String> {
        self.place(p, mode, uid, gid, Content::Bytes(data.to_vec()))
    }

    /// Overwrite the content of an existing file (same table entry, a new inode), as defaults/plutil do.
    pub fn rewrite(&mut self, p: &str, data: &[u8]) -> Result<()> {
        let key = self.resolve(p, true);
        let m = self.meta(&key);
        match &mut self.be {
            Backend::Host(_) => {
                let host = self.host(&key);
                let tmp = host.with_file_name(format!("{}.m27new", basename(&key)));
                fs::write(&tmp, data).with_context(|| format!("writing {}", tmp.display()))?;
                if let Err(e) = fs::rename(&tmp, &host) {
                    // never leave the temp file in the root (found by the random edits test: rewriting a folder)
                    let _ = fs::remove_file(&tmp);
                    return Err(e).with_context(|| format!("replacing {key}"));
                }
            }
            Backend::Mem(mem) => {
                let i = mem.add_inode(Data::Bytes(data.into()), None);
                mem.xattrs.remove(&key);
                match mem.nodes.get_mut(&key) {
                    // rename(2) replaces a file or a symlink (a link loop's last link), never a directory
                    Some(Node::Dir(_)) => bail!("replacing {key}: is a directory"),
                    Some(n) => *n = Node::File(i),
                    None => {
                        mem.attach(&key, Node::File(i)).with_context(|| format!("replacing {key}"))?;
                    }
                }
            }
        }
        self.set_key(&key, m);
        Ok(())
    }

    pub fn drop_prefix(&mut self, prefix: &str) {
        self.table.retain(|k, _| !under(k, prefix));
        self.touched.retain(|k| !under(k, prefix));
    }

    /// `/bin/mv src dst`. Returns the final key. Every path of a moved subtree keeps its meta under the new name.
    pub fn mv(&mut self, src: &str, dst: &str) -> Result<String> {
        let sk = self.resolve(src, false);
        let mut dk = self.resolve(dst, true);
        if self.key_is_dir(&dk) {
            dk = join(&dk, &basename(&sk));
        } else {
            dk = self.resolve(dst, false);
        }
        let entries: Vec<(String, Meta)> = self
            .subtree(&sk)
            .into_iter()
            .map(|k| {
                let m = self.meta(&k);
                (k, m)
            })
            .collect();
        if let Some(t) = self.lty(&dk) {
            if t != Ty::Dir {
                self.remove_file(&dk)?;
            }
        }
        self.rename(&sk, &dk)?;
        self.drop_prefix(&sk);
        self.drop_prefix(&dk);
        for (k, m) in entries {
            let nk = format!("{}{}", dk, &k[sk.len()..]);
            self.set_key(&nk, m);
        }
        Ok(dk)
    }

    /// rm -f of a file or symlink. Returns whether something was there.
    pub fn rm_file(&mut self, p: &str) -> bool {
        let k = self.resolve(p, false);
        match self.lty(&k) {
            Some(t) if t != Ty::Dir => {
                if self.remove_file(&k).is_ok() {
                    self.drop_prefix(&k);
                    return true;
                }
                false
            }
            _ => false,
        }
    }

    /// rmdir: only an empty directory goes.
    pub fn rmdir(&mut self, p: &str) -> bool {
        let k = self.resolve(p, false);
        if self.remove_dir(&k).is_ok() {
            self.drop_prefix(&k);
            return true;
        }
        false
    }

    /// Create a symlink with a new-file meta (root, parent's group, 0755). A host tree off Unix skips it with a warning.
    pub fn symlink(&mut self, p: &str, target: &str) -> Result<()> {
        let parent = dirname(p);
        self.mkdir_p(&parent)?;
        let key = join(&self.resolve(&parent, true), &basename(p));
        if self.lty(&key).is_some() {
            self.remove_file(&key)?;
        }
        self.make_symlink(target, &key)?;
        let m = self.new_meta(&key, 0o755);
        self.set_key(&key, m);
        Ok(())
    }

    // ---- manifest

    /// The keys this run recorded, with their meta (what `write_manifest` writes), in key order.
    pub fn manifest(&self) -> Vec<(String, Meta)> {
        self.touched.iter().filter(|k| self.lty(k).is_some()).map(|k| (k.clone(), self.meta(k))).collect()
    }

    pub fn write_manifest(&self, out: &Path) -> Result<usize> {
        let mut s = String::new();
        let mut n = 0;
        for (k, m) in self.manifest() {
            s.push_str(&format!(
                "{{\"path\":{},\"uid\":{},\"gid\":{},\"mode\":{},\"flags\":{}}}\n",
                serde_json::to_string(&k)?,
                m.uid,
                m.gid,
                m.mode,
                m.flags
            ));
            n += 1;
        }
        let tmp = out.with_file_name(format!("{}.tmp", out.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default()));
        fs::write(&tmp, s).with_context(|| format!("writing {}", tmp.display()))?;
        fs::rename(&tmp, out).with_context(|| format!("renaming into {}", out.display()))?;
        Ok(n)
    }
}

fn ensure_file(p: &Path) -> Result<()> {
    let md = fs::metadata(p).with_context(|| format!("reading {}", p.display()))?;
    if !md.is_file() {
        bail!("{} is not a file", p.display());
    }
    Ok(())
}

pub fn load_manifest(path: &Path) -> Result<HashMap<String, Meta>> {
    let text = fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    let mut out = HashMap::new();
    for (i, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let v: serde_json::Value = serde_json::from_str(line).with_context(|| format!("{}:{}", path.display(), i + 1))?;
        let p = v.get("path").and_then(|x| x.as_str()).with_context(|| format!("{}:{}: no path", path.display(), i + 1))?;
        let g = |k: &str| v.get(k).and_then(|x| x.as_u64()).unwrap_or(0) as u32;
        out.insert(p.to_string(), Meta { uid: g("uid"), gid: g("gid"), mode: g("mode") & 0o7777, flags: g("flags") });
    }
    Ok(out)
}

/// A sorted listing of a memory tree, for tests and diffs: (key, kind, inode or link target).
pub fn listing(m: &MemFs) -> BTreeMap<String, String> {
    m.nodes
        .iter()
        .map(|(k, n)| {
            let v = match n {
                Node::Dir(_) => "d".to_string(),
                Node::File(i) => format!("f{i}"),
                Node::Link(t) => format!("l{t}"),
            };
            (k.clone(), v)
        })
        .collect()
}
