//! File contents written into a volume's partition before the volume exists: extraction puts what the volume will
//! hold unchanged straight into the blocks it will have there ([`Place`]), and the volume writer takes those blocks
//! over ([`Placed`]) instead of copying the bytes from the scratch space. Nothing placed is ever changed afterwards,
//! so whatever reads the extracted files (translation, root-apply, a second run of a later step) reads them from the
//! partition, at the offsets the entry lists name.
//!
//! The placed area is one run of blocks from [`crate::apfs_tree_write::place_start`] on. What the volume does not use
//! of it (zero runs that become holes, the arm64 half of a fat program, files something else replaced) is free space
//! of the volume. The writer puts everything else behind it.

use anyhow::{ensure, Context, Result};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

const BS: u64 = 4096;
/// Contents go out in writes of this size.
const FLUSH: usize = 4 << 20;
/// Of those writes, one in this many is read back when the volume is done (as for the writer's own file data).
const SAMPLE_EVERY: u64 = 32;
/// Zero runs shorter than this are not recorded: one block less than the shortest hole, because a run can gain the
/// last block of a slice, which is zero only once what follows the slice is cut off.
const ZERO_MIN: u64 = crate::apfs_tree_write::HOLE_MIN_BLOCKS - 1;

pub(crate) fn read_at(f: &File, buf: &mut [u8], off: u64) -> Result<()> {
    #[cfg(unix)]
    std::os::unix::fs::FileExt::read_exact_at(f, buf, off)?;
    #[cfg(windows)]
    {
        let mut done = 0;
        while done < buf.len() {
            let n = std::os::windows::fs::FileExt::seek_read(f, &mut buf[done..], off + done as u64)?;
            ensure!(n > 0, "short read");
            done += n;
        }
    }
    Ok(())
}

fn write_at(f: &File, buf: &[u8], off: u64) -> std::io::Result<()> {
    #[cfg(unix)]
    std::os::unix::fs::FileExt::write_all_at(f, buf, off)?;
    #[cfg(windows)]
    {
        let mut done = 0;
        while done < buf.len() {
            let n = std::os::windows::fs::FileExt::seek_write(f, &buf[done..], off + done as u64)?;
            if n == 0 {
                return Err(std::io::ErrorKind::WriteZero.into());
            }
            done += n;
        }
    }
    Ok(())
}

/// Decides from (path in its part, size, first bytes: up to 4 KiB) whether a file's content goes into the volume as
/// it is.
pub type Wanted = dyn Fn(&str, u64, &[u8]) -> bool + Send + Sync;

/// The partition while files are extracted onto it. One content is written at a time.
pub struct Place {
    target: PathBuf,
    start: u64,
    limit: u64,
    wanted: Box<Wanted>,
    st: Mutex<State>,
}

struct State {
    f: File,
    /// bytes not written yet and where they go (block aligned); how many of them were looked at for zeros
    buf: Vec<u8>,
    at: u64,
    scanned: usize,
    /// the zero run the last block looked at ends, within one content
    run: Option<(u64, u64)>,
    zeros: Vec<(u64, u64)>,
    samples: Vec<(u64, u64, String)>,
    writes: u64,
}

impl State {
    fn end_run(&mut self) {
        if let Some((a, b)) = self.run.take() {
            if b - a >= ZERO_MIN * BS {
                self.zeros.push((a, b - a));
            }
        }
    }
    fn scan(&mut self) {
        while self.scanned + BS as usize <= self.buf.len() {
            let here = self.at + self.scanned as u64;
            if self.buf[self.scanned..self.scanned + BS as usize].iter().all(|&x| x == 0) {
                let a = self.run.map_or(here, |r| r.0);
                self.run = Some((a, here + BS));
            } else {
                self.end_run();
            }
            self.scanned += BS as usize;
        }
    }
    fn flush(&mut self) -> std::io::Result<()> {
        let n = self.buf.len() / BS as usize * BS as usize;
        if n > 0 {
            write_at(&self.f, &self.buf[..n], self.at)?;
            self.writes += 1;
            if self.writes % SAMPLE_EVERY == 1 {
                self.samples.push((self.at, n as u64, crate::hash::hex(&<sha2::Sha256 as sha2::Digest>::digest(&self.buf[..n]))));
            }
            self.buf.drain(..n);
            self.at += n as u64;
            self.scanned -= n;
        }
        Ok(())
    }
}

impl std::fmt::Debug for Place {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Place({} {}..{})", self.target.display(), self.start, self.limit)
    }
}

