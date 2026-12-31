//! What an updater needs from apfs-edit: streamed data, renames and moves, symlinks, hard links, file flags, and
//! transactions that are all or nothing. Every result is read back with our reader and checked with apfsck.
//! `APFS_CUT_EXPORT=DIR` keeps the images the cut and random tests produce, and `APFS_KEEP_BIG=FILE` the large one,
//! for Apple's `fsck_apfs`.
#![cfg(unix)]

mod apfs_edit_common;
use apfs_edit_common::*;

use anathema_media::apfs::Container;
use anathema_media::apfs_edit::dev::Fault;
use anathema_media::apfs_edit::fs::Attrs;
use anathema_media::apfs_edit::{transaction, Editor};
use anathema_media::apfs_write::MemTree;
use anathema_media::readat::FileAt;
use anyhow::Result;
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::path::Path;

const UF_NODUMP: u32 = 1;
const UF_HIDDEN: u32 = 0x8000;
const SF_RESTRICTED: u32 = 0x8_0000;

#[derive(Clone, Debug, PartialEq)]
enum Kind {
    Dir,
    File(Vec<u8>),
    Link(String),
}

#[derive(Clone, Debug, PartialEq)]
struct Obj {
    kind: Kind,
    mode: u16,
    uid: u32,
    gid: u32,
    flags: u32,
    mtime: Option<u64>,
    xattrs: BTreeMap<String, Vec<u8>>,
}

impl Obj {
    fn new(kind: Kind, mode: u16, gid: u32) -> Obj {
        Obj { kind, mode, uid: 0, gid, flags: 0, mtime: None, xattrs: BTreeMap::new() }
    }
}

/// Paths name objects; two paths of one object are hard links.
#[derive(Clone, Default, Debug)]
struct Model {
    names: BTreeMap<String, u32>,
    objs: BTreeMap<u32, Obj>,
    next: u32,
}

fn parent_of(p: &str) -> &str {
    &p[..p.rfind('/').unwrap()]
}

impl Model {
    fn add(&mut self, path: &str, o: Obj) {
        self.next += 1;
        self.objs.insert(self.next, o);
        assert!(self.names.insert(path.to_string(), self.next).is_none(), "{path} twice");
    }
    fn get(&mut self, path: &str) -> &mut Obj {
        self.objs.get_mut(&self.names[path]).unwrap()
    }
    fn gid_of(&mut self, dir: &str) -> u32 {
        if dir.is_empty() {
            0
        } else {
            self.get(dir).gid
        }
    }
    fn names_of(&self, path: &str) -> usize {
        let id = self.names[path];
        self.names.values().filter(|&&x| x == id).count()
    }
    fn rename(&mut self, from: &str, to: &str) {
        let pre = format!("{from}/");
        let moved: Vec<String> = self.names.keys().filter(|k| *k == from || k.starts_with(&pre)).cloned().collect();
        for k in moved {
            let id = self.names.remove(&k).unwrap();
            self.names.insert(format!("{to}{}", &k[from.len()..]), id);
        }
    }
    fn remove(&mut self, path: &str) {
        let id = self.names.remove(path).unwrap();
        if !self.names.values().any(|&x| x == id) {
            self.objs.remove(&id);
        }
    }
    fn paths(&self, pred: impl Fn(&Obj) -> bool) -> Vec<String> {
        self.names.iter().filter(|(_, id)| pred(&self.objs[id])).map(|(p, _)| p.clone()).collect()
    }
}

