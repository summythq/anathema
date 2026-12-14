//! Builds an `apfs_tree_write::Tree` from a directory tree plus an ownership
//! manifest. The manifest is authoritative for metadata (it is how ownership,
//! flags and xattrs survive on hosts that cannot store them); the directory
//! tree supplies file contents. Format: see APFS-WRITER.md.

use crate::apfs_tree_write::{Data, Ent, Ino, Kind, Tree};
use anyhow::{bail, ensure, Context, Result};
use base64::Engine;
use std::collections::HashMap;
use anathema_vtree::{Data as VData, Kind as VKind, ReadFs, Stat};
use std::path::{Path, PathBuf};

#[derive(Debug, Default, Clone)]
pub struct MEntry {
    pub t: Option<char>,
    pub uid: Option<u32>,
    pub gid: Option<u32>,
    pub mode: Option<u16>,
    pub flags: Option<u32>,
    pub mtime: Option<u64>,
    pub ctime: Option<u64>,
    pub btime: Option<u64>,
    pub atime: Option<u64>,
    pub link: Option<String>,
    pub hard: Option<String>,
    pub rdev: Option<u32>,
    pub xattrs: Option<Vec<(String, Vec<u8>)>>,
}

#[derive(Debug, Default)]
pub struct LoadStats {
    pub from_manifest: u64,
    pub defaulted: u64,
    pub manifest_only: u64,
    /// Manifest lines for paths missing from the tree that carry no type (ignored).
    pub ignored: u64,
    pub decompressed: u64,
}

fn norm(p: &str) -> String {
    let p = p.trim_start_matches("./").trim_start_matches('/');
    let p = p.trim_end_matches('/');
    if p == "." {
        String::new()
    } else {
        p.to_string()
    }
}

impl MEntry {
    /// Later manifest lines win field by field.
    fn merge(&mut self, o: MEntry) {
        macro_rules! take {
            ($($f:ident),*) => { $( if o.$f.is_some() { self.$f = o.$f; } )* };
        }
        take!(t, uid, gid, mode, flags, mtime, ctime, btime, atime, link, hard, rdev, xattrs);
    }
}

/// Parses JSON-lines entries (keys `p`/`path`, `u`/`uid`, `g`/`gid`,
/// `m`/`mode`, `fl`/`flags`, ...) or `path<TAB>uid<TAB>gid<TAB>mode(octal)`
/// lines. Later lines for the same path win field by field.
pub fn parse_manifest(text: &str) -> Result<HashMap<String, MEntry>> {
    let mut m = HashMap::new();
    for (ln, line) in text.lines().enumerate() {
        let line = line.trim_end_matches('\r');
        if line.trim().is_empty() || line.starts_with('#') {
            continue;
        }
        let ctx = || format!("manifest line {}", ln + 1);
        if line.starts_with('{') {
            let v: serde_json::Value = serde_json::from_str(line).with_context(ctx)?;
            let p = v.get("p").or_else(|| v.get("path")).and_then(|x| x.as_str()).with_context(ctx)?;
            let alias = |k: &str| match k {
                "u" => "uid",
                "g" => "gid",
                "m" => "mode",
                "fl" => "flags",
                _ => "",
            };
            let num = |k: &str| v.get(k).or_else(|| v.get(alias(k))).and_then(|x| x.as_u64());
            let s = |k: &str| v.get(k).and_then(|x| x.as_str()).map(str::to_string);
            let xattrs = match v.get("x") {
                Some(serde_json::Value::Object(o)) => {
                    let mut xs = Vec::new();
                    for (k, val) in o {
                        let b = base64::engine::general_purpose::STANDARD.decode(val.as_str().with_context(ctx)?).with_context(ctx)?;
                        xs.push((k.clone(), b));
                    }
                    Some(xs)
                }
                Some(_) => bail!("{}: \"x\" must be an object", ctx()),
                None => None,
            };
            let e = MEntry {
                t: s("t").and_then(|t| t.chars().next()),
                uid: num("u").map(|x| x as u32),
                gid: num("g").map(|x| x as u32),
                mode: num("m").map(|x| (x & 0o7777) as u16),
                flags: num("fl").map(|x| x as u32),
                mtime: num("mt"),
                ctime: num("ct"),
                btime: num("bt"),
                atime: num("at"),
                link: s("l"),
                hard: s("h").map(|h| norm(&h)),
                rdev: num("rd").map(|x| x as u32),
                xattrs,
            };
            m.entry(norm(p)).or_insert_with(MEntry::default).merge(e);
        } else {
            let f: Vec<&str> = line.split('\t').collect();
            ensure!(f.len() >= 4, "{}: expected path<TAB>uid<TAB>gid<TAB>mode", ctx());
            if f[1] == "uid" {
                continue; // header
            }
            let mode = u32::from_str_radix(f[3].trim(), 8).with_context(ctx)?;
            let t = match mode & 0o170000 {
                0o040000 => Some('d'),
                0o100000 => Some('f'),
                0o120000 => Some('l'),
                _ => None,
            };
            let e = MEntry {
                t,
                uid: Some(f[1].trim().parse().with_context(ctx)?),
                gid: Some(f[2].trim().parse().with_context(ctx)?),
                mode: Some((mode & 0o7777) as u16),
                ..Default::default()
            };
            m.entry(norm(f[0])).or_insert_with(MEntry::default).merge(e);
        }
    }
    Ok(m)
}

