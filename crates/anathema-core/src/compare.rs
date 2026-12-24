//! `compare-direct --out DIR [--images DIR] [--keep]` (development): checks that the volume written straight from the
//! entry lists is the one the host tree gives. DIR is a build made with `--image-from tree --deterministic` (its
//! `tree` and `manifest.jsonl` are kept). The direct tree is made from the same inputs, m27aot builds and account,
//! with a fresh payload, and both are compared name by name: kind, owner, mode, flags, xattrs, link target, size,
//! content, hard links, inode order, times and the container size. `--images` also writes both volumes (times of
//! the host tree taken over where the build stamped its own) with the same UUIDs and compares them byte for byte.

use crate::{direct, ev, payload, Args};
use anathema_media::apfs_tree_write::{self as w, Data, Kind, Tree};
use anathema_media::apfs_tree;
use anyhow::{bail, Context, Result};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};

fn content_hash(t: &Tree, i: usize) -> Result<[u8; 32]> {
    let ino = &t.inodes[i];
    let mut h = Sha256::new();
    let mut feed = |r: &mut dyn Read| -> Result<()> {
        let mut buf = vec![0u8; 1 << 20];
        loop {
            let n = r.read(&mut buf)?;
            if n == 0 {
                return Ok(());
            }
            h.update(&buf[..n]);
        }
    };
    match &ino.data {
        Data::Path(p) => feed(&mut std::fs::File::open(p).with_context(|| format!("opening {}", p.display()))?)?,
        Data::Slice(p, off) => {
            use std::io::{Seek, SeekFrom};
            let mut f = std::fs::File::open(p)?;
            f.seek(SeekFrom::Start(*off))?;
            feed(&mut f.take(ino.size))?
        }
        Data::Bytes(b) => h.update(b),
        Data::Patched(p) => feed(&mut p.reader()?)?,
        Data::None => {}
    }
    Ok(h.finalize().into())
}

#[cfg(unix)]
fn same_host_file(a: &Data, b: &Data) -> bool {
    use std::os::unix::fs::MetadataExt;
    match (a, b) {
        (Data::Path(x), Data::Path(y)) => match (std::fs::metadata(x), std::fs::metadata(y)) {
            (Ok(m), Ok(n)) => m.dev() == n.dev() && m.ino() == n.ino(),
            _ => false,
        },
        _ => false,
    }
}
#[cfg(not(unix))]
fn same_host_file(_a: &Data, _b: &Data) -> bool {
    false
}

struct Report {
    problems: Vec<String>,
    counts: HashMap<&'static str, u64>,
}

impl Report {
    fn bad(&mut self, what: &'static str, text: String) {
        *self.counts.entry(what).or_default() += 1;
        if self.counts[what] <= 20 {
            self.problems.push(format!("{what}: {text}"));
        }
    }
}

