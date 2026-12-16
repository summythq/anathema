//! decmpfs compression of a volume's files before it is written, the way macOS 27.3 compresses files itself (what
//! `ditto --hfsCompression` writes on a 27.3 guest): type 8, LZVN in 64 KiB chunks in the resource fork, whose start
//! is a little-endian table of nblocks+1 chunk offsets (no classic resource-fork header or map). A chunk LZVN does
//! not make smaller is stored as 0x06 and its bytes. The 27.3 kernel refused the zlib forms (type 3 inline, type 4
//! classic fork) this writer made before: init failed to exec a type-4 launchd. Files too small to save a block in a
//! fork stay plain (macOS has no inline LZVN either). AppleFSCompressionTypeZlib, which decodes LZVN too, is in the
//! kernel collection. The compressed resource forks go to one spill file first, so the container can be sized from the
//! real compressed size; the writer copies them into the volume in inode order (the volume does not depend on the
//! order the threads finished in).
//!
//! Left uncompressed: the dyld shared caches (mapped by the kernel's shared region code, 1 GB each), the folders
//! the boot path reads raw (Kernels, KernelCollections, usr/standalone), files larger than MAX_SIZE, and every file
//! that compression would not make at least one 4 KiB block smaller.

use crate::apfs_tree_write::{Compressed, Data, Ino, Kind, Tree};
use anyhow::{bail, Context, Result};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

const CHUNK: usize = 64 << 10;
pub const MAX_SIZE: u64 = 128 << 20;
const BS: u64 = 4096;

#[derive(Debug, Default, Clone, Copy)]
pub struct Stats {
    pub files: u64,
    pub forks: u64,
    /// eligible, but not one block smaller compressed
    pub kept: u64,
    /// 4 KiB blocks the compressed files took before and after
    pub blocks_before: u64,
    pub blocks_after: u64,
}

/// Paths a volume reads before or outside decmpfs, or maps whole: never compressed.
pub fn excluded(path: &str) -> bool {
    const PREFIXES: [&str; 6] = [
        "System/Library/dyld/",
        "System/DriverKit/System/Library/dyld/",
        "System/Library/Kernels/",
        "System/Library/KernelCollections/",
        "System/Library/PrelinkedKernels/",
        "usr/standalone/",
    ];
    PREFIXES.iter().any(|p| path.starts_with(p))
}

fn read_all(ino: &Ino) -> Result<Vec<u8>> {
    Ok(match &ino.data {
        Data::Path(p) => std::fs::read(p).with_context(|| format!("reading {}", p.display()))?,
        Data::Slice(p, off) => {
            let mut f = std::fs::File::open(p).with_context(|| format!("opening {}", p.display()))?;
            f.seek(SeekFrom::Start(*off))?;
            let mut v = vec![0u8; ino.size as usize];
            f.read_exact(&mut v)?;
            v
        }
        Data::Bytes(b) => b.clone(),
        Data::None => bail!("file without data"),
    })
}

/// One chunk as type 8 stores it: an LZVN stream (Apple's encoder, end marker included), or 0x06 and the bytes as
/// they are when that is not shorter.
fn chunk(data: &[u8]) -> Result<Vec<u8>> {
    if let Some(z) = crate::lzvn_enc::encode(data, data.len()) {
        if z.len() < data.len() {
            return Ok(z);
        }
    }
    let mut raw = Vec::with_capacity(data.len() + 1);
    raw.push(0x06);
    raw.extend_from_slice(data);
    Ok(raw)
}

fn header(kind: u32, size: u64) -> Vec<u8> {
    let mut h = b"fpmc".to_vec();
    h.extend_from_slice(&kind.to_le_bytes());
    h.extend_from_slice(&size.to_le_bytes());
    h
}

/// A type 8 resource fork: nblocks+1 little-endian offsets (the first is the table's size, the last the fork's
/// size), then the chunks.
fn resource_fork(chunks: &[Vec<u8>]) -> Vec<u8> {
    let table = 4 * (chunks.len() + 1);
    let mut r = Vec::with_capacity(table + chunks.iter().map(Vec::len).sum::<usize>());
    let mut off = table;
    r.extend_from_slice(&(off as u32).to_le_bytes());
    for c in chunks {
        off += c.len();
        r.extend_from_slice(&(off as u32).to_le_bytes());
    }
    for c in chunks {
        r.extend_from_slice(c);
    }
    r
}

enum Out {
    Keep,
    Fork(Vec<u8>, u64, u64),
}