/// What is left after the walk: entries only in the manifest (dirs, symlinks, devices, empty files) and hard links.
fn finish(tree: &mut Tree, by_path: &mut HashMap<String, usize>, manifest: &HashMap<String, MEntry>, pending_hard: &mut Vec<(String, String)>, st: &mut LoadStats) -> Result<()> {
    // entries only in the manifest (dirs, symlinks, devices, empty files, hard links)
    let mut extra: Vec<(&String, &MEntry)> = manifest.iter().filter(|(p, _)| !by_path.contains_key(*p)).collect();
    extra.sort_by_key(|(p, _)| (p.matches('/').count(), (*p).clone()));
    for (p, m) in extra {
        if pending_hard.iter().any(|(h, _)| h == p) {
            continue;
        }
        if let Some(h) = &m.hard {
            pending_hard.push((p.clone(), h.clone()));
            continue;
        }
        let (dir, name) = match p.rsplit_once('/') {
            Some((d, n)) => (d.to_string(), n.to_string()),
            None => (String::new(), p.clone()),
        };
        let Some(t) = m.t else {
            st.ignored += 1;
            continue;
        };
        let parent = *by_path.get(&dir).with_context(|| format!("{p}: parent directory {dir:?} is missing"))?;
        ensure!(t != 'f', "{p}: regular file listed in the manifest is missing from the tree");
        let mut ino = Ino::new(kind_of(t, m.link.clone(), m.rdev.unwrap_or(0))?);
        let r = &tree.inodes[0];
        (ino.mtime, ino.ctime, ino.btime, ino.atime) = (r.mtime, r.ctime, r.btime, r.atime);
        apply(&mut ino, m, st);
        st.manifest_only += 1;
        let idx = tree.inodes.len();
        tree.inodes.push(ino);
        tree.ents.push(Ent { parent, name, ino: idx });
        by_path.insert(p.clone(), idx);
    }
    pending_hard.sort();
    for (p, target) in std::mem::take(pending_hard) {
        let ino = *by_path.get(&target).with_context(|| format!("{p}: hard link target {target:?} not found"))?;
        ensure!(!tree.inodes[ino].is_dir_pub(), "{p}: hard link to a directory");
        let (dir, name) = match p.rsplit_once('/') {
            Some((d, n)) => (d.to_string(), n.to_string()),
            None => (String::new(), p.clone()),
        };
        let parent = *by_path.get(&dir).with_context(|| format!("{p}: parent directory {dir:?} is missing"))?;
        tree.ents.push(Ent { parent, name, ino });
        by_path.insert(p, ino);
    }
    Ok(())
}

fn kind_of(t: char, link: Option<String>, rdev: u32) -> Result<Kind> {
    Ok(match t {
        'd' => Kind::Dir,
        'f' => Kind::File,
        'l' => Kind::Symlink(link.context("symlink without a target")?),
        'c' => Kind::Chr(rdev),
        'b' => Kind::Blk(rdev),
        'p' => Kind::Fifo,
        's' => Kind::Sock,
        _ => bail!("unknown entry type {t:?}"),
    })
}

