//! A host directory standing in for a macOS root, plus the ownership table that a root-run script would have left in
//! the filesystem. Paths handed to the methods are absolute-in-tree ("/System/Library/..."); table keys are the
//! symlink-resolved form of the same.

use anyhow::{bail, Context, Result};
use std::collections::{BTreeSet, HashMap};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Meta {
    pub uid: u32,
    pub gid: u32,
    pub mode: u32,
    pub flags: u32,
}

pub struct Tree {
    root: PathBuf,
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

impl Tree {
    pub fn new(root: &Path, base: HashMap<String, Meta>) -> Tree {
        Tree { root: root.to_path_buf(), base, table: HashMap::new(), touched: BTreeSet::new() }
    }

    pub fn host(&self, key: &str) -> PathBuf {
        let rel = key.trim_start_matches('/');
        if rel.is_empty() {
            self.root.clone()
        } else {
            self.root.join(rel)
        }
    }

    /// Resolve `p` to a real in-tree key. Symlinks (absolute targets are re-rooted at the tree) are followed in every
    /// component, and in the last one only when `follow_last`. `..` never climbs above the root.
    pub fn resolve(&self, p: &str, follow_last: bool) -> String {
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
            let host = self.host(&key_of(&cur));
            let is_link = fs::symlink_metadata(&host).map(|m| m.file_type().is_symlink()).unwrap_or(false);
            if is_link {
                hops += 1;
                if hops > 40 {
                    break;
                }
                if let Ok(t) = fs::read_link(&host) {
                    let t = t.to_string_lossy().replace('\\', "/");
                    cur.pop();
                    if t.starts_with('/') {
                        cur.clear();
                    }
                    for x in comps(&t).into_iter().rev() {
                        work.push(x);
                    }
                }
            }
        }
        key_of(&cur)
    }

    // ---- queries

    pub fn lexists(&self, p: &str) -> bool {
        fs::symlink_metadata(self.host(&self.resolve(p, false))).is_ok()
    }
    pub fn exists(&self, p: &str) -> bool {
        fs::symlink_metadata(self.host(&self.resolve(p, true))).is_ok()
    }
    pub fn is_file(&self, p: &str) -> bool {
        fs::metadata(self.host(&self.resolve(p, true))).map(|m| m.is_file()).unwrap_or(false)
    }
    pub fn is_dir(&self, p: &str) -> bool {
        fs::metadata(self.host(&self.resolve(p, true))).map(|m| m.is_dir()).unwrap_or(false)
    }
    fn key_is_dir(&self, key: &str) -> bool {
        fs::symlink_metadata(self.host(key)).map(|m| m.is_dir()).unwrap_or(false)
    }
    fn key_is_link(&self, key: &str) -> bool {
        fs::symlink_metadata(self.host(key)).map(|m| m.file_type().is_symlink()).unwrap_or(false)
    }