/// Compare the whole volume with the model, including which names are the same inode, link counts and parents.
fn same(path: &Path, m: &Model) -> Result<(), String> {
    let c = Container::open(Box::new(FileAt::open(path).unwrap())).unwrap();
    let v = c.open_volume(0).unwrap();
    let mut seen = BTreeMap::new(); // path -> real inode
    let mut stack = vec![(String::new(), 2u64)];
    while let Some((dir, id)) = stack.pop() {
        for e in v.list_dir(id).unwrap() {
            let p = format!("{dir}/{}", e.name);
            let ino = v.inode(e.id).map_err(|x| format!("{p}: {x}"))?;
            let Some(mid) = m.names.get(&p) else { return Err(format!("{p} should not exist")) };
            let want = &m.objs[mid];
            let kind = if ino.is_dir() {
                stack.push((p.clone(), e.id));
                Kind::Dir
            } else if ino.is_symlink() {
                Kind::Link(v.readlink(&ino).unwrap())
            } else {
                Kind::File(v.read_file(&ino).map_err(|x| format!("{p}: {x}"))?)
            };
            let xattrs: BTreeMap<String, Vec<u8>> = v.xattrs(e.id).unwrap().into_iter().filter(|(n, _)| n.starts_with("com.example.")).collect();
            let got = Obj { kind, mode: ino.mode & 0o7777, uid: ino.uid, gid: ino.gid, flags: ino.bsd_flags, mtime: want.mtime.map(|_| ino.mtime), xattrs };
            if got != *want {
                let short = |o: &Obj| format!("{:?}", Obj { kind: match &o.kind { Kind::File(d) => Kind::Link(format!("{} bytes", d.len())), k => k.clone() }, ..o.clone() });
                return Err(format!("{p} differs: {} instead of {}", short(&got), short(want)));
            }
            let want_links = if ino.is_dir() { m.names.keys().filter(|k| parent_of(k) == p).count() } else { m.names_of(&p) };
            if ino.nlink as usize != want_links {
                return Err(format!("{p}: link count {} instead of {want_links}", ino.nlink));
            }
            if (ino.is_dir() || ino.nlink == 1) && ino.parent != id {
                return Err(format!("{p}: parent {} instead of {id}", ino.parent));
            }
            seen.insert(p, e.id);
        }
    }
    if seen.len() != m.names.len() {
        let missing: Vec<_> = m.names.keys().filter(|k| !seen.contains_key(*k)).take(5).collect();
        return Err(format!("{} entries instead of {}, missing {missing:?}", seen.len(), m.names.len()));
    }
    for (a, ida) in &seen {
        for (b, idb) in &seen {
            if (ida == idb) != (m.names[a] == m.names[b]) {
                return Err(format!("{a} and {b}: hard links differ"));
            }
        }
        if m.names_of(a) == 1 && seen.values().filter(|x| *x == ida).count() != 1 {
            return Err(format!("{a}: shares its inode"));
        }
    }
    Ok(())
}

fn verify(path: &Path, m: &Model) {
    apfsck(path);
    let mut ed = Editor::open(path.to_str().unwrap(), false).unwrap();
    ed.verify_spaceman().unwrap();
    ed.select_read("Data").unwrap();
    let (have, sum) = ed.alloc_balance().unwrap();
    assert_eq!(have, sum, "apfs_fs_alloc_count vs node counts + data totals + 1");
    if let Err(e) = same(path, m) {
        panic!("{e}");
    }
}

#[derive(Clone, Debug)]
enum Op {
    Put(String, Vec<u8>, Attrs),
    Mkdir(String),
    Symlink(String, String),
    Link(String, String),
    Mv(String, String),
    Rm(String),
    Chflags(String, u32),
    Chmod(String, u16),
    Chown(String, u32, u32),
    XSet(String, String, Vec<u8>),
    XRm(String, String),
}

