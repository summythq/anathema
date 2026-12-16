//! apfs-edit round trips: images from our writer are edited, then read back with our reader (and apfs-fuse when
//! `APFS_FUSE` is set) and checked with strict apfsck (`APFSCK`, `apfsck -cw`; skipped when not installed).
//! Includes randomized edit sequences, many-record transactions that split and shrink trees, injected crashes in
//! the middle of a commit, dry runs and refusals.
#![cfg(unix)]

use anathema_media::apfs::Container;
use anathema_media::apfs_edit::dev::Fault;
use anathema_media::apfs_edit::fs::Attrs;
use anathema_media::apfs_edit::Editor;
use anathema_media::apfs_write::{mkfs, Kind, MemTree, Params};
use anathema_media::readat::FileAt;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

const T0: u64 = 1_700_000_000_000_000_000;

struct Tmp(PathBuf);
impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
fn tmpdir(tag: &str) -> Tmp {
    let base = std::env::var_os("APFS_EDIT_TMP").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    let d = base.join(format!("apfs-edit-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    Tmp(d)
}

/// Build an image from a MemTree into `path` (sparse).
fn build(path: &Path, blocks: u64, tree: &mut MemTree) {
    let f = std::fs::File::create(path).unwrap();
    f.set_len(blocks * 4096).unwrap();
    let p = Params { blocks, name: "Data".into(), vol_uuid: [7; 16], cont_uuid: [9; 16], time_ns: T0, sparse: true, preboot: None };
    mkfs(f, &p, tree).unwrap();
}

/// Linux CI installs the outside checkers, so a missing one fails there instead of skipping the check.
fn checkers_required() -> bool {
    cfg!(target_os = "linux") && std::env::var("CI").is_ok_and(|v| v == "true")
}

fn apfsck(path: &Path) {
    apfsck_with(path, "-cw");
}

fn apfsck_with(path: &Path, opts: &str) {
    let tool = std::env::var("APFSCK").unwrap_or_else(|_| "apfsck".into());
    if Command::new(&tool).arg("-v").output().is_err() {
        assert!(!checkers_required(), "CI: apfsck not found (set APFSCK)");
        return;
    }
    let out = Command::new(&tool).arg(opts).arg(path).output().unwrap();
    assert!(out.status.success(), "apfsck {opts} {}: {}{}", path.display(), String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
}

#[derive(Clone, Debug, PartialEq)]
enum Node {
    Dir { mode: u16, uid: u32, gid: u32, xattrs: BTreeMap<String, Vec<u8>> },
    File { mode: u16, uid: u32, gid: u32, data: Vec<u8>, xattrs: BTreeMap<String, Vec<u8>> },
}

type Model = BTreeMap<String, Node>;

/// The whole volume as seen by our reader.
fn read_back(path: &Path) -> Model {
    let c = Container::open(Box::new(FileAt::open(path).unwrap())).unwrap();
    let v = c.open_volume(0).unwrap();
    let mut out = Model::new();
    let mut stack = vec![(String::new(), 2u64)];
    while let Some((dir, id)) = stack.pop() {
        for e in v.list_dir(id).unwrap() {
            let p = format!("{dir}/{}", e.name);
            let ino = v.inode(e.id).unwrap();
            let mut xattrs = BTreeMap::new();
            for n in ["com.example.a", "com.example.b", "com.apple.FinderInfo"] {
                if let Some(x) = v.xattr(e.id, n).unwrap() {
                    xattrs.insert(n.to_string(), x);
                }
            }
            let (mode, uid, gid) = (ino.mode & 0o7777, ino.uid, ino.gid);
            if ino.is_dir() {
                out.insert(p.clone(), Node::Dir { mode, uid, gid, xattrs });
                stack.push((p, e.id));
            } else {
                out.insert(p, Node::File { mode, uid, gid, data: v.read_file(&ino).unwrap(), xattrs });
            }
        }
    }
    out
}

/// The same through apfs-fuse (contents, modes, owners), when `APFS_FUSE` names the binary.
fn fuse_check(path: &Path, want: &Model) {
    let Ok(tool) = std::env::var("APFS_FUSE") else {
        assert!(!checkers_required(), "CI: APFS_FUSE is not set");
        return;
    };
    let mnt = path.with_extension("mnt");
    std::fs::create_dir_all(&mnt).unwrap();
    let st = Command::new(&tool).arg(path).arg(&mnt).status().unwrap();
    assert!(st.success(), "apfs-fuse failed");
    let root = mnt.join("root");
    let res = std::panic::catch_unwind(|| {
        use std::os::unix::fs::MetadataExt;
        for (p, n) in want {
            let f = root.join(&p[1..]);
            let md = std::fs::symlink_metadata(&f).unwrap_or_else(|e| panic!("apfs-fuse: {p}: {e}"));
            match n {
                Node::Dir { mode, uid, gid, .. } => {
                    assert!(md.is_dir(), "{p}");
                    assert_eq!((md.mode() as u16 & 0o7777, md.uid(), md.gid()), (*mode, *uid, *gid), "apfs-fuse {p}");
                }
                Node::File { mode, uid, gid, data, .. } => {
                    assert_eq!((md.mode() as u16 & 0o7777, md.uid(), md.gid()), (*mode, *uid, *gid), "apfs-fuse {p}");
                    assert!(std::fs::read(&f).unwrap() == *data, "apfs-fuse {p}: contents differ");
                }
            }
        }
    });
    let _ = Command::new("fusermount3").arg("-u").arg(&mnt).status();
    let _ = std::fs::remove_dir(&mnt);
    if let Err(e) = res {
        std::panic::resume_unwind(e);
    }
}

fn verify(path: &Path, want: &Model) {
    apfsck(path);
    let mut ed = Editor::open(path.to_str().unwrap(), false).unwrap();
    ed.select_read("Data").unwrap();
    let (have, sum) = ed.alloc_balance().unwrap();
    assert_eq!(have, sum, "apfs_fs_alloc_count vs node counts + data totals + 1");
    let got = read_back(path);
    assert_eq!(got.keys().collect::<Vec<_>>(), want.keys().collect::<Vec<_>>(), "paths differ");
    for (p, n) in want {
        assert!(got[p] == *n, "{p} differs: got {:?}", match &got[p] {
            Node::File { mode, uid, gid, data, xattrs } => format!("file {mode:o} {uid}:{gid} {} bytes {:?}", data.len(), xattrs.keys().collect::<Vec<_>>()),
            d => format!("{d:?}"),
        });
    }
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
    fn bytes(&mut self, n: usize) -> Vec<u8> {
        (0..n).map(|_| self.next() as u8).collect()
    }
}

/// A starting tree: /d1, /d1/d2, a few files, mirrored in the model.
fn base_tree(files: usize) -> (MemTree, Model) {
    let mut t = MemTree::new(T0);
    let mut m = Model::new();
    let d1 = t.dir(MemTree::ROOT, "d1");
    let d2 = t.dir(d1, "d2");
    m.insert("/d1".into(), Node::Dir { mode: 0o755, uid: 0, gid: 0, xattrs: BTreeMap::new() });
    m.insert("/d1/d2".into(), Node::Dir { mode: 0o755, uid: 0, gid: 0, xattrs: BTreeMap::new() });
    for i in 0..files {
        let data: Vec<u8> = (0..(i * 997) % 9000).map(|j| (i * 31 + j) as u8).collect();
        let (dir, pre) = [(MemTree::ROOT, ""), (d1, "/d1"), (d2, "/d1/d2")][i % 3];
        let name = format!("f{i}");
        t.file(dir, &name, &data);
        m.insert(format!("{pre}/{name}"), Node::File { mode: 0o644, uid: 0, gid: 0, data, xattrs: BTreeMap::new() });
    }
    (t, m)
}

fn parent_of(p: &str) -> &str {
    &p[..p.rfind('/').unwrap()]
}

/// One random edit applied to both the editor and the model; returns false when it chose nothing.
fn random_op(ed: &mut Editor, m: &mut Model, r: &mut Rng, serial: &mut u32) -> bool {
    let dirs: Vec<String> = std::iter::once(String::new()).chain(m.iter().filter(|(_, n)| matches!(n, Node::Dir { .. })).map(|(p, _)| p.clone())).collect();
    let files: Vec<String> = m.iter().filter(|(_, n)| matches!(n, Node::File { .. })).map(|(p, _)| p.clone()).collect();
    let names = ["new", "Ärger", "日本", "straße", "x.plist", "e\u{301}"];
    match r.below(9) {
        0 | 1 => {
            // create a file
            let d = &dirs[r.below(dirs.len() as u64) as usize];
            *serial += 1;
            let p = format!("{d}/{}-{serial}", names[r.below(names.len() as u64) as usize]);
            let size = [0, 1, 100, 4096, 4097, 20000, 70000][r.below(7) as usize];
            let data = r.bytes(size);
            ed.put_file(&p, &data, Attrs::default()).unwrap();
            m.insert(p, Node::File { mode: 0o644, uid: 0, gid: dirs_gid(m, d), data, xattrs: BTreeMap::new() });
        }
        2 if !files.is_empty() => {
            let p = files[r.below(files.len() as u64) as usize].clone();
            let n = [0, 5, 4096, 12345, 50000][r.below(5) as usize];
            let data = r.bytes(n);
            let mode = (r.below(2) == 0).then_some(0o600);
            ed.put_file(&p, &data, Attrs { mode, owner: None }).unwrap();
            if let Some(Node::File { data: d, mode: md, .. }) = m.get_mut(&p) {
                *d = data;
                if let Some(x) = mode {
                    *md = x;
                }
            }
        }
        3 if !files.is_empty() => {
            let p = files[r.below(files.len() as u64) as usize].clone();
            ed.rm(&p).unwrap();
            m.remove(&p);
        }
        4 => {
            let d = &dirs[r.below(dirs.len() as u64) as usize];
            *serial += 1;
            let p = format!("{d}/dir-{serial}");
            ed.mkdir(&p, Attrs::default()).unwrap();
            m.insert(p, Node::Dir { mode: 0o755, uid: 0, gid: dirs_gid(m, d), xattrs: BTreeMap::new() });
        }
        5 => {
            let empty: Vec<String> = dirs.iter().filter(|d| !d.is_empty() && !m.keys().any(|k| parent_of(k) == d.as_str())).cloned().collect();
            if empty.is_empty() {
                return false;
            }
            let p = empty[r.below(empty.len() as u64) as usize].clone();
            ed.rm(&p).unwrap();
            m.remove(&p);
        }
        6 if m.len() > 0 => {
            let keys: Vec<String> = m.keys().cloned().collect();
            let p = keys[r.below(keys.len() as u64) as usize].clone();
            let mode = 0o700 + r.below(0o77) as u16;
            ed.chmod(&p, mode).unwrap();
            match m.get_mut(&p).unwrap() {
                Node::Dir { mode: x, .. } | Node::File { mode: x, .. } => *x = mode,
            }
        }
        7 if m.len() > 0 => {
            let keys: Vec<String> = m.keys().cloned().collect();
            let p = keys[r.below(keys.len() as u64) as usize].clone();
            let (u, g) = (r.below(600) as u32, r.below(100) as u32);
            ed.chown(&p, u, g).unwrap();
            match m.get_mut(&p).unwrap() {
                Node::Dir { uid, gid, .. } | Node::File { uid, gid, .. } => (*uid, *gid) = (u, g),
            }
        }
        8 if m.len() > 0 => {
            let keys: Vec<String> = m.keys().cloned().collect();
            let p = keys[r.below(keys.len() as u64) as usize].clone();
            let name = ["com.example.a", "com.example.b"][r.below(2) as usize];
            let xs = match m.get_mut(&p).unwrap() {
                Node::Dir { xattrs, .. } | Node::File { xattrs, .. } => xattrs,
            };
            if xs.contains_key(name) && r.below(2) == 0 {
                ed.xattr_rm(&p, name).unwrap();
                xs.remove(name);
            } else {
                let n = [1, 50, 3804][r.below(3) as usize];
                let v = r.bytes(n);
                ed.xattr_set(&p, name, &v).unwrap();
                xs.insert(name.into(), v);
            }
        }
        _ => return false,
    }
    true
}

/// New entries take the parent's group (BSD semantics); the root and writer directories are 0.
fn dirs_gid(m: &Model, d: &str) -> u32 {
    match m.get(d) {
        Some(Node::Dir { gid, .. }) => *gid,
        _ => 0,
    }
}

#[test]
fn single_edits_round_trip() {
    let t = tmpdir("single");
    let img = t.0.join("a.img");
    let (mut tree, mut m) = base_tree(12);
    build(&img, 16384, &mut tree);
    verify(&img, &m);
    let mut ed = Editor::open(img.to_str().unwrap(), true).unwrap();
    ed.select("Data").unwrap();
    ed.put_file("/d1/new.plist", b"<plist/>", Attrs { mode: Some(0o600), owner: Some((501, 20)) }).unwrap();
    ed.rm("/f0").unwrap();
    ed.put_file("/d1/d2/f2", &vec![0xAB; 9000], Attrs::default()).unwrap();
    let r = ed.commit(false, Fault::default()).unwrap();
    assert_eq!((r.old_xid, r.new_xid), (1, 2));
    m.insert("/d1/new.plist".into(), Node::File { mode: 0o600, uid: 501, gid: 20, data: b"<plist/>".to_vec(), xattrs: BTreeMap::new() });
    m.remove("/f0");
    if let Some(Node::File { data, .. }) = m.get_mut("/d1/d2/f2") {
        *data = vec![0xAB; 9000];
    }
    verify(&img, &m);
    fuse_check(&img, &m);
    let mut ed = Editor::open(img.to_str().unwrap(), true).unwrap();
    assert_eq!(ed.ck.xid, 2);
    assert!(ed.container_refusal().is_none());
    ed.verify_spaceman().unwrap();
}

#[test]
fn random_edit_sequences() {
    let rounds: u32 = std::env::var("APFS_EDIT_ROUNDS").ok().and_then(|x| x.parse().ok()).unwrap_or(25);
    for seed in [0x1234_5678u64, 0xdead_beef, 42] {
        let t = tmpdir(&format!("rand{seed:x}"));
        let img = t.0.join("r.img");
        let (mut tree, mut m) = base_tree(30);
        build(&img, 32768, &mut tree);
        let mut r = Rng(seed);
        let mut serial = 0;
        for round in 0..rounds {
            let mut ed = Editor::open(img.to_str().unwrap(), true).unwrap();
            ed.select("Data").unwrap();
            let n = 1 + r.below(6);
            let mut did = 0;
            for _ in 0..n {
                did += random_op(&mut ed, &mut m, &mut r, &mut serial) as u32;
            }
            if did == 0 {
                continue;
            }
            ed.commit(false, Fault::default()).unwrap_or_else(|e| panic!("seed {seed:x} round {round}: {e:#}"));
            verify(&img, &m);
            if round % 8 == 0 {
                fuse_check(&img, &m);
            }
        }
    }
}

#[test]
fn big_transactions_split_and_shrink_trees() {
    let t = tmpdir("big");
    let img = t.0.join("b.img");
    let (mut tree, mut m) = base_tree(1500);
    build(&img, 65536, &mut tree);
    let mut ed = Editor::open(img.to_str().unwrap(), true).unwrap();
    ed.select("Data").unwrap();
    let root_levels = ed.vol.as_ref().unwrap().fs.info.node_count;
    // 1200 new files in one directory: leaves, index nodes and the object map all split
    for i in 0..1200 {
        let p = format!("/d1/new-{i:05}-ÄÖÜ");
        let data = vec![(i % 251) as u8; (i * 13) % 5000];
        ed.put_file(&p, &data, Attrs::default()).unwrap();
        m.insert(p, Node::File { mode: 0o644, uid: 0, gid: 0, data, xattrs: BTreeMap::new() });
    }
    ed.commit(false, Fault::default()).unwrap();
    verify(&img, &m);
    let mut ed = Editor::open(img.to_str().unwrap(), true).unwrap();
    ed.select("Data").unwrap();
    assert!(ed.vol.as_ref().unwrap().fs.info.node_count > root_levels);
    // remove most files again: nodes empty out and disappear
    let gone: Vec<String> = m.keys().filter(|p| matches!(m[*p], Node::File { .. })).enumerate().filter(|(i, _)| i % 10 != 0).map(|(_, p)| p.clone()).collect();
    for p in &gone {
        ed.rm(p).unwrap();
        m.remove(p);
    }
    ed.commit(false, Fault::default()).unwrap();
    verify(&img, &m);
    fuse_check(&img, &m);
}

fn sha(path: &Path) -> Vec<u8> {
    use sha2::Digest;
    sha2::Sha256::digest(std::fs::read(path).unwrap()).to_vec()
}

#[test]
fn dry_run_writes_nothing() {
    let t = tmpdir("dry");
    let img = t.0.join("d.img");
    let (mut tree, m) = base_tree(5);
    build(&img, 16384, &mut tree);
    let before = sha(&img);
    let mut ed = Editor::open(img.to_str().unwrap(), false).unwrap();
    ed.select("Data").unwrap();
    ed.put_file("/x", b"data", Attrs::default()).unwrap();
    ed.rm("/f0").unwrap();
    let r = ed.commit(true, Fault::default()).unwrap();
    assert!(!r.written && r.staged_blocks > 0);
    assert!(ed.log.iter().any(|l| l.contains("put /x")));
    assert_eq!(sha(&img), before);
    verify(&img, &m);
}

/// Power loss at every point of a commit (and a torn block at each point): the image must still be the old one.
#[test]
fn interrupted_commit_keeps_the_old_checkpoint() {
    let t = tmpdir("crash");
    let img = t.0.join("c.img");
    let (mut tree, m) = base_tree(20);
    build(&img, 16384, &mut tree);
    let pristine = std::fs::read(&img).unwrap();
    let edit = |ed: &mut Editor| {
        ed.select("Data").unwrap();
        ed.put_file("/d1/new", &vec![7u8; 10000], Attrs::default()).unwrap();
        ed.rm("/f3").unwrap();
        ed.chmod("/d1", 0o700).unwrap();
    };
    // count the writes of a full commit
    let total = {
        let mut ed = Editor::open(img.to_str().unwrap(), false).unwrap();
        edit(&mut ed);
        ed.commit(true, Fault::default()).unwrap().staged_blocks + ed.ck.objs.len() + 3
    };
    let mut seen_old = 0;
    for k in 0..total {
        for torn in [false, true] {
            std::fs::write(&img, &pristine).unwrap();
            let mut ed = Editor::open(img.to_str().unwrap(), true).unwrap();
            edit(&mut ed);
            let res = ed.commit(false, Fault { after_writes: Some(k), torn });
            drop(ed);
            let ed = Editor::open(img.to_str().unwrap(), false).unwrap();
            if res.is_ok() {
                continue;
            }
            // before the superblock is complete the old checkpoint must be the latest valid one
            if ed.ck.xid == 1 {
                seen_old += 1;
                verify(&img, &m);
            } else {
                // the new superblock made it: the new state is complete; unless block 0 was rewritten too (a torn
                // write whose missing half equals the old bytes), it is reported as not cleanly unmounted
                assert_eq!(ed.ck.xid, 2);
                assert!(ed.container_refusal().is_some() || ed.ck.block0_current, "crash after {k} writes (torn {torn}, {total} in all): {res:?}");
                apfsck_with(&img, if ed.ck.block0_current { "-cw" } else { "-w" });
            }
        }
    }
    assert!(seen_old > 10, "the crash points did not cover the commit ({seen_old})");
}

#[test]
fn refusals() {
    let t = tmpdir("refuse");
    let img = t.0.join("r.img");
    let (mut tree, _) = base_tree(3);
    build(&img, 16384, &mut tree);
    let mut ed = Editor::open(img.to_str().unwrap(), true).unwrap();
    ed.select("Data").unwrap();
    assert!(ed.rm("/d1").is_err(), "non-empty directory");
    assert!(ed.rm("/nope").is_err());
    assert!(ed.put_file("/d1", b"x", Attrs::default()).is_err(), "directory as file");
    assert!(ed.xattr_set("/f0", "com.apple.decmpfs", b"x").is_err(), "fs-owned xattr");
    assert!(ed.xattr_set("/f0", "big", &vec![0; 4000]).is_err(), "stream xattr");
    assert!(ed.select("System").is_err());
    // an unclean container (new checkpoint, block 0 not updated) is refused
    let mut ed = Editor::open(img.to_str().unwrap(), true).unwrap();
    ed.select("Data").unwrap();
    ed.put_file("/z", b"z", Attrs::default()).unwrap();
    let total = ed.commit(true, Fault::default()).unwrap().staged_blocks + ed.ck.objs.len() + 2;
    let mut ed = Editor::open(img.to_str().unwrap(), true).unwrap();
    ed.select("Data").unwrap();
    ed.put_file("/z", b"z", Attrs::default()).unwrap();
    // everything but block 0: new blocks, ephemeral objects, one map block, the superblock
    assert!(ed.commit(false, Fault { after_writes: Some(total), torn: false }).is_err());
    let mut ed = Editor::open(img.to_str().unwrap(), true).unwrap();
    assert!(ed.select("Data").unwrap_err().to_string().contains("cleanly unmounted"));
}

#[test]
fn compressed_file_is_replaced_by_plain_data() {
    let t = tmpdir("decmpfs");
    let img = t.0.join("z.img");
    let mut tree = MemTree::new(T0);
    let f = tree.file(MemTree::ROOT, "c.plist", b"");
    // decmpfs type 3, inline uncompressed data marker 0xff
    let mut hdr = b"fpmc".to_vec();
    hdr.extend_from_slice(&3u32.to_le_bytes());
    hdr.extend_from_slice(&5u64.to_le_bytes());
    hdr.extend_from_slice(b"\xffhello");
    tree.compress(f, hdr, 5, vec![]);
    let _ = Kind::File;
    build(&img, 16384, &mut tree);
    let c = Container::open(Box::new(FileAt::open(&img).unwrap())).unwrap();
    let v = c.open_volume(0).unwrap();
    assert_eq!(v.read_file(&v.lookup("/c.plist", true).unwrap()).unwrap(), b"hello");
    drop(v);
    drop(c);
    let mut ed = Editor::open(img.to_str().unwrap(), true).unwrap();
    ed.select("Data").unwrap();
    ed.put_file("/c.plist", b"plain now", Attrs::default()).unwrap();
    ed.commit(false, Fault::default()).unwrap();
    let mut m = Model::new();
    m.insert("/c.plist".into(), Node::File { mode: 0o644, uid: 0, gid: 0, data: b"plain now".to_vec(), xattrs: BTreeMap::new() });
    verify(&img, &m);
    let c = Container::open(Box::new(FileAt::open(&img).unwrap())).unwrap();
    let v = c.open_volume(0).unwrap();
    let ino = v.lookup("/c.plist", true).unwrap();
    assert!(!ino.compressed() && v.xattr(ino.id, "com.apple.decmpfs").unwrap().is_none());
}

/// Black-box check of our name hash against an Apple-written volume: every hashed directory record's stored hash
/// must equal `name_hash` of its name. `APFS_OBS_IMAGE=IMAGE[@BYTES|@pN] APFS_OBS_VOLUME=NAME`.
#[test]
#[ignore = "needs an Apple-written image (APFS_OBS_IMAGE, APFS_OBS_VOLUME)"]
fn apple_name_hashes() {
    let (Ok(img), Ok(vol)) = (std::env::var("APFS_OBS_IMAGE"), std::env::var("APFS_OBS_VOLUME")) else { return };
    let mut ed = Editor::open(&img, false).unwrap();
    ed.select_read(&vol).unwrap();
    let (mut n, mut bad) = (0u64, vec![]);
    let mut stack = vec![2u64];
    while let Some(d) = stack.pop() {
        for e in ed.entries(d).unwrap() {
            let stored = u32::from_le_bytes(e.key[8..12].try_into().unwrap());
            let ours = anathema_media::apfs_write::name_hash(&e.name).unwrap();
            n += 1;
            if stored != ours {
                bad.push(format!("{:?} ({}) stored {stored:#x} ours {ours:#x}", e.name, e.name.chars().map(|c| format!("U+{:04X}", c as u32)).collect::<Vec<_>>().join(" ")));
            }
            if e.kind == 4 {
                stack.push(e.id);
            }
        }
    }
    eprintln!("{n} names, {} differ", bad.len());
    for b in bad.iter().take(40) {
        eprintln!("  {b}");
    }
    assert!(bad.is_empty());
}
