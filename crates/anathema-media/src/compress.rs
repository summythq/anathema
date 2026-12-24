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
//! Only the kinds of files [`compressible`] allows are compressed: text the system reads and never maps (property
//! lists, strings, JSON, XML, HTML, scripts, man pages, ...) and arm64-only Mach-O files. Everything else is left
//! plain, above all the x86_64 programs and libraries ([`runs_here`]) and the data files frameworks map. Also left
//! plain: the dyld shared caches (mapped by the kernel's shared region code, 1 GB each), the folders the boot path
//! reads raw (Kernels, KernelCollections, usr/standalone), files larger than MAX_SIZE, and every file that compression
//! would not make at least one 4 KiB block smaller.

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
    /// files left plain because [`compressible`] does not allow them, and their 4 KiB blocks
    pub plain: u64,
    pub plain_blocks: u64,
}

/// Whether `head` (a file's first bytes) starts an x86_64 Mach-O, thin or fat: a program, library or plug-in this PC
/// can run, which the kernel or dyld maps into memory. Such files are never compressed.
///
/// Why only an allowlist is compressed ([`compressible`]): on the 27.3 x86_64 kernel, a page of a decmpfs-compressed file that came in through a page fault becomes
/// dirty for good when the same range is later read with read(), as tar, cp, codesign, ReportCrash and spindump do
/// with the programs that are running. Its contents are right, but nothing can clean it: APFS's pageout of a
/// compressed file always fails with EINVAL, because the data fork is empty and every offset is past its end
/// (`apfs_vnop_pageout: ... cluster_pageout ... returned 22 ... filesize 0`). The kernel retries those pages
/// whenever it needs memory, about 150 times a second, and the desktop freezes (hub #1256). msync and
/// MS_INVALIDATE do not drop them either. A plain file's dirty page is written back like any other. Programs and
/// libraries are mapped by definition; frameworks map data files of many kinds (asset catalogs, fonts, ICU data,
/// model weights, `.gaze` lists: hub #1323), too many to list, so the writer names what is safe instead.
pub fn runs_here(head: &[u8]) -> bool {
    const X86_64: u32 = 0x0100_0007;
    let be = |o: usize| head.get(o..o + 4).map(|b| u32::from_be_bytes(b.try_into().unwrap()));
    let le = |o: usize| head.get(o..o + 4).map(|b| u32::from_le_bytes(b.try_into().unwrap()));
    match be(0) {
        // MH_MAGIC_64 / MH_MAGIC as stored on a little-endian machine
        Some(0xcffa_edfe) | Some(0xcefa_edfe) => le(4) == Some(X86_64),
        // FAT_MAGIC (20-byte entries) / FAT_MAGIC_64 (32-byte entries), big-endian
        Some(m @ (0xcafe_babe | 0xcafe_babf)) => {
            let step = if m == 0xcafe_babe { 20 } else { 32 };
            let n = be(4).unwrap_or(0) as usize;
            // Java class files share FAT_MAGIC; their version field makes n large
            n <= 32 && (0..n).any(|i| be(8 + i * step) == Some(X86_64))
        }
        _ => false,
    }
}

fn is_macho(head: &[u8]) -> bool {
    let be = |o: usize| head.get(o..o + 4).map(|b| u32::from_be_bytes(b.try_into().unwrap()));
    match be(0) {
        Some(0xcffa_edfe) | Some(0xcefa_edfe) => true,
        // a Java class file shares FAT_MAGIC; its version field makes the slice count large
        Some(0xcafe_babe) | Some(0xcafe_babf) => be(4).is_some_and(|n| n <= 32),
        _ => false,
    }
}