fn apply(ed: &mut Editor, ops: &[Op]) -> Result<()> {
    for op in ops {
        match op {
            Op::Put(p, d, a) => ed.put_file(p, d, *a)?,
            Op::Mkdir(p) => ed.mkdir(p, Attrs::default())?,
            Op::Symlink(p, t) => ed.symlink(p, t, Attrs::default())?,
            Op::Link(a, b) => ed.hard_link(a, b)?,
            Op::Mv(a, b) => ed.rename(a, b)?,
            Op::Rm(p) => ed.rm(p)?,
            Op::Chflags(p, f) => ed.chflags(p, *f)?,
            Op::Chmod(p, m) => ed.chmod(p, *m)?,
            Op::Chown(p, u, g) => ed.chown(p, *u, *g)?,
            Op::XSet(p, n, d) => ed.xattr_set(p, n, d)?,
            Op::XRm(p, n) => ed.xattr_rm(p, n)?,
        }
    }
    Ok(())
}

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
    fn pick<'a, T>(&mut self, v: &'a [T]) -> &'a T {
        &v[self.below(v.len() as u64) as usize]
    }
    fn bytes(&mut self, n: usize) -> Vec<u8> {
        (0..n).map(|_| self.next() as u8).collect()
    }
}

const NAMES: [&str; 6] = ["new", "Ärger", "日本", "straße", "x.plist", "e\u{301}"];

/// Choose one operation that the volume must accept, and apply it to the model.
fn random_op(m: &mut Model, r: &mut Rng, serial: &mut u32) -> Option<Op> {
    let dirs: Vec<String> = std::iter::once(String::new()).chain(m.paths(|o| o.kind == Kind::Dir)).collect();
    let files = m.paths(|o| matches!(o.kind, Kind::File(_)));
    let all: Vec<String> = m.names.keys().cloned().collect();
    let dir = r.pick(&dirs).clone();
    *serial += 1;
    let fresh = format!("{dir}/{}-{serial}", r.pick(&NAMES));
    Some(match r.below(14) {
        0 | 1 => {
            let n = *r.pick(&[0, 1, 100, 4096, 4097, 20000, 70000]);
            let data = r.bytes(n);
            let gid = m.gid_of(&dir);
            m.add(&fresh, Obj::new(Kind::File(data.clone()), 0o644, gid));
            Op::Put(fresh, data, Attrs::default())
        }
        2 if !files.is_empty() => {
            let p = r.pick(&files).clone();
            let n = *r.pick(&[0, 5, 4096, 12345, 50000]);
            let data = r.bytes(n);
            let a = Attrs {
                mode: (r.below(2) == 0).then_some(0o600),
                owner: (r.below(3) == 0).then_some((501, 20)),
                flags: (r.below(3) == 0).then_some(SF_RESTRICTED),
                mtime: (r.below(2) == 0).then_some(T0 + *serial as u64),
                crtime: None,
            };
            let o = m.get(&p);
            o.kind = Kind::File(data.clone());
            if let Some(x) = a.mode {
                o.mode = x;
            }
            if let Some(x) = a.owner {
                (o.uid, o.gid) = x;
            }
            if let Some(x) = a.flags {
                o.flags = x;
            }
            o.mtime = a.mtime;
            Op::Put(p, data, a)
        }
        3 => {
            let gid = m.gid_of(&dir);
            m.add(&fresh, Obj::new(Kind::Dir, 0o755, gid));
            Op::Mkdir(fresh)
        }
        4 => {
            let target = format!("../{}-{serial}", r.pick(&NAMES));
            let gid = m.gid_of(&dir);
            m.add(&fresh, Obj::new(Kind::Link(target.clone()), 0o755, gid));
            Op::Symlink(fresh, target)
        }
        5 if !files.is_empty() => {
            let p = r.pick(&files).clone();
            let id = m.names[&p];
            m.names.insert(fresh.clone(), id);
            Op::Link(p, fresh)
        }
        6 | 7 | 8 if !all.is_empty() => {
            let p = r.pick(&all).clone();
            let to = if r.below(8) == 0 {
                // the same name in another case, on this case-insensitive volume
                let (d, n) = p.rsplit_once('/').unwrap();
                let up = if n.starts_with("new") { n.replacen("new", "NEW", 1) } else { n.replacen("NEW", "new", 1) };
                if up == n {
                    return None;
                }
                format!("{d}/{up}")
            } else {
                fresh
            };
            if to == p || to.starts_with(&format!("{p}/")) {
                return None;
            }
            // a modification time set before stays; renames only change the change time
            m.rename(&p, &to);
            Op::Mv(p, to)
        }
        9 if !all.is_empty() => {
            let p = r.pick(&all).clone();
            let pre = format!("{p}/");
            if m.names_of(&p) > 1 || m.names.keys().any(|k| k.starts_with(&pre)) {
                return None;
            }
            m.remove(&p);
            Op::Rm(p)
        }
        10 if !all.is_empty() => {
            let p = r.pick(&all).clone();
            let f = *r.pick(&[0, UF_NODUMP, UF_HIDDEN, SF_RESTRICTED, UF_HIDDEN | SF_RESTRICTED]);
            m.get(&p).flags = f;
            Op::Chflags(p, f)
        }
        11 if !all.is_empty() => {
            let p = r.pick(&all).clone();
            let mode = 0o700 + r.below(0o77) as u16;
            m.get(&p).mode = mode;
            Op::Chmod(p, mode)
        }
        12 if !all.is_empty() => {
            let p = r.pick(&all).clone();
            let (u, g) = (r.below(600) as u32, r.below(100) as u32);
            let o = m.get(&p);
            (o.uid, o.gid) = (u, g);
            Op::Chown(p, u, g)
        }
        13 if !all.is_empty() => {
            let marked = m.paths(|o| !o.xattrs.is_empty());
            let p = if !marked.is_empty() && r.below(2) == 0 { r.pick(&marked).clone() } else { r.pick(&all).clone() };
            let name = r.pick(&["com.example.a", "com.example.b"]).to_string();
            let o = m.get(&p);
            if o.xattrs.contains_key(&name) {
                o.xattrs.remove(&name);
                Op::XRm(p, name)
            } else {
                let n = *r.pick(&[1, 50, 3804]);
                let v = r.bytes(n);
                o.xattrs.insert(name.clone(), v.clone());
                Op::XSet(p, name, v)
            }
        }
        _ => return None,
    })
}