fn ns(t: std::io::Result<std::time::SystemTime>) -> u64 {
    t.ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_nanos() as u64).unwrap_or(0)
}

/// Applies manifest metadata onto an inode (manifest wins).
fn apply(ino: &mut Ino, m: &MEntry, st: &mut LoadStats) {
    if let Some(v) = m.uid {
        ino.uid = v;
    }
    if let Some(v) = m.gid {
        ino.gid = v;
    }
    if let Some(v) = m.mode {
        ino.perm = v;
    }
    if let Some(v) = m.flags {
        ino.flags = v;
    }
    if let Some(v) = m.mtime {
        ino.mtime = v;
        ino.ctime = v;
        ino.btime = v;
        ino.atime = v;
    }
    if let Some(v) = m.ctime {
        ino.ctime = v;
    }
    if let Some(v) = m.btime {
        ino.btime = v;
    }
    if let Some(v) = m.atime {
        ino.atime = v;
    }
    if let Some(x) = &m.xattrs {
        ino.xattrs = x.clone();
    }
    // tree contents are the plain bytes: store compressed files decompressed
    let had = ino.flags & 0x20 != 0 || ino.xattrs.iter().any(|(n, _)| n == "com.apple.decmpfs");
    if had && matches!(ino.kind, Kind::File) {
        ino.flags &= !0x20;
        ino.xattrs.retain(|(n, _)| n != "com.apple.decmpfs" && n != "com.apple.ResourceFork");
        st.decompressed += 1;
    }
    ino.xattrs.sort_by(|a, b| a.0.cmp(&b.0));
}

pub fn load(root: &Path, manifest: &HashMap<String, MEntry>) -> Result<(Tree, LoadStats)> {
    let mut st = LoadStats::default();
    let mut tree = Tree::default();
    let mut by_path: HashMap<String, usize> = HashMap::new();
    #[cfg(unix)]
    let mut by_devino: HashMap<(u64, u64), usize> = HashMap::new();
    let mut pending_hard: Vec<(String, String)> = Vec::new();

    let rmeta = std::fs::metadata(root).with_context(|| format!("reading {}", root.display()))?;
    ensure!(rmeta.is_dir(), "{} is not a directory", root.display());
    let mut rino = Ino::new(Kind::Dir);
    from_fs(&mut rino, &rmeta);
    match manifest.get("") {
        Some(m) => {
            apply(&mut rino, m, &mut st);
            st.from_manifest += 1;
        }
        None => {
            // like a real macOS volume root: root:wheel 0755, never the host directory's mode
            rino.uid = 0;
            rino.gid = 0;
            rino.perm = 0o755;
            st.defaulted += 1;
        }
    }
    tree.inodes.push(rino);
    by_path.insert(String::new(), 0);

    // walk the directory tree, parents before children
    let mut stack: Vec<(PathBuf, String)> = vec![(root.to_path_buf(), String::new())];
    while let Some((dir, rel)) = stack.pop() {
        let mut names: Vec<(String, PathBuf)> = Vec::new();
        for e in std::fs::read_dir(&dir).with_context(|| format!("reading {}", dir.display()))? {
            let e = e?;
            let name = e.file_name().into_string().map_err(|n| anyhow::anyhow!("{}: file name is not UTF-8: {n:?}", dir.display()))?;
            names.push((name, e.path()));
        }
        names.sort();
        let parent = by_path[&rel];
        for (name, path) in names {
            let relp = if rel.is_empty() { name.clone() } else { format!("{rel}/{name}") };
            let md = std::fs::symlink_metadata(&path).with_context(|| format!("stat {}", path.display()))?;
            let m = manifest.get(&relp);
            if let Some(h) = m.and_then(|m| m.hard.clone()) {
                pending_hard.push((relp, h));
                continue;
            }
            #[cfg(unix)]
            if md.is_file() {
                use std::os::unix::fs::MetadataExt;
                if md.nlink() > 1 {
                    if let Some(&ino) = by_devino.get(&(md.dev(), md.ino())) {
                        tree.ents.push(Ent { parent, name, ino });
                        by_path.insert(relp, ino);
                        continue;
                    }
                }
            }
            let ft = md.file_type();
            let t = if ft.is_dir() {
                'd'
            } else if ft.is_symlink() {
                'l'
            } else if ft.is_file() {
                'f'
            } else {
                special_type(&md)
            };
            if let Some(mt) = m.and_then(|m| m.t) {
                ensure!(mt == t, "{relp}: manifest says type {mt:?} but the tree has {t:?}");
            }
            let link = if t == 'l' {
                match m.and_then(|m| m.link.clone()) {
                    Some(l) => Some(l),
                    None => Some(std::fs::read_link(&path)?.to_str().with_context(|| format!("{relp}: symlink target is not UTF-8"))?.to_string()),
                }
            } else {
                None
            };
            let mut ino = Ino::new(kind_of(t, link, m.and_then(|m| m.rdev).unwrap_or_else(|| fs_rdev(&md)))?);
            from_fs(&mut ino, &md);
            if t == 'f' {
                ino.size = md.len();
                ino.data = Data::Path(path.clone());
            }
            match m {
                Some(m) => {
                    apply(&mut ino, m, &mut st);
                    st.from_manifest += 1;
                }
                None => st.defaulted += 1,
            }
            let idx = tree.inodes.len();
            tree.inodes.push(ino);
            tree.ents.push(Ent { parent, name, ino: idx });
            #[cfg(unix)]
            if md.is_file() {
                use std::os::unix::fs::MetadataExt;
                if md.nlink() > 1 {
                    by_devino.insert((md.dev(), md.ino()), idx);
                }
            }
            if t == 'd' {
                stack.push((path, relp.clone()));
            }
            by_path.insert(relp, idx);
        }
    }

    finish(&mut tree, &mut by_path, manifest, &mut pending_hard, &mut st)?;
    Ok((tree, st))
}

