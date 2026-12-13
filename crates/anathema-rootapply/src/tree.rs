//! A macOS root behind the `anathema_vtree::Fs` trait (a host directory or an in-memory tree), plus the ownership
//! table that a root-run script would have left in the filesystem. Paths handed to the methods are
//! absolute-in-tree ("/System/Library/..."); table keys are the symlink-resolved form of the same.

use anathema_vtree::{Data, Fs, Kind};
use anyhow::{bail, Context, Result};
use std::collections::{BTreeSet, HashMap};
use std::fs;
use std::path::Path;

pub use anathema_vtree::{basename, dirname, join};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Meta {
    pub uid: u32,
    pub gid: u32,
    pub mode: u32,
    pub flags: u32,
}

pub struct Tree<'a> {
    fs: &'a mut dyn Fs,
    base: HashMap<String, Meta>,
    table: HashMap<String, Meta>,
    touched: BTreeSet<String>,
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

impl<'a> Tree<'a> {
    pub fn new(fs: &'a mut dyn Fs, base: HashMap<String, Meta>) -> Tree<'a> {
        Tree { fs, base, table: HashMap::new(), touched: BTreeSet::new() }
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
            let here = key_of(&cur);
            if self.key_is_link(&here) {
                hops += 1;
                if hops > 40 {
                    break;
                }
                if let Ok(t) = self.fs.read_link(&here) {
                    let t = t.replace('\\', "/");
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
        self.fs.lstat(&self.resolve(p, false)).is_some()
    }
    pub fn exists(&self, p: &str) -> bool {
        self.fs.lstat(&self.resolve(p, true)).is_some()
    }
    pub fn is_file(&self, p: &str) -> bool {
        self.fs.lstat(&self.resolve(p, true)).is_some_and(|s| s.kind == Kind::File)
    }
    pub fn is_dir(&self, p: &str) -> bool {
        self.key_is_dir(&self.resolve(p, true))
    }
    /// Size in bytes of the file at `p`, 0 when there is none.
    pub fn size(&self, p: &str) -> u64 {
        self.fs.lstat(&self.resolve(p, true)).map(|s| s.size).unwrap_or(0)
    }
    fn key_is_dir(&self, key: &str) -> bool {
        self.fs.lstat(key).is_some_and(|s| s.kind == Kind::Dir)
    }
    fn key_is_link(&self, key: &str) -> bool {
        self.fs.lstat(key).is_some_and(|s| s.kind == Kind::Symlink)
    }
    /// Is there anything at exactly this resolved key (no symlink followed in the last name)?
    pub fn key_exists(&self, key: &str) -> bool {
        self.fs.lstat(key).is_some()
    }
    pub fn key_dir(&self, key: &str) -> bool {
        self.key_is_dir(key)
    }

    /// Sorted names inside directory `p`.
    pub fn list(&self, p: &str) -> Vec<String> {
        let mut v = self.fs.list(&self.resolve(p, true)).unwrap_or_default();
        v.retain(|n| !n.is_empty());
        v.sort();
        v
    }

    pub fn read(&self, p: &str) -> Result<Vec<u8>> {
        let k = self.resolve(p, true);
        self.fs.read(&k).with_context(|| format!("reading {k}"))
    }

    // ---- the table

    pub fn meta(&self, key: &str) -> Meta {
        if let Some(m) = self.table.get(key) {
            return *m;
        }
        if let Some(m) = self.base.get(key) {
            return *m;
        }
        let mode = self.fs.lstat(key).map(|s| s.mode & 0o7777).unwrap_or(0o644);
        Meta { uid: 0, gid: 0, mode, flags: 0 }
    }

    fn set_key(&mut self, key: &str, m: Meta) {
        self.table.insert(key.to_string(), m);
        self.touched.insert(key.to_string());
        if !self.key_is_link(key) {
            self.fs.chmod(key, m.mode);
        }
    }

    /// Make the whole tree workable for an unprivileged owner: every directory gets u+rwx and every regular file u+rw
    /// on the host (a root run ignores modes, the host user does not: dslocal's `Default` is 0600 in the root tar,
    /// some binaries are 0111). A path whose real mode is not already in the base manifest gets it recorded first,
    /// so the manifest still carries the true mode. Returns how many paths were opened up.
    pub fn open_up(&mut self) -> Result<usize> {
        if !self.fs.needs_open_up() {
            return Ok(0);
        }
        let mut n = 0;
        let mut stack = vec!["/".to_string()];
        while let Some(key) = stack.pop() {
            let st = self.fs.lstat(&key).with_context(|| format!("lstat {key}"))?;
            if st.kind == Kind::Symlink {
                continue;
            }
            let keep = match st.kind {
                Kind::Dir => 0o700,
                Kind::File => 0o600,
                _ => 0,
            };
            if st.mode & keep != keep {
                if !self.base.contains_key(&key) && !self.table.contains_key(&key) {
                    self.table.insert(key.clone(), Meta { uid: 0, gid: 0, mode: st.mode, flags: 0 });
                    self.touched.insert(key.clone());
                }
                self.fs.chmod(&key, st.mode | keep);
                n += 1;
            }
            if st.kind == Kind::Dir {
                for name in self.fs.list(&key).with_context(|| format!("reading {key}"))? {
                    stack.push(join(&key, &name));
                }
            }
        }
        Ok(n)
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
            if let Ok(names) = self.fs.list(key) {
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
            match self.fs.lstat(&next) {
                Some(st) => {
                    if st.kind != Kind::Dir {
                        bail!("{next} exists and is not a directory");
                    }
                }
                None => {
                    self.fs.mkdir(&next).with_context(|| format!("mkdir {next}"))?;
                    let m = self.new_meta(&next, 0o755);
                    self.set_key(&next, m);
                }
            }
            cur = next;
        }
        Ok(())
    }

    /// Put a brand new inode at `p` (replacing whatever is there) with `data`. Owner is `uid`, group is the parent's
    /// unless `gid` is given. `take` says a host file in `data` may be moved instead of copied. Returns the key.
    pub fn place(&mut self, p: &str, mode: u32, uid: u32, gid: Option<u32>, data: Data, take: bool) -> Result<String> {
        let (parent, name) = match p.trim_end_matches('/').rsplit_once('/') {
            Some((d, n)) => (if d.is_empty() { "/".to_string() } else { d.to_string() }, n.to_string()),
            None => ("/".to_string(), p.to_string()),
        };
        self.mkdir_p(&parent)?;
        let key = join(&self.resolve(&parent, true), &name);
        if self.key_is_dir(&key) {
            bail!("{key} is a directory");
        }
        self.fs.put(&key, data, take).with_context(|| format!("installing {key}"))?;
        let gid = gid.unwrap_or_else(|| self.meta(&dirname(&key)).gid);
        self.set_key(&key, Meta { uid, gid, mode, flags: 0 });
        Ok(key)
    }

    pub fn write_bytes(&mut self, p: &str, data: &[u8], mode: u32, uid: u32, gid: Option<u32>) -> Result<String> {
        self.place(p, mode, uid, gid, Data::mem(data.to_vec()), false)
    }

    /// Overwrite the content of an existing file in place (same table entry), as defaults/plutil do.
    pub fn rewrite(&mut self, p: &str, data: &[u8]) -> Result<()> {
        let key = self.resolve(p, true);
        let m = self.meta(&key);
        self.fs.put(&key, Data::mem(data.to_vec()), false).with_context(|| format!("replacing {key}"))?;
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
        self.fs.rename(&sk, &dk).with_context(|| format!("mv {sk} {dk}"))?;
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
        match self.fs.lstat(&k) {
            Some(st) if st.kind != Kind::Dir => {
                if self.fs.remove(&k).is_ok() {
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
        if self.key_is_dir(&k) && self.fs.remove(&k).is_ok() {
            self.drop_prefix(&k);
            return true;
        }
        false
    }

    // ---- manifest

    /// The manifest lines for what was touched and still exists.
    pub fn manifest(&self) -> Result<(String, usize)> {
        let mut s = String::new();
        let mut n = 0;
        for k in &self.touched {
            if self.fs.lstat(k).is_none() {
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
        Ok((s, n))
    }

    pub fn write_manifest(&self, out: &Path) -> Result<usize> {
        let (s, n) = self.manifest()?;
        let tmp = out.with_file_name(format!("{}.tmp", out.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default()));
        fs::write(&tmp, s).with_context(|| format!("writing {}", tmp.display()))?;
        fs::rename(&tmp, out).with_context(|| format!("renaming into {}", out.display()))?;
        Ok(n)
    }
}

pub fn load_manifest(path: &Path) -> Result<HashMap<String, Meta>> {
    let text = fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    parse_manifest(&text).with_context(|| format!("{}", path.display()))
}

pub fn parse_manifest(text: &str) -> Result<HashMap<String, Meta>> {
    let mut out = HashMap::new();
    for (i, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let v: serde_json::Value = serde_json::from_str(line).with_context(|| format!("line {}", i + 1))?;
        let p = v.get("path").and_then(|x| x.as_str()).with_context(|| format!("line {}: no path", i + 1))?;
        let g = |k: &str| v.get(k).and_then(|x| x.as_u64()).unwrap_or(0) as u32;
        out.insert(p.to_string(), Meta { uid: g("uid"), gid: g("gid"), mode: g("mode") & 0o7777, flags: g("flags") });
    }
    Ok(out)
}

impl Tree<'_> {
    /// Create a symlink with a new-file meta (root, parent's group, 0755).
    pub fn symlink(&mut self, p: &str, target: &str) -> Result<()> {
        let parent = dirname(p);
        self.mkdir_p(&parent)?;
        let key = join(&self.resolve(&parent, true), &basename(p));
        self.fs.symlink(&key, target).with_context(|| format!("symlink {key}"))?;
        let m = self.new_meta(&key, 0o755);
        self.set_key(&key, m);
        Ok(())
    }
}