/// What compression makes of one file's bytes: a resource fork (written to `spill`), or nothing.
fn one(data: &[u8], spill: &Mutex<std::fs::File>) -> Result<Out> {
    let size = data.len() as u64;
    let before = size.div_ceil(BS);
    let chunks: Vec<Vec<u8>> = data.chunks(CHUNK).map(chunk).collect::<Result<_>>()?;
    let fork = resource_fork(&chunks);
    if (fork.len() as u64).div_ceil(BS) >= before {
        return Ok(Out::Keep);
    }
    let mut f = spill.lock().unwrap();
    let off = f.seek(SeekFrom::End(0))?;
    f.write_all(&fork)?;
    Ok(Out::Fork(header(8, size), off, fork.len() as u64))
}

/// The first path of every inode (for the exclusion list).
fn first_paths(t: &Tree) -> Vec<Option<String>> {
    let mut dir: Vec<Option<String>> = vec![None; t.inodes.len()];
    dir[0] = Some(String::new());
    let mut out: Vec<Option<String>> = vec![None; t.inodes.len()];
    for e in &t.ents {
        let Some(parent) = dir[e.parent].clone() else { continue };
        let p = if parent.is_empty() { e.name.clone() } else { format!("{parent}/{}", e.name) };
        if matches!(t.inodes[e.ino].kind, Kind::Dir) {
            dir[e.ino] = Some(p.clone());
        }
        if out[e.ino].is_none() {
            out[e.ino] = Some(p);
        }
    }
    out
}