/// Whether a file may be compressed (see [`runs_here`] for why this is an allowlist). Allowed: text formats that
/// programs parse after reading them and do not map (property lists, strings tables, JSON, XML, HTML, CSS,
/// JavaScript, RTF, source and headers, scripts by extension or by a `#!` line, and everything under `share/man`),
/// and Mach-O files without an x86_64 slice, which never run on this system. Picked from the 27.3 tree: these kinds
/// save about 1 GB of container; compressing the kinds left out would save about 2.7 GB more, but any of them may be
/// mapped. Left out on purpose: `.loctable` and `.mdplist` (seen mapped), `.nib`, images, Metal libraries, models.
/// `head` is the file's first bytes.
pub fn compressible(path: &str, head: &[u8]) -> bool {
    if is_macho(head) {
        return !runs_here(head);
    }
    const EXT: [&str; 44] = [
        "plist", "strings", "stringsdict", "json", "xml", "html", "htm", "xhtml", "css", "js", "txt", "rtf", "md", "svg", "csv",
        "tsv", "yaml", "yml", "ini", "conf", "cfg", "sh", "py", "pl", "pm", "pod", "rb", "tcl", "vim", "lua", "h", "hpp", "c",
        "m", "mm", "swift", "utf8", "sdef", "dtd", "xsl", "xslt", "xsd", "entitlements", "applescript",
    ];
    let name = path.rsplit('/').next().unwrap_or(path);
    // libc maps the locale tables (usr/share/locale/*/LC_COLLATE and friends): no extension, 81 KB, seen in the v6.4
    // gate (hub #1339). Plain whatever their name looks like.
    if name.starts_with("LC_") {
        return false;
    }
    let by_ext = name.rsplit_once('.').is_some_and(|(stem, ext)| !stem.is_empty() && EXT.iter().any(|e| ext.eq_ignore_ascii_case(e)));
    by_ext || head.starts_with(b"#!") || path.starts_with("usr/share/man/") || path.contains("/share/man/")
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
    read_data(&ino.data, ino.size)
}