/// /d1, /d1/d2 and a few files, with the model of them.
fn base_tree(files: usize) -> (MemTree, Model) {
    let mut t = MemTree::new(T0);
    let mut m = Model::default();
    let d1 = t.dir(MemTree::ROOT, "d1");
    let d2 = t.dir(d1, "d2");
    m.add("/d1", Obj::new(Kind::Dir, 0o755, 0));
    m.add("/d1/d2", Obj::new(Kind::Dir, 0o755, 0));
    for i in 0..files {
        let data: Vec<u8> = (0..(i * 997) % 9000).map(|j| (i * 31 + j) as u8).collect();
        let (dir, pre) = [(MemTree::ROOT, ""), (d1, "/d1"), (d2, "/d1/d2")][i % 3];
        t.file(dir, &format!("f{i}"), &data);
        m.add(&format!("{pre}/f{i}"), Obj::new(Kind::File(data), 0o644, 0));
    }
    (t, m)
}

#[test]
fn random_update_sequences() {
    let rounds: u32 = std::env::var("APFS_EDIT_ROUNDS").ok().and_then(|x| x.parse().ok()).unwrap_or(30);
    for seed in [0x0bad_5eedu64, 0x5151_5151, 7, 99_991] {
        let t = tmpdir(&format!("upd{seed:x}"));
        let img = t.0.join("u.img");
        let (mut tree, mut m) = base_tree(30);
        build(&img, 32768, &mut tree);
        let mut r = Rng(seed);
        let mut serial = 0;
        let mut kinds = [0u32; 11];
        for round in 0..rounds {
            let n = 1 + r.below(12);
            let ops: Vec<Op> = (0..n).filter_map(|_| random_op(&mut m, &mut r, &mut serial)).collect();
            for o in &ops {
                let k = match o {
                    Op::Put(..) => 0, Op::Mkdir(..) => 1, Op::Symlink(..) => 2, Op::Link(..) => 3, Op::Mv(..) => 4, Op::Rm(..) => 5,
                    Op::Chflags(..) => 6, Op::Chmod(..) => 7, Op::Chown(..) => 8, Op::XSet(..) => 9, Op::XRm(..) => 10,
                };
                kinds[k] += 1;
            }
            if ops.is_empty() {
                continue;
            }
            transaction(img.to_str().unwrap(), "Data", false, Fault::default(), &mut |ed| apply(ed, &ops))
                .unwrap_or_else(|e| panic!("seed {seed:x} round {round}: {e:#}\n{ops:?}"));
            apfsck(&img);
            if let Err(e) = same(&img, &m) {
                panic!("seed {seed:x} round {round}: {e}\n{ops:?}");
            }
        }
        verify(&img, &m);
        if let Some(d) = std::env::var_os("APFS_CUT_EXPORT") {
            std::fs::copy(&img, Path::new(&d).join(format!("random-{seed:x}.img"))).unwrap();
        }
        eprintln!("seed {seed:x}: put/mkdir/symlink/link/mv/rm/chflags/chmod/chown/xset/xrm {kinds:?}");
    }
}