pub fn run(a: &Args) -> Result<()> {
    let out = PathBuf::from(a.need("out")?);
    let (inputs, aot, tree_dir) = (out.join("inputs"), out.join("aot"), out.join("tree"));
    let manifest = std::fs::read_to_string(out.join("manifest.jsonl")).context("reading manifest.jsonl (build with --image-from tree first)")?;
    ev::step("old", "Loading the host tree");
    let m = apfs_tree::parse_manifest(&manifest)?;
    let (old, _) = apfs_tree::load(&tree_dir, &m)?;
    let old_bytes = crate::build::dir_bytes(&tree_dir)?;
    ev::step("new", "Building the tree from the entry lists");
    let pay = out.join("payload-direct");
    let assets = crate::build::assets_dir(a)?;
    let (installer, companion) = (assets.join(crate::build::INSTALLER_APP), assets.join(crate::build::COMPANION_APP));
    payload::make(&inputs, &aot, &pay, &out.join("creds"), Some(&installer), &companion, &crate::rt::commit(&assets.join("rt")), false, false)?;
    // the account's generated uid and creation time as the host tree has them (fixed with --deterministic, drawn
    // otherwise): the direct tree gets the same, so a build made without --deterministic compares too
    let fixed = account_of(&tree_dir, &out.join("creds"))?;
    let t0 = std::time::Instant::now();
    let (new, new_bytes) = direct::build(&inputs, &aot, &pay, &fixed, crate::build::BUILD_TIME_NS, false)?;
    ev::log(format!("direct tree in {:.0}s: {} inodes, {} names", t0.elapsed().as_secs_f64(), new.inodes.len(), new.ents.len()));

    let mut r = Report { problems: Vec::new(), counts: HashMap::new() };
    let (dold, dnew) = (direct::describe(&old), direct::describe(&new));
    for (p, (d, _)) in &dold {
        match dnew.get(p) {
            None => r.bad("only-in-old", format!("{p} {d}")),
            Some((e, _)) if e != d => r.bad("metadata", format!("{p}: old {d} / new {e}")),
            _ => {}
        }
    }
    for (p, (d, _)) in &dnew {
        if !dold.contains_key(p) {
            r.bad("only-in-new", format!("{p} {d}"));
        }
    }
    // inode numbers follow the order of `inodes`
    if old.inodes.len() != new.inodes.len() {
        r.bad("inode-count", format!("old {} new {}", old.inodes.len(), new.inodes.len()));
    }
    let mut new_by_old: Vec<Option<usize>> = vec![None; old.inodes.len()];
    for (p, (_, oi)) in &dold {
        if let Some((_, ni)) = dnew.get(p) {
            if new_by_old[*oi].is_none() {
                new_by_old[*oi] = Some(*ni);
            }
            if oi != ni {
                r.bad("inode-order", format!("{p}: old #{oi} new #{ni}"));
            }
        }
    }
    if old_bytes != new_bytes {
        r.bad("container-bytes", format!("old {old_bytes} new {new_bytes}"));
    }
    ev::step("contents", "Comparing contents and times");
    let (mut same_file, mut hashed, mut input_times, mut build_times) = (0u64, 0u64, 0u64, 0u64);
    let mut prog = ev::Progress::new("files");
    for (oi, ni) in new_by_old.iter().enumerate() {
        prog.at(oi as u64 + 1, old.inodes.len() as u64);
        let Some(ni) = *ni else { continue };
        let (o, n) = (&old.inodes[oi], &new.inodes[ni]);
        if matches!(o.kind, Kind::File) && matches!(n.kind, Kind::File) {
            if same_host_file(&o.data, &n.data) {
                same_file += 1;
            } else if o.size == n.size {
                hashed += 1;
                if content_hash(&old, oi)? != content_hash(&new, ni)? {
                    r.bad("content", format!("inode #{oi}"));
                }
            }
        }
        // the installer's times must come through; the build stamps its own time elsewhere (the host path: its clock)
        if n.mtime != crate::build::BUILD_TIME_NS {
            input_times += 1;
            if (o.mtime, o.ctime, o.btime) != (n.mtime, n.mtime, n.btime) {
                r.bad("time", format!("inode #{oi}: old m{} c{} b{} / new {}", o.mtime, o.ctime, o.btime, n.mtime));
            }
        } else {
            build_times += 1;
        }
    }
    ev::log(format!(
        "{} names old, {} new; {same_file} files are the same host file, {hashed} hashed; {input_times} inodes carry the installer's time, {build_times} the build's",
        dold.len(),
        dnew.len()
    ));
    importcheck_parity(&inputs, &aot, &mut r)?;
    for p in &r.problems {
        ev::warn(p.clone());
    }
    if let Some(dir) = a.path("images") {
        if r.problems.is_empty() {
            {
                let size = crate::build::container_size(&new);
                images(&dir, old, new, size, a.flag("keep"))?;
            }
        } else {
            ev::warn("images not compared: the trees differ".to_string());
        }
    }
    if !r.problems.is_empty() {
        bail!("the direct tree differs: {:?}", r.counts);
    }
    ev::log("the direct tree is the host tree's, name for name".to_string());
    Ok(())
}

/// Writes both volumes with the host tree's build-time stamps copied over and the same UUIDs, and compares them.
/// Sized as `build` sizes it, so the new one can be compared with a `--deterministic --image-from entries` build's.
fn images(dir: &Path, mut old: Tree, new: Tree, size: u64, keep: bool) -> Result<()> {
    std::fs::create_dir_all(dir)?;
    for (o, n) in old.inodes.iter_mut().zip(&new.inodes) {
        (o.mtime, o.ctime, o.btime, o.atime) = (n.mtime, n.ctime, n.btime, n.atime);
    }
    let opts = w::Opts {
        size: Some(size),
        vol_uuid: crate::build::TEST_VOL_UUID,
        nx_uuid: crate::build::TEST_NX_UUID,
        volname: "M27".into(),
        case_sensitive: false,
        role: 0,
        preboot: Some(crate::build::TEST_PREBOOT_UUID),
        gpt: false,
        time: Some(crate::build::BUILD_TIME_NS),
    };
    let mut sums = Vec::new();
    for (name, t) in [("old", &old), ("new", &new)] {
        ev::step("image", &format!("Writing the {name} volume"));
        let p = dir.join(format!("{name}.img"));
        let rep = w::write(t, &p, &opts)?;
        let mut h = Sha256::new();
        let mut f = std::fs::File::open(&p)?;
        let mut buf = vec![0u8; 8 << 20];
        loop {
            let n = f.read(&mut buf)?;
            if n == 0 {
                break;
            }
            h.update(&buf[..n]);
        }
        let sum = format!("{:x}", h.finalize());
        ev::log(format!("{name}: {} files, {} bytes of data, sha256 {sum}", rep.files, rep.data_bytes));
        sums.push(sum);
        if !keep && name == "new" {
            let _ = std::fs::remove_file(&p);
        }
    }
    if sums[0] != sums[1] {
        bail!("the two volumes differ (both kept in {})", dir.display());
    }
    // the same bytes: one copy is enough (--keep keeps the new one for apfsck and mounting)
    let _ = std::fs::remove_file(dir.join("old.img"));
    ev::log("the two volumes are byte for byte the same".to_string());
    Ok(())
}

