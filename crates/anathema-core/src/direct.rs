//! The macOS volume straight from the entry lists: the root `root::assemble` would lay out on the host, edited by
//! the same root-apply script, but held in memory (`anathema_rootapply::MemFs`) with every file's content left where
//! it already is (an extracted file or blob, a slice of a fat file, a payload file, or bytes the script wrote). The
//! APFS writer reads those directly. Nothing is written by Apple's names on the host, so no host symlinks, modes,
//! case rules or path limits are involved, and the tree, which is most of the disk use, is never written.
//!
//! The result is meant to be the image the host tree gives, entry for entry: same names, kinds, link targets,
//! owners, modes, flags, contents, hard links and inode order. Times differ only where the host path stamps the
//! build time (folders, links and files made during the build), and there one build time is used.

use crate::root::{layers, require_safari, slice_of, Slice, MOUNT_POINTS, SAFARI};
use anathema_media::apfs_tree_write::{Data as AData, Ent, Ino, Kind, Tree as ATree};
use anathema_rootapply::tree::join;
use anathema_rootapply::{Data, Fixed, MemFs, Meta, Node, Tree};
use anyhow::{bail, Context, Result};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

const UF_COMPRESSED: u32 = 0x20;

#[derive(Debug, Default)]
pub struct Stats {
    pub recompiled: u64,
    pub dropped: u64,
    pub thinned: u64,
    pub copied: u64,
    /// folders no entry names but an entry needs (the host path makes them with its default mode)
    pub implied: u64,
}

/// The parents of `key` as folders, made where missing.
fn parents(m: &mut MemFs, key: &str, st: &mut Stats) -> Result<()> {
    let mut cur = String::from("/");
    let comps: Vec<&str> = key.split('/').filter(|c| !c.is_empty()).collect();
    for c in &comps[..comps.len().saturating_sub(1)] {
        let next = join(&cur, c);
        match m.node(&next) {
            Some(Node::Dir(_)) => {}
            // the host would follow a symlink here (create_dir_all); no installer seen so far has one
            Some(_) => bail!("{key}: {next} is not a folder in the entry lists"),
            None => {
                m.add(&next, Node::Dir(Default::default()))?;
                st.implied += 1;
            }
        }
        cur = next;
    }
    Ok(())
}

/// What `root::assemble` lays out, as a memory tree, plus the ownership it records (its base manifest). With
/// `carry`, also the installer's BSD flags (less UF_COMPRESSED: contents are stored as plain bytes) and extended
/// attributes, which the host tree path cannot keep and so leaves out.
pub fn assemble(inputs: &Path, aot_dir: &Path, carry: bool) -> Result<(MemFs, HashMap<String, Meta>, Stats)> {
    let mut all = layers(inputs)?;
    let rebuilt: HashSet<String> = std::fs::read_to_string(aot_dir.join("list.tsv"))
        .with_context(|| format!("reading {}", aot_dir.join("list.tsv").display()))?
        .lines()
        .filter_map(|l| l.split('\t').next())
        .map(str::to_string)
        .collect();
    for d in MOUNT_POINTS {
        if !all.get(d).is_some_and(|e| e.kind == 'd') {
            all.insert(d.into(), crate::root::Entry { kind: 'd', mode: 0o755, uid: 0, gid: 0, src: crate::inputs::Loc::whole(PathBuf::new()), target: String::new(), mtime: None, flags: 0, xattrs: Vec::new(), first: None });
        }
    }
    all.retain(|p, _| !p.starts_with("System/Library/dyld/dyld_shared_cache_x86_64"));
    let mut m = MemFs::new();
    let mut base = HashMap::new();
    let mut st = Stats::default();
    let failed = crate::root::failed_programs(aot_dir);
    let mut left = crate::root::LeftOut::default();
    // one inode per extracted file: the host path hard links every name of it to the same file
    let mut by_src: HashMap<crate::inputs::Loc, usize> = HashMap::new();
    let total = all.len() as u64;
    let mut prog = crate::ev::Progress::new("files");
    for (i, (rel, e)) in all.iter().enumerate() {
        prog.at(i as u64 + 1, total);
        let key = format!("/{rel}");
        parents(&mut m, &key, &mut st)?;
        match e.kind {
            'd' => match m.node(&key) {
                Some(Node::Dir(_)) => {}
                Some(_) => bail!("{key}: a folder and something else"),
                None => m.add(&key, Node::Dir(Default::default()))?,
            },
            'l' => m.add(&key, Node::Link(e.target.clone())).with_context(|| format!("linking {key}"))?,
            'f' => {
                let ino = match slice_of(&e.src.head(4096)?) {
                    Slice::ArmOnly => {
                        if rebuilt.contains(rel) {
                            st.recompiled += 1;
                        } else {
                            st.dropped += 1;
                            left.add(rel, &failed);
                        }
                        continue;
                    }
                    Slice::X86(off, len) => {
                        st.thinned += 1;
                        let have = e.src.len().with_context(|| format!("{rel}: reading its size"))?;
                        if off.checked_add(len).is_none_or(|end| end > have) {
                            bail!("{rel}: bad fat header");
                        }
                        // a new file on the host path: the build's time
                        m.add_inode(Data::Slice(e.src.path.clone(), e.src.off + off, len), None)
                    }
                    Slice::No | Slice::AsIs => {
                        st.copied += 1;
                        match by_src.get(&e.src) {
                            Some(&i) => i,
                            None => {
                                let data = match e.src.len {
                                    Some(n) => Data::Slice(e.src.path.clone(), e.src.off, n),
                                    None => Data::Path(e.src.path.clone()),
                                };
                                let i = m.add_inode(data, e.mtime);
                                by_src.insert(e.src.clone(), i);
                                i
                            }
                        }
                    }
                };
                m.add(&key, Node::File(ino)).with_context(|| format!("adding {key}"))?;
            }
            _ => continue,
        }
        let flags = if carry { e.flags & !UF_COMPRESSED } else { 0 };
        if carry {
            m.set_xattrs(&key, e.xattrs.clone());
        }
        base.insert(key, Meta { uid: e.uid, gid: e.gid, mode: e.mode & 0o7777, flags });
    }
    require_safari(matches!(m.node(&format!("/{SAFARI}")), Some(Node::File(_))))?;
    crate::ev::log(format!("root: {} recompiled, {} dropped, {} thinned, {} copied, {} implied folders", st.recompiled, st.dropped, st.thinned, st.copied, st.implied));
    left.report(aot_dir)?;
    Ok((m, base, st))
}