/// A transaction with every kind of operation, including a replaced compressed file and a moved hard link.
fn mixed() -> (MemTree, Model, Vec<Op>, Model) {
    let (mut t, mut m) = base_tree(20);
    let c = t.file(MemTree::ROOT, "c.plist", b"");
    let mut hdr = b"fpmc".to_vec();
    hdr.extend_from_slice(&3u32.to_le_bytes());
    hdr.extend_from_slice(&5u64.to_le_bytes());
    hdr.extend_from_slice(b"\xffhello");
    t.compress(c, hdr, 5, vec![]);
    let mut o = Obj::new(Kind::File(b"hello".to_vec()), 0o644, 0);
    o.flags = 0x20;
    m.add("/c.plist", o);
    let old = m.clone();
    let mut r = Rng(77);
    let (big, rep) = (r.bytes(150_000), r.bytes(30_000));
    let ops = vec![
        Op::Mkdir("/previous".into()),
        Op::Mv("/f0".into(), "/previous/f0".into()),
        Op::Mv("/d1/d2".into(), "/previous/d2".into()),
        Op::Put("/f0".into(), big.clone(), Attrs::default()),
        Op::Put("/d1/f1".into(), rep.clone(), Attrs { mode: Some(0o755), flags: Some(SF_RESTRICTED), mtime: Some(T0 + 5), ..Default::default() }),
        Op::Put("/c.plist".into(), b"plain now".to_vec(), Attrs::default()),
        Op::Symlink("/d1/ln".into(), "../f0".into()),
        Op::Link("/f3".into(), "/d1/f3-too".into()),
        Op::Mv("/d1/f3-too".into(), "/previous/f3".into()),
        Op::Mv("/f6".into(), "/F6".into()),
        Op::Chflags("/f9".into(), UF_HIDDEN),
        Op::Rm("/f12".into()),
        Op::XSet("/f9".into(), "com.example.a".into(), vec![9; 3000]),
    ];
    let mut n = m.clone();
    n.add("/previous", Obj::new(Kind::Dir, 0o755, 0));
    n.rename("/f0", "/previous/f0");
    n.rename("/d1/d2", "/previous/d2");
    n.add("/f0", Obj::new(Kind::File(big), 0o644, 0));
    {
        let o = n.get("/d1/f1");
        (o.kind, o.mode, o.flags, o.mtime) = (Kind::File(rep), 0o755, SF_RESTRICTED, Some(T0 + 5));
    }
    {
        let o = n.get("/c.plist");
        (o.kind, o.flags) = (Kind::File(b"plain now".to_vec()), 0);
    }
    n.add("/d1/ln", Obj::new(Kind::Link("../f0".into()), 0o755, 0));
    let f3 = n.names["/f3"];
    n.names.insert("/previous/f3".into(), f3);
    n.rename("/f6", "/F6");
    n.get("/f9").flags = UF_HIDDEN;
    n.get("/f9").xattrs.insert("com.example.a".into(), vec![9; 3000]);
    n.remove("/f12");
    drop(m);
    (t, old, ops, n)
}

