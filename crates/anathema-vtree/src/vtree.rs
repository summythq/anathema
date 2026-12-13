use crate::{comps, Data, Entry, Fs, Kind, ReadFs, Stat};
use std::collections::BTreeMap;
use std::io;

enum Body {
    Dir(BTreeMap<String, Node>),
    File(Data),
    Link(String),
}

struct Node {
    body: Body,
    mode: u32,
    mtime: u64,
    ident: Option<(u64, u64)>,
}

/// The tree in memory. Directories are nested maps, so a folder lists and moves with what is in it.
pub struct VTree {
    root: Node,
    /// when the tree was made: the time of everything that is not backed by a file
    now: u64,
}

fn err(kind: io::ErrorKind, m: impl Into<String>) -> io::Error {
    io::Error::new(kind, m.into())
}

impl Default for VTree {
    fn default() -> Self {
        VTree::new()
    }
}

impl VTree {
    pub fn new() -> VTree {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(0);
        VTree { root: Node { body: Body::Dir(BTreeMap::new()), mode: 0o755, mtime: now, ident: None }, now }
    }

    /// Builds the tree from entries, parents before children (the order `root::entries` gives). Ownership and flags
    /// are not kept here: they travel in the manifest.
    pub fn from_entries(entries: impl IntoIterator<Item = Entry>) -> io::Result<VTree> {
        let mut t = VTree::new();
        for e in entries {
            t.insert(e)?;
        }
        Ok(t)
    }

    /// A copy of everything in `src`, with the modes `src` reports (a [`DiskFs`](crate::DiskFs) reports host modes).
    pub fn from_fs(src: &dyn ReadFs) -> io::Result<VTree> {
        fn walk(src: &dyn ReadFs, t: &mut VTree, key: &str) -> io::Result<()> {
            for n in src.list(key)? {
                let k = crate::join(key, &n);
                let Some(st) = src.lstat(&k) else { continue };
                let (kind, target, data) = match st.kind {
                    Kind::Dir => (Kind::Dir, None, Data::Empty),
                    Kind::File => (Kind::File, None, src.data(&k)?),
                    Kind::Symlink => (Kind::Symlink, Some(src.read_link(&k)?), Data::Empty),
                    Kind::Special(_) => continue,
                };
                let path = k.trim_start_matches('/').to_string();
                t.insert(Entry { path, kind, mode: st.mode, uid: 0, gid: 0, flags: 0, target, data, ident: st.ident })?;
                if st.kind == Kind::Dir {
                    walk(src, t, &k)?;
                }
            }
            Ok(())
        }
        let mut t = VTree::new();
        if let Some(st) = src.lstat("/") {
            t.root.mode = st.mode;
        }
        walk(src, &mut t, "/")?;
        Ok(t)
    }

    pub fn insert(&mut self, e: Entry) -> io::Result<()> {
        let key = format!("/{}", e.path);
        let body = match e.kind {
            Kind::Dir => Body::Dir(BTreeMap::new()),
            Kind::File => Body::File(e.data),
            Kind::Symlink => Body::Link(e.target.ok_or_else(|| err(io::ErrorKind::InvalidInput, format!("{key}: symlink without a target")))?),
            Kind::Special(_) => return Err(err(io::ErrorKind::Unsupported, format!("{key}: special files are not kept in a VTree"))),
        };
        let now = self.now;
        let mtime = match &body {
            Body::File(d) => file_mtime(d).unwrap_or(now),
            _ => now,
        };
        self.mkdir_p_parents(&key);
        let (parent, name) = self.parent_mut(&key)?;
        match parent.get(&name) {
            // a directory listed twice (a mount point the layers also have): keep what is under it
            Some(Node { body: Body::Dir(_), .. }) if matches!(body, Body::Dir(_)) => {
                if let Some(n) = parent.get_mut(&name) {
                    n.mode = e.mode;
                }
            }
            _ => {
                parent.insert(name, Node { body, mode: e.mode, mtime, ident: e.ident });
            }
        }
        Ok(())
    }

    /// The folders above `key` that are not there yet (the layers do not list every one), as root-owned 0755.
    fn mkdir_p_parents(&mut self, key: &str) {
        let cs = comps(key);
        let now = self.now;
        let mut cur = &mut self.root;
        for c in &cs[..cs.len().saturating_sub(1)] {
            let Body::Dir(m) = &mut cur.body else { return };
            cur = m.entry(c.to_string()).or_insert_with(|| Node { body: Body::Dir(BTreeMap::new()), mode: 0o755, mtime: now, ident: None });
        }
    }

    fn walk(&self, key: &str) -> Option<&Node> {
        let mut cur = &self.root;
        for c in comps(key) {
            match &cur.body {
                Body::Dir(m) => cur = m.get(c)?,
                _ => return None,
            }
        }
        Some(cur)
    }

    fn walk_mut(&mut self, key: &str) -> Option<&mut Node> {
        let mut cur = &mut self.root;
        for c in comps(key) {
            match &mut cur.body {
                Body::Dir(m) => cur = m.get_mut(c)?,
                _ => return None,
            }
        }
        Some(cur)
    }