fn from_stat(ino: &mut Ino, st: &Stat) {
    ino.mtime = st.mtime;
    ino.ctime = st.mtime;
    ino.atime = st.atime.max(st.mtime);
    ino.btime = if st.btime == 0 || st.btime > st.mtime { st.mtime } else { st.btime };
    ino.perm = (st.mode & 0o7777) as u16;
}

/// `load`, over any tree behind `ReadFs`: a directory ([`anathema_vtree::DiskFs`]) or one in memory
/// ([`anathema_vtree::VTree`]). Same rules: the manifest wins for metadata, the tree supplies the content.
pub fn load_fs(src: &dyn ReadFs, manifest: &HashMap<String, MEntry>) -> Result<(Tree, LoadStats)> {
    let mut st = LoadStats::default();
    let mut tree = Tree::default();
    let mut by_path: HashMap<String, usize> = HashMap::new();
    let mut by_ident: HashMap<(u64, u64), usize> = HashMap::new();
    let mut pending_hard: Vec<(String, String)> = Vec::new();

    let rstat = src.lstat("/").context("the root of the tree is missing")?;
    ensure!(rstat.kind == VKind::Dir, "the root of the tree is not a directory");
    let mut rino = Ino::new(Kind::Dir);
    from_stat(&mut rino, &rstat);
    match manifest.get("") {
        Some(m) => {
            apply(&mut rino, m, &mut st);
            st.from_manifest += 1;
        }
        None => st.defaulted += 1,
    }
    tree.inodes.push(rino);
    by_path.insert(String::new(), 0);

    // walk the tree, parents before children
    let mut stack: Vec<(String, String)> = vec![("/".to_string(), String::new())];
    while let Some((dir, rel)) = stack.pop() {
        let mut names = src.list(&dir).with_context(|| format!("reading {dir}"))?;
        names.sort();
        let parent = by_path[&rel];
        for name in names {
            let relp = if rel.is_empty() { name.clone() } else { format!("{rel}/{name}") };
            let key = anathema_vtree::join(&dir, &name);
            let fst = src.lstat(&key).with_context(|| format!("stat {key}"))?;
            let m = manifest.get(&relp);
            if let Some(h) = m.and_then(|m| m.hard.clone()) {
                pending_hard.push((relp, h));
                continue;
            }
            if fst.kind == VKind::File {
                if let Some(id) = fst.ident {
                    if let Some(&ino) = by_ident.get(&id) {
                        tree.ents.push(Ent { parent, name, ino });
                        by_path.insert(relp, ino);
                        continue;
                    }
                }
            }
            let t = match fst.kind {
                VKind::Dir => 'd',
                VKind::Symlink => 'l',
                VKind::File => 'f',
                VKind::Special(c) => c,
            };
            if let Some(mt) = m.and_then(|m| m.t) {
                ensure!(mt == t, "{relp}: manifest says type {mt:?} but the tree has {t:?}");
            }
            let link = if t == 'l' {
                match m.and_then(|m| m.link.clone()) {
                    Some(l) => Some(l),
                    None => Some(src.read_link(&key)?),
                }
            } else {
                None
            };
            let mut ino = Ino::new(kind_of(t, link, m.and_then(|m| m.rdev).unwrap_or(fst.rdev))?);
            from_stat(&mut ino, &fst);
            if t == 'f' {
                ino.size = fst.size;
                ino.data = match src.data(&key)? {
                    VData::Empty => Data::None,
                    VData::Mem(b) => Data::Bytes(b.as_ref().clone()),
                    VData::File(p) => Data::Path(p),
                    VData::Slice(p, off, len) => Data::Slice(p, off, len),
                };
            }
            match m {
                Some(m) => {
                    apply(&mut ino, m, &mut st);
                    st.from_manifest += 1;
                }
                None => st.defaulted += 1,
            }
            let idx = tree.inodes.len();
            tree.inodes.push(ino);
            tree.ents.push(Ent { parent, name, ino: idx });
            if fst.kind == VKind::File {
                if let Some(id) = fst.ident {
                    by_ident.insert(id, idx);
                }
            }
            if t == 'd' {
                stack.push((key, relp.clone()));
            }
            by_path.insert(relp, idx);
        }
    }
    finish(&mut tree, &mut by_path, manifest, &mut pending_hard, &mut st)?;
    Ok((tree, st))
}