/// Power loss after every single block write of a transaction, data blocks included, and with that write torn three
/// ways: the volume is entirely the old or entirely the new state.
#[test]
fn a_cut_at_every_write_leaves_old_or_new() {
    let t = tmpdir("cuts");
    let img = t.0.join("c.img");
    let (mut tree, old, ops, new) = mixed();
    build(&img, 8192, &mut tree);
    verify(&img, &old);
    let pristine = std::fs::read(&img).unwrap();
    let total = {
        let (_, ed) = transaction(img.to_str().unwrap(), "Data", false, Fault::default(), &mut |ed| apply(ed, &ops)).unwrap();
        ed.dev.writes()
    };
    verify(&img, &new);
    let export = std::env::var_os("APFS_CUT_EXPORT").map(std::path::PathBuf::from);
    let (mut was_old, mut was_new, mut unclean) = (0, 0, 0);
    // block 0 must differ from the old one only in its first sector (macOS does not mount a half-written one)
    assert!(std::fs::read(&img).unwrap()[512..4096] == pristine[512..4096], "block 0 changed beyond its first sector");
    let tears = [None, Some((0, 512)), Some((0, 2048)), Some((512, 4096)), Some((2048, 4096)), Some((0, 40))];
    for k in 0..total {
        for (ti, torn) in tears.iter().enumerate() {
            // the last write is block 0: there a disk tears between sectors, never inside one
            if k == total - 1 && *torn == Some((0, 40)) {
                continue;
            }
            std::fs::write(&img, &pristine).unwrap();
            let res = transaction(img.to_str().unwrap(), "Data", false, Fault { after_writes: Some(k), torn: *torn }, &mut |ed| apply(ed, &ops));
            assert!(res.is_err(), "no failure at write {k} of {total}");
            drop(res);
            if let Some(d) = &export {
                std::fs::copy(&img, d.join(format!("cut-{k:04}-{ti}.img"))).unwrap();
            }
            let ed = Editor::open(img.to_str().unwrap(), false).unwrap();
            let dirty = ed.container_refusal().is_some();
            unclean += dirty as u32;
            match ed.ck.xid {
                1 => {
                    was_old += 1;
                    apfsck(&img);
                    same(&img, &old).unwrap_or_else(|e| panic!("cut after {k} writes, torn {torn:?}: {e}"));
                }
                2 => {
                    was_new += 1;
                    apfsck_with(&img, if ed.ck.block0_current { "-cw" } else { "-w" });
                    same(&img, &new).unwrap_or_else(|e| panic!("cut after {k} writes, torn {torn:?}: {e}"));
                }
                x => panic!("cut after {k} writes: transaction {x}"),
            }
        }
    }
    let cuts = was_old + was_new;
    eprintln!("{total} block writes, {cuts} cuts: {was_old} old, {was_new} new ({unclean} of all reported not cleanly unmounted)");
    // the commit happens with the superblock, the last write but one: only a cut in block 0, or a torn superblock whose
    // missing part was there already, comes after it
    assert!(was_new <= 2 * tears.len() && was_old >= cuts - 2 * tears.len(), "{was_old} old, {was_new} new");
}

