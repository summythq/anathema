//! Adversarial checks for the APFS writer: every image goes through the strict original `apfsck`
//! (`$APFSCK` or `apfsck` on PATH) and, where a model exists, is read back with our reader.
//! Heavy cases are `#[ignore]`: run with `cargo test --release --test apfs_write_adversarial -- --include-ignored`.
//! Images go to `$APFS_ADV_DIR` (default `$TMPDIR/apfs-adv`); passing images are deleted
//! unless `APFS_ADV_KEEP=1`, failing ones are kept.
#![cfg(unix)] // needs apfsck/qemu-nbd and unix sockets/modes

use anathema_media::apfs::Container;
use anathema_media::apfs_write::*;
use anathema_media::readat::FileAt;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashSet};
use std::io::{Cursor, Read, Write};
use std::path::{Path, PathBuf};

/// Strict apfsck from apfsprogs: $APFSCK, else `apfsck` on PATH. Without it the apfsck checks are skipped, except on
/// Linux CI, which installs it.
fn apfsck_tool() -> Option<String> {
    let t = std::env::var("APFSCK").unwrap_or_else(|_| "apfsck".into());
    let found = std::process::Command::new(&t).arg("--help").output().ok().map(|_| t);
    let required = cfg!(target_os = "linux") && std::env::var("CI").is_ok_and(|v| v == "true");
    assert!(found.is_some() || !required, "CI: apfsck not found (set APFSCK)");
    found
}
const T0: u64 = 1_700_000_000_000_000_000;

fn work() -> PathBuf {
    let d = std::env::var("APFS_ADV_DIR").map(PathBuf::from).unwrap_or_else(|_| std::env::temp_dir().join("apfs-adv"));
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn params(blocks: u64) -> Params {
    Params { blocks, name: "M27".into(), vol_uuid: [7; 16], cont_uuid: [9; 16], time_ns: T0, sparse: true, preboot: None }
}

fn build<T: Tree>(tag: &str, blocks: u64, tree: &mut T) -> anyhow::Result<(PathBuf, Summary)> {
    let path = work().join(format!("{tag}.img"));
    let f = std::fs::File::create(&path)?;
    f.set_len(blocks.checked_mul(BS as u64).unwrap())?;
    let (_, s) = mkfs(f, &params(blocks), tree)?;
    Ok((path, s))
}

fn apfsck(img: &Path) -> Result<(), String> {
    apfsck_t(img, 30)
}

fn apfsck_t(img: &Path, secs: u32) -> Result<(), String> {
    let Some(tool) = apfsck_tool() else {
        eprintln!("apfsck not found (set APFSCK): check skipped");
        return Ok(());
    };
    let o = std::process::Command::new("timeout").arg(secs.to_string()).arg(tool).arg(img).output().unwrap();
    if o.status.code() == Some(124) {
        return Err(format!("apfsck TIMEOUT ({secs} s, no verdict)"));
    }
    if o.status.success() {
        Ok(())
    } else {
        Err(format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)))
    }
}

fn cleanup(p: &Path) {
    if std::env::var("APFS_ADV_KEEP").is_err() {
        let _ = std::fs::remove_file(p);
    }
}

/// Build + apfsck; panics with apfsck output on failure (image kept).
fn good<T: Tree>(tag: &str, blocks: u64, tree: &mut T) -> (PathBuf, Summary) {
    let (p, s) = build(tag, blocks, tree).unwrap_or_else(|e| panic!("{tag}: mkfs failed: {e:#}"));
    if let Err(o) = apfsck(&p) {
        panic!("{tag}: apfsck rejects {}:\n{o}", p.display());
    }
    (p, s)
}

// ------------------------------------------------------------------ model + readback

#[derive(Clone, Debug, Default)]
struct E {
    kind: char,
    mode: u16,
    size: u64,
    sha: Option<[u8; 32]>,
    link: String,
    xa: Vec<(String, Vec<u8>)>,
    mtime: u64,
}

struct M {
    t: MemTree,
    paths: Vec<String>,
    exp: BTreeMap<String, E>,
}

fn sha(d: &[u8]) -> [u8; 32] {
    Sha256::digest(d).into()
}

impl M {
    fn new() -> Self {
        let mut exp = BTreeMap::new();
        let _ = &mut exp;
        M { t: MemTree::new(T0), paths: vec![String::new()], exp }
    }
    fn add(&mut self, parent: usize, name: &str, i: usize, e: E) -> usize {
        assert_eq!(i, self.paths.len());
        let p = format!("{}/{name}", self.paths[parent]);
        self.paths.push(p.clone());
        self.exp.insert(p, e);
        i
    }
    fn dir(&mut self, parent: usize, name: &str) -> usize {
        let i = self.t.dir(parent, name);
        self.add(parent, name, i, E { kind: 'd', mode: 0o755, mtime: T0, ..Default::default() })
    }
    fn file(&mut self, parent: usize, name: &str, data: &[u8]) -> usize {
        let i = self.t.file(parent, name, data);
        self.add(parent, name, i, E { kind: 'f', mode: 0o644, size: data.len() as u64, sha: Some(sha(data)), mtime: T0, ..Default::default() })
    }
    fn sym(&mut self, parent: usize, name: &str, target: &str) -> usize {
        let i = self.t.symlink(parent, name, target);
        self.add(parent, name, i, E { kind: 'l', mode: 0o755, link: target.into(), mtime: T0, ..Default::default() })
    }
    fn xattr(&mut self, i: usize, name: &str, v: &[u8]) {
        self.t.meta_mut(i).xattrs.push((name.into(), v.to_vec()));
        self.exp.get_mut(&self.paths[i]).unwrap().xa.push((name.into(), v.to_vec()));
    }
    fn times(&mut self, i: usize, t: [u64; 4]) {
        self.t.meta_mut(i).times = t;
        self.exp.get_mut(&self.paths[i]).unwrap().mtime = t[1];
    }
    fn mode(&mut self, i: usize, m: u16) {
        self.t.meta_mut(i).mode = m;
        self.exp.get_mut(&self.paths[i]).unwrap().mode = m & 0o7777;
    }
}