impl Ino {
    pub fn is_dir_pub(&self) -> bool {
        matches!(self.kind, Kind::Dir)
    }
}

#[cfg(unix)]
fn fs_rdev(md: &std::fs::Metadata) -> u32 {
    use std::os::unix::fs::MetadataExt;
    md.rdev() as u32
}

#[cfg(not(unix))]
fn fs_rdev(_md: &std::fs::Metadata) -> u32 {
    0
}

#[cfg(unix)]
fn special_type(md: &std::fs::Metadata) -> char {
    use std::os::unix::fs::FileTypeExt;
    let ft = md.file_type();
    if ft.is_char_device() {
        'c'
    } else if ft.is_block_device() {
        'b'
    } else if ft.is_fifo() {
        'p'
    } else {
        's'
    }
}

#[cfg(not(unix))]
fn special_type(_md: &std::fs::Metadata) -> char {
    's'
}

fn from_fs(ino: &mut Ino, md: &std::fs::Metadata) {
    let mt = ns(md.modified());
    ino.mtime = mt;
    ino.ctime = mt;
    ino.atime = ns(md.accessed()).max(mt);
    let bt = ns(md.created());
    ino.btime = if bt == 0 || bt > mt { mt } else { bt };
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        ino.perm = (md.mode() & 0o7777) as u16;
        // ownership is never taken from the host: it comes from the manifest, default root:wheel
    }
    #[cfg(not(unix))]
    {
        ino.perm = match ino.kind {
            Kind::Dir => 0o755,
            Kind::Symlink(_) => 0o755,
            _ => 0o644,
        };
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("apfs_tree_{name}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn root_without_manifest_entry_is_root_wheel_0755() {
        let d = tmp("root0700");
        std::fs::write(d.join("f"), b"x").unwrap();
        std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o700)).unwrap();
        let (tree, _) = load(&d, &HashMap::new()).unwrap();
        let r = &tree.inodes[0];
        assert_eq!((r.uid, r.gid, r.perm), (0, 0, 0o755));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn root_manifest_entry_still_wins() {
        let d = tmp("rootmanifest");
        std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o700)).unwrap();
        let m = parse_manifest("/\t0\t80\t40775\n").unwrap();
        let (tree, _) = load(&d, &m).unwrap();
        assert_eq!((tree.inodes[0].gid, tree.inodes[0].perm), (80, 0o775));
        std::fs::remove_dir_all(&d).unwrap();
    }
}