#[test]
fn a_refusal_anywhere_writes_nothing() {
    let t = tmpdir("nowrite");
    let img = t.0.join("n.img");
    let (mut tree, mut m) = base_tree(6);
    build(&img, 4096, &mut tree);
    let before = std::fs::read(&img).unwrap();
    let run = |ops: &[Op]| transaction(img.to_str().unwrap(), "Data", false, Fault::default(), &mut |ed| apply(ed, ops)).map(|_| ()).map_err(|e| format!("{e:#}"));
    let put = Op::Put("/first".into(), vec![1; 100_000], Attrs::default());
    for (bad, why) in [
        (Op::Rm("/nope".into()), "/nope: not found"),
        (Op::Mv("/f0".into(), "/f3".into()), "/f3: already exists"),
        (Op::Mv("/d1".into(), "/d1/d2/d1".into()), "cannot move into itself"),
        (Op::Chflags("/f0".into(), 0x20), "cannot be changed"),
        (Op::Symlink("/f0".into(), "x".into()), "already exists"),
        (Op::Put("/big".into(), vec![0; 20 << 20], Attrs::default()), "the container is full"),
    ] {
        let e = run(&[put.clone(), bad.clone()]).err().unwrap_or_else(|| panic!("{:.60} was accepted", format!("{bad:?}")));
        assert!(e.contains(why), "{bad:?}: {e}");
        assert!(std::fs::read(&img).unwrap() == before, "{e}: the image changed");
    }
    // after a failed operation the transaction cannot be committed, even by a caller that carries on
    let mut ed = Editor::open(img.to_str().unwrap(), true).unwrap();
    ed.select("Data").unwrap();
    assert!(ed.rm("/nope").is_err());
    ed.chmod("/f0", 0o600).unwrap();
    assert!(ed.commit(false, Fault::default()).unwrap_err().to_string().contains("nothing can be committed"));
    assert!(std::fs::read(&img).unwrap() == before);
    // a case-only rename is not "already exists", and a dry run writes nothing
    transaction(img.to_str().unwrap(), "Data", true, Fault::default(), &mut |ed| apply(ed, &[Op::Mv("/d1".into(), "/D1".into())])).unwrap();
    assert!(std::fs::read(&img).unwrap() == before);
    run(&[Op::Mv("/d1".into(), "/D1".into())]).unwrap();
    m.rename("/d1", "/D1");
    verify(&img, &m);
}

/// Deterministic file contents of any length without holding them.
struct Stream {
    seed: u64,
    at: u64,
    len: u64,
}
impl Read for Stream {
    fn read(&mut self, b: &mut [u8]) -> std::io::Result<usize> {
        let n = (self.len - self.at).min(b.len() as u64) as usize;
        for (i, x) in b[..n].iter_mut().enumerate() {
            let p = self.at + i as u64;
            *x = ((p / 8).wrapping_add(self.seed).wrapping_mul(0x9E37_79B9_7F4A_7C15) >> (8 * (p % 8))) as u8;
        }
        self.at += n as u64;
        Ok(n)
    }
}

