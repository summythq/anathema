//! A macOS root as a tree of entries behind a small fs-like trait. Two implementations: [`DiskFs`] (a host
//! directory, what the pipeline always used; needs Unix modes and symlinks to be faithful) and [`VTree`] (the whole
//! tree in memory, content referenced from files by offset and length, so it works on any host).
//!
//! Paths are absolute inside the tree ("/System/Library/CoreServices"); "/" is the root. Symlink resolution is the
//! caller's business (`anathema-rootapply`'s `Tree` does it): every method here looks at exactly the name it is given.

mod disk;
mod vtree;

pub use disk::DiskFs;
pub use vtree::VTree;

use std::io::{self, Read, Seek, SeekFrom};
use std::path::PathBuf;
use std::sync::Arc;

/// Where a file's bytes come from.
#[derive(Clone, Debug)]
pub enum Data {
    Empty,
    /// generated in memory (shared: cloning an entry does not copy the bytes)
    Mem(Arc<Vec<u8>>),
    /// a whole host file
    File(PathBuf),
    /// `len` bytes at `off` in a host file: an installer-backed file, or the x86_64 slice of a fat Mach-O
    Slice(PathBuf, u64, u64),
}

impl Data {
    pub fn mem(bytes: Vec<u8>) -> Data {
        Data::Mem(Arc::new(bytes))
    }

    pub fn len(&self) -> io::Result<u64> {
        Ok(match self {
            Data::Empty => 0,
            Data::Mem(b) => b.len() as u64,
            Data::File(p) => std::fs::metadata(p)?.len(),
            Data::Slice(_, _, len) => *len,
        })
    }

    pub fn is_empty(&self) -> io::Result<bool> {
        Ok(self.len()? == 0)
    }

    /// The host file behind this data, when it is a whole file.
    pub fn host_file(&self) -> Option<&std::path::Path> {
        match self {
            Data::File(p) => Some(p),
            _ => None,
        }
    }

    pub fn open(&self) -> io::Result<Box<dyn Read + Send>> {
        Ok(match self {
            Data::Empty => Box::new(io::empty()),
            Data::Mem(b) => Box::new(MemReader { b: b.clone(), at: 0 }),
            Data::File(p) => Box::new(std::fs::File::open(p)?),
            Data::Slice(p, off, len) => {
                let mut f = std::fs::File::open(p)?;
                f.seek(SeekFrom::Start(*off))?;
                Box::new(f.take(*len))
            }
        })
    }

    pub fn read_all(&self) -> io::Result<Vec<u8>> {
        let mut v = Vec::new();
        self.open()?.read_to_end(&mut v)?;
        Ok(v)
    }
}

struct MemReader {
    b: Arc<Vec<u8>>,
    at: usize,
}

impl Read for MemReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = buf.len().min(self.b.len() - self.at);
        buf[..n].copy_from_slice(&self.b[self.at..self.at + n]);
        self.at += n;
        Ok(n)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Dir,
    File,
    Symlink,
    /// device, fifo or socket: type letter as in the manifests ('c', 'b', 'p', 's')
    Special(char),
}

/// What `lstat` reports. `mode` is the permission bits as this file system stores them (a [`DiskFs`] host mode, or
/// the real mode in a [`VTree`]).
#[derive(Clone, Debug)]
pub struct Stat {
    pub kind: Kind,
    pub mode: u32,
    pub size: u64,
    /// nanoseconds since the epoch; 0 when unknown
    pub mtime: u64,
    pub atime: u64,
    pub btime: u64,
    pub rdev: u32,
    /// Names with the same identity are hard links of one inode.
    pub ident: Option<(u64, u64)>,
}

/// One entry of a tree, as `root::entries` produces them. Hard links share `ident`.
#[derive(Clone, Debug)]
pub struct Entry {
    /// root-relative, no leading slash
    pub path: String,
    pub kind: Kind,
    pub mode: u32,
    pub uid: u32,
    pub gid: u32,
    pub flags: u32,
    pub target: Option<String>,
    pub data: Data,
    pub ident: Option<(u64, u64)>,
}

/// Reading a tree.
pub trait ReadFs {
    /// Does not follow a symlink in the last component. None when there is nothing at `key`.
    fn lstat(&self, key: &str) -> Option<Stat>;
    fn read_link(&self, key: &str) -> io::Result<String>;
    /// Sorted names inside the directory.
    fn list(&self, key: &str) -> io::Result<Vec<String>>;
    /// Where a regular file's bytes are.
    fn data(&self, key: &str) -> io::Result<Data>;
    fn read(&self, key: &str) -> io::Result<Vec<u8>> {
        self.data(key)?.read_all()
    }
}

/// Changing a tree. The parent of what is created must exist.
pub trait Fs: ReadFs {
    fn mkdir(&mut self, key: &str) -> io::Result<()>;
    /// Replaces whatever non-directory is at `key` with a new file (a new inode). `take` says the host file in
    /// `Data::File` is no longer needed: a disk may move it instead of copying.
    fn put(&mut self, key: &str, data: Data, take: bool) -> io::Result<()>;
    fn symlink(&mut self, key: &str, target: &str) -> io::Result<()>;
    /// A file or symlink, or an empty directory.
    fn remove(&mut self, key: &str) -> io::Result<()>;
    /// Moves a name (and what is under it) to a free name, or over a non-directory.
    fn rename(&mut self, from: &str, to: &str) -> io::Result<()>;
    /// Sets the permission bits. A disk keeps the owner able to work on the file; a [`VTree`] stores them as given.
    fn chmod(&mut self, key: &str, mode: u32);
    /// True when the tree is on a host disk whose modes may lock the owner out (the extractor keeps Apple's modes),
    /// so rootapply opens it up first.
    fn needs_open_up(&self) -> bool {
        false
    }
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

pub fn comps(p: &str) -> Vec<&str> {
    p.split('/').filter(|c| !c.is_empty()).collect()
}