/// The APFS tree for an applied memory root, in the order `apfs_tree::load` walks a host tree (so inode numbers
/// match), with the ownership the manifest would carry. Also returns the byte count `build` sizes the container
/// from (what `dir_bytes` adds up on the host: every file and symlink rounded up to 4 KiB, per name).
pub fn image_tree(t: &Tree, build_time: u64) -> Result<(ATree, u64)> {
    let m = t.mem().context("not a memory tree")?;
    let mut tree = ATree::default();
    let mut bytes = 0u64;
    let stamp = |ino: &mut Ino, ns: u64| {
        (ino.mtime, ino.ctime, ino.btime, ino.atime) = (ns, ns, ns, ns);
    };
    let own = |ino: &mut Ino, meta: Option<Meta>| {
        if let Some(x) = meta {
            ino.uid = x.uid;
            ino.gid = x.gid;
            ino.perm = (x.mode & 0o7777) as u16;
            ino.flags = x.flags;
        }
    };
    let mut root = Ino::new(Kind::Dir);
    stamp(&mut root, build_time);
    match t.recorded("/") {
        Some(x) => own(&mut root, Some(x)),
        None => {
            root.uid = 0;
            root.gid = 0;
            root.perm = 0o755;
        }
    }
    tree.inodes.push(root);
    let mut by_inode: HashMap<usize, usize> = HashMap::new();
    let mut stack: Vec<(String, usize)> = vec![("/".to_string(), 0)];
    while let Some((dir, parent)) = stack.pop() {
        let Some(Node::Dir(names)) = m.node(&dir) else { bail!("{dir} is not a folder") };
        for name in names {
            let key = join(&dir, name);
            let node = m.node(&key).with_context(|| format!("{key} is listed but missing"))?;
            let meta = t.recorded(&key);
            let mut ino = match node {
                Node::Dir(_) => {
                    let mut i = Ino::new(Kind::Dir);
                    i.perm = 0o755;
                    stamp(&mut i, build_time);
                    i
                }
                Node::Link(target) => {
                    bytes += (target.len() as u64).div_ceil(4096) * 4096;
                    let mut i = Ino::new(Kind::Symlink(target.clone()));
                    // what lstat says of a symlink on the build host
                    i.perm = 0o777;
                    stamp(&mut i, build_time);
                    i
                }
                Node::File(n) => {
                    let inode = m.inode(*n);
                    let size = inode.data.len().with_context(|| format!("size of {key}"))?;
                    bytes += size.div_ceil(4096) * 4096;
                    if let Some(&idx) = by_inode.get(n) {
                        tree.ents.push(Ent { parent, name: name.clone(), ino: idx });
                        continue;
                    }
                    let mut i = Ino::new(Kind::File);
                    i.perm = 0o644;
                    i.size = size;
                    i.data = match &inode.data {
                        Data::Path(p) => AData::Path(p.clone()),
                        Data::Slice(p, off, _) => AData::Slice(p.clone(), *off),
                        Data::Bytes(b) => AData::Bytes(b.to_vec()),
                        Data::Patched(pf) => AData::Patched(pf.clone()),
                    };
                    stamp(&mut i, inode.mtime.unwrap_or(build_time));
                    i
                }
            };
            own(&mut ino, meta);
            ino.xattrs = m.xattrs(&key).to_vec();
            ino.xattrs.sort_by(|a, b| a.0.cmp(&b.0));
            let idx = tree.inodes.len();
            tree.inodes.push(ino);
            tree.ents.push(Ent { parent, name: name.clone(), ino: idx });
            match node {
                Node::File(n) => {
                    by_inode.insert(*n, idx);
                }
                Node::Dir(_) => stack.push((key, idx)),
                Node::Link(_) => {}
            }
        }
    }
    Ok((tree, bytes))
}

/// Assembles the root from the entry lists, applies the root-apply script to it in memory and returns the APFS tree
/// and the byte count for the container size. `pay` must stay until the image is written: the tree refers to it.
pub fn build(inputs: &Path, aot_dir: &Path, pay: &Path, fixed: &Fixed, build_time: u64, carry: bool) -> Result<(ATree, u64)> {
    let (mem, base, _) = assemble(inputs, aot_dir, carry)?;
    let t = anathema_rootapply::apply(Tree::in_memory(mem, base), pay, None, true, fixed)?;
    image_tree(&t, build_time)
}

