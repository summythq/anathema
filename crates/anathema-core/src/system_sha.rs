//! The "system sha": one hash over every file of the volume except what belongs to the login account, so that a
//! user's build can be compared with ours when they report a bug. The image's own sha cannot be: the account's
//! password salt is random per install. Times are left out, and so is the layout on disk.

use anathema_media::apfs_tree_write::{Data, Kind, Tree};
use anyhow::{Context, Result};
use sha2::{Digest, Sha256};
use std::io::{Read, Seek, SeekFrom};
use std::sync::atomic::{AtomicUsize, Ordering};

const NODE: &str = "private/var/db/dslocal/nodes/Default";

/// The name a path is listed under, or None when the file is the account's own.
fn listed(path: &str, user: &str) -> Option<String> {
    // the account record (password hash, salt, ids), the groups naming it and the autologin password
    if path == format!("{NODE}/users/{user}.plist") || path.strip_prefix(NODE).is_some_and(|p| p.starts_with("/groups/")) || path == "private/etc/kcpassword" {
        return None;
    }
    // the home folder's files are the same for everybody, only its name is not
    let home = format!("Users/{user}");
    match path.strip_prefix(&home) {
        Some(rest) if rest.is_empty() || rest.starts_with('/') => Some(format!("Users/<user>{rest}")),
        _ => Some(path.to_string()),
    }
}

fn hex(d: impl AsRef<[u8]>) -> String {
    d.as_ref().iter().map(|b| format!("{b:02x}")).collect()
}

fn content(data: &Data, size: u64) -> Result<String> {
    let mut h = Sha256::new();
    let file = |p: &std::path::Path, off: u64, h: &mut Sha256| -> Result<()> {
        let mut f = std::fs::File::open(p).with_context(|| format!("reading {}", p.display()))?;
        f.seek(SeekFrom::Start(off))?;
        let mut f = f.take(size);
        let mut buf = vec![0u8; 1 << 16];
        loop {
            let n = f.read(&mut buf)?;
            if n == 0 {
                return Ok(());
            }
            h.update(&buf[..n]);
        }
    };
    match data {
        Data::None => {}
        Data::Bytes(b) => h.update(b),
        Data::Path(p) => file(p, 0, &mut h)?,
        Data::Slice(p, off) => file(p, *off, &mut h)?,
    }
    Ok(hex(h.finalize()))
}

/// Returns the sha and the sorted list it is the sha of (one line a path), which shows where two builds differ.
pub(crate) fn system_sha(t: &Tree, user: &str) -> Result<(String, String)> {
    let mut dir_path = vec![None; t.inodes.len()];
    dir_path[0] = Some(String::new());
    // a folder is named after its parent: go round until every entry has a path
    let mut paths: Vec<(String, usize)> = Vec::with_capacity(t.ents.len());
    let mut waiting: Vec<usize> = (0..t.ents.len()).collect();
    while !waiting.is_empty() {
        let before = waiting.len();
        waiting.retain(|&i| {
            let e = &t.ents[i];
            let Some(parent) = &dir_path[e.parent] else { return true };
            let p = if parent.is_empty() { e.name.clone() } else { format!("{parent}/{}", e.name) };
            if matches!(t.inodes[e.ino].kind, Kind::Dir) {
                dir_path[e.ino] = Some(p.clone());
            }
            paths.push((p, e.ino));
            false
        });
        anyhow::ensure!(waiting.len() < before, "system sha: entries without a parent folder");
    }
    let files: Vec<usize> = (0..t.inodes.len()).filter(|&i| matches!(t.inodes[i].kind, Kind::File)).collect();
    let next = AtomicUsize::new(0);
    let workers = std::thread::available_parallelism().map_or(1, |n| n.get()).clamp(1, 8);
    let mut sums = vec![String::new(); t.inodes.len()];
    let parts: Vec<Result<Vec<(usize, String)>>> = std::thread::scope(|s| {
        let handles: Vec<_> = (0..workers)
            .map(|_| {
                s.spawn(|| {
                    let mut out = Vec::new();
                    while let Some(&i) = files.get(next.fetch_add(1, Ordering::Relaxed)) {
                        out.push((i, content(&t.inodes[i].data, t.inodes[i].size)?));
                    }
                    Ok(out)
                })
            })
            .collect();
        handles.into_iter().map(|h| h.join().unwrap_or_else(|_| Err(anyhow::anyhow!("a hashing thread failed")))).collect()
    });
    for part in parts {
        for (i, h) in part? {
            sums[i] = h;
        }
    }
    let mut lines: Vec<String> = paths
        .into_iter()
        .filter_map(|(p, i)| {
            let p = listed(&p, user)?;
            let n = &t.inodes[i];
            let what = match &n.kind {
                Kind::Dir => "d".to_string(),
                Kind::File => format!("f {} {}", n.size, sums[i]),
                Kind::Symlink(to) => format!("l {to:?}"),
                Kind::Chr(d) => format!("c {d}"),
                Kind::Blk(d) => format!("b {d}"),
                Kind::Fifo => "p".to_string(),
                Kind::Sock => "s".to_string(),
            };
            let mut xattrs: Vec<String> = n.xattrs.iter().map(|(k, v)| format!(" {k:?}={}", hex(Sha256::digest(v)))).collect();
            xattrs.sort();
            Some(format!("{p:?} {:o} {} {} {:x} {what}{}\n", n.perm, n.uid, n.gid, n.flags, xattrs.concat()))
        })
        .collect();
    lines.sort_unstable();
    let list = lines.concat();
    Ok((hex(Sha256::digest(&list)), list))
}

#[cfg(test)]
mod tests {
    use super::*;
    use anathema_media::apfs_tree_write::{Ent, Ino};

    fn tree(user: &str, record: &[u8], tool: &[u8]) -> Tree {
        let mut t = Tree::default();
        t.inodes.push(Ino::new(Kind::Dir));
        let mut add = |parent: usize, name: &str, data: Option<&[u8]>| {
            let mut n = Ino::new(if data.is_some() { Kind::File } else { Kind::Dir });
            if let Some(d) = data {
                n.size = d.len() as u64;
                n.data = Data::Bytes(d.to_vec());
            }
            t.inodes.push(n);
            let ino = t.inodes.len() - 1;
            t.ents.push(Ent { parent, name: name.into(), ino });
            ino
        };
        let mut d = 0;
        for part in NODE.split('/').chain(["users"]) {
            d = add(d, part, None);
        }
        add(d, &format!("{user}.plist"), Some(record));
        let users = add(0, "Users", None);
        let home = add(users, user, None);
        add(home, "file", Some(b"template"));
        add(0, "tool", Some(tool));
        t
    }

    #[test]
    fn the_account_does_not_change_it_and_the_system_does() {
        let sha = |user, record: &[u8], tool: &[u8]| system_sha(&tree(user, record, tool), user).unwrap().0;
        assert_eq!(sha("alice", b"salt one", b"v1"), sha("bob", b"salt two", b"v1"));
        assert_ne!(sha("alice", b"salt one", b"v1"), sha("alice", b"salt one", b"v2"));
    }
}