    /// Sorted names inside directory `p`.
    pub fn list(&self, p: &str) -> Vec<String> {
        let mut v: Vec<String> = match fs::read_dir(self.host(&self.resolve(p, true))) {
            Ok(rd) => rd.filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().into_owned()).collect(),
            Err(_) => Vec::new(),
        };
        v.sort();
        v
    }

    pub fn read(&self, p: &str) -> Result<Vec<u8>> {
        let h = self.host(&self.resolve(p, true));
        fs::read(&h).with_context(|| format!("reading {}", h.display()))
    }

    // ---- the table

    pub fn meta(&self, key: &str) -> Meta {
        if let Some(m) = self.table.get(key) {
            return *m;
        }
        if let Some(m) = self.base.get(key) {
            return *m;
        }
        let mode = match fs::symlink_metadata(self.host(key)) {
            Ok(md) => host_mode(&md),
            Err(_) => 0o644,
        };
        Meta { uid: 0, gid: 0, mode, flags: 0 }
    }

    fn set_key(&mut self, key: &str, m: Meta) {
        self.table.insert(key.to_string(), m);
        self.touched.insert(key.to_string());
        self.host_chmod(key, m.mode);
    }

    #[cfg(unix)]
    fn host_chmod(&self, key: &str, mode: u32) {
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
    fn host_chmod(&self, _key: &str, _mode: u32) {}

    /// Make the whole tree workable for an unprivileged owner: every directory gets u+rwx and every regular file u+rw
    /// on the host (a root run ignores modes, the host user does not: dslocal's `Default` is 0600 in the root tar,
    /// some binaries are 0111). A path whose real mode is not already in the base manifest gets it recorded first,
    /// so the manifest still carries the true mode. Returns how many paths were opened up.
    #[cfg(unix)]
    pub fn open_up(&mut self) -> Result<usize> {
        use std::os::unix::fs::PermissionsExt;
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
                fs::set_permissions(&h, fs::Permissions::from_mode(mode | keep))
                    .with_context(|| format!("chmod u+rw {}", h.display()))?;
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
            if let Ok(rd) = fs::read_dir(self.host(key)) {
                let mut names: Vec<String> = rd.filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().into_owned()).collect();
                names.sort();
                for n in names {
                    out.extend(self.subtree(&join(key, &n)));
                }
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
            match fs::symlink_metadata(self.host(&next)) {
                Ok(md) => {
                    if !md.is_dir() {
                        bail!("{next} exists and is not a directory");
                    }
                }
                Err(_) => {
                    fs::create_dir(self.host(&next)).with_context(|| format!("mkdir {next}"))?;
                    let m = self.new_meta(&next, 0o755);
                    self.set_key(&next, m);
                }
            }
            cur = next;
        }
        Ok(())
    }

    /// Put a brand new inode at `p` (replacing whatever is there). `fill` writes the content to the temp path it is
    /// given. Owner is root, group is the parent's unless `gid` is given. Returns the key.
    pub fn place(&mut self, p: &str, mode: u32, uid: u32, gid: Option<u32>, fill: impl FnOnce(&Path) -> Result<()>) -> Result<String> {
        let (parent, name) = match p.trim_end_matches('/').rsplit_once('/') {
            Some((d, n)) => (if d.is_empty() { "/".to_string() } else { d.to_string() }, n.to_string()),
            None => ("/".to_string(), p.to_string()),
        };
        self.mkdir_p(&parent)?;
        let key = join(&self.resolve(&parent, true), &name);
        let host = self.host(&key);
        if let Ok(md) = fs::symlink_metadata(&host) {
            if md.is_dir() {
                bail!("{key} is a directory");
            }
            fs::remove_file(&host).with_context(|| format!("removing {key}"))?;
        }
        let tmp = host.with_file_name(format!("{name}.m27new"));
        let _ = fs::remove_file(&tmp);
        fill(&tmp)?;
        fs::rename(&tmp, &host).with_context(|| format!("installing {key}"))?;
        let gid = gid.unwrap_or_else(|| self.meta(&dirname(&key)).gid);
        self.set_key(&key, Meta { uid, gid, mode, flags: 0 });
        Ok(key)
    }

    pub fn write_bytes(&mut self, p: &str, data: &[u8], mode: u32, uid: u32, gid: Option<u32>) -> Result<String> {
        self.place(p, mode, uid, gid, |tmp| {
            let mut f = fs::File::create(tmp).with_context(|| format!("creating {}", tmp.display()))?;
            f.write_all(data)?;
            Ok(())
        })
    }

    /// Overwrite the content of an existing file in place (same table entry), as defaults/plutil do.
    pub fn rewrite(&mut self, p: &str, data: &[u8]) -> Result<()> {
        let key = self.resolve(p, true);
        let m = self.meta(&key);
        let host = self.host(&key);
        let tmp = host.with_file_name(format!("{}.m27new", basename(&key)));
        fs::write(&tmp, data).with_context(|| format!("writing {}", tmp.display()))?;
        fs::rename(&tmp, &host).with_context(|| format!("replacing {key}"))?;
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
        let entries: Vec<(String, Meta)> = self.subtree(&sk).into_iter().map(|k| {
            let m = self.meta(&k);
            (k, m)
        }).collect();
        let dh = self.host(&dk);
        if let Ok(md) = fs::symlink_metadata(&dh) {
            if !md.is_dir() {
                fs::remove_file(&dh)?;
            }
        }
        fs::rename(self.host(&sk), &dh).with_context(|| format!("mv {sk} {dk}"))?;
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
        let h = self.host(&k);
        match fs::symlink_metadata(&h) {
            Ok(md) if !md.is_dir() => {
                if fs::remove_file(&h).is_ok() {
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
        if fs::remove_dir(self.host(&k)).is_ok() {
            self.drop_prefix(&k);
            return true;
        }
        false
    }

    // ---- manifest

    pub fn write_manifest(&self, out: &Path) -> Result<usize> {
        let mut s = String::new();
        let mut n = 0;
        for k in &self.touched {
            if fs::symlink_metadata(self.host(k)).is_err() {
                continue;
            }
            let m = self.meta(k);
            s.push_str(&format!(
                "{{\"path\":{},\"uid\":{},\"gid\":{},\"mode\":{},\"flags\":{}}}\n",
                serde_json::to_string(k)?,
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

impl Tree {
    /// Create a symlink with a new-file meta (root, parent's group, 0755). Unix hosts only.
    #[cfg(unix)]
    pub fn symlink(&mut self, p: &str, target: &str) -> Result<()> {
        let parent = dirname(p);
        self.mkdir_p(&parent)?;
        let key = join(&self.resolve(&parent, true), &basename(p));
        let h = self.host(&key);
        if fs::symlink_metadata(&h).is_ok() {
            fs::remove_file(&h)?;
        }
        std::os::unix::fs::symlink(target, &h).with_context(|| format!("symlink {key}"))?;
        let m = self.new_meta(&key, 0o755);
        self.set_key(&key, m);
        Ok(())
    }

    #[cfg(not(unix))]
    pub fn symlink(&mut self, p: &str, _target: &str) -> Result<()> {
        eprintln!("warning: symlink {p} skipped on this host");
        Ok(())
    }
}