/// importcheck asked through the entry lists answers as it does on the host tree: the same cache files, and the
/// same "does the root ship this" for every install name the m27aot builds link and every path of the system volume.
fn importcheck_parity(inputs: &Path, aot: &Path, r: &mut Report) -> Result<()> {
    use crate::importcheck::{install_names, shipped_answers, Inputs};
    use anathema_media::m27::Store;
    ev::step("importcheck", "Comparing importcheck on the host tree and on the entry lists");
    let (ch, lh) = crate::root::check_inputs(inputs, Store::Tree)?;
    let (cp, lp) = crate::root::check_inputs(inputs, Store::Blobs)?;
    // as sets: the host lists a folder in its own order, the cache loader sorts the names anyway
    let names = |c: &Vec<Vec<(String, crate::inputs::Loc)>>| c.iter().map(|s| s.iter().filter(|(n, _)| n.starts_with("dyld_shared_cache_x86_64")).map(|(n, _)| n.clone()).collect::<std::collections::BTreeSet<_>>()).collect::<Vec<_>>();
    if names(&ch) != names(&cp) {
        r.bad("importcheck-caches", format!("host {:?} / entries {:?}", names(&ch), names(&cp)));
    }
    let mut asked: Vec<String> = Vec::new();
    for line in std::fs::read_to_string(aot.join("list.tsv"))?.lines() {
        if let Some((_, f)) = line.split_once('\t') {
            asked.extend(install_names(&std::fs::read(aot.join(f))?));
        }
    }
    let system = crate::inputs::Part::load(inputs, "system")?;
    asked.extend(system.order.iter().map(|p| format!("/{p}")));
    asked.sort();
    asked.dedup();
    let aot_paths = std::collections::HashSet::new();
    let host = shipped_answers(&Inputs { caches: ch, layers: lh, aot_paths: aot_paths.clone(), m27aot: PathBuf::new() }, &asked)?;
    let list = shipped_answers(&Inputs { caches: cp, layers: lp, aot_paths, m27aot: PathBuf::new() }, &asked)?;
    let mut differ = 0;
    for ((n, a), b) in asked.iter().zip(&host).zip(&list) {
        if a != b {
            differ += 1;
            r.bad("importcheck", format!("{n}: host {a:?} / entries {b:?}"));
        }
    }
    ev::log(format!("importcheck: {} paths asked both ways, {differ} answers differ", asked.len()));
    Ok(())
}

fn account_of(tree: &Path, creds: &Path) -> Result<anathema_rootapply::Fixed> {
    let user = std::fs::read_to_string(creds.join("user")).context("reading creds/user")?.trim().to_string();
    let p = tree.join(format!("private/var/db/dslocal/nodes/Default/users/{user}.plist"));
    let v = plist::Value::from_file(&p).with_context(|| format!("reading {}", p.display()))?;
    let d = v.as_dictionary().context("user record is not a dictionary")?;
    let first = |k: &str| d.get(k).and_then(|x| x.as_array()).and_then(|a| a.first()).cloned();
    let uuid = first("generateduid").and_then(|x| x.as_string().map(str::to_string));
    let now = first("accountPolicyData")
        .and_then(|x| x.as_data().map(<[u8]>::to_vec))
        .and_then(|b| plist::Value::from_reader(std::io::Cursor::new(b)).ok())
        .and_then(|x| x.as_dictionary().and_then(|d| d.get("creationTime")).and_then(|t| t.as_real()));
    Ok(anathema_rootapply::Fixed { uuid, now })
}