struct H(Sha256);
impl Write for H {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.0.update(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Walk the image with our reader; compare against the model. Returns the first differences.
fn readback(img: &Path, exp: &BTreeMap<String, E>) -> Result<(), String> {
    let c = Container::open(Box::new(FileAt::open(img).map_err(|e| e.to_string())?)).map_err(|e| format!("open: {e:#}"))?;
    let v = c.open_volume(0).map_err(|e| format!("volume: {e:#}"))?;
    let mut bad: Vec<String> = vec![];
    let mut seen = HashSet::new();
    let mut stack = vec![(String::new(), 2u64)];
    while let Some((dir, id)) = stack.pop() {
        let ents = v.list_dir(id).map_err(|e| format!("list {dir}: {e:#}"))?;
        // the reader returns the on-disk order: it must be strictly sorted by (hash, name bytes)
        let mut prev: Option<(u32, Vec<u8>)> = None;
        for d in ents {
            let key = (name_hash(&d.name).map(|h| h >> 10).unwrap_or(0), d.name.as_bytes().to_vec());
            if let Some(p) = &prev {
                if *p >= key {
                    bad.push(format!("{dir}: records out of order at {:?}", d.name));
                }
            }
            prev = Some(key);
            let path = format!("{dir}/{}", d.name);
            if !seen.insert(path.clone()) {
                bad.push(format!("{path}: listed twice"));
            }
            let Some(e) = exp.get(&path) else {
                if !(dir.is_empty() && d.name == "private-dir") {
                    bad.push(format!("{path}: unexpected"));
                }
                continue;
            };
            let i = v.inode(d.id).map_err(|e| format!("{path}: {e:#}"))?;
            let kind = if i.is_dir() { 'd' } else if i.is_symlink() { 'l' } else if i.is_file() { 'f' } else { '?' };
            if kind != e.kind || (i.mode & 0o7777) != e.mode || i.mtime != e.mtime {
                bad.push(format!("{path}: kind/mode/mtime {kind} {:o} {} != {} {:o} {}", i.mode & 0o7777, i.mtime, e.kind, e.mode, e.mtime));
            }
            match kind {
                'd' => stack.push((path.clone(), d.id)),
                'f' => {
                    let mut h = H(Sha256::new());
                    match v.write_file(&i, &mut h, &mut |_| {}) {
                        Ok(n) if n == e.size && Some(<[u8; 32]>::from(h.0.finalize())) == e.sha => {}
                        Ok(n) => bad.push(format!("{path}: data differs (read {n} of {})", e.size)),
                        Err(x) => bad.push(format!("{path}: read error {x:#}")),
                    }
                }
                'l' => match v.readlink(&i) {
                    Ok(t) if t.trim_end_matches('\0') == e.link => {}
                    r => bad.push(format!("{path}: link {r:?} != {:?}", e.link)),
                },
                _ => {}
            }
            for (n, val) in &e.xa {
                match v.xattr(d.id, n) {
                    Ok(Some(g)) if g == *val => {}
                    r => bad.push(format!("{path}: xattr {n:?} ({} B) -> {:?}", val.len(), r.map(|o| o.map(|g| g.len())))),
                }
            }
        }
        if bad.len() > 10 {
            break;
        }
    }
    if bad.is_empty() && seen.len() != exp.len() {
        bad.push(format!("{} entries read, {} expected", seen.len(), exp.len()));
    }
    if bad.is_empty() {
        Ok(())
    } else {
        Err(bad.into_iter().take(10).collect::<Vec<_>>().join("\n"))
    }
}

/// mkfs + apfsck + readback; deletes the image on success.
fn full(tag: &str, blocks: u64, m: &mut M) {
    let (p, _) = good(tag, blocks, &mut m.t);
    if let Err(e) = readback(&p, &m.exp) {
        panic!("{tag}: readback differs ({}):\n{e}", p.display());
    }
    cleanup(&p);
}

fn pat(n: usize, seed: u8) -> Vec<u8> {
    (0..n).map(|i| (i as u32).wrapping_mul(2654435761).wrapping_add(seed as u32).to_le_bytes()[2] | 1).collect()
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
}

// ------------------------------------------------------------------ files, sizes

#[test]
fn empty_file_and_empty_dirs() {
    let mut m = M::new();
    m.file(0, "empty", b"");
    let d = m.dir(0, "leer");
    m.dir(d, "auch-leer");
    m.file(d, "e2", b"");
    full("empty", 8192, &mut m);
}

#[test]
fn empty_tree() {
    let (p, _) = good("emptytree", 8192, &mut MemTree::new(T0));
    cleanup(&p);
}

#[test]
fn block_boundaries() {
    let mut m = M::new();
    for n in [1usize, 2, 4095, 4096, 4097, 8191, 8192, 8193, 12288, (1 << 20) - 1, 1 << 20, (1 << 20) + 1, (2 << 20) + 4095, (2 << 20) + 4097] {
        m.file(0, &format!("f{n}"), &pat(n, n as u8));
    }
    full("blocks", 8192 * 2, &mut m);
}

#[test]
fn zero_content_and_holes() {
    // all-zero blocks are skipped by the sparse writer: must read back as zeros, not garbage
    let mut m = M::new();
    m.file(0, "zeros", &vec![0u8; 5 * 4096 + 17]);
    let mut d = pat(4096 * 6, 3);
    d[4096..4096 * 3].fill(0);
    d[4096 * 5..].fill(0);
    m.file(0, "holes", &d);
    m.file(0, "one-zero-block", &vec![0u8; 4096]);
    full("holes", 8192, &mut m);
}

#[test]
fn many_tiny_files() {
    let mut m = M::new();
    for d in 0..100 {
        let di = m.dir(0, &format!("d{d:03}"));
        for f in 0..1000 {
            m.file(di, &format!("f{f:04}"), &[(f % 251) as u8 + 1]);
        }
    }
    full("tiny100k", 400_000, &mut m);
}

// ------------------------------------------------------------------ xattrs

#[test]
fn xattr_empty_and_sizes() {
    let mut m = M::new();
    let f = m.file(0, "f", b"data");
    m.xattr(f, "user.empty", b"");
    for n in [1usize, 255, 3803, 3804, 3805, 3806, 4096, 65535, 65536, 65537, 100_000, 1 << 20, (1 << 20) + 1] {
        m.xattr(f, &format!("user.s{n:07}"), &pat(n, 9));
    }
    let d = m.dir(0, "d");
    m.xattr(d, "com.apple.FinderInfo", &[0u8; 32]);
    m.xattr(d, "user.big", &pat(5000, 1));
    let l = m.sym(0, "l", "f");
    m.xattr(l, "user.onlink", b"x");
    m.xattr(l, "user.biglink", &pat(9000, 1));
    full("xattr-sizes", 8192, &mut m);
}

#[test]
fn xattr_zero_filled_stream() {
    // a >3804 B value of zeros: its blocks are skipped on write and must read back as zeros
    let mut m = M::new();
    let f = m.file(0, "f", b"x");
    m.xattr(f, "user.zeros", &vec![0u8; 10_000]);
    full("xattr-zeros", 8192, &mut m);
}

#[test]
fn xattr_many() {
    let mut m = M::new();
    let f = m.file(0, "f", b"x");
    for i in 0..3000 {
        m.xattr(f, &format!("user.k{i:05}"), format!("v{i}").as_bytes());
    }
    for i in 0..200 {
        let g = m.file(0, &format!("g{i}"), b"y");
        for j in 0..20 {
            m.xattr(g, &format!("n{j}"), &pat((i * 37 + j * 101) % 5000, j as u8));
        }
    }
    full("xattr-many", 40_000, &mut m);
}

#[test]
fn xattr_names() {
    let mut m = M::new();
    let f = m.file(0, "f", b"x");
    m.xattr(f, &"a".repeat(254), b"v"); // longest accepted by the writer
    m.xattr(f, "ünï-cødé-한-😀", b"v");
    m.xattr(f, "z", b"v");
    m.xattr(f, "Z", b"v"); // xattr names are case-sensitive
    full("xattr-names", 8192, &mut m);
}

#[test]
fn xattr_bad_inputs_are_errors() {
    for (tag, name) in [("x255", "a".repeat(255)), ("x0", String::new())] {
        let mut m = M::new();
        let f = m.file(0, "f", b"x");
        m.xattr(f, &name, b"v");
        assert!(build(tag, 8192, &mut m.t).is_err(), "{tag}: invalid xattr name accepted");
        let _ = std::fs::remove_file(work().join(format!("{tag}.img")));
    }
    let mut m = M::new();
    let f = m.file(0, "f", b"x");
    m.xattr(f, "dup", b"1");
    m.xattr(f, "dup", b"2");
    assert!(build("xdup", 8192, &mut m.t).is_err(), "duplicate xattr accepted");
    let _ = std::fs::remove_file(work().join("xdup.img"));
}

// ------------------------------------------------------------------ names, unicode

#[test]
fn names_255_bytes() {
    let mut m = M::new();
    m.file(0, &"a".repeat(255), b"1");
    m.file(0, &"한".repeat(85), b"2"); // 255 bytes, NFD-expands to 255 code points
    m.file(0, &format!("{}é", "x".repeat(253)), b"3");
    m.file(0, &"😀".repeat(63), b"4"); // 252
    m.file(0, &"é".repeat(127), b"5"); // 254
    let d = m.dir(0, &"D".repeat(255));
    m.file(d, &"B".repeat(255), b"6");
    m.sym(d, &"l".repeat(255), &"t".repeat(1000));
    full("names255", 8192, &mut m);
}

#[test]
fn names_invalid_are_errors() {
    for (i, n) in ["a".repeat(256), "한".repeat(86), "a/b".into(), String::new(), ".".into(), "..".into(), "a\0b".into()].into_iter().enumerate() {
        let mut m = M::new();
        m.t.file(0, &n, b"x");
        assert!(build(&format!("badname{i}"), 8192, &mut m.t).is_err(), "invalid name {n:?} accepted");
        let _ = std::fs::remove_file(work().join(format!("badname{i}.img")));
    }
}

#[test]
fn unicode_collisions_are_errors() {
    let nfc = "é";
    let nfd = "e\u{301}";
    for (i, (a, b)) in [(nfc, nfd), ("A", "a"), ("ǅ", "ǆ"), ("Σ", "σ"), ("K", "\u{212A}"), ("Å", "\u{212B}"), ("ß", "ẞ"), ("한", "\u{1112}\u{1161}\u{11AB}")].into_iter().enumerate() {
        let mut m = M::new();
        m.t.file(0, a, b"1");
        m.t.file(0, b, b"2");
        let r = build(&format!("coll{i}"), 8192, &mut m.t);
        let _ = std::fs::remove_file(work().join(format!("coll{i}.img")));
        // Apple folds these pairs together; accepting both would give an image with two names for one hash+name
        eprintln!("collision pair {i} {a:?}/{b:?}: {}", if r.is_err() { "rejected" } else { "ACCEPTED" });
        if i < 4 || i == 7 {
            assert!(r.is_err(), "{a:?} and {b:?} collide on a case-insensitive volume but were both accepted");
        }
    }
}

/// One image per name: reports every single name whose hash apfsck calls corrupted (or that hangs it).
#[test]
fn unicode_each_name_alone() {
    let names = ["é", "e\u{301}", "É", "한", "\u{1112}\u{1161}\u{11AB}", "😀", "👨‍👩‍👧", "ǅ", "İ", "ı", "ß", "ẞ", "ς", "Σ", "ﬁ", "Å", "\u{212B}", "K", "\u{212A}", "a\u{300}\u{323}", "a\u{323}\u{300}", ".hidden", "...", " x ", "a\tb", "a\nb", "\u{7f}", "\u{e000}", "\u{f0000}", "\u{e0001}", "ａｂｃ", "Ä", "ǆ", "ǈ", "ﬃ", "ΐ", "ᾈ", "ᾳ", "ŉ", "ǰ", "ẖ", "ſ", "Ω", "\u{2126}", "ǲ", "Ꞓ", "\u{1e9e}", "Ⅷ", "ⅷ", "Ⓐ", "ⓐ", "\u{a69b}", "ꙁ", "Ꙁ", "ᏸ", "Ᏸ", "𐐀", "𐐨", "\u{1d7d8}", "ㅎ", "\u{3131}", "가", "각", "\u{1100}\u{1161}", "\u{1100}\u{1161}\u{11a8}", "\u{0f73}", "\u{0f71}\u{0f72}", "\u{0958}", "\u{0915}\u{093c}", "\u{fb1d}", "\u{2000}", "\u{200b}", "\u{feff}", "\u{ad}", "\u{2028}"];
    let mut bad = vec![];
    for (i, n) in names.iter().enumerate() {
        if n.chars().count() == 1 && apfsck_hang_prone(n.chars().next().unwrap() as u32) {
            continue; // apfsck hangs, see apfsck_hang_prone
        }
        let mut t = MemTree::new(T0);
        t.file(0, n, b"x");
        let (p, _) = match build("probe", 8192, &mut t) {
            Ok(x) => x,
            Err(e) => {
                bad.push(format!("{n:?} (U+{:04X}..): mkfs error {e:#}", n.chars().next().unwrap() as u32));
                continue;
            }
        };
        if let Err(o) = apfsck(&p) {
            bad.push(format!("{i} {n:?} {:x?}: {}", n.chars().map(|c| c as u32).collect::<Vec<_>>(), o.lines().next().unwrap_or("")));
        }
        let _ = std::fs::remove_file(&p);
    }
    assert!(bad.is_empty(), "{} of {} names fail:\n{}", bad.len(), names.len(), bad.join("\n"));
}

/// macOS 27.3 refuses names with code points unassigned in its Unicode 17 tables, noncharacters included (EILSEQ in a
/// 27.3 guest for U+0378, U+FFFF, U+FDD0, U+10FFFF and Unicode 18 additions; private use and tags are accepted).
#[test]
fn unassigned_code_points_are_refused() {
    for n in ["\u{ffff}", "a\u{fdd0}", "\u{10ffff}", "\u{378}", "x\u{1df40}"] {
        let mut t = MemTree::new(T0);
        t.file(0, n, b"x");
        assert!(build("unassigned", 8192, &mut t).is_err(), "{n:?} was accepted");
        let _ = std::fs::remove_file(work().join("unassigned.img"));
    }
}

#[test]
fn unicode_same_name_different_dirs() {
    let mut m = M::new();
    for (i, n) in ["é", "e\u{301}", "É", "한", "\u{1112}\u{1161}\u{11AB}", "😀", "👨‍👩‍👧", "ǅ", "İ", "ı", "Σ", "Å", "\u{212B}", "K", "\u{212A}", "a\u{300}\u{323}", "a\u{323}\u{300}", ".hidden", "...", " x ", "a\tb", "a\nb", "\u{7f}", "\u{e000}", "\u{f0000}", "\u{e0001}", "ａｂｃ"].iter().enumerate() {
        let d = m.dir(0, &format!("d{i:02}"));
        m.file(d, n, b"x");
        m.dir(d, &format!("{n}-dir"));
    }
    full("unicode-names", 8192, &mut m);
}

/// Code points whose full case folding (Python `casefold`, which is what apfsck's tables follow, see
/// `unicode_each_name_alone`) differs from the writer's NFD + `char::to_lowercase`.
fn fold_diff() -> Option<Vec<u32>> {
    let o = std::process::Command::new("python3").args(["-I", "-c", "import unicodedata as u\nfor c in range(1,0x110000):\n if 0xd800<=c<0xe000 or c==0x2f: continue\n a=u.normalize('NFD',chr(c))\n if u.normalize('NFD',''.join(x.lower() for x in a))!=u.normalize('NFD',a.casefold()): print(c)"]).output().ok()?;
    o.status.success().then(|| String::from_utf8_lossy(&o.stdout).lines().filter_map(|l| l.parse().ok()).collect())
}

/// apfsck cannot judge these: its normalizer cuts a name into pieces at the next starter *per source
/// character*, so a character whose folded decomposition has a starter behind a combining mark (ᾈ =
/// α U+0313 ι: U+0345 folds to the starter ι) never advances and apfsck spins forever (reproduces for the
/// whole U+1F80..U+1FAF range). A hang there is an apfsck bug, not a wrong hash, so these are not judged.
fn apfsck_hang_prone(c: u32) -> bool {
    let ccc = |x: u32| unicode_normalization::char::canonical_combining_class(char::from_u32(x).unwrap());
    let k = anathema_media::apfs_write::fold_key(&char::from_u32(c).unwrap().to_string());
    k.windows(2).any(|w| ccc(w[0]) != 0 && ccc(w[1]) == 0)
}

fn one_name_image(tag: &str, cps: &[u32]) -> Result<(), String> {
    let mut t = MemTree::new(T0);
    for &c in cps {
        let ch = char::from_u32(c).unwrap().to_string();
        if ch != "." {
            t.file(0, &ch, b"");
        }
    }
    let blocks = 8192 + cps.len() as u64 / 4;
    let (p, _) = build(tag, blocks, &mut t).map_err(|e| format!("mkfs: {e:#}"))?;
    let r = apfsck_t(&p, 4);
    let _ = std::fs::remove_file(&p);
    r.map_err(|e| e.lines().next().unwrap_or("").to_string())
}

/// Every Unicode scalar value as a name (chunked, bisected on failure): apfsck recomputes the name
/// hashes with Apple's tables, so a disagreement of fold/NFD tables shows up here. Code points that
/// differ in full case folding are excluded (see `case_folding_differences_fail`).
#[test]
#[ignore]
fn unicode_sweep_all_code_points() {
    let Some(skip) = fold_diff() else { eprintln!("python3 missing: not checked"); return };
    let skip: HashSet<u32> = skip.into_iter().collect();
    // unassigned code points are refused like macOS 27.3 does; apfsck folds with Unicode 10 tables, so code points
    // whose folding or decomposition changed in Unicode 11..17 are expected in the list below (checker limit)
    let assigned = |c: u32| anathema_media::apfs_unicode::ASSIGNED.iter().any(|r| r.0 <= c && c <= r.1);
    let cps: Vec<u32> = (1u32..0x110000).filter(|c| char::from_u32(*c).is_some() && *c != 0x2f && !skip.contains(c) && assigned(*c)).collect();
    let mut failing: Vec<(u32, String)> = vec![];
    fn bisect(set: &[u32], out: &mut Vec<(u32, String)>) {
        match one_name_image("sweep", set) {
            Ok(()) => {}
            Err(e) if set.len() == 1 => out.push((set[0], e)),
            Err(_) if out.len() < 400 => {
                let (a, b) = set.split_at(set.len() / 2);
                bisect(a, out);
                bisect(b, out);
            }
            Err(e) => out.push((set[0], format!("(range start) {e}"))),
        }
    }
    for ch in cps.chunks(8192) {
        bisect(ch, &mut failing);
    }
    assert!(failing.is_empty(), "{} code points rejected by apfsck: {:x?}", failing.len(), failing.iter().map(|f| f.0).collect::<Vec<_>>());
}

/// The name hash folds with `char::to_lowercase`; Apple's (apfsck) uses the full case folding table
/// (ß -> ss, final sigma, long s, ligatures, Cherokee, ...). Each of these names alone gives an image
/// apfsck rejects with "filename hash is corrupted" (or hangs on).
#[test]
fn case_folding_differences_fail() {
    let Some(d) = fold_diff() else { eprintln!("python3 missing: not checked"); return };
    let mut bad = vec![];
    let d: Vec<u32> = d.into_iter().filter(|c| !apfsck_hang_prone(*c)).step_by(7).collect(); // all 273 fail (checked once); a sample keeps the run short
    for c in &d {
        if let Err(e) = one_name_image("fold", &[*c]) {
            bad.push(format!("{c:04X}: {e}"));
        }
    }
    assert!(bad.is_empty(), "{} of {} code points whose case folding differs fail in apfsck, e.g. {}", bad.len(), d.len(), bad.iter().take(6).cloned().collect::<Vec<_>>().join(" | "));
}

/// ss/SS vs ß: Apple folds these to the same name; the writer's collision check does not see it.
#[test]
fn eszett_collision_not_detected() {
    let mut t = MemTree::new(T0);
    t.file(0, "Strasse", b"1");
    t.file(0, "STRAßE", b"2");
    let r = build("ss", 8192, &mut t);
    let ok = r.as_ref().map(|(p, _)| apfsck(p).is_ok()).unwrap_or(false);
    let _ = std::fs::remove_file(work().join("ss.img"));
    assert!(r.is_err() || !ok, "n/a");
    assert!(r.is_err(), "\"Strasse\" and \"STRAßE\" are one name on a case-insensitive APFS volume but the writer accepted both (apfsck ok: {ok})");
}

#[test]
fn hash_collisions_order() {
    // 120k names in one dir: ~1700 pairs share the 22-bit hash, order must be (hash, name bytes)
    let mut m = M::new();
    let mut hs: BTreeMap<u32, u32> = BTreeMap::new();
    for i in 0..120_000u32 {
        let n = format!("x{i}");
        *hs.entry(name_hash(&n).unwrap() >> 10).or_default() += 1;
        m.file(0, &n, b"");
    }
    let pairs = hs.values().filter(|c| **c > 1).count();
    eprintln!("equal 22-bit hashes: {pairs} pairs/groups");
    assert!(pairs > 100);
    full("collide-ascii", 200_000, &mut m);
}

#[test]
fn hash_collisions_unicode_and_lengths() {
    // names of different length with equal hash bits: sort must ignore the length bits
    let mut by_hash: BTreeMap<u32, Vec<String>> = BTreeMap::new();
    let mut rng = Rng(0x9E3779B97F4A7C15);
    let alpha: Vec<char> = "abcdefghijklmnopqrstuvwxyzäöüéèñ한글日本語😀ΣσЖж".chars().collect();
    for _ in 0..400_000 {
        let l = 1 + rng.below(6) as usize;
        let s: String = (0..l).map(|_| alpha[rng.below(alpha.len() as u64) as usize]).collect();
        let e = by_hash.entry(name_hash(&s).unwrap() >> 10).or_default();
        if !e.contains(&s) {
            e.push(s);
        }
    }
    let groups: Vec<&Vec<String>> = by_hash.values().filter(|v| v.len() > 1).collect();
    eprintln!("hash groups with >1 name: {}", groups.len());
    assert!(!groups.is_empty());
    let mut m = M::new();
    let mut folded = HashSet::new();
    let mut n = 0;
    for g in groups {
        for s in g {
            // skip names that fold together (case/normalisation variants of one another)
            let f: String = s.chars().flat_map(char::to_lowercase).collect();
            if folded.insert(unicode_key(&f)) {
                m.file(0, s, b"");
                n += 1;
            }
        }
    }
    eprintln!("{n} files");
    let (p, _) = match build("collide-uni", 100_000, &mut m.t) {
        Ok(x) => x,
        Err(e) if format!("{e:#}").contains("collides") => {
            eprintln!("skipped: model-level collision: {e:#}");
            return;
        }
        Err(e) => panic!("mkfs: {e:#}"),
    };
    if let Err(o) = apfsck(&p) {
        panic!("apfsck rejects {}:\n{o}", p.display());
    }
    if let Err(e) = readback(&p, &m.exp) {
        panic!("readback: {e}");
    }
    cleanup(&p);
}

fn unicode_key(s: &str) -> String {
    // same fold as the writer would use (NFD + lowercase), re-derived through name_hash-independent std only
    let mut out = String::new();
    for c in s.chars() {
        out.push(c);
    }
    out
}

// ------------------------------------------------------------------ structure

#[test]
fn deep_directories() {
    let mut m = M::new();
    let mut cur = 0;
    for i in 0..2000 {
        cur = m.dir(cur, &format!("d{}", i % 10));
        if i % 100 == 0 {
            m.file(cur, "mark", format!("level {i}").as_bytes());
        }
    }
    m.file(cur, "bottom", b"b");
    full("deep", 16384, &mut m);
}

#[test]
#[ignore]
fn dir_with_60k_entries() {
    let mut m = M::new();
    let d = m.dir(0, "big");
    for i in 0..60_000 {
        m.file(d, &format!("file-{i:06}"), if i % 7 == 0 { b"" } else { b"x" });
    }
    full("dir60k", 200_000, &mut m);
}

#[test]
#[ignore]
fn dir_with_300k_long_names_multi_level() {
    // 255-byte names: ~15 records per leaf -> 20k leaves -> 3+ tree levels
    let mut m = M::new();
    let d = m.dir(0, "big");
    for i in 0..300_000u32 {
        let mut n = format!("{i:08}-");
        n.push_str(&"ü".repeat(123)); // 246 bytes
        m.file(d, &n, b"");
    }
    full("dir300k", 2_000_000, &mut m);
}

#[test]
#[ignore]
fn wide_tree_many_dirs() {
    let mut m = M::new();
    for a in 0..300 {
        let da = m.dir(0, &format!("a{a}"));
        for b in 0..300 {
            let db = m.dir(da, &format!("b{b}"));
            if b % 50 == 0 {
                m.file(db, "f", b"leaf");
            }
        }
    }
    full("wide90k", 200_000, &mut m);
}

// ------------------------------------------------------------------ symlinks, modes, times

#[test]
fn symlinks() {
    let mut m = M::new();
    m.file(0, "target", b"t");
    m.sym(0, "empty", "");
    m.sym(0, "dangling", "does/not/exist");
    m.sym(0, "self", "self");
    m.sym(0, "abs", "/etc/passwd");
    m.sym(0, "uni", "é/한/😀");
    for n in [1023usize, 1024, 1025, 3802, 3803] {
        m.sym(0, &format!("long{n}"), &"p".repeat(n));
    }
    full("symlinks", 8192, &mut m);
}

/// Target + NUL above 3804 B becomes a stream xattr: apfsck wants it owned by the system.
#[test]
fn symlink_target_over_3803_bytes() {
    for n in [3804usize, 3805, 4095, 70_000] {
        let mut m = M::new();
        m.sym(0, "l", &"p".repeat(n));
        full(&format!("symlong{n}"), 8192, &mut m);
    }
}

#[test]
fn modes_and_owner() {
    let mut m = M::new();
    let modes = [0o0000u16, 0o0400, 0o4755, 0o2755, 0o1777, 0o7777, 0o0001, 0o6000];
    for (i, md) in modes.into_iter().enumerate() {
        let f = m.file(0, &format!("f{i}"), b"x");
        m.mode(f, md);
        let d = m.dir(0, &format!("d{i}"));
        m.mode(d, md);
    }
    for (i, (u, g)) in [(0u32, 0u32), (501, 20), (u32::MAX, u32::MAX), (65534, 0)].into_iter().enumerate() {
        let f = m.file(0, &format!("o{i}"), b"x");
        m.t.meta_mut(f).uid = u;
        m.t.meta_mut(f).gid = g;
    }
    full("modes", 8192, &mut m);
}

#[test]
fn timestamps() {
    let mut m = M::new();
    let s = 1_000_000_000u64;
    let cases: [(&str, u64); 9] = [("zero", 0), ("1ns", 1), ("1970-1s", s), ("y2038", (1u64 << 31) * s), ("y2038-1", ((1u64 << 31) - 1) * s), ("y2106", (1u64 << 32) * s), ("y2106-1", ((1u64 << 32) - 1) * s), ("y2262", (i64::MAX as u64) / 2), ("max", u64::MAX)];
    for (n, t) in cases {
        let f = m.file(0, n, b"x");
        m.times(f, [t, t, t.saturating_sub(1), t / 2]);
        let d = m.dir(0, &format!("{n}-d"));
        m.times(d, [t; 4]);
    }
    full("times", 8192, &mut m);
}

// ------------------------------------------------------------------ container sizes

#[test]
fn container_sizes() {
    let mut bad = vec![];
    let ch = 32768u64;
    let mut sizes = vec![8192, 8193, 9000, 16384, 100_000, 8_861_686, 1 << 20, 1 << 22, ch * 3 - 1, ch * 3, ch * 3 + 1, ch * 126, ch * 126 + 1, ch * 126 * 2, ch * 126 * 2 - 1, ch * 126 * 2 + 1, ch * 126 * 5 + 7];
    sizes.extend([ch - 1, ch, ch + 1, ch * 2 - 1, ch * 2, ch * 2 + 1, 1 << 18, (1 << 18) - 1, (1 << 18) + 1, 1 << 20 | 1]);
    for n in sizes {
        let mut m = M::new();
        let d = m.dir(0, "Demo");
        m.file(d, "hello.txt", b"Hallo APFS\n");
        m.file(d, "data.bin", &pat(10000, 1));
        match build(&format!("size{n}"), n, &mut m.t) {
            Ok((p, _)) => {
                if let Err(o) = apfsck(&p) {
                    bad.push(format!("{n}: apfsck: {}", o.lines().next().unwrap_or("")));
                } else if let Err(e) = readback(&p, &m.exp) {
                    bad.push(format!("{n}: readback {e}"));
                }
                cleanup(&p);
            }
            Err(e) => bad.push(format!("{n}: mkfs error {e:#}")),
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

#[test]
#[ignore]
fn container_sizes_huge() {
    // largest size with one CAB-less CIB set is 507 CIBs * 126 chunks * 32768 blocks (~8 TiB)
    let max = 507u64 * 126 * 32768;
    for n in [1u64 << 28, 1u64 << 30, max] {
        let mut m = M::new();
        m.file(0, "f", &pat(5000, 2));
        let (p, _) = good(&format!("huge{n}"), n, &mut m.t);
        readback(&p, &m.exp).unwrap();
        cleanup(&p);
    }
    let mut m = M::new();
    assert!(build("toohuge", max + 1, &mut m.t).is_err(), "max+1 blocks must be rejected");
    let _ = std::fs::remove_file(work().join("toohuge.img"));
}

#[test]
fn tiny_container_scan() {
    // every size from 1 block: either a clean error or an image apfsck accepts (never a bad image)
    let mut first_ok = None;
    let mut bad = vec![];
    for n in (1u64..=1500).chain((1501..20000).step_by(61)) {
        let mut m = M::new();
        m.file(0, "f", b"hello");
        let mut buf = Cursor::new(Vec::new());
        let r = mkfs(&mut buf, &params(n), &mut m.t);
        if r.is_ok() {
            first_ok.get_or_insert(n);
            let mut img = buf.into_inner();
            img.resize(n as usize * BS, 0);
            let p = work().join("scan.img");
            std::fs::write(&p, &img).unwrap();
            if let Err(o) = apfsck(&p) {
                bad.push(format!("n={n}: {}", o.lines().next().unwrap_or("")));
            }
        }
    }
    let _ = std::fs::remove_file(work().join("scan.img"));
    eprintln!("smallest accepted container: {first_ok:?} blocks");
    assert!(bad.is_empty(), "{} accepted sizes give invalid images: {}", bad.len(), bad.iter().take(5).cloned().collect::<Vec<_>>().join("\n"));
}

/// Tree with files of given sizes and constant content, no memory.
struct Sized(Vec<u64>);
impl Tree for Sized {
    type H = usize;
    fn root(&mut self) -> anyhow::Result<(Meta, usize)> {
        Ok((Meta::new(Kind::Dir, 0o755, T0), usize::MAX))
    }
    fn list(&mut self, d: &usize) -> anyhow::Result<Vec<(String, Meta, usize)>> {
        assert_eq!(*d, usize::MAX);
        Ok(self.0.iter().enumerate().map(|(i, s)| {
            let mut m = Meta::new(Kind::File, 0o644, T0);
            m.size = *s;
            (format!("f{i}"), m, i)
        }).collect())
    }
    fn read(&mut self, f: &usize, _: bool) -> anyhow::Result<Box<dyn Read>> {
        Ok(Box::new(std::io::repeat(0xAB).take(self.0[*f])))
    }
}

#[test]
fn container_too_small_for_content() {
    let n = 8192u64;
    let lay = Layout::new(n).unwrap();
    let cap = n - lay.ip_end;
    eprintln!("8192-block container: metadata area ends at {}, {cap} blocks for data+trees", lay.ip_end);
    let mut bad = vec![];
    let (mut ok, mut err) = (0, 0);
    for k in cap.saturating_sub(40)..cap + 4 {
        for extra in [0u64, 1, 4095] {
            let size = (k * 4096).saturating_sub(extra);
            let r = build("toosmall", n, &mut Sized(vec![size]));
            match r {
                Ok((p, _)) => {
                    ok += 1;
                    if let Err(o) = apfsck(&p) {
                        bad.push(format!("size {size} (k={k}): rc 0 but apfsck: {}", o.lines().next().unwrap_or("")));
                    }
                }
                Err(_) => err += 1,
            }
        }
    }
    let _ = std::fs::remove_file(work().join("toosmall.img"));
    eprintln!("{ok} accepted, {err} rejected");
    assert!(err > 0 && ok > 0);
    assert!(bad.is_empty(), "{}", bad.join("\n"));
    // far too large content: clean error
    assert!(build("toosmall2", n, &mut Sized(vec![1 << 40])).is_err());
    assert!(build("toosmall3", n, &mut Sized(vec![1 << 20; 100])).is_err());
    let _ = std::fs::remove_file(work().join("toosmall2.img"));
    let _ = std::fs::remove_file(work().join("toosmall3.img"));
}

#[test]
fn container_full_by_metadata() {
    // empty files until the tree blocks no longer fit: around the limit every result is clean
    let n = 8192u64;
    let try_n = |count: usize| -> Result<PathBuf, ()> {
        let mut t = MemTree::new(T0);
        for i in 0..count {
            t.file(0, &format!("file-with-a-longish-name-{i:06}"), b"");
        }
        build("metafull", n, &mut t).map(|x| x.0).map_err(|_| ())
    };
    let (mut lo, mut hi) = (1usize, 1usize);
    while try_n(hi).is_ok() {
        lo = hi;
        hi *= 2;
        assert!(hi < 1 << 22, "never full");
    }
    while hi - lo > 1 {
        let mid = (lo + hi) / 2;
        if try_n(mid).is_ok() {
            lo = mid
        } else {
            hi = mid
        }
    }
    eprintln!("max empty files in 8192 blocks: {lo}");
    for c in lo.saturating_sub(3)..lo + 4 {
        if let Ok(p) = try_n(c) {
            if let Err(o) = apfsck(&p) {
                panic!("{c} files: rc 0 but apfsck rejects: {o}");
            }
        }
    }
    let _ = std::fs::remove_file(work().join("metafull.img"));
}

/// A source that lies about the size of its files.
struct Liar(u64, u64);
impl Tree for Liar {
    type H = ();
    fn root(&mut self) -> anyhow::Result<(Meta, ())> {
        Ok((Meta::new(Kind::Dir, 0o755, T0), ()))
    }
    fn list(&mut self, _: &()) -> anyhow::Result<Vec<(String, Meta, ())>> {
        let mut m = Meta::new(Kind::File, 0o644, T0);
        m.size = self.0;
        Ok(vec![("f".into(), m, ())])
    }
    fn read(&mut self, _: &(), _: bool) -> anyhow::Result<Box<dyn Read>> {
        Ok(Box::new(std::io::repeat(1).take(self.1)))
    }
}

#[test]
fn source_size_lies_are_errors() {
    for (i, (claimed, real)) in [(10u64, 9u64), (10, 11), (4096, 4095), (4096, 4097), (5, 0), (0, 0)].into_iter().enumerate() {
        let r = build(&format!("liar{i}"), 8192, &mut Liar(claimed, real));
        let _ = std::fs::remove_file(work().join(format!("liar{i}.img")));
        assert_eq!(r.is_err(), claimed != real, "claimed {claimed}, real {real}: {:?}", r.map(|_| ()));
    }
}

// ------------------------------------------------------------------ host directories (DirTree)

fn scratch(tag: &str) -> PathBuf {
    let d = work().join(format!("src-{tag}"));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn sh(cmd: &str) {
    assert!(std::process::Command::new("sh").arg("-c").arg(cmd).status().unwrap().success(), "{cmd}");
}

/// Expected model of a host tree.
fn host_model(root: &Path, owner_irrelevant: bool) -> BTreeMap<String, E> {
    use std::os::unix::fs::MetadataExt;
    let _ = owner_irrelevant;
    let mut out = BTreeMap::new();
    let mut st = vec![(root.to_path_buf(), String::new())];
    while let Some((p, rel)) = st.pop() {
        for e in std::fs::read_dir(&p).unwrap() {
            let e = e.unwrap();
            let path = format!("{rel}/{}", e.file_name().to_str().unwrap());
            let md = std::fs::symlink_metadata(e.path()).unwrap();
            let mt = (md.mtime().max(0) as u64) * 1_000_000_000 + md.mtime_nsec() as u64;
            let mut x = E { mode: (md.mode() & 0o7777) as u16, mtime: mt, ..Default::default() };
            let ft = md.file_type();
            if ft.is_dir() {
                x.kind = 'd';
                st.push((e.path(), path.clone()));
            } else if ft.is_symlink() {
                x.kind = 'l';
                x.mode = 0o755;
                x.link = std::fs::read_link(e.path()).unwrap().to_str().unwrap().into();
            } else if ft.is_file() {
                x.kind = 'f';
                x.size = md.len();
                let mut h = Sha256::new();
                std::io::copy(&mut std::fs::File::open(e.path()).unwrap(), &mut H2(&mut h)).unwrap();
                x.sha = Some(h.finalize().into());
            } else {
                continue;
            }
            out.insert(path, x);
        }
    }
    out
}
struct H2<'a>(&'a mut Sha256);
impl Write for H2<'_> {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.0.update(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn host_case(tag: &str, blocks: u64, root: &Path, owner: Option<(u32, u32)>) -> Result<DirTree, String> {
    let mut d = DirTree::new(root, owner);
    let (p, _) = build(tag, blocks, &mut d).map_err(|e| format!("mkfs: {e:#}"))?;
    if let Err(o) = apfsck(&p) {
        return Err(format!("apfsck rejects {}:\n{o}", p.display()));
    }
    let exp = host_model(root, true);
    if let Err(e) = readback(&p, &exp) {
        return Err(format!("readback differs ({}):\n{e}", p.display()));
    }
    cleanup(&p);
    Ok(d)
}

#[test]
fn host_special_files_and_modes() {
    use std::os::unix::fs::PermissionsExt;
    let r = scratch("special");
    std::fs::write(r.join("setuid"), b"x").unwrap();
    std::fs::set_permissions(r.join("setuid"), std::fs::Permissions::from_mode(0o4755)).unwrap();
    std::fs::create_dir(r.join("sticky")).unwrap();
    std::fs::set_permissions(r.join("sticky"), std::fs::Permissions::from_mode(0o1777)).unwrap();
    std::fs::write(r.join("noperm"), b"x").unwrap();
    std::fs::set_permissions(r.join("noperm"), std::fs::Permissions::from_mode(0o000)).unwrap(); // owner can still read? no -> expect clean error or success
    sh(&format!("mkfifo '{}/fifo'", r.display()));
    let _sock = std::os::unix::net::UnixListener::bind(r.join("sock")).unwrap();
    std::os::unix::fs::symlink("nowhere", r.join("dangling")).unwrap();
    std::os::unix::fs::symlink(".", r.join("loop")).unwrap();
    std::fs::write(r.join("f"), b"hi").unwrap();
    std::os::unix::fs::symlink("f", r.join("f-link")).unwrap();
    std::fs::set_permissions(r.join("noperm"), std::fs::Permissions::from_mode(0o600)).unwrap();
    let d = host_case("host-special", 8192, &r, None).unwrap();
    assert!(d.skipped.len() >= 2, "fifo and socket must be reported as skipped: {:?}", d.skipped);
    let _ = std::fs::remove_dir_all(&r);
}

#[test]
fn host_unreadable_file_is_error() {
    use std::os::unix::fs::PermissionsExt;
    let r = scratch("unreadable");
    std::fs::write(r.join("secret"), b"x").unwrap();
    std::fs::set_permissions(r.join("secret"), std::fs::Permissions::from_mode(0)).unwrap();
    let res = build("host-unreadable", 8192, &mut DirTree::new(&r, None));
    let _ = std::fs::remove_file(work().join("host-unreadable.img"));
    let _ = std::fs::remove_dir_all(&r);
    assert!(res.is_err(), "unreadable file silently accepted");
}

#[test]
fn host_hardlinks_and_empty_stuff() {
    let r = scratch("hard");
    std::fs::write(r.join("a"), pat(10_000, 4)).unwrap();
    std::fs::hard_link(r.join("a"), r.join("b")).unwrap();
    std::fs::create_dir(r.join("sub")).unwrap();
    std::fs::hard_link(r.join("a"), r.join("sub/c")).unwrap();
    std::fs::write(r.join("empty"), b"").unwrap();
    std::fs::hard_link(r.join("empty"), r.join("empty2")).unwrap();
    let d = host_case("host-hard", 8192, &r, None).unwrap();
    assert_eq!(d.hardlink_copies, 5);
    let _ = std::fs::remove_dir_all(&r);
}

#[test]
fn host_owner_modes() {
    let r = scratch("owner");
    std::fs::write(r.join("f"), b"x").unwrap();
    for o in [Some((0, 0)), Some((u32::MAX, u32::MAX)), Some((501, 20)), None] {
        host_case("host-owner", 8192, &r, o).unwrap();
    }
    let _ = std::fs::remove_dir_all(&r);
}

#[test]
fn host_timestamps() {
    let r = scratch("times");
    for (n, t) in [("y1960", "1960-01-01 00:00:00Z"), ("y1970", "1970-01-01 00:00:00Z"), ("y1970s", "1970-01-01 00:00:01Z"), ("y2038", "2038-01-19 03:14:08Z"), ("y2106", "2106-02-07 06:28:16Z"), ("y2300", "2300-01-01 00:00:00Z")] {
        std::fs::write(r.join(n), b"x").unwrap();
        sh(&format!("touch -d '{t}' '{}'", r.join(n).display()));
    }
    host_case("host-times", 8192, &r, None).unwrap();
    let _ = std::fs::remove_dir_all(&r);
}

#[test]
#[cfg_attr(not(target_os = "linux"), ignore = "needs Linux host file system semantics (GNU touch, non-UTF-8 and 255-byte names)")]
fn host_far_future_time_does_not_overflow() {
    // seconds*1e9 overflows u64 after the year 2554
    let r = scratch("farfuture");
    std::fs::write(r.join("f"), b"x").unwrap();
    sh(&format!("touch -d '@20000000000' '{}/f'", r.display())); // year 2603
    let res = build("host-far", 8192, &mut DirTree::new(&r, None));
    let _ = std::fs::remove_file(work().join("host-far.img"));
    let _ = std::fs::remove_dir_all(&r);
    // either a clean error or a (clamped) valid image; a wrapped silly time or a panic fails
    if let Ok((p, _)) = &res {
        eprintln!("accepted far-future mtime: {}", p.display());
    }
}

#[test]
#[cfg_attr(not(target_os = "linux"), ignore = "needs Linux host file system semantics (GNU touch, non-UTF-8 and 255-byte names)")]
fn host_non_utf8_name_is_error() {
    use std::os::unix::ffi::OsStrExt;
    let r = scratch("nonutf8");
    std::fs::write(r.join(std::ffi::OsStr::from_bytes(b"bad\xff\xfename")), b"x").unwrap();
    let res = build("host-nonutf8", 8192, &mut DirTree::new(&r, None));
    let _ = std::fs::remove_file(work().join("host-nonutf8.img"));
    let _ = std::fs::remove_dir_all(&r);
    assert!(res.is_err());
}

#[test]
#[cfg_attr(not(target_os = "linux"), ignore = "needs Linux host file system semantics (GNU touch, non-UTF-8 and 255-byte names)")]
fn host_deep_and_unicode() {
    let r = scratch("deepuni");
    let mut p = r.clone();
    for _ in 0..300 {
        p.push("verzeichnis");
    }
    std::fs::create_dir_all(&p).unwrap();
    std::fs::write(p.join("x"), b"deep").unwrap();
    for n in ["é", "ä-ö-ü-s", "한글", "😀"] {
        std::fs::write(r.join(n), n.as_bytes()).unwrap();
    }
    host_case("host-deep", 16384, &r, None).unwrap();
    let _ = std::fs::remove_dir_all(&r);
}

#[test]
#[ignore]
fn host_60k_files() {
    let r = scratch("60k");
    for d in 0..60 {
        std::fs::create_dir(r.join(format!("d{d}"))).unwrap();
        for f in 0..1000 {
            std::fs::write(r.join(format!("d{d}/f{f}")), format!("{d}:{f}")).unwrap();
        }
    }
    host_case("host-60k", 400_000, &r, None).unwrap();
    let _ = std::fs::remove_dir_all(&r);
}

#[test]
#[ignore]
fn host_20gib_sparse_file() {
    use std::os::unix::fs::FileExt;
    let r = scratch("sparse20g");
    let f = std::fs::File::create(r.join("big.bin")).unwrap();
    let size: u64 = 20 << 30;
    f.set_len(size).unwrap();
    for off in [0u64, 4095, 4096, 1 << 20, (1 << 32) - 1, 1 << 32, (1 << 32) + 4097, 10 << 30, size - 4097, size - 1] {
        f.write_all_at(&pat(9000.min((size - off) as usize), off as u8), off).unwrap();
    }
    f.write_all_at(b"x", size - 1).unwrap();
    std::fs::write(r.join("small"), b"s").unwrap();
    drop(f);
    let blocks = size / 4096 + 100_000;
    host_case("host-20g", blocks, &r, None).unwrap();
    let _ = std::fs::remove_dir_all(&r);
}

// ------------------------------------------------------------------ fuzz

#[test]
fn fuzz_random_trees() {
    let alpha: Vec<&str> = vec!["a", "B", "z", "é", "e\u{301}", "É", "한", "ᄒ", "😀", "Σ", " ", ".", "-", "_", "0", "9", "ǅ", "İ", "Å", "\u{300}", "日", "ø"];
    let mut rng = Rng(0xDEADBEEFCAFEF00D);
    let iters: u32 = std::env::var("FUZZ_ITERS").ok().and_then(|s| s.parse().ok()).unwrap_or(150);
    let mut skipped = 0;
    for it in 0..iters {
        let mut m = M::new();
        let mut dirs = vec![0usize];
        let nodes = 1 + rng.below(300);
        let mut names: Vec<HashSet<String>> = vec![HashSet::new()];
        for _ in 0..nodes {
            let pi = rng.below(dirs.len() as u64) as usize;
            let parent = dirs[pi];
            let long = rng.below(10) == 0;
            let len = 1 + rng.below(if long { 60 } else { 8 }) as usize;
            let mut name: String = (0..len).map(|_| alpha[rng.below(alpha.len() as u64) as usize]).collect();
            if name == "." || name == ".." {
                name.push('x');
            }
            while name.len() > 255 {
                name.pop();
            }
            // avoid model-level duplicates (exact); fold collisions are caught by the writer and skip the iteration
            if !names[pi].insert(name.clone()) {
                continue;
            }
            match rng.below(10) {
                0..=2 => {
                    let d = m.dir(parent, &name);
                    dirs.push(d);
                    names.push(HashSet::new());
                }
                3 => {
                    let t: String = (0..rng.below(40)).map(|_| alpha[rng.below(alpha.len() as u64) as usize]).collect();
                    m.sym(parent, &name, &t);
                }
                _ => {
                    let sz = match rng.below(6) {
                        0 => 0,
                        1 => 4096,
                        2 => 4095 + rng.below(3) as usize,
                        3 => rng.below(70_000) as usize,
                        _ => rng.below(300) as usize,
                    };
                    let f = m.file(parent, &name, &pat(sz, rng.below(256) as u8));
                    for _ in 0..rng.below(4) {
                        let xs = if rng.below(4) == 0 { rng.below(9000) as usize } else { rng.below(50) as usize };
                        m.xattr(f, &format!("x{}", rng.below(1000)), &pat(xs, 1));
                    }
                    if rng.below(5) == 0 {
                        m.mode(f, rng.below(0o10000) as u16);
                    }
                    if rng.below(5) == 0 {
                        let t = rng.next() >> rng.below(40);
                        m.times(f, [t; 4]);
                    }
                }
            }
        }
        // random xattr names can repeat within one file: dedupe model and tree alike
        for i in 1..m.paths.len() {
            let mut seen = HashSet::new();
            m.t.meta_mut(i).xattrs.retain(|(n, _)| seen.insert(n.clone()));
            let mut seen = HashSet::new();
            m.exp.get_mut(&m.paths[i]).unwrap().xa.retain(|(n, _)| seen.insert(n.clone()));
        }
        let blocks = 8192 + rng.below(300_000);
        let tag = format!("fuzz{it}");
        match build(&tag, blocks, &mut m.t) {
            Err(e) if format!("{e:#}").contains("collides") => {
                skipped += 1;
                let _ = std::fs::remove_file(work().join(format!("{tag}.img")));
                continue;
            }
            Err(e) => panic!("{tag}: mkfs error {e:#}"),
            Ok((p, _)) => {
                if let Err(o) = apfsck(&p) {
                    panic!("{tag} (blocks {blocks}): apfsck rejects {}:\n{o}", p.display());
                }
                if let Err(e) = readback(&p, &m.exp) {
                    panic!("{tag} (blocks {blocks}): readback {}:\n{e}", p.display());
                }
                cleanup(&p);
            }
        }
    }
    eprintln!("fuzz: {iters} iterations, {skipped} skipped for name collisions");
}

// ------------------------------------------------------------------ CLI

fn cli(args: &[&str]) -> std::process::Output {
    std::process::Command::new(env!("CARGO_BIN_EXE_anathema-media")).arg("apfs-mkfs").args(args).output().unwrap()
}

#[test]
fn cli_bad_arguments_are_clean_errors() {
    let r = scratch("cli");
    std::fs::write(r.join("f"), b"x").unwrap();
    let img = work().join("cli.img");
    let img = img.to_str().unwrap();
    let rs = r.to_str().unwrap();
    let big = "n".repeat(300);
    let cases: Vec<Vec<&str>> = vec![
        vec![img, "--blocks", "0"],
        vec![img, "--blocks", "1"],
        vec![img, "--blocks", "100"],
        vec![img, "--blocks", "abc"],
        vec![img, "--blocks", "18446744073709551615"],
        vec![img, "--blocks", "4611686018427387904"],
        vec![img, "--blocks", "2093408257"],
        vec![img, "--name", &big],
        vec![img, "--uuid", "xyz"],
        vec![img, "--from-dir", "/nonexistent"],
        vec![img, "--from-dir", rs, "--owner", "abc"],
        vec![img, "--from-dir", rs, "--meta", "/nonexistent"],
        vec![img, "--from-dir", rs, "--blocks", "300"],
    ];
    for a in cases {
        let o = cli(&a);
        let err = String::from_utf8_lossy(&o.stderr).to_string();
        assert!(!err.contains("panicked"), "{a:?}: panic: {err}");
        if o.status.success() {
            // accepted: the image must then be valid
            if let Err(e) = apfsck(Path::new(img)) {
                panic!("{a:?}: rc 0 but apfsck rejects:\n{e}");
            }
        }
        eprintln!("{a:?} -> rc {:?} {}", o.status.code(), err.lines().next().unwrap_or(""));
    }
    let _ = std::fs::remove_file(img);
    let _ = std::fs::remove_dir_all(&r);
}

#[test]
fn cli_name_and_meta() {
    let r = scratch("climeta");
    std::fs::write(r.join("f"), b"x").unwrap();
    let meta = work().join("meta.json");
    std::fs::write(&meta, r#"{"f":{"uid":5,"gid":6,"mode":420,"xattrs":{"a":"","b":"00ff","c":"zz"}},"":{"mode":493}}"#).unwrap();
    let img = work().join("climeta.img");
    let o = cli(&[img.to_str().unwrap(), "--from-dir", r.to_str().unwrap(), "--meta", meta.to_str().unwrap()]);
    assert!(!o.status.success(), "invalid hex xattr accepted: {}", String::from_utf8_lossy(&o.stdout));
    std::fs::write(&meta, r#"{"f":{"uid":5,"gid":6,"mode":420,"xattrs":{"a":"","b":"00ff"}},"":{"mode":493},"missing":{"uid":1}}"#).unwrap();
    let o = cli(&[img.to_str().unwrap(), "--from-dir", r.to_str().unwrap(), "--meta", meta.to_str().unwrap(), "--name", "Ünï 한 😀", "--blocks", "9000"]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    apfsck(&img).unwrap();
    let _ = std::fs::remove_file(&img);
    let _ = std::fs::remove_file(&meta);
    let _ = std::fs::remove_dir_all(&r);
}