/// Every name of a tree with what the image keeps of it, for comparisons: (path, description). Hard links show as
/// the first name of their inode, contents as (size, source); times are left out (see `times`).
pub fn describe(t: &ATree) -> BTreeMap<String, (String, usize)> {
    let mut path_of: Vec<String> = vec![String::new(); t.inodes.len()];
    let mut out = BTreeMap::new();
    let mut first: HashMap<usize, String> = HashMap::new();
    let mut dir_path: HashMap<usize, String> = HashMap::new();
    dir_path.insert(0, String::new());
    for e in &t.ents {
        let parent = dir_path.get(&e.parent).cloned().unwrap_or_default();
        let p = format!("{parent}/{}", e.name);
        if matches!(t.inodes[e.ino].kind, Kind::Dir) {
            dir_path.insert(e.ino, p.clone());
        }
        let f = first.entry(e.ino).or_insert_with(|| p.clone()).clone();
        path_of[e.ino] = f.clone();
        let i = &t.inodes[e.ino];
        let kind = match &i.kind {
            Kind::Dir => "d".to_string(),
            Kind::File => format!("f {}", i.size),
            Kind::Symlink(s) => format!("l {s}"),
            k => format!("{k:?}"),
        };
        let link = if f != p { format!(" = {f}") } else { String::new() };
        out.insert(p, (format!("{kind} {}:{} {:o} {:x} x{}{link}", i.uid, i.gid, i.perm, i.flags, i.xattrs.len()), e.ino));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use anathema_media::m27::{blob_name, Store};
    use sha2::{Digest, Sha256};

    const T_IN: u64 = 1_700_000_000_123_456_789;
    const T_BUILD: u64 = 1_796_594_400_000_000_000;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("anathema-direct-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn fat() -> Vec<u8> {
        let mut v = vec![0u8; 0x3000];
        let w = |v: &mut Vec<u8>, at: usize, x: u32| v[at..at + 4].copy_from_slice(&x.to_be_bytes());
        w(&mut v, 0, 0xCAFE_BABE);
        w(&mut v, 4, 2);
        for (i, (cpu, off)) in [(0x0100_0007u32, 0x1000u32), (0x0100_000C, 0x2000)].into_iter().enumerate() {
            let at = 8 + 20 * i;
            w(&mut v, at, cpu);
            w(&mut v, at + 8, off);
            w(&mut v, at + 12, 16);
            w(&mut v, at + 16, 12);
        }
        v[0x1000..0x1010].copy_from_slice(b"x86_64 slice!!!!");
        v[0x2000..0x2010].copy_from_slice(b"arm64 slice.....");
        v
    }

    const PLIST: &[u8] = b"<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<plist version=\"1.0\"><dict><key>Label</key><string>x</string><key>_PanicOnCrash</key><true/></dict></plist>\n";
    const ADMIN: &[u8] = b"<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<plist version=\"1.0\"><dict><key>name</key><array><string>admin</string></array></dict></plist>\n";

    /// (path, type, mode, uid, gid, content or link target). Names a Windows host refuses, NFD, a path far past
    /// 260 characters, hard links, symlinks (relative and absolute), a fat file, an arm64-only file, skipped folders.
    fn system_rows() -> Vec<(String, char, u32, u32, u32, Vec<u8>)> {
        let d = |p: &str| (p.to_string(), 'd', 0o755, 0, 0, vec![]);
        let f = |p: &str, b: &[u8]| (p.to_string(), 'f', 0o644, 0, 0, b.to_vec());
        let l = |p: &str, t: &str| (p.to_string(), 'l', 0o755, 0, 0, t.as_bytes().to_vec());
        let mut v = vec![
            f("/.file", b""),
            d("/System"),
            d("/System/Library"),
            d("/System/Library/Templates"),
            d("/System/Library/Templates/Data"),
            d("/System/Library/Templates/Data/Library"),
            d("/System/Library/Templates/Data/Library/Preferences"),
            d("/System/Library/Templates/Data/private"),
            d("/System/Library/Templates/Data/private/etc"),
            d("/System/Library/Templates/Data/private/var"),
            d("/System/Library/Templates/Data/private/var/db"),
            d("/System/Library/Templates/Data/private/var/db/dslocal"),
            d("/System/Library/Templates/Data/private/var/db/dslocal/nodes"),
            d("/System/Library/Templates/Data/private/var/db/dslocal/nodes/Default"),
            d("/System/Library/Templates/Data/private/var/db/dslocal/nodes/Default/groups"),
            f("/System/Library/Templates/Data/private/var/db/dslocal/nodes/Default/groups/admin.plist", ADMIN),
            d("/System/Library/Templates/Data/private/var/db/dslocal/nodes/Default/users"),
            d("/System/Library/LaunchDaemons"),
            f("/System/Library/LaunchDaemons/com.apple.bluetoothd.plist", PLIST),
            f("/System/Library/LaunchDaemons/com.apple.thing.plist", PLIST),
            l("/System/Library/LaunchDaemons/com.apple.alias.plist", "/System/Library/LaunchDaemons/com.apple.thing.plist"),
            d("/System/Library/CoreServices"),
            d("/System/Library/CoreServices/MenuBarAgent.app"),
            f("/System/Library/CoreServices/MenuBarAgent.app/Info.plist", PLIST),
            d("/System/Library/Fonts"),
            f("/System/Library/Fonts/\u{30d2}\u{30e9}\u{30ad}\u{3099}\u{30ce}\u{89d2}.ttc", b"nfd"),
            f("/System/Library/Fonts/\u{30d2}\u{30e9}\u{30ae}\u{30ce}.ttc", b"nfc"),
            d("/System/Library/Kernels"),
            f("/System/Library/Kernels/kernel", b"skipped"),
            d("/System/Volumes"),
            d("/System/Volumes/Data"),
            d("/bin"),
            f("/bin/ls", b"ls"),
            d("/usr"),
            d("/usr/bin"),
            f("/usr/bin/fat", &fat()),
            f("/usr/bin/armonly", &[0xCF, 0xFA, 0xED, 0xFE, 0x0C, 0, 0, 1, 0, 0, 0, 0]),
            f("/usr/bin/plain", b"plain"),
            ("/usr/bin/plainlink".to_string(), 'h', 0o644, 0, 0, b"/usr/bin/plain".to_vec()),
            d("/usr/libexec"),
            f("/usr/libexec/init_featureflags", b"featureflags"),
            d("/usr/share"),
            f("/usr/share/ttk::button.ntcl", b"colon"),
            f("/usr/share/hash.", b"trailing dot"),
            f("/usr/share/name ", b"trailing space"),
            f("/usr/share/CON", b"reserved"),
            f("/usr/share/a<b>c|d?e*f\"g", b"forbidden"),
            // only one of Case/case: the volume is case-insensitive (the writer refuses both, as APFS would)
            f("/usr/share/Case", b"upper"),
            l("/var", "private/var"),
            l("/etc", "private/etc"),
            l("/tmp", "private/tmp"),
            l("/System/Library/up", "../../usr/bin/plain"),
            // as on the installer: the cryptex's mount point is a link, and Safari a link into it
            d("/System/Cryptexes"),
            l("/System/Cryptexes/App", "../../System/Volumes/Preboot/Cryptexes/App"),
            d("/System/Library/Templates/Data/Applications"),
            l("/System/Library/Templates/Data/Applications/Safari.app", "../System/Cryptexes/App/System/Applications/Safari.app"),
        ];
        let mut deep = String::from("/usr/share/deep");
        v.push(d(&deep));
        for i in 0..14 {
            deep = format!("{deep}/{}", format!("level{i:02}-").repeat(3));
            v.push(d(&deep));
        }
        v.push(f(&format!("{deep}/far.txt"), b"far away"));
        v
    }

    fn app_rows() -> Vec<(String, char, u32, u32, u32, Vec<u8>)> {
        let d = |p: &str| (p.to_string(), 'd', 0o755, 0, 0, vec![]);
        vec![
            d("/System"),
            d("/System/Applications"),
            d("/System/Applications/Safari.app"),
            d("/System/Applications/Safari.app/Contents"),
            d("/System/Applications/Safari.app/Contents/MacOS"),
            ("/System/Applications/Safari.app/Contents/MacOS/Safari".into(), 'f', 0o755, 0, 0, fat()),
            d("/usr"),
            d("/usr/libexec"),
            ("/usr/libexec/SafariArmOnly".into(), 'f', 0o755, 0, 0, vec![0xCF, 0xFA, 0xED, 0xFE, 0x0C, 0, 0, 1, 0, 0, 0, 0]),
        ]
    }

    fn rosetta_rows() -> Vec<(String, char, u32, u32, u32, Vec<u8>)> {
        vec![
            ("/System".into(), 'd', 0o755, 0, 0, vec![]),
            ("/System/Library".into(), 'd', 0o755, 0, 0, vec![]),
            ("/System/Library/dyld".into(), 'd', 0o755, 0, 0, vec![]),
            ("/System/Library/dyld/dyld_shared_cache_x86_64".into(), 'f', 0o755, 0, 0, b"stock cache".to_vec()),
            ("/System/Library/dyld/aot_shared_cache.0".into(), 'f', 0o755, 0, 0, b"aot".to_vec()),
            ("/System/Library/Rosetta".into(), 'f', 0o755, 0, 80, b"rosetta only".to_vec()),
            ("/System/x86Support".into(), 'd', 0o755, 0, 0, vec![]),
            ("/System/x86Support/stock cache".into(), 'f', 0o755, 0, 0, b"stock".to_vec()),
        ]
    }

    /// Writes a part the way `m27-extract` does, in either store.
    fn write_part(inputs: &Path, part: &str, rows: &[(String, char, u32, u32, u32, Vec<u8>)], store: Store) {
        let dir = inputs.join(part);
        std::fs::create_dir_all(&dir).unwrap();
        let mut tsv = String::from("path\ttype\tmode\tuid\tgid\tflags\tsize\tsha256\ttarget\txattrs\tmtime\tblob\n");
        let mut blobs: HashMap<String, String> = HashMap::new();
        for (p, t, mode, uid, gid, data) in rows {
            let rel = p.trim_start_matches('/');
            let (size, target, blob) = match t {
                'f' => {
                    let blob = match store {
                        Store::Tree => {
                            let host = dir.join(rel);
                            std::fs::create_dir_all(host.parent().unwrap()).unwrap();
                            std::fs::write(&host, data).unwrap();
                            std::fs::File::options().write(true).open(&host).unwrap().set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_nanos(T_IN)).unwrap();
                            String::new()
                        }
                        Store::Blobs => {
                            let b = blob_name(blobs.len() as u64);
                            let host = dir.join(&b);
                            std::fs::create_dir_all(host.parent().unwrap()).unwrap();
                            std::fs::write(&host, data).unwrap();
                            b
                        }
                        Store::Packs => {
                            use std::io::{Seek, SeekFrom, Write};
                            let pack = dir.join("p/000.pack");
                            std::fs::create_dir_all(pack.parent().unwrap()).unwrap();
                            let mut f = std::fs::OpenOptions::new().create(true).append(false).write(true).open(&pack).unwrap();
                            let start = f.seek(SeekFrom::End(0)).unwrap().div_ceil(4096) * 4096;
                            f.seek(SeekFrom::Start(start)).unwrap();
                            f.write_all(data).unwrap();
                            format!("p/000.pack@{start}")
                        }
                    };
                    blobs.insert(p.clone(), blob.clone());
                    (data.len(), String::new(), blob)
                }
                'h' => {
                    let first = String::from_utf8(data.clone()).unwrap();
                    if store == Store::Tree {
                        std::fs::hard_link(dir.join(first.trim_start_matches('/')), dir.join(rel)).unwrap();
                    }
                    // as m27-extract writes it: the size of the content it shares
                    let size = rows.iter().find(|r| r.0 == first).map(|r| r.5.len()).unwrap_or(0);
                    (size, first.clone(), blobs[&first].clone())
                }
                'l' => {
                    let t = String::from_utf8(data.clone()).unwrap();
                    #[cfg(unix)]
                    if store == Store::Tree {
                        std::os::unix::fs::symlink(&t, dir.join(rel)).unwrap();
                    }
                    (0, t, String::new())
                }
                _ => {
                    if store == Store::Tree {
                        std::fs::create_dir_all(dir.join(rel)).unwrap();
                    }
                    (0, String::new(), String::new())
                }
            };
            let sha = if *t == 'f' { format!("{:x}", Sha256::digest(data)) } else { String::new() };
            tsv += &format!("{p}\t{t}\t{mode:o}\t{uid}\t{gid}\t0\t{size}\t{sha}\t{target}\t\t{T_IN}\t{blob}\n");
        }
        std::fs::write(inputs.join(format!("{part}.tsv")), tsv).unwrap();
    }

    fn inputs(dir: &Path, store: Store) -> (PathBuf, PathBuf) {
        let inp = dir.join("inputs");
        write_part(&inp, "system", &system_rows(), store);
        write_part(&inp, "cryptex-app", &app_rows(), store);
        write_part(&inp, "cryptex-rosetta", &rosetta_rows(), store);
        let aot = dir.join("aot");
        std::fs::create_dir_all(&aot).unwrap();
        std::fs::write(aot.join("list.tsv"), "usr/bin/armonly\tusr_bin_armonly.x86\n").unwrap();
        std::fs::write(aot.join("usr_bin_armonly.x86"), b"x86 build").unwrap();
        (inp, aot)
    }

    fn payload(dir: &Path, aot: &Path) -> PathBuf {
        let p = dir.join("payload");
        let w = |rel: &str, b: &[u8]| {
            let f = p.join(rel);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(f, b).unwrap();
        };
        w("creds/user", b"anathema\n");
        w("creds/shd.b64", b"YWJj");
        w("cache/System/Library/dyld/dyld_shared_cache_x86_64", b"patched cache");
        let mut list = std::fs::read(aot.join("list.tsv")).unwrap();
        for name in crate::build::COMPANION_PROGRAMS {
            list.extend(format!("Applications/Anathema.app/Contents/MacOS/{name}\t{name}.x86\n").bytes());
            w(&format!("aot/{name}.x86"), format!("x86 {name}").as_bytes());
        }
        w("aot/list.tsv", &list);
        w("companion/Anathema.app/Contents/Info.plist", b"companion info");
        w("companion/Anathema.app/Contents/Resources/bundle.json", b"bundle");
        w("companion/build", b"0123abcd");
        w("aot/usr_bin_armonly.x86", b"x86 build");
        w("Index.plist", b"bplist00");
        // written 0644, as a Windows host would: the volume's modes do not come from here
        w("installer/M27Installer.app/Contents/MacOS/M27Installer", b"installer program");
        w("installer/M27Installer.app/Contents/Info.plist", b"installer info");
        p
    }

    fn fixed() -> Fixed {
        Fixed { uuid: Some("A1B2C3D4-0000-4000-8000-000000000001".into()), now: Some(1_796_594_400.0) }
    }

    fn content(t: &ATree, i: usize) -> Vec<u8> {
        let ino = &t.inodes[i];
        match &ino.data {
            AData::Path(p) => std::fs::read(p).unwrap(),
            AData::Slice(p, off) => std::fs::read(p).unwrap()[*off as usize..(*off + ino.size) as usize].to_vec(),
            AData::Bytes(b) => b.clone(),
            AData::Patched(p) => anathema_rootapply::Data::Patched(p.clone()).read().unwrap(),
            AData::None => vec![],
        }
    }

    fn opts() -> anathema_media::apfs_tree_write::Opts {
        anathema_media::apfs_tree_write::Opts { size: None, vol_uuid: [1; 16], nx_uuid: [2; 16], volname: "M27".into(), case_sensitive: false, role: 0, preboot: None, gpt: false, time: Some(T_BUILD) }
    }

    /// Every name in an image with kind, owner, mode, link target or content, read back with the APFS reader.
    fn read_image(img: &Path) -> BTreeMap<String, String> {
        let c = anathema_media::apfs::open_image(img).unwrap();
        let v = c.open_volume(0).unwrap();
        let mut out = BTreeMap::new();
        let mut stack = vec![(String::new(), 2u64)];
        while let Some((dir, id)) = stack.pop() {
            for e in v.list_dir(id).unwrap() {
                let p = format!("{dir}/{}", e.name);
                let i = v.inode(e.id).unwrap();
                let what = if i.is_dir() {
                    stack.push((p.clone(), e.id));
                    "d".to_string()
                } else if i.is_symlink() {
                    format!("l {}", v.readlink(&i).unwrap())
                } else {
                    format!("f {} n{}", String::from_utf8_lossy(&v.read_file(&i).unwrap()), i.nlink)
                };
                out.insert(p, format!("{what} {}:{} {:o}", i.uid, i.gid, i.mode & 0o7777));
            }
        }
        out
    }

    /// The direct tree is the host tree's: names, owners, modes, links, contents, hard links, inode order and the
    /// container size; with the build's times taken over, the two volumes are the same bytes.
    #[cfg(unix)]
    #[test]
    fn direct_matches_the_host_tree() {
        let d = tmp("cmp");
        let (old_dir, new_dir) = (d.join("old"), d.join("new"));
        let (inp_t, aot_t) = inputs(&old_dir, Store::Tree);
        let (inp_b, aot_b) = inputs(&new_dir, Store::Blobs);
        // the host path, as build.rs runs it
        let tree = old_dir.join("tree");
        let base = old_dir.join("base.jsonl");
        crate::root::assemble(&inp_t, &aot_t, &tree, &base).unwrap();
        let pay_t = payload(&old_dir, &aot_t);
        let mut t = Tree::new(&tree, anathema_rootapply::tree::load_manifest(&base).unwrap());
        t.open_up().unwrap();
        let t = anathema_rootapply::apply(t, &pay_t, None, true, &fixed()).unwrap();
        let applied = old_dir.join("apply.jsonl");
        t.write_manifest(&applied).unwrap();
        let manifest = [std::fs::read_to_string(&base).unwrap(), std::fs::read_to_string(&applied).unwrap()].concat();
        let (mut old, _) = anathema_media::apfs_tree::load(&tree, &anathema_media::apfs_tree::parse_manifest(&manifest).unwrap()).unwrap();
        let old_bytes = crate::build::dir_bytes(&tree).unwrap();
        // the direct path, from a blob store
        let pay_b = payload(&new_dir, &aot_b);
        let (new, new_bytes) = build(&inp_b, &aot_b, &pay_b, &fixed(), T_BUILD, false).unwrap();

        let (a, b) = (describe(&old), describe(&new));
        let names = |m: &BTreeMap<String, (String, usize)>| m.iter().map(|(k, v)| format!("{k} {}", v.0)).collect::<Vec<_>>();
        assert_eq!(names(&a), names(&b));
        assert_eq!(old.inodes.len(), new.inodes.len());
        for (k, (_, i)) in &a {
            assert_eq!(*i, b[k].1, "inode order at {k}");
            if matches!(old.inodes[*i].kind, Kind::File) {
                assert_eq!(content(&old, *i), content(&new, *i), "content of {k}");
            }
        }
        assert_eq!(old_bytes, new_bytes);
        // installer times come through; everything the build made has the build's time
        let at = |p: &str| &new.inodes[b[p].1];
        assert_eq!(at("/usr/bin/plain").mtime, T_IN);
        assert_eq!(old.inodes[a["/usr/bin/plain"].1].mtime, T_IN);
        assert_eq!(at("/usr/bin/fat").mtime, T_BUILD);
        assert_eq!(at("/usr/bin").mtime, T_BUILD);
        // the awkward cases are all there
        assert!(b["/usr/bin/plainlink"].0.ends_with("= /usr/bin/plain"));
        assert!(b["/usr/bin/fat"].0.starts_with("f 16 "));
        assert!(!b.contains_key("/System/Library/Kernels/kernel"));
        assert!(b["/usr/bin/armonly"].0.starts_with("f 9 "));
        assert!(b.contains_key("/usr/share/ttk::button.ntcl") && b.contains_key("/usr/share/hash.") && b.contains_key("/usr/share/CON"));
        assert!(b.keys().any(|k| k.len() > 300));
        assert!(b.contains_key("/System/Library/Rosetta") && !b.contains_key("/System/Library/dyld/aot_shared_cache.0"));
        // the App cryptex is under its mount point, thinned; what has no x86_64 code and no build is left out
        assert!(b["/System/Cryptexes/App/System/Applications/Safari.app/Contents/MacOS/Safari"].0.starts_with("f 16 "));
        assert!(b.contains_key("/System/Cryptexes/App/usr/libexec"));
        assert!(!b.contains_key("/System/Cryptexes/App/usr/libexec/SafariArmOnly"));
        assert!(!b.contains_key("/usr/libexec/SafariArmOnly"));
        assert!(b.contains_key("/Applications/Safari.app"));
        // the stock caches' second copy stays out of the volume (both paths)
        assert!(!b.keys().any(|k| k.starts_with("/System/x86Support")));

        // --deterministic: the host path pins the same times by itself, and two writes are the same bytes
        let m = anathema_media::apfs_tree::parse_manifest(&manifest).unwrap();
        let pinned = |img: &Path| {
            let (t, _) = anathema_media::apfs_tree::load_pinned(&tree, &m, Some(T_BUILD)).unwrap();
            anathema_media::apfs_tree_write::write(&t, img, &opts()).unwrap();
            std::fs::read(img).unwrap()
        };
        let first = pinned(&d.join("pinned1.img"));
        // reading moves access times; a later second write must not notice
        std::fs::File::options().write(true).open(tree.join("usr/bin/plain")).unwrap()
            .set_times(std::fs::FileTimes::new().set_accessed(std::time::SystemTime::now())).unwrap();
        assert!(first == pinned(&d.join("pinned2.img")), "two host-path writes differ");
        let direct_img = d.join("direct.img");
        anathema_media::apfs_tree_write::write(&new, &direct_img, &opts()).unwrap();
        assert!(first == std::fs::read(&direct_img).unwrap(), "host path and entry lists differ");

        // byte for byte, once the host tree's build-time stamps are the build's
        for (o, n) in old.inodes.iter_mut().zip(&new.inodes) {
            (o.mtime, o.ctime, o.btime, o.atime) = (n.mtime, n.ctime, n.btime, n.atime);
        }
        for (i, (o, n)) in old.inodes.iter().zip(&new.inodes).enumerate() {
            let strip = |x: &Ino| {
                let mut y = x.clone();
                y.data = AData::None;
                format!("{y:?}")
            };
            assert_eq!(strip(o), strip(n), "inode #{i}");
        }
        let ents = |t: &ATree| t.ents.iter().map(|e| format!("{} {} {}", e.parent, e.name, e.ino)).collect::<Vec<_>>();
        assert_eq!(ents(&old), ents(&new));
        let (ia, ib) = (d.join("old.img"), d.join("new.img"));
        anathema_media::apfs_tree_write::write(&old, &ia, &opts()).unwrap();
        anathema_media::apfs_tree_write::write(&new, &ib, &opts()).unwrap();
        assert!(std::fs::read(&ia).unwrap() == std::fs::read(&ib).unwrap(), "the volumes differ");
        let back = read_image(&ib);
        assert!(back["/usr/bin/plain"].starts_with("f plain n2"));
        assert_eq!(back["/usr/bin/fat"], "f x86_64 slice!!!! n1 0:0 644");
        // the same from a pack store: the same volume, byte for byte
        let pk_dir = d.join("packs");
        let (inp_p, aot_p) = inputs(&pk_dir, Store::Packs);
        assert!(std::fs::read_dir(inp_p.join("system")).unwrap().count() == 1, "only p/");
        let pay_p = payload(&pk_dir, &aot_p);
        let (packed, _) = build(&inp_p, &aot_p, &pay_p, &fixed(), T_BUILD, false).unwrap();
        assert_eq!(names(&describe(&packed)), names(&b));
        for (i, (x, y)) in packed.inodes.iter().zip(&new.inodes).enumerate() {
            let strip = |x: &Ino| {
                let mut y = x.clone();
                y.data = AData::None;
                format!("{y:?}")
            };
            assert_eq!(strip(x), strip(y), "inode #{i}");
            if matches!(x.kind, Kind::File) {
                assert_eq!(content(&packed, i), content(&new, i), "content of inode #{i}");
            }
        }
        let ic = d.join("packs.img");
        anathema_media::apfs_tree_write::write(&packed, &ic, &opts()).unwrap();
        assert!(std::fs::read(&ic).unwrap() == std::fs::read(&ib).unwrap(), "the pack store gives another volume");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// The direct path alone, as a Windows host runs it: nothing but blobs on the host, and the image holds every
    /// name the host could not.
    #[test]
    fn direct_from_blobs_reads_back() {
        let d = tmp("blobs");
        let (inp, aot) = inputs(&d, Store::Blobs);
        let pay = payload(&d, &aot);
        let (t, _) = build(&inp, &aot, &pay, &fixed(), T_BUILD, false).unwrap();
        let img = d.join("v.img");
        anathema_media::apfs_tree_write::write(&t, &img, &opts()).unwrap();
        let back = read_image(&img);
        let want = |p: &str, s: &str| assert!(back.get(p).is_some_and(|v| v.starts_with(s)), "{p}: {:?}", back.get(p));
        want("/usr/share/ttk::button.ntcl", "f colon");
        want("/usr/share/hash.", "f trailing dot");
        want("/usr/share/name ", "f trailing space");
        want("/usr/share/CON", "f reserved");
        want("/usr/share/a<b>c|d?e*f\"g", "f forbidden");
        want("/usr/share/Case", "f upper");
        want("/System/Library/Fonts/\u{30d2}\u{30e9}\u{30ad}\u{3099}\u{30ce}\u{89d2}.ttc", "f nfd");
        want("/System/Library/Fonts/\u{30d2}\u{30e9}\u{30ae}\u{30ce}.ttc", "f nfc");
        want("/var", "l private/var");
        want("/System/Library/up", "l ../../usr/bin/plain");
        want("/System/Cryptexes/App", "d");
        want("/System/Cryptexes/App/System/Applications/Safari.app/Contents/MacOS/Safari", "f x86_64 slice!!!!");
        want("/Applications/Safari.app", "l ../System/Cryptexes/App/System/Applications/Safari.app");
        want("/usr/bin/plainlink", "f plain n2");
        want("/usr/bin/fat", "f x86_64 slice!!!!");
        want("/usr/bin/armonly", "f x86 build");
        want("/usr/libexec/init_featureflags", "f #!/bin/sh");
        want("/usr/libexec/init_featureflags.real", "f featureflags");
        want("/System/Library/dyld/dyld_shared_cache_x86_64", "f patched cache");
        want("/System/Library/LaunchDaemons/com.apple.bluetoothd.plist.off", "f ");
        want("/private/var/db/dslocal/nodes/Default/users/anathema.plist", "f ");
        assert!(back.keys().any(|k| k.ends_with("/far.txt") && k.len() > 300));
        // the on-stick disk installer, all root:wheel
        for p in ["", "/M27Installer.app", "/M27Installer.app/Contents", "/M27Installer.app/Contents/MacOS"] {
            assert_eq!(back[&format!("/usr/local/m27{p}")], "d 0:0 755", "{p}");
        }
        assert_eq!(back["/usr/local/m27/M27Installer.app/Contents/MacOS/M27Installer"], "f installer program n1 0:0 755");
        assert_eq!(back["/usr/local/m27/M27Installer.app/Contents/Info.plist"], "f installer info n1 0:0 644");
        assert_eq!(back["/usr/local/m27/installer-mode"], "f  n1 0:0 644");
        for (p, src, mode) in [
            ("/usr/local/m27/install-to-disk.sh", "install-to-disk.sh", "755"),
            ("/usr/local/m27/m27-installer-agent.sh", "m27-installer-agent.sh", "755"),
            ("/Library/LaunchDaemons/m27.installer.plist", "m27.installer.plist", "644"),
        ] {
            let text = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/m27/r273/usb/agent").join(src)).unwrap();
            assert_eq!(back[p], format!("f {} n1 0:0 {mode}", text.replace("\r\n", "\n")), "{p}");
        }
        let du = &back["/private/var/db/com.apple.xpc.launchd/disabled.501.plist"];
        assert!(du.contains("com.apple.DiskArbitrationAgent") && du.ends_with(" 0:0 644"), "{du}");
        // the companion app, install.json and the update helper's job, as pipeline/45-companion.sh lays them out
        assert_eq!(back["/Applications"], "d 0:80 775");
        for p in ["/Library", "/Library/LaunchDaemons", "/Library/Anathema", "/Library/Anathema/Updates", "/Library/Logs", "/Library/Logs/Anathema"] {
            assert_eq!(back[p], "d 0:0 755", "{p}");
        }
        assert_eq!(back["/Library/Anathema/Updates/requests"], "d 0:80 1770");
        for p in ["", "/Contents", "/Contents/MacOS", "/Contents/Resources"] {
            assert_eq!(back[&format!("/Applications/Anathema.app{p}")], "d 0:0 755", "{p}");
        }
        for name in crate::build::COMPANION_PROGRAMS {
            assert_eq!(back[&format!("/Applications/Anathema.app/Contents/MacOS/{name}")], format!("f x86 {name} n1 0:0 755"));
        }
        assert_eq!(back["/Library/Anathema/anathema-update-helper"], "f x86 anathema-update-helper n1 0:0 755");
        assert_eq!(back["/Applications/Anathema.app/Contents/Info.plist"], "f companion info n1 0:0 644");
        assert_eq!(back["/Applications/Anathema.app/Contents/Resources/bundle.json"], "f bundle n1 0:0 644");
        let info = "{\n  \"format\": 1,\n  \"system\": \"VERSION\",\n  \"build\": \"0123abcd\",\n  \"built\": \"2026-12-06\",\n  \"components\": {\n    \"loader\": \"0.1.0\",\n    \"kexts\": \"VERSION\",\n    \"kernel\": \"27.3\"\n  },\n  \"previous\": null,\n  \"updated\": null\n}\n".replace("VERSION", anathema_rootapply::SYSTEM_VERSION);
        assert_eq!(back["/Library/Anathema/install.json"], format!("f {info} n1 0:0 644"));
        let daemon = &back["/Library/LaunchDaemons/net.summyt.anathema.updater.plist"];
        assert!(daemon.contains("<string>/Library/Anathema/anathema-update-helper</string>") && daemon.ends_with(" 0:0 644"), "{daemon}");
        // nothing named by Apple was written on the host: only the blobs and our own files
        let mut stack = vec![inp.clone()];
        while let Some(x) = stack.pop() {
            for e in std::fs::read_dir(&x).unwrap() {
                let e = e.unwrap();
                let n = e.file_name().to_string_lossy().into_owned();
                assert!(n.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c)), "{n}");
                if e.file_type().unwrap().is_dir() {
                    stack.push(e.path());
                }
            }
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Without Safari's program neither path gives a system.
    #[test]
    fn a_system_without_safari_fails_the_build() {
        let d = tmp("nosafari");
        let (inp, aot) = inputs(&d, Store::Blobs);
        let rows: Vec<_> = app_rows().into_iter().filter(|r| !r.0.ends_with("/MacOS/Safari")).collect();
        write_part(&inp, "cryptex-app", &rows, Store::Blobs);
        let check = |e: anyhow::Error| assert!(format!("{e:#}").contains("has no Safari"), "{e:#}");
        check(build(&inp, &aot, &payload(&d, &aot), &fixed(), T_BUILD, false).map(|_| ()).unwrap_err());
        #[cfg(unix)]
        check(crate::root::assemble(&inp, &aot, &d.join("tree"), &d.join("base.jsonl")).unwrap_err());
        let _ = std::fs::remove_dir_all(&d);
    }

    /// --carry-meta: the installer's flags (less UF_COMPRESSED) and xattrs reach the volume; a rename keeps them, a
    /// file the script writes anew has none.
    #[test]
    fn carry_meta_reaches_the_volume() {
        let d = tmp("carry");
        let (inp, aot) = inputs(&d, Store::Blobs);
        // flags and xattrs on a few rows, as m27-extract writes them
        let tsv = inp.join("system.tsv");
        let text = std::fs::read_to_string(&tsv).unwrap();
        let edited: Vec<String> = text
            .lines()
            .map(|l| {
                let mut c: Vec<String> = l.split('\t').map(str::to_string).collect();
                let (flags, xv) = match c[0].as_str() {
                    "/usr/bin/plain" => ("80020", "com.apple.rootless=cmVzdHJpY3RlZA=="),
                    "/System/Library/LaunchDaemons/com.apple.bluetoothd.plist" => ("80000", "com.apple.rootless=Ymx1ZQ=="),
                    "/System/Library/LaunchDaemons/com.apple.thing.plist" => ("80000", "com.apple.rootless=dGhpbmc="),
                    "/usr" => ("8000", ""),
                    _ => return l.to_string(),
                };
                c[5] = flags.into();
                c.resize(13, String::new());
                c[12] = xv.into();
                c.join("\t")
            })
            .collect();
        std::fs::write(&tsv, edited.join("\n") + "\n").unwrap();
        let pay = payload(&d, &aot);
        let (t, _) = build(&inp, &aot, &pay, &fixed(), T_BUILD, true).unwrap();
        let img = d.join("v.img");
        anathema_media::apfs_tree_write::write(&t, &img, &opts()).unwrap();
        let c = anathema_media::apfs::open_image(&img).unwrap();
        let v = c.open_volume(0).unwrap();
        let find = |p: &str| {
            let mut id = 2u64;
            for comp in p.split('/').filter(|x| !x.is_empty()) {
                id = v.list_dir(id).unwrap().into_iter().find(|e| e.name == comp).unwrap_or_else(|| panic!("{p}")).id;
            }
            v.inode(id).unwrap()
        };
        let plain = find("/usr/bin/plain");
        assert_eq!(plain.bsd_flags, 0x80000, "UF_COMPRESSED dropped, SF_RESTRICTED kept");
        assert_eq!(v.xattrs(plain.id).unwrap(), vec![("com.apple.rootless".to_string(), b"restricted".to_vec())]);
        assert_eq!(v.read_file(&plain).unwrap(), b"plain");
        assert_eq!(find("/usr").bsd_flags, 0x8000);
        // renamed by the script (.off): the xattr went with it
        let off = find("/System/Library/LaunchDaemons/com.apple.bluetoothd.plist.off");
        assert_eq!(v.xattrs(off.id).unwrap(), vec![("com.apple.rootless".to_string(), b"blue".to_vec())]);
        // rewritten by the script (_PanicOnCrash removed): a new file, no xattrs, flags kept with its record
        let thing = find("/System/Library/LaunchDaemons/com.apple.thing.plist");
        assert!(v.xattrs(thing.id).unwrap().is_empty());
        // without --carry-meta nothing of it is there
        let (t0, _) = build(&inp, &aot, &pay, &fixed(), T_BUILD, false).unwrap();
        assert!(t0.inodes.iter().all(|i| i.flags == 0 && i.xattrs.is_empty()));
        let _ = std::fs::remove_dir_all(&d);
    }
}