/// Compresses every eligible file of `t` in place (see the module comment), `threads` at a time; compressed
/// resource forks go to `spill`, which must stay until the volume is written.
pub fn compress(t: &mut Tree, spill: &Path, threads: usize) -> Result<Stats> {
    let paths = first_paths(t);
    let todo: Vec<usize> = (0..t.inodes.len())
        .filter(|&i| {
            let ino = &t.inodes[i];
            matches!(ino.kind, Kind::File)
                && ino.size > 0
                && ino.size <= MAX_SIZE
                && ino.compressed.is_none()
                && !ino.xattrs.iter().any(|(n, _)| n == "com.apple.decmpfs" || n == "com.apple.ResourceFork")
                && paths[i].as_deref().is_some_and(|p| !excluded(p))
        })
        .collect();
    let f = std::fs::OpenOptions::new().read(true).write(true).create(true).truncate(true).open(spill).with_context(|| format!("creating {}", spill.display()))?;
    let spill_file = Mutex::new(f);
    let results: Mutex<Vec<(usize, Out)>> = Mutex::new(Vec::with_capacity(todo.len()));
    let next = AtomicUsize::new(0);
    let failed: Mutex<Option<anyhow::Error>> = Mutex::new(None);
    let tree: &Tree = t;
    std::thread::scope(|s| {
        for _ in 0..threads.max(1) {
            s.spawn(|| loop {
                let k = next.fetch_add(1, Ordering::Relaxed);
                let Some(&i) = todo.get(k) else { break };
                let r = read_all(&tree.inodes[i]).and_then(|d| one(&d, &spill_file)).with_context(|| format!("compressing {}", paths[i].as_deref().unwrap_or("?")));
                match r {
                    Ok(o) => results.lock().unwrap().push((i, o)),
                    Err(e) => {
                        failed.lock().unwrap().get_or_insert(e);
                        break;
                    }
                }
            });
        }
    });
    if let Some(e) = failed.into_inner().unwrap() {
        return Err(e);
    }
    spill_file.into_inner().unwrap().sync_all()?;
    let mut st = Stats::default();
    for (i, o) in results.into_inner().unwrap() {
        let ino = &mut t.inodes[i];
        let before = ino.size.div_ceil(BS);
        let (x, rsrc, after) = match o {
            Out::Keep => {
                st.kept += 1;
                continue;
            }
            Out::Fork(h, off, len) => {
                st.forks += 1;
                (h, Some((Data::Slice(spill.to_path_buf(), off), len)), len.div_ceil(BS))
            }
        };
        st.files += 1;
        st.blocks_before += before;
        st.blocks_after += after;
        ino.compressed = Some(Compressed { size: ino.size, rsrc });
        ino.xattrs.push(("com.apple.decmpfs".into(), x));
        ino.xattrs.sort_by(|a, b| a.0.cmp(&b.0));
        ino.data = Data::None;
        ino.size = 0;
    }
    Ok(st)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::apfs_tree_write::{Ent, Opts};

    fn tmp(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("anathema-compress-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// Every kind of file reads back byte for byte through the APFS reader: type 8 forks (one and many chunks,
    /// incompressible chunks inside), kept (too small to save a block, or incompressible), excluded paths, hard
    /// links, xattrs kept.
    #[test]
    fn compressed_files_read_back() {
        let d = tmp("rb");
        let mut rng = 0x1234_5678u64;
        let mut noise = |n: usize| -> Vec<u8> {
            (0..n)
                .map(|_| {
                    rng ^= rng << 13;
                    rng ^= rng >> 7;
                    rng ^= rng << 17;
                    rng as u8
                })
                .collect()
        };
        let text = |n: usize| -> Vec<u8> { b"the quick brown fox jumps over the lazy dog. ".iter().cycle().take(n).copied().collect() };
        let mut mixed = text(200_000);
        mixed.extend(noise(70_000));
        mixed.extend(text(9));
        let files: Vec<(&str, Vec<u8>)> = vec![
            ("small.txt", text(100)),
            ("page.txt", text(4096)),
            ("big.txt", text(1_000_000)),
            ("mixed.bin", mixed),
            ("noise.bin", noise(50_000)),
            ("one", b"x".to_vec()),
            ("dyld_shared_cache_x86_64", text(300_000)),
        ];
        let mut t = Tree::default();
        let mut root = Ino::new(Kind::Dir);
        root.perm = 0o755;
        t.inodes.push(root);
        let mut sys = Ino::new(Kind::Dir);
        sys.perm = 0o755;
        t.inodes.push(sys);
        t.ents.push(Ent { parent: 0, name: "System".into(), ino: 1 });
        let mut lib = Ino::new(Kind::Dir);
        lib.perm = 0o755;
        t.inodes.push(lib);
        t.ents.push(Ent { parent: 1, name: "Library".into(), ino: 2 });
        let mut dyld = Ino::new(Kind::Dir);
        dyld.perm = 0o755;
        t.inodes.push(dyld);
        t.ents.push(Ent { parent: 2, name: "dyld".into(), ino: 3 });
        for (name, data) in &files {
            let mut f = Ino::new(Kind::File);
            f.perm = 0o644;
            f.size = data.len() as u64;
            f.data = Data::Bytes(data.clone());
            if *name == "big.txt" {
                f.xattrs.push(("com.apple.rootless".into(), b"keep".to_vec()));
            }
            t.inodes.push(f);
            let parent = if name.starts_with("dyld_") { 3 } else { 0 };
            t.ents.push(Ent { parent, name: name.to_string(), ino: t.inodes.len() - 1 });
        }
        // a hard link to big.txt
        let big = t.ents.iter().find(|e| e.name == "big.txt").unwrap().ino;
        t.ents.push(Ent { parent: 0, name: "big-link".into(), ino: big });
        let st = compress(&mut t, &d.join("spill"), 3).unwrap();
        assert_eq!((st.forks, st.kept), (2, 4), "{st:?}");
        assert!(st.blocks_after < st.blocks_before);
        let img = d.join("v.img");
        let o = Opts { size: None, vol_uuid: [1; 16], nx_uuid: [2; 16], volname: "T".into(), case_sensitive: false, role: 0, gpt: false, time: Some(1), preboot: None };
        crate::apfs_tree_write::write(&t, &img, &o).unwrap();
        let c = crate::apfs::open_image(&img).unwrap();
        let v = c.open_volume(0).unwrap();
        for (name, data) in &files {
            let p = if name.starts_with("dyld_") { format!("/System/Library/dyld/{name}") } else { format!("/{name}") };
            let i = v.lookup(&p, false).unwrap();
            assert_eq!(&v.read_file(&i).unwrap(), data, "{name}");
            assert_eq!(i.logical_size(), data.len() as u64, "{name}");
            let compressed = i.bsd_flags & 0x20 != 0;
            let want = matches!(*name, "big.txt" | "mixed.bin");
            assert_eq!(compressed, want, "{name}");
        }
        let big_i = v.lookup("/big.txt", false).unwrap();
        let h = v.xattr(big_i.id, "com.apple.decmpfs").unwrap().unwrap();
        assert_eq!(h.len(), 16, "type 8 keeps nothing inline");
        assert_eq!(&h[..4], b"fpmc");
        assert_eq!(u32::from_le_bytes(h[4..8].try_into().unwrap()), 8);
        assert_eq!(u64::from_le_bytes(h[8..16].try_into().unwrap()), 1_000_000);
        let link = v.lookup("/big-link", false).unwrap();
        assert_eq!(v.read_file(&link).unwrap(), files[2].1);
        assert_eq!(v.xattr(link.id, "com.apple.rootless").unwrap().as_deref(), Some(&b"keep"[..]));
        // apfsck, where it is installed (CI builds it with tools/apfsck/type8.patch, which teaches it type 8): the
        // compressed tree and the same tree written without compression must both be clean, and damage behind the
        // first compressed file must still be found.
        if let Some(apfsck) = apfsck_tool() {
            let run = |img: &std::path::Path| {
                let o = std::process::Command::new(&apfsck).arg(img).output().unwrap();
                (o.status.success(), String::from_utf8_lossy(&o.stdout).to_string() + &String::from_utf8_lossy(&o.stderr))
            };
            let (ok, out) = run(&img);
            assert!(ok, "apfsck on the compressed image (is it built with tools/apfsck/type8.patch?): {out}");
            for (what, report, damage) in [
                // noise.bin is plain and comes after both compressed files; apfsck checks its stream after every inode
                ("the size of a later plain file's extents", "Data stream", damage_alloced_size as fn(&mut [u8])),
                // mixed.bin's fork is the second compressed one: its offset table is file data, with no checksum
                ("the second compressed file's chunk offsets", "compressed file", damage_second_fork),
            ] {
                let mut bytes = std::fs::read(&img).unwrap();
                damage(&mut bytes);
                let bad = d.join("bad.img");
                std::fs::write(&bad, bytes).unwrap();
                let (ok, out) = run(&bad);
                assert!(!ok && out.contains(report), "apfsck missed {what}: {out}");
            }
            let plain = d.join("plain.img");
            let mut t2 = Tree::default();
            t2.inodes = t.inodes.iter().map(|i| { let mut i = i.clone(); if i.compressed.is_some() { i.compressed = None; i.xattrs.retain(|(n, _)| n != "com.apple.decmpfs"); } i }).collect();
            t2.ents = t.ents.clone();
            for (name, data) in &files {
                let parent = if name.starts_with("dyld_") { 3 } else { 0 };
                let e = t2.ents.iter().find(|e| e.parent == parent && e.name == *name).unwrap().ino;
                t2.inodes[e].size = data.len() as u64;
                t2.inodes[e].data = Data::Bytes(data.clone());
            }
            crate::apfs_tree_write::write(&t2, &plain, &o).unwrap();
            let (ok, out) = run(&plain);
            assert!(ok, "apfsck on the same tree uncompressed: {out}");
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    /// noise.bin's inode says its 50000 bytes occupy one block more than they do (the metadata block is resealed, so
    /// only a check of the value itself can see it).
    fn damage_alloced_size(img: &mut [u8]) {
        let mut want = 50_000u64.to_le_bytes().to_vec();
        want.extend_from_slice(&53_248u64.to_le_bytes());
        let at = img.windows(16).position(|w| w == want).expect("noise.bin's stream sizes");
        img[at + 8..at + 16].copy_from_slice(&57_344u64.to_le_bytes());
        let block = &mut img[at / 4096 * 4096..][..4096];
        let sum = crate::apfs_tree_write::fletcher64(block);
        block[..8].copy_from_slice(&sum.to_le_bytes());
    }

    /// The second chunk offset of mixed.bin's resource fork (five chunks, so its table starts with 24) points far
    /// outside the fork.
    fn damage_second_fork(img: &mut [u8]) {
        let at = (0..img.len()).step_by(4096).find(|&at| img[at..at + 4] == 24u32.to_le_bytes() && img[at + 4..at + 8] != [0; 4]).expect("mixed.bin's fork");
        img[at + 4..at + 8].copy_from_slice(&0x00ff_ffffu32.to_le_bytes());
    }

    /// apfsck from apfsprogs: $APFSCK, else `apfsck` on PATH; required on Linux CI.
    fn apfsck_tool() -> Option<String> {
        let t = std::env::var("APFSCK").unwrap_or_else(|_| "apfsck".into());
        let found = std::process::Command::new(&t).arg("--help").output().ok().map(|_| t);
        let required = cfg!(target_os = "linux") && std::env::var("CI").is_ok_and(|v| v == "true");
        assert!(found.is_some() || !required, "CI: apfsck not found (set APFSCK)");
        found
    }
}