/// A file's bytes from where its `Data` says they are.
pub fn read_data(data: &Data, size: u64) -> Result<Vec<u8>> {
    Ok(match data {
        Data::Path(p) => std::fs::read(p).with_context(|| format!("reading {}", p.display()))?,
        Data::Slice(p, off) => {
            let mut f = std::fs::File::open(p).with_context(|| format!("opening {}", p.display()))?;
            f.seek(SeekFrom::Start(*off))?;
            let mut v = vec![0u8; size as usize];
            f.read_exact(&mut v)?;
            v
        }
        Data::Bytes(b) => b.clone(),
        Data::Patched(p) => {
            let mut v = Vec::with_capacity(p.len as usize);
            p.reader()?.read_to_end(&mut v)?;
            v
        }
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
    Plain,
    Fork(Vec<u8>, u64, u64),
}

/// What compression makes of one file, for a writer that compresses as it writes: the file stays as it is (with its
/// bytes, already read; `Plain` when [`compressible`] does not allow it, `Keep` when compressing would not save a
/// block), or becomes a decmpfs header and a resource fork.
pub enum Outcome {
    Plain(Vec<u8>),
    Keep(Vec<u8>),
    Fork { header: Vec<u8>, fork: Vec<u8> },
}

/// The one decision both writers make for an eligible file at `path` with these bytes (`compress` with a spill file,
/// and the in-place writer that compresses as it writes): the allowlist first, then whether LZVN saves a block.
pub fn compress_bytes(path: &str, data: Vec<u8>) -> Result<Outcome> {
    if !compressible(path, &data) {
        return Ok(Outcome::Plain(data));
    }
    let before = (data.len() as u64).div_ceil(BS);
    let chunks: Vec<Vec<u8>> = data.chunks(CHUNK).map(chunk).collect::<Result<_>>()?;
    let fork = resource_fork(&chunks);
    if (fork.len() as u64).div_ceil(BS) >= before {
        return Ok(Outcome::Keep(data));
    }
    Ok(Outcome::Fork { header: header(8, data.len() as u64), fork })
}

/// The inodes [`compress`] considers, with their first paths (what [`compressible`] decides by); None for the rest,
/// which are written as they are.
pub fn eligible(t: &Tree) -> Vec<Option<String>> {
    let paths = first_paths(t);
    (0..t.inodes.len())
        .map(|i| {
            let ino = &t.inodes[i];
            let ok = matches!(ino.kind, Kind::File)
                && ino.size > 0
                && ino.size <= MAX_SIZE
                && ino.compressed.is_none()
                && !ino.xattrs.iter().any(|(n, _)| n == "com.apple.decmpfs" || n == "com.apple.ResourceFork")
                && paths[i].as_deref().is_some_and(|p| !excluded(p));
            if ok { paths[i].clone() } else { None }
        })
        .collect()
}

/// Turns `ino` into the compressed file `header` and a resource fork of `len` bytes at `rsrc` describe, and counts it.
pub fn apply(ino: &mut Ino, header: Vec<u8>, rsrc: Data, len: u64, st: &mut Stats) {
    st.forks += 1;
    st.files += 1;
    st.blocks_before += ino.size.div_ceil(BS);
    st.blocks_after += len.div_ceil(BS);
    ino.compressed = Some(Compressed { size: ino.size, rsrc: Some((rsrc, len)) });
    ino.xattrs.push(("com.apple.decmpfs".into(), header));
    ino.xattrs.sort_by(|a, b| a.0.cmp(&b.0));
    ino.data = Data::None;
    ino.size = 0;
}

/// What compression makes of one file's bytes: a resource fork (written to `spill`), or nothing.
fn one(path: &str, data: &[u8], spill: &Mutex<std::fs::File>) -> Result<Out> {
    Ok(match compress_bytes(path, data.to_vec())? {
        Outcome::Plain(_) => Out::Plain,
        Outcome::Keep(_) => Out::Keep,
        Outcome::Fork { header, fork } => {
            let mut f = spill.lock().unwrap();
            let off = f.seek(SeekFrom::End(0))?;
            f.write_all(&fork)?;
            Out::Fork(header, off, fork.len() as u64)
        }
    })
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
    let elig = eligible(t);
    let todo: Vec<usize> = (0..t.inodes.len()).filter(|&i| elig[i].is_some()).collect();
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
                if k % 512 == 0 {
                    crate::progress::report("apfs/compress", k as u64, todo.len() as u64, "files");
                }
                let r = read_all(&tree.inodes[i]).and_then(|d| one(paths[i].as_deref().unwrap_or(""), &d, &spill_file)).with_context(|| format!("compressing {}", paths[i].as_deref().unwrap_or("?")));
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
        match o {
            Out::Keep => st.kept += 1,
            Out::Plain => {
                st.plain += 1;
                st.plain_blocks += t.inodes[i].size.div_ceil(BS);
            }
            Out::Fork(h, off, len) => apply(&mut t.inodes[i], h, Data::Slice(spill.to_path_buf(), off), len, &mut st),
        }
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
        // Mach-O headers in front of compressible bytes: thin x86_64, fat with an x86_64 slice, thin arm64
        let macho = |head: &[u8]| -> Vec<u8> { head.iter().copied().chain(text(200_000)).collect() };
        let fat: Vec<u8> = [&[0xca, 0xfe, 0xba, 0xbe, 0, 0, 0, 2][..], &[1, 0, 0, 7], &[0; 16], &[1, 0, 0, 12], &[0; 16]].concat();
        let files: Vec<(&str, Vec<u8>)> = vec![
            ("small.txt", text(100)),
            ("page.txt", text(4096)),
            ("big.txt", text(1_000_000)),
            ("mixed.txt", mixed),
            ("noise.raw", noise(50_000)),
            ("one", b"x".to_vec()),
            ("dyld_shared_cache_x86_64", text(300_000)),
            ("prog_x86", macho(&[0xcf, 0xfa, 0xed, 0xfe, 7, 0, 0, 1, 3, 0, 0, 0, 2, 0, 0, 0])),
            ("prog_fat", macho(&fat)),
            ("prog_arm64", macho(&[0xcf, 0xfa, 0xed, 0xfe, 12, 0, 0, 1, 2, 0, 0, 0x80, 2, 0, 0, 0])),
            ("Assets.car", text(200_000)),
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
        assert_eq!((st.forks, st.kept, st.plain), (3, 2, 5), "{st:?}");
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
            let want = matches!(*name, "big.txt" | "mixed.txt" | "prog_arm64");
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
                // noise.raw is plain and comes after both compressed files; apfsck checks its stream after every inode
                ("the size of a later plain file's extents", "Data stream", damage_alloced_size as fn(&mut [u8])),
                // mixed.txt's fork is the second compressed one: its offset table is file data, with no checksum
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

    #[test]
    fn x86_64_programs_are_recognised() {
        let thin = |cpu: u32| -> Vec<u8> { [&[0xcf, 0xfa, 0xed, 0xfe][..], &cpu.to_le_bytes(), &[0; 8]].concat() };
        assert!(runs_here(&thin(0x0100_0007)));
        assert!(!runs_here(&thin(0x0100_000c)), "arm64");
        // 32-bit i386 is not x86_64
        assert!(!runs_here(&[&[0xce, 0xfa, 0xed, 0xfe][..], &7u32.to_le_bytes()].concat()));
        let fat = |magic: u32, step: usize, cpus: &[u32]| -> Vec<u8> {
            let mut v = magic.to_be_bytes().to_vec();
            v.extend((cpus.len() as u32).to_be_bytes());
            for c in cpus {
                v.extend(c.to_be_bytes());
                v.extend(vec![0; step - 4]);
            }
            v
        };
        assert!(runs_here(&fat(0xcafe_babe, 20, &[0x0100_000c, 0x0100_0007])));
        assert!(runs_here(&fat(0xcafe_babf, 32, &[0x0100_000c, 0x0100_0007])));
        assert!(!runs_here(&fat(0xcafe_babe, 20, &[0x0100_000c])), "arm64 only");
        // a Java class file: CAFEBABE, minor 0, major 65
        assert!(!runs_here(&[0xca, 0xfe, 0xba, 0xbe, 0, 0, 0, 65, 0, 0, 0, 7]));
        assert!(!runs_here(b"#!/bin/sh\n"));
        assert!(!runs_here(&[0xcf, 0xfa]), "too short");
    }

    #[test]
    fn only_the_allowlist_is_compressed() {
        let x86: &[u8] = &[0xcf, 0xfa, 0xed, 0xfe, 7, 0, 0, 1, 2, 0, 0, 0];
        let arm64: &[u8] = &[0xcf, 0xfa, 0xed, 0xfe, 12, 0, 0, 1, 2, 0, 0, 0];
        let java: &[u8] = &[0xca, 0xfe, 0xba, 0xbe, 0, 0, 0, 65];
        for (p, head) in [
            ("System/Library/CoreServices/SystemVersion.plist", &b"<?xml"[..]),
            ("System/Library/Frameworks/AppKit.framework/Resources/en.lproj/Localizable.strings", b"\xff\xfe"),
            ("usr/share/man/man1/ls.1", b".Dd"),
            ("usr/share/doc/a/index.HTML", b"<html"),
            ("usr/libexec/some-script", b"#!/bin/sh\n"),
            ("System/Library/PrivateFrameworks/A.framework/Versions/A/A", arm64),
        ] {
            assert!(compressible(p, head), "{p}");
        }
        for (p, head) in [
            ("System/Library/CoreServices/Finder.app/Contents/MacOS/Finder", x86),
            ("System/Library/CoreServices/SystemAppearance.bundle/Contents/Resources/Aqua.car", &b"BOMStore"[..]),
            ("System/Library/PrivateFrameworks/SensitiveContentAnalysisML.framework/Versions/A/Resources/gaze/misc/persons/persons.gaze", &[1, 0, 0, 0]),
            ("System/Library/PrivateFrameworks/X.framework/Resources/en.lproj/X.loctable", b"bplist00"),
            ("m/model.espresso.weights", &[0; 4]),
            ("usr/share/icu/icudt78l.dat", &[0; 4]),
            ("a/x.unknownkind", b"text"),
            ("a/noextension", b"text"),
            // mapped by libc's setlocale (hub #1339)
            ("usr/share/locale/en_US.UTF-8/LC_COLLATE", b"1.1A\x00"),
            ("usr/share/locale/de_DE.UTF-8/LC_CTYPE", b"RuneMag"),
            ("usr/share/locale/x/LC_TIME.txt", b"text"),
            ("a/.plist", b"<?xml"),
            ("a/Main.class", java),
        ] {
            assert!(!compressible(p, head), "{p}");
        }
    }

    /// noise.raw's inode says its 50000 bytes occupy one block more than they do (the metadata block is resealed, so
    /// only a check of the value itself can see it).
    fn damage_alloced_size(img: &mut [u8]) {
        let mut want = 50_000u64.to_le_bytes().to_vec();
        want.extend_from_slice(&53_248u64.to_le_bytes());
        let at = img.windows(16).position(|w| w == want).expect("noise.raw's stream sizes");
        img[at + 8..at + 16].copy_from_slice(&57_344u64.to_le_bytes());
        let block = &mut img[at / 4096 * 4096..][..4096];
        let sum = crate::apfs_tree_write::fletcher64(block);
        block[..8].copy_from_slice(&sum.to_le_bytes());
    }

    /// The second chunk offset of mixed.txt's resource fork (five chunks, so its table starts with 24) points far
    /// outside the fork.
    fn damage_second_fork(img: &mut [u8]) {
        let at = (0..img.len()).step_by(4096).find(|&at| img[at..at + 4] == 24u32.to_le_bytes() && img[at + 4..at + 8] != [0; 4]).expect("mixed.txt's fork");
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