impl Place {
    /// `start..limit` (bytes, block aligned) of `target` is what contents may use; one that would pass `limit` is
    /// not taken.
    pub fn new(target: &Path, start: u64, limit: u64, wanted: Box<Wanted>) -> Result<Place> {
        ensure!(target.is_absolute(), "{} is not an absolute path", target.display());
        ensure!(start % BS == 0, "the placed area does not start on a block");
        let f = File::options().read(true).write(true).open(target).with_context(|| format!("opening {}", target.display()))?;
        let st = State { f, buf: Vec::with_capacity(FLUSH + (1 << 20)), at: start, scanned: 0, run: None, zeros: vec![], samples: vec![], writes: 0 };
        Ok(Place { target: target.to_path_buf(), start, limit, wanted, st: Mutex::new(st) })
    }

    /// A place for `size` bytes of `rel`, when it is wanted and there is room: the entry list's blob column.
    pub(crate) fn begin(&self, rel: &str, size: u64, head: &[u8]) -> Option<String> {
        let s = self.st.lock().unwrap();
        let at = s.at + s.buf.len() as u64;
        let fits = at.checked_add(size).is_some_and(|e| e <= self.limit);
        (size > 0 && fits && (self.wanted)(rel, size, head)).then(|| format!("{}@{at}", self.target.display()))
    }

    pub(crate) fn write(&self, b: &[u8]) -> std::io::Result<()> {
        let mut s = self.st.lock().unwrap();
        s.buf.extend_from_slice(b);
        s.scan();
        if s.buf.len() >= FLUSH {
            s.flush()?;
        }
        Ok(())
    }

    /// The content is complete: the next one starts on a new block, and the rest of this one's last block is zero.
    pub(crate) fn end(&self) {
        let mut s = self.st.lock().unwrap();
        let n = s.buf.len().next_multiple_of(BS as usize);
        s.buf.resize(n, 0);
        s.scan();
        s.end_run();
    }

    /// Writes out what is buffered and describes the placed area in `file`.
    pub fn finish(&self, file: &Path) -> Result<()> {
        let mut s = self.st.lock().unwrap();
        s.flush().with_context(|| format!("writing {}", self.target.display()))?;
        s.f.sync_all()?;
        let v = json!({"target": self.target, "start": self.start, "end": s.at, "zeros": s.zeros, "samples": s.samples});
        std::fs::write(file, serde_json::to_vec(&v)?).with_context(|| format!("writing {}", file.display()))
    }
}

/// A finished placed area.
#[derive(Debug, Clone)]
pub struct Placed {
    pub target: PathBuf,
    /// bytes from the start of the partition, block aligned
    pub start: u64,
    pub end: u64,
    /// recorded zero runs: offset -> length
    zeros: BTreeMap<u64, u64>,
    pub(crate) samples: Vec<(u64, u64, String)>,
}

/// Where the bytes of some of a file's blocks come from.
#[derive(Debug, PartialEq)]
pub(crate) enum Src {
    /// blocks of the placed area from this one on
    At(u64),
    Hole,
    /// to be written: whole blocks
    New(Vec<u8>),
}

/// A file as (number of blocks, source) pieces, in order.
pub(crate) type Plan = Vec<(u64, Src)>;

impl Placed {
    pub fn load(file: &Path) -> Result<Placed> {
        let v: Value = serde_json::from_slice(&std::fs::read(file).with_context(|| format!("reading {}", file.display()))?)?;
        let n = |v: &Value| v.as_u64().context("not a number");
        let list = |k: &str| v[k].as_array().with_context(|| format!("{}: no {k}", file.display()));
        let mut p = Placed { target: v["target"].as_str().context("no target")?.into(), start: n(&v["start"])?, end: n(&v["end"])?, zeros: BTreeMap::new(), samples: vec![] };
        for z in list("zeros")? {
            p.zeros.insert(n(&z[0])?, n(&z[1])?);
        }
        for s in list("samples")? {
            p.samples.push((n(&s[0])?, n(&s[1])?, s[2].as_str().context("no hash")?.into()));
        }
        ensure!(p.start % BS == 0 && p.end % BS == 0 && p.start <= p.end, "{}: a bad placed area", file.display());
        Ok(p)
    }