    fn parent_mut(&mut self, key: &str) -> io::Result<(&mut BTreeMap<String, Node>, String)> {
        let cs = comps(key);
        let (name, dirs) = cs.split_last().ok_or_else(|| err(io::ErrorKind::InvalidInput, "the root has no parent"))?;
        let mut cur = &mut self.root;
        for c in dirs {
            cur = match &mut cur.body {
                Body::Dir(m) => m.get_mut(*c).ok_or_else(|| err(io::ErrorKind::NotFound, format!("{key}: a parent folder is missing")))?,
                _ => return Err(err(io::ErrorKind::NotADirectory, format!("{key}: a parent is not a folder"))),
            };
        }
        match &mut cur.body {
            Body::Dir(m) => Ok((m, name.to_string())),
            _ => Err(err(io::ErrorKind::NotADirectory, format!("{key}: the parent is not a folder"))),
        }
    }
}

fn file_mtime(d: &Data) -> Option<u64> {
    let p = match d {
        Data::File(p) | Data::Slice(p, _, _) => p,
        _ => return None,
    };
    let t = std::fs::metadata(p).ok()?.modified().ok()?;
    t.duration_since(std::time::UNIX_EPOCH).ok().map(|d| d.as_nanos() as u64)
}

impl ReadFs for VTree {
    fn lstat(&self, key: &str) -> Option<Stat> {
        let n = self.walk(key)?;
        let (kind, size) = match &n.body {
            Body::Dir(_) => (Kind::Dir, 0),
            Body::File(d) => (Kind::File, d.len().unwrap_or(0)),
            Body::Link(t) => (Kind::Symlink, t.len() as u64),
        };
        Some(Stat { kind, mode: n.mode, size, mtime: n.mtime, atime: n.mtime, btime: n.mtime, rdev: 0, ident: n.ident })
    }
    fn read_link(&self, key: &str) -> io::Result<String> {
        match self.walk(key).map(|n| &n.body) {
            Some(Body::Link(t)) => Ok(t.clone()),
            Some(_) => Err(err(io::ErrorKind::InvalidInput, format!("{key} is not a symlink"))),
            None => Err(err(io::ErrorKind::NotFound, key)),
        }
    }
    fn list(&self, key: &str) -> io::Result<Vec<String>> {
        match self.walk(key).map(|n| &n.body) {
            Some(Body::Dir(m)) => Ok(m.keys().cloned().collect()),
            Some(_) => Err(err(io::ErrorKind::NotADirectory, format!("{key} is not a folder"))),
            None => Err(err(io::ErrorKind::NotFound, key)),
        }
    }
    fn data(&self, key: &str) -> io::Result<Data> {
        match self.walk(key).map(|n| &n.body) {
            Some(Body::File(d)) => Ok(d.clone()),
            Some(_) => Err(err(io::ErrorKind::InvalidInput, format!("{key} is not a file"))),
            None => Err(err(io::ErrorKind::NotFound, key)),
        }
    }
}

impl Fs for VTree {
    fn mkdir(&mut self, key: &str) -> io::Result<()> {
        let now = self.now;
        let (p, name) = self.parent_mut(key)?;
        if p.contains_key(&name) {
            return Err(err(io::ErrorKind::AlreadyExists, key));
        }
        p.insert(name, Node { body: Body::Dir(BTreeMap::new()), mode: 0o755, mtime: now, ident: None });
        Ok(())
    }
    fn put(&mut self, key: &str, data: Data, _take: bool) -> io::Result<()> {
        let now = self.now;
        let (p, name) = self.parent_mut(key)?;
        if matches!(p.get(&name), Some(Node { body: Body::Dir(_), .. })) {
            return Err(err(io::ErrorKind::IsADirectory, format!("{key} is a directory")));
        }
        p.insert(name, Node { body: Body::File(data), mode: 0o644, mtime: now, ident: None });
        Ok(())
    }
    fn symlink(&mut self, key: &str, target: &str) -> io::Result<()> {
        let now = self.now;
        let (p, name) = self.parent_mut(key)?;
        if matches!(p.get(&name), Some(Node { body: Body::Dir(_), .. })) {
            return Err(err(io::ErrorKind::IsADirectory, format!("{key} is a directory")));
        }
        p.insert(name, Node { body: Body::Link(target.to_string()), mode: 0o755, mtime: now, ident: None });
        Ok(())
    }
    fn remove(&mut self, key: &str) -> io::Result<()> {
        let (p, name) = self.parent_mut(key)?;
        match p.get(&name) {
            None => Err(err(io::ErrorKind::NotFound, key)),
            Some(Node { body: Body::Dir(m), .. }) if !m.is_empty() => Err(err(io::ErrorKind::DirectoryNotEmpty, key)),
            Some(_) => {
                p.remove(&name);
                Ok(())
            }
        }
    }
    fn rename(&mut self, from: &str, to: &str) -> io::Result<()> {
        // refuse to move a folder into itself
        if to.len() > from.len() && to.starts_with(from) && to.as_bytes()[from.len()] == b'/' {
            return Err(err(io::ErrorKind::InvalidInput, format!("cannot move {from} into itself")));
        }
        {
            let (p, name) = self.parent_mut(to)?;
            if matches!(p.get(&name), Some(Node { body: Body::Dir(_), .. })) {
                return Err(err(io::ErrorKind::IsADirectory, format!("{to} is a directory")));
            }
        }
        let node = {
            let (p, name) = self.parent_mut(from)?;
            p.remove(&name).ok_or_else(|| err(io::ErrorKind::NotFound, from))?
        };
        let (p, name) = self.parent_mut(to)?;
        p.insert(name, node);
        Ok(())
    }
    fn chmod(&mut self, key: &str, mode: u32) {
        if let Some(n) = self.walk_mut(key) {
            n.mode = mode & 0o7777;
        }
    }
}