/// Compares what is written to it with a `Stream`.
struct Check(Stream, bool);
impl Write for Check {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        let mut want = vec![0; b.len()];
        let n = self.0.read(&mut want)?;
        self.1 &= n == b.len() && want == b;
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// 5,500 file operations and more than 5 GiB of new data in one transaction, across two chunk-info blocks. Writes
/// that much to disk, so it only runs when asked for: `APFS_EDIT_TMP=DIR cargo test --release ... -- --ignored`.
#[test]
#[ignore = "writes more than 5 GiB"]
fn five_thousand_files_and_five_gib() {
    let t = tmpdir("huge");
    let img = t.0.join("h.img");
    let mut tree = MemTree::new(T0);
    tree.dir(MemTree::ROOT, "usr");
    build(&img, 24 << 18, &mut tree);
    let path = img.to_str().unwrap().to_string();
    // the old system: 1,500 files in 30 directories
    let old_len = |i: u64| 1 + (i * 7919) % 60_000;
    transaction(&path, "Data", false, Fault::default(), &mut |ed| {
        for d in 0..30 {
            ed.mkdir(&format!("/usr/d{d}"), Attrs::default())?;
        }
        for i in 0..1500u64 {
            ed.put_from(&format!("/usr/d{}/f{i}", i % 30), old_len(i), &mut Stream { seed: i, at: 0, len: old_len(i) }, Attrs::default())?;
        }
        Ok(())
    })
    .unwrap();
    apfsck(&img);
    // the update: 1,000 moved away, 500 replaced, 4,500 new
    let len = |i: u64| 200_000 + (i * 104_729) % 1_900_000;
    let start = std::time::Instant::now();
    let (r, _) = transaction(&path, "Data", false, Fault::default(), &mut |ed| {
        // start near the end of the first chunk-info block's 16 GiB
        ed.set_alloc_cursor(31 << 17);
        ed.mkdir("/previous", Attrs::default())?;
        for i in 0..1000u64 {
            ed.rename(&format!("/usr/d{}/f{i}", i % 30), &format!("/previous/f{i}"))?;
        }
        for i in 1000..1500u64 {
            ed.put_from(&format!("/usr/d{}/f{i}", i % 30), len(i), &mut Stream { seed: i + 100_000, at: 0, len: len(i) }, Attrs::default())?;
        }
        for i in 1500..6000u64 {
            ed.put_from(&format!("/usr/d{}/g{i}", i % 30), len(i), &mut Stream { seed: i + 100_000, at: 0, len: len(i) }, Attrs::default())?;
        }
        Ok(())
    })
    .unwrap();
    let new_bytes: u64 = (1000..6000).map(len).sum();
    assert!(new_bytes >= 5 << 30, "{new_bytes}");
    eprintln!("{new_bytes} new bytes in {:?}, {r:?}", start.elapsed());
    apfsck(&img);
    let mut ed = Editor::open(&path, false).unwrap();
    ed.verify_spaceman().unwrap();
    ed.select_read("Data").unwrap();
    let (have, sum) = ed.alloc_balance().unwrap();
    assert_eq!(have, sum);
    let c = Container::open(Box::new(FileAt::open(&img).unwrap())).unwrap();
    let v = c.open_volume(0).unwrap();
    let check = |p: String, seed: u64, len: u64| {
        let ino = v.lookup(&p, true).unwrap_or_else(|e| panic!("{p}: {e}"));
        let mut w = Check(Stream { seed, at: 0, len }, true);
        v.write_file(&ino, &mut w, &mut |_| {}).unwrap();
        assert!(w.1 && w.0.at == len, "{p}: contents differ");
    };
    for i in 0..1000 {
        check(format!("/previous/f{i}"), i, old_len(i));
    }
    for i in 1000..1500 {
        check(format!("/usr/d{}/f{i}", i % 30), i + 100_000, len(i));
    }
    for i in 1500..6000 {
        check(format!("/usr/d{}/g{i}", i % 30), i + 100_000, len(i));
    }
    if let Some(to) = std::env::var_os("APFS_KEEP_BIG") {
        std::fs::rename(&img, to).unwrap();
    }
}

/// A compressed file whose data is in the resource fork: replacing it frees the fork's stream.
#[test]
fn a_compressed_resource_fork_is_freed() {
    let t = tmpdir("fork");
    let img = t.0.join("f.img");
    let (mut tree, mut m) = base_tree(3);
    let c = tree.file(MemTree::ROOT, "big.bin", b"");
    let mut hdr = b"fpmc".to_vec();
    hdr.extend_from_slice(&4u32.to_le_bytes());
    hdr.extend_from_slice(&100_000u64.to_le_bytes());
    tree.compress(c, hdr, 100_000, vec![0x5A; 30_000]);
    build(&img, 8192, &mut tree);
    let free = |p: &Path| Editor::open(p.to_str().unwrap(), false).unwrap().free_blocks();
    let before = free(&img);
    transaction(img.to_str().unwrap(), "Data", false, Fault::default(), &mut |ed| ed.put_file("/big.bin", b"plain", Attrs::default())).unwrap();
    m.add("/big.bin", Obj::new(Kind::File(b"plain".to_vec()), 0o644, 0));
    verify(&img, &m);
    // 8 blocks of the fork are free again, 1 holds the new contents
    assert!(free(&img) >= before + 6, "{before} -> {}", free(&img));
    let c = Container::open(Box::new(FileAt::open(&img).unwrap())).unwrap();
    let v = c.open_volume(0).unwrap();
    let id = v.lookup("/big.bin", true).unwrap().id;
    assert!(v.xattr_names(id).unwrap().is_empty());
}