    /// Reads up to `most` samples, spread over the area, back: whether the partition still holds what was placed.
    pub fn intact(&self, most: usize) -> Result<bool> {
        let f = File::open(&self.target).with_context(|| format!("opening {}", self.target.display()))?;
        let step = self.samples.len().div_ceil(most.max(1)).max(1);
        let mut buf = Vec::new();
        for (off, len, want) in self.samples.iter().step_by(step) {
            buf.resize(*len as usize, 0);
            if read_at(&f, &mut buf, *off).is_err() || crate::hash::hex(&<sha2::Sha256 as sha2::Digest>::digest(&buf)) != *want {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Whether `size` bytes at `off` of `path` are placed on blocks of their own.
    pub(crate) fn holds(&self, path: &Path, off: u64, size: u64) -> bool {
        path == self.target && off % BS == 0 && off >= self.start && off.checked_add(size).is_some_and(|e| e <= self.end)
    }

    /// How a file of `size` bytes, `base_len` of them placed at `off` with `edits` (sorted) over them, is made of
    /// placed blocks, holes (exactly the ones a copy of it would have) and new blocks. `read` gives the file's bytes.
    /// Placed blocks are never written to: an edited one, or a last one with other bytes after the file's end, is new.
    pub(crate) fn plan(&self, off: u64, base_len: u64, size: u64, edits: &[(u64, Vec<u8>)], f: &File, read: &dyn Fn(u64, &mut [u8]) -> Result<()>) -> Result<Plan> {
        let blocks = size.div_ceil(BS);
        let placed = base_len.min(size).div_ceil(BS);
        // blocks that are not the placed ones as they are
        let mut new: Vec<(u64, u64)> = edits.iter().filter(|(_, b)| !b.is_empty()).map(|(o, b)| (o / BS, (o + b.len() as u64).div_ceil(BS))).collect();
        let tail = base_len.min(size) % BS;
        if tail > 0 {
            let mut b = vec![0u8; (BS - tail) as usize];
            read_at(f, &mut b, off + placed * BS - (BS - tail))?;
            if b.iter().any(|&x| x != 0) {
                new.push((placed - 1, placed));
            }
        }
        if blocks > placed {
            new.push((placed, blocks));
        }
        new.sort_unstable();
        // (first block, blocks, zero, source), zero runs not judged yet
        let mut parts: Vec<(u64, bool, Src)> = Vec::new();
        let mut at = 0;
        for (a, b) in new.into_iter().chain([(blocks, blocks)]) {
            let (a, b) = (a.max(at), b.min(blocks));
            self.placed_parts(off, at, a, &mut parts);
            if b > a {
                let mut buf = vec![0u8; ((b - a) * BS) as usize];
                let want = (size - a * BS).min(buf.len() as u64) as usize;
                read(a * BS, &mut buf[..want])?;
                let mut blk = buf.chunks_exact(BS as usize).peekable();
                while let Some(first) = blk.next() {
                    let zero = first.iter().all(|&x| x == 0);
                    let mut d = first.to_vec();
                    while let Some(n) = blk.next_if(|n| n.iter().all(|&x| x == 0) == zero) {
                        d.extend_from_slice(n);
                    }
                    parts.push((d.len() as u64 / BS, zero, Src::New(d)));
                }
            }
            at = at.max(b);
        }
        // neighbouring zero parts are one run: a hole from HOLE_MIN_BLOCKS on, else blocks like any other
        let mut plan = Plan::new();
        let mut parts = parts.into_iter().peekable();
        while let Some(p) = parts.next() {
            if !p.1 {
                plan.push((p.0, p.2));
                continue;
            }
            let mut run = vec![p];
            while let Some(q) = parts.next_if(|q| q.1) {
                run.push(q);
            }
            let n: u64 = run.iter().map(|r| r.0).sum();
            if n >= crate::apfs_tree_write::HOLE_MIN_BLOCKS {
                plan.push((n, Src::Hole));
            } else {
                plan.extend(run.into_iter().map(|r| (r.0, r.2)));
            }
        }
        Ok(plan)
    }

    /// Blocks `a..b` of a file placed at `off`, split at the recorded zero runs.
    fn placed_parts(&self, off: u64, a: u64, b: u64, parts: &mut Vec<(u64, bool, Src)>) {
        if a >= b {
            return;
        }
        let (lo, hi) = (off + a * BS, off + b * BS);
        let mut at = lo;
        let mut push = |from: u64, to: u64, zero: bool| {
            if to > from {
                parts.push(((to - from) / BS, zero, Src::At(from / BS)));
            }
        };
        let before = self.zeros.range(..lo).next_back();
        for (&z, &n) in before.into_iter().chain(self.zeros.range(lo..hi)) {
            let (s, e) = (z.max(lo), (z + n).min(hi));
            if e > s {
                push(at, s, false);
                push(s, e, true);
                at = e;
            }
        }
        push(at, hi, false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::apfs_tree_write::{self as tw, Data, Ent, Ino, Kind, Opts, Tree};
    use anathema_rootapply::tree::Patched;
    use std::sync::Arc;

    fn noise(n: usize, seed: u32) -> Vec<u8> {
        (0..n as u32).map(|k| (k.wrapping_mul(2654435761).wrapping_add(seed) >> 13) as u8 | 1).collect()
    }

    /// Everything a volume says about its files: names, kinds, owners, times, sizes, holes, xattrs, contents.
    fn listing(img: &Path) -> Vec<String> {
        use sha2::Digest;
        let c = crate::apfs::open_image(img).unwrap();
        let v = c.open_volume(0).unwrap();
        let (mut out, mut stack) = (vec![], vec![(String::new(), 2u64)]);
        while let Some((dir, id)) = stack.pop() {
            for d in v.list_dir(id).unwrap() {
                let i = v.inode(d.id).unwrap();
                let body = if i.is_file() { crate::hash::hex(&sha2::Sha256::digest(v.read_file(&i).unwrap())) } else { String::new() };
                out.push(format!("{dir}/{} {i:?} {:?} {body}", d.name, v.xattrs(d.id).unwrap().iter().filter(|x| x.0 != "com.apple.ResourceFork").collect::<Vec<_>>()));
                if i.is_dir() {
                    stack.push((format!("{dir}/{}", d.name), d.id));
                }
            }
        }
        out.sort();
        out
    }

    /// A volume whose files were placed while they were extracted says the same as one they were copied into:
    /// whole files, slices out of a fat file (also named twice), patched files that grow, holes, files that end in
    /// the middle of a block with other bytes behind them, compressed, kept and replaced ones.
    #[test]
    fn placed_volume_matches_the_copied_one() {
        let dir = std::env::temp_dir().join(format!("anathema-place-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let text = |n: usize| -> Vec<u8> { b"the quick brown fox ".iter().cycle().take(n).copied().collect() };
        let z = |n: usize| vec![0u8; n];
        let fat = [noise(8192, 1), noise(20_000, 2), z(480), noise(30_000, 3), z(500_000), noise(5000, 4)].concat();
        // an x86 slice whose last block is zero only once the next slice is cut off: 15 recorded zero blocks and that one
        let edge = [noise(4096, 5), z(15 * 4096 + 100), noise(9000, 6)].concat();
        let cache = [noise(300_000, 7), z(200_000), noise(100_000, 8)].concat();
        let mut whole: Vec<(String, Vec<u8>)> = vec![
            ("big.bin".into(), noise(5 << 20, 9)),
            ("hole.bin".into(), [noise(10, 10), z(1 << 20), noise(10, 11)].concat()),
            ("short.bin".into(), [noise(4096, 12), z(15 * 4096), noise(1, 13)].concat()),
            ("zero.bin".into(), z(300_000)),
            ("long.txt".into(), text(200_000)),
            ("noise.txt".into(), noise(50_000, 14)),
            ("tiny.txt".into(), text(40)),
            ("empty.bin".into(), vec![]),
        ];
        whole.extend((0..400).map(|i| (format!("s{i}.bin"), noise(1 + i * 41 % 9000, i as u32))));
        let o = Opts { size: Some(96 << 20), vol_uuid: [5; 16], nx_uuid: [6; 16], volname: "v".into(), case_sensitive: false, role: 0, preboot: None, gpt: false, time: Some(0) };
        let (a, b) = (dir.join("a"), dir.join("b"));
        std::fs::write(&a, vec![0x11u8; 96 << 20]).unwrap();
        std::fs::write(&b, vec![0x22u8; 96 << 20]).unwrap();
        let start = tw::place_start(96 << 20).unwrap();
        // long.txt and the empty file are not wanted: they stay in the store
        let place = Place::new(&b, start, 90 << 20, Box::new(|p, _, _| p != "long.txt")).unwrap();
        let put = |name: &str, d: &[u8]| -> Option<u64> {
            let at: u64 = place.begin(name, d.len() as u64, &d[..d.len().min(4096)])?.rsplit_once('@').unwrap().1.parse().unwrap();
            for c in d.chunks(70_001) {
                place.write(c).unwrap();
            }
            place.end();
            Some(at)
        };
        let (fat_at, edge_at, cache_at) = (put("fat", &fat).unwrap(), put("edge", &edge).unwrap(), put("cache", &cache).unwrap());
        put("replaced by another file", &noise(3 << 20, 20)).unwrap();
        let at: Vec<Option<u64>> = whole.iter().map(|(n, d)| put(n, d)).collect();
        assert!(place.begin("no room", 80 << 20, b"x").is_none());
        place.finish(&dir.join("placed.json")).unwrap();
        let placed = Placed::load(&dir.join("placed.json")).unwrap();
        assert!(placed.intact(4).unwrap() && !placed.samples.is_empty());
        let before = std::fs::read(&b).unwrap();

        // the same tree over host files, and over the placed contents
        let make = |on: bool| -> Tree {
            let mut t = Tree::default();
            t.inodes.push(Ino::new(Kind::Dir));
            let mut add = |name: &str, size: usize, data: Data| {
                let mut n = Ino::new(Kind::File);
                (n.size, n.data, n.mtime) = (size as u64, data, size as u64);
                t.inodes.push(n);
                t.ents.push(Ent { parent: 0, name: name.into(), ino: t.inodes.len() - 1 });
            };
            let src = |name: &str, d: &[u8], at: Option<u64>| -> (PathBuf, u64) {
                if let (true, Some(at)) = (on, at) {
                    return (b.clone(), at);
                }
                let p = dir.join(format!("src-{name}"));
                std::fs::write(&p, d).unwrap();
                (p, 0)
            };
            let (p, at0) = src("fat", &fat, Some(fat_at));
            add("x86", 20_000, Data::Slice(p.clone(), at0 + 8192));
            add("x86-again", 20_000, Data::Slice(p.clone(), at0 + 8192));
            add("unaligned", 1000, Data::Slice(p, at0 + 9000));
            let (p, at0) = src("edge", &edge, Some(edge_at));
            add("edge", 4096 + 15 * 4096 + 50, Data::Slice(p, at0));
            let (base, base_off) = src("cache", &cache, Some(cache_at));
            let len = cache.len() as u64 + 70_000;
            let edits = vec![(48, vec![1; 8]), (8190, vec![2; 5]), (350_000, vec![3; 2]), (cache.len() as u64 - 9000, noise(79_000, 30))];
            add("patched", len as usize, Data::Patched(Arc::new(Patched { base, base_off, base_len: cache.len() as u64, len, edits })));
            for ((n, d), at) in whole.iter().zip(&at) {
                let (p, off) = src(n, d, *at);
                add(n, d.len(), Data::Slice(p, off));
            }
            t
        };
        let (ra, _, sa) = tw::write_in_place_compressing(&make(false), &a, &o, 0, 3).unwrap();
        let (rb, ip, sb) = tw::write_in_place_placed(&make(true), &b, &o, 0, 3, &placed).unwrap();
        assert_eq!((sa.files, sa.kept, sa.plain, sa.plain_blocks, sa.blocks_after), (sb.files, sb.kept, sb.plain, sb.plain_blocks, sb.blocks_after));
        assert_eq!((ra.files, ra.data_bytes, ra.sparse_bytes), (rb.files, rb.data_bytes, rb.sparse_bytes));
        assert!(sa.files > 0 && sa.kept > 0 && sa.plain > 0 && ra.sparse_bytes > 0);
        assert!(ip.placed_bytes > 5 << 20 && ip.placed_free > 3 << 20, "{ip:?}");
        let (la, lb) = (listing(&a), listing(&b));
        assert_eq!(la.len(), whole.len() + 5);
        for (x, y) in la.iter().zip(&lb) {
            assert_eq!(x, y);
        }
        // the placed bytes are as they were, so a later step can run again over them
        let after = std::fs::read(&b).unwrap();
        assert!(before[placed.start as usize..placed.end as usize] == after[placed.start as usize..placed.end as usize]);
        // an independent check of the structures, the free space map above all
        // ($APFSCK, else on PATH; required on Linux CI)
        let tool = std::env::var("APFSCK").unwrap_or_else(|_| "apfsck".into());
        if std::process::Command::new(&tool).arg("--help").output().is_ok() {
            for img in [&a, &b] {
                let r = std::process::Command::new(&tool).arg("-cw").arg(img).output().unwrap();
                assert!(r.status.success(), "{}: {}{}", img.display(), String::from_utf8_lossy(&r.stdout), String::from_utf8_lossy(&r.stderr));
            }
        } else {
            assert!(!(cfg!(target_os = "linux") && std::env::var("CI").is_ok_and(|v| v == "true")), "CI: apfsck not found (set APFSCK)");
        }
        // another container than the one the contents were placed for, and lost contents, are refused
        assert!(tw::write_in_place_placed(&make(true), &a, &o, 0, 3, &placed).is_err());
        std::fs::write(&b, vec![0u8; 96 << 20]).unwrap();
        assert!(!placed.intact(4).unwrap());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
