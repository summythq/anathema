use crate::{Data, Fs, Kind, ReadFs, Stat};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// A host directory standing in for a root.
pub struct DiskFs {
    root: PathBuf,
}

fn ns(t: io::Result<std::time::SystemTime>) -> u64 {
    t.ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_nanos() as u64).unwrap_or(0)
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

#[cfg(unix)]
fn special(md: &fs::Metadata) -> (char, u32) {
    use std::os::unix::fs::{FileTypeExt, MetadataExt};
    let ft = md.file_type();
    let t = if ft.is_char_device() {
        'c'
    } else if ft.is_block_device() {
        'b'
    } else if ft.is_fifo() {
        'p'
    } else {
        's'
    };
    (t, md.rdev() as u32)
}
#[cfg(not(unix))]
fn special(_md: &fs::Metadata) -> (char, u32) {
    ('s', 0)
}

#[cfg(unix)]
fn ident(md: &fs::Metadata) -> Option<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    (md.is_file() && md.nlink() > 1).then(|| (md.dev(), md.ino()))
}
#[cfg(not(unix))]
fn ident(_md: &fs::Metadata) -> Option<(u64, u64)> {
    None
}

impl DiskFs {
    pub fn new(root: &Path) -> DiskFs {
        DiskFs { root: root.to_path_buf() }
    }

    pub fn host(&self, key: &str) -> PathBuf {
        let rel = key.trim_start_matches('/');
        if rel.is_empty() {
            self.root.clone()
        } else {
            self.root.join(rel)
        }
    }
}

impl ReadFs for DiskFs {
    fn lstat(&self, key: &str) -> Option<Stat> {
        let md = fs::symlink_metadata(self.host(key)).ok()?;
        let ft = md.file_type();
        let (kind, rdev) = if ft.is_dir() {
            (Kind::Dir, 0)
        } else if ft.is_symlink() {
            (Kind::Symlink, 0)
        } else if ft.is_file() {
            (Kind::File, 0)
        } else {
            let (t, r) = special(&md);
            (Kind::Special(t), r)
        };
        let mtime = ns(md.modified());
        let bt = ns(md.created());
        Some(Stat { kind, mode: host_mode(&md), size: md.len(), mtime, atime: ns(md.accessed()).max(mtime), btime: if bt == 0 || bt > mtime { mtime } else { bt }, rdev, ident: ident(&md) })
    }
    fn read_link(&self, key: &str) -> io::Result<String> {
        let t = fs::read_link(self.host(key))?;
        t.into_os_string().into_string().map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "symlink target is not UTF-8"))
    }
    fn list(&self, key: &str) -> io::Result<Vec<String>> {
        let mut v = Vec::new();
        for e in fs::read_dir(self.host(key))? {
            let n = e?.file_name().into_string().map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "file name is not UTF-8"))?;
            v.push(n);
        }
        v.sort();
        Ok(v)
    }
    fn data(&self, key: &str) -> io::Result<Data> {
        Ok(Data::File(self.host(key)))
    }
}

impl Fs for DiskFs {
    fn mkdir(&mut self, key: &str) -> io::Result<()> {
        fs::create_dir(self.host(key))
    }
    fn put(&mut self, key: &str, data: Data, take: bool) -> io::Result<()> {
        let host = self.host(key);
        if let Ok(md) = fs::symlink_metadata(&host) {
            if md.is_dir() {
                return Err(io::Error::other(format!("{key} is a directory")));
            }
            fs::remove_file(&host)?;
        }
        let name = host.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let tmp = host.with_file_name(format!("{name}.m27new"));
        let _ = fs::remove_file(&tmp);
        match &data {
            Data::File(src) if take => {
                if fs::rename(src, &tmp).is_err() {
                    fs::copy(src, &tmp)?;
                    fs::remove_file(src)?;
                }
            }
            Data::File(src) => {
                fs::copy(src, &tmp)?;
            }
            d => {
                let mut r = d.open()?;
                let mut f = fs::File::create(&tmp)?;
                io::copy(&mut r, &mut f)?;
            }
        }
        fs::rename(&tmp, &host)
    }
    fn symlink(&mut self, key: &str, target: &str) -> io::Result<()> {
        let h = self.host(key);
        if fs::symlink_metadata(&h).is_ok() {
            fs::remove_file(&h)?;
        }
        symlink(target, &h)
    }
    fn remove(&mut self, key: &str) -> io::Result<()> {
        let h = self.host(key);
        if fs::symlink_metadata(&h)?.is_dir() {
            fs::remove_dir(h)
        } else {
            fs::remove_file(h)
        }
    }
    fn rename(&mut self, from: &str, to: &str) -> io::Result<()> {
        let dh = self.host(to);
        if let Ok(md) = fs::symlink_metadata(&dh) {
            if !md.is_dir() {
                fs::remove_file(&dh)?;
            }
        }
        fs::rename(self.host(from), dh)
    }
    #[cfg(unix)]
    fn chmod(&mut self, key: &str, mode: u32) {
        use std::os::unix::fs::PermissionsExt;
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
    fn chmod(&mut self, _key: &str, _mode: u32) {}
    fn needs_open_up(&self) -> bool {
        cfg!(unix)
    }
}

#[cfg(unix)]
fn symlink(target: &str, at: &Path) -> io::Result<()> {
    std::os::unix::fs::symlink(target, at)
}
#[cfg(not(unix))]
fn symlink(_target: &str, _at: &Path) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}
