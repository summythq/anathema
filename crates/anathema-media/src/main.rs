use anathema_media::readat::{FileAt, ReadAt};
use anathema_media::{aea, apfs, apfs_tree, apfs_tree_write, dsc, download, feed, hash, http, im4p, manifest, tahoe, zip};
use anyhow::{bail, Context, Result};
use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};

/// Options that take no value (an optional 0 or 1 right after them is read as one).
const SWITCHES: [&str; 2] = ["autologin", "bluetoothd"];

struct Args {
    pos: Vec<String>,
    opts: Vec<(String, String)>,
}

impl Args {
    fn parse(raw: &[String]) -> Self {
        let mut pos = Vec::new();
        let mut opts = Vec::new();
        let mut i = 0;
        while i < raw.len() {
            if let Some(name) = raw[i].strip_prefix("--") {
                // a switch: --autologin alone, or --autologin 0 / --autologin 1
                if SWITCHES.contains(&name) {
                    let v = raw.get(i + 1).filter(|v| *v == "0" || *v == "1");
                    opts.push((name.to_string(), v.cloned().unwrap_or_else(|| "1".into())));
                    i += 1 + v.is_some() as usize;
                    continue;
                }
                let v = raw.get(i + 1).cloned().unwrap_or_default();
                opts.push((name.to_string(), v));
                i += 2;
            } else {
                pos.push(raw[i].clone());
                i += 1;
            }
        }
        Self { pos, opts }
    }
    fn opt(&self, name: &str) -> Option<&str> {
        self.opts.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
    }
    /// A switch given on the command line (and not turned off with 0).
    fn switch(&self, name: &str) -> bool {
        self.opt(name).is_some_and(|v| v != "0")
    }
    fn product(&self) -> &str {
        self.opt("product").unwrap_or(feed::DEFAULT_PRODUCT)
    }
}

fn open_source(s: &str) -> Result<Box<dyn ReadAt>> {
    if s.starts_with("http://") || s.starts_with("https://") {
        Ok(Box::new(http::Remote::open(http::client()?, s)?))
    } else if let Some(spec) = s.strip_prefix("nbd:") {
        Ok(Box::new(anathema_media::nbd::NbdAt::open(spec)?))
    } else {
        Ok(Box::new(FileAt::open(Path::new(s)).with_context(|| format!("opening {s}"))?))
    }
}

fn resolve_source(a: &Args) -> Result<String> {
    if let Some(s) = a.pos.first() {
        return Ok(s.clone());
    }
    let all = feed::fetch_feed()?;
    let c = feed::pick(&all, a.product(), a.opt("build")).context("no matching restore in the feed")?;
    Ok(c.url.clone())
}

fn out_dir(a: &Args) -> Result<PathBuf> {
    let explicit = a.opt("out").is_some();
    let dir = a.opt("out").map(PathBuf::from).unwrap_or_else(download::default_out);
    download::guard_out(&dir, explicit)?;
    Ok(dir)
}

fn progress(label: &'static str) -> impl FnMut(u64) {
    let mut last = std::time::Instant::now();
    move |n| {
        if last.elapsed() > std::time::Duration::from_secs(2) {
            eprint!("\r{label} {:.2} GB   ", n as f64 / 1e9);
            last = std::time::Instant::now();
        }
    }
}

fn member_bytes(z: &zip::Zip, name: &str) -> Result<Vec<u8>> {
    z.read(name)
}

fn load_manifest(z: &zip::Zip) -> Result<manifest::Manifest> {
    manifest::parse(&member_bytes(z, "BuildManifest.plist")?)
}

fn identity<'a>(m: &'a manifest::Manifest, a: &Args) -> Result<&'a manifest::Identity> {
    let class = match a.opt("class") {
        Some(c) => c.to_string(),
        None => manifest::device_class(a.product())
            .context("unknown device class for product, pass --class")?
            .to_string(),
    };
    m.select(&class, a.opt("variant"))
}

fn pick_volume<'a>(c: &'a apfs::Container, a: &Args) -> Result<apfs::Volume<'a>> {
    let index = match a.opt("volume") {
        Some(v) => v.parse::<usize>()?,
        None => {
            let vols = c.volumes()?;
            vols.iter().find(|v| v.role == 1).or(vols.first()).context("container has no volumes")?.index
        }
    };
    let live = c.open_volume(index)?;
    match a.opt("snapshot") {
        Some("live") => Ok(live),
        Some(x) => live.at_snapshot(x.parse()?),
        None => match live.latest_snapshot()? {
            Some(s) => Ok(s),
            None => Ok(live),
        },
    }
}

struct Sha256Sink(sha2::Sha256);
impl Write for Sha256Sink {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        sha2::Digest::update(&mut self.0, b);
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn apfs_export(v: &apfs::Volume, outd: &Path, manifest: &Path) -> Result<()> {
    use base64::Engine;
    use serde_json::{json, Map, Value};
    let t0 = std::time::Instant::now();
    std::fs::create_dir_all(outd)?;
    let mut mf = BufWriter::new(File::create(manifest)?);
    let (mut nd, mut nf, mut nl, mut nh, mut no, mut bytes) = (0u64, 0u64, 0u64, 0u64, 0u64, 0u64);
    let mut seen: std::collections::HashMap<u64, String> = std::collections::HashMap::new();
    let mut stack = vec![(String::new(), 2u64)];
    while let Some((path, id)) = stack.pop() {
        let ino = v.inode(id)?;
        let t = match ino.mode & 0xf000 {
            0x4000 => "d",
            0x8000 => "f",
            0xa000 => "l",
            0x2000 => "c",
            0x6000 => "b",
            0x1000 => "p",
            0xc000 => "s",
            m => bail!("{path}: unknown file type {m:#x}"),
        };
        let dest = outd.join(&path);
        let mut o = Map::new();
        o.insert("p".into(), json!(path));
        o.insert("t".into(), json!(t));
        let hard = t != "d" && ino.nlink > 1;
        if let (true, Some(prev)) = (hard, seen.get(&id)) {
            o.insert("h".into(), json!(prev));
            let src = outd.join(prev);
            if std::fs::hard_link(&src, &dest).is_err() {
                std::fs::copy(&src, &dest)?;
            }
            nh += 1;
            writeln!(mf, "{}", Value::Object(o))?;
            continue;
        }
        if hard {
            seen.insert(id, path.clone());
        }
        o.insert("u".into(), json!(ino.uid));
        o.insert("g".into(), json!(ino.gid));
        o.insert("m".into(), json!(ino.mode & 0o7777));
        let fl = ino.bsd_flags & !0x20;
        if fl != 0 {
            o.insert("fl".into(), json!(fl));
        }
        o.insert("mt".into(), json!(ino.mtime));
        o.insert("ct".into(), json!(ino.ctime));
        o.insert("bt".into(), json!(ino.btime));
        o.insert("at".into(), json!(ino.atime));
        match t {
            "d" => {
                nd += 1;
                std::fs::create_dir_all(&dest)?;
            }
            "l" => {
                nl += 1;
                let target = v.readlink(&ino)?;
                #[cfg(unix)]
                std::os::unix::fs::symlink(&target, &dest)?;
                o.insert("l".into(), json!(target));
            }
            "f" => {
                nf += 1;
                let n = export_file(v, &ino, &dest).with_context(|| format!("exporting {path}"))?;
                bytes += n;
                o.insert("sz".into(), json!(n));
            }
            _ => {
                no += 1;
                if let Some(r) = ino.rdev {
                    o.insert("rd".into(), json!(r));
                }
            }
        }
        let mut x = Map::new();
        for (name, val) in v.xattrs(id)? {
            if name == "com.apple.fs.symlink" || (ino.compressed() && (name == "com.apple.decmpfs" || name == "com.apple.ResourceFork")) {
                continue;
            }
            x.insert(name, json!(base64::engine::general_purpose::STANDARD.encode(val)));
        }
        if !x.is_empty() {
            o.insert("x".into(), Value::Object(x));
        }
        writeln!(mf, "{}", Value::Object(o))?;
        if t == "d" {
            let mut e = v.list_dir(id)?;
            e.sort_by(|x, y| y.name.cmp(&x.name));
            for d in e {
                stack.push((if path.is_empty() { d.name } else { format!("{path}/{}", d.name) }, d.id));
            }
        }
    }
    mf.flush()?;
    eprintln!("{nd} dirs, {nf} files, {nl} symlinks, {nh} hardlinks, {no} other, {bytes} bytes, {:.1}s", t0.elapsed().as_secs_f64());
    Ok(())
}

/// Writes a file, seeking over all-zero 64 KiB chunks so the output stays sparse.
fn export_file(v: &apfs::Volume, ino: &apfs::Inode, dest: &Path) -> Result<u64> {
    use std::io::{Seek, SeekFrom};
    struct Sparse {
        f: File,
        pos: u64,
        buf: Vec<u8>,
    }
    const CH: usize = 64 << 10;
    impl Sparse {
        fn flush_chunk(&mut self, n: usize) -> std::io::Result<()> {
            if self.buf[..n].iter().all(|&b| b == 0) {
                self.f.seek(SeekFrom::Current(n as i64))?;
            } else {
                self.f.write_all(&self.buf[..n])?;
            }
            self.pos += n as u64;
            Ok(())
        }
    }
    impl Write for Sparse {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            let mut rest = b;
            while !rest.is_empty() {
                let room = CH - self.buf.len();
                let n = room.min(rest.len());
                self.buf.extend_from_slice(&rest[..n]);
                rest = &rest[n..];
                if self.buf.len() == CH {
                    self.flush_chunk(CH)?;
                    self.buf.clear();
                }
            }
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut s = Sparse { f: File::create(dest)?, pos: 0, buf: Vec::with_capacity(CH) };
    let n = v.write_file(ino, &mut s, &mut |_| {})?;
    let tail = s.buf.len();
    if tail > 0 {
        s.flush_chunk(tail)?;
    }
    s.f.set_len(s.pos)?;
    Ok(n)
}

fn run(args: Vec<String>) -> Result<()> {
    let cmd = args.first().map(String::as_str).unwrap_or("help");
    let a = Args::parse(&args[1.min(args.len())..]);
    match cmd {
        "list" => {
            let all = feed::fetch_feed()?;
            let list = feed::for_product(&all, a.product());
            if list.is_empty() {
                bail!("the feed has no restore for {}", a.product());
            }
            for (i, c) in list.iter().enumerate() {
                println!("{} {} {} {} sha1={}", if i == 0 { "*" } else { " " }, c.version, c.build, c.url, c.sha1);
            }
        }
        "products" => {
            let all = feed::fetch_feed()?;
            let mut p: Vec<_> = all.iter().map(|c| c.product.as_str()).collect();
            p.dedup();
            println!("{}", p.join(" "));
        }
        "resolve" => {
            let all = feed::fetch_feed()?;
            let c = feed::pick(&all, a.product(), a.opt("build")).context("no matching restore")?;
            println!("{}", c.url);
        }
        "download" => {
            let all = feed::fetch_feed()?;
            let c = feed::pick(&all, a.product(), a.opt("build")).context("no matching restore")?;
            let dir = out_dir(&a)?;
            eprintln!("{} {} {} -> {}", c.product, c.version, c.build, dir.display());
            let path = download::download(&c.url, &dir, (!c.sha1.is_empty()).then_some(c.sha1.as_str()))?;
            println!("{}", path.display());
        }
        "kdk" => {
            let sub = a.pos.first().map(String::as_str).unwrap_or("");
            match sub {
                "fetch" => {
                    let build = a.pos.get(1).context("usage: kdk fetch <build> [--out DIR]")?;
                    let k = anathema_media::kdk::pin::by_build(build).with_context(|| format!("no pinned KDK {build}"))?;
                    let dir = a.opt("out").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."));
                    let target = dir.join(k.url.rsplit('/').next().unwrap());
                    let mut last = std::time::Instant::now();
                    download::download_verified(k.url, &target, k.size, k.sha256, &mut |have, len| {
                        if last.elapsed().as_secs() >= 2 {
                            eprint!("\r{:5.1}%  {:.2} / {:.2} GB   ", have as f64 * 100.0 / len.max(1) as f64, have as f64 / 1e9, len as f64 / 1e9);
                            last = std::time::Instant::now();
                        }
                    })?;
                    eprintln!();
                    println!("{}", target.display());
                }
                "extract" => {
                    let (Some(dmg), Some(out)) = (a.pos.get(1), a.pos.get(2)) else { bail!("usage: kdk extract <dmg> <outdir>") };
                    let mut last = std::time::Instant::now();
                    let r = anathema_media::kdk::extract::extract(Path::new(dmg), Path::new(out), &mut |done, total| {
                        if last.elapsed().as_secs() >= 2 {
                            eprint!("\r{:5.1}%   ", done as f64 * 100.0 / total.max(1) as f64);
                            last = std::time::Instant::now();
                        }
                    })?;
                    eprintln!();
                    println!("{} files, {} bytes, longest path {}", r.files, r.bytes, r.longest_path);
                }
                _ => bail!("usage: kdk fetch <25G342|26C60> [--out DIR] | kdk extract <dmg> <outdir>"),
            }
        }
        "ls" => {
            let src = open_source(&resolve_source(&a)?)?;
            let z = zip::Zip::open(&*src)?;
            for e in &z.entries {
                println!("{:>14} {:>14} {}", e.size, e.csize, e.name);
            }
        }
        "manifest" => {
            let src = open_source(&resolve_source(&a)?)?;
            let z = zip::Zip::open(&*src)?;
            let m = load_manifest(&z)?;
            println!("build {} version {}", m.build, m.version);
            println!("products {}", m.products.join(" "));
            let id = identity(&m, &a)?;
            println!("identity class={} variant={} chip={} board={}", id.device_class, id.variant, id.chip, id.board);
            for c in &id.components {
                println!("  {:<28} {}", c.name, c.path);
            }
        }
        "im4p" => {
            let (member, out) = (a.pos.get(1).context("usage: im4p <ipsw> <member> [out]")?, a.pos.get(2));
            let src = open_source(&a.pos[0])?;
            let z = zip::Zip::open(&*src)?;
            let (im, data) = im4p::decode(&member_bytes(&z, member)?)?;
            println!("type {} desc {:?} payload {} bytes -> {} bytes compression {:?}", im.kind, im.desc, im.payload.len(), data.len(), im.compression);
            if let Ok(mo) = im4p::parse_macho(&data) {
                println!("mach-o cpu {:#x} filetype {:#x} ncmds {} fileset entries {}", mo.cpu, mo.filetype, mo.ncmds, mo.entries.len());
                for e in mo.entries.iter().take(8) {
                    println!("  {e}");
                }
            } else if let Ok(t) = im4p::parse_devicetree(&data) {
                let mut s = String::new();
                t.dump(0, &mut s);
                for l in s.lines().take(40) {
                    println!("{l}");
                }
            }
            if let Some(o) = out {
                std::fs::write(o, &data)?;
            }
        }
        "aea-info" => {
            let member = a.pos.get(1).context("usage: aea-info <ipsw> <member>")?;
            let src = open_source(&a.pos[0])?;
            let z = zip::Zip::open(&*src)?;
            let e = z.find(member).context("member not found")?.clone();
            let h = aea::read_header(&mut z.reader(&e)?)?;
            println!("profile {} size {}", h.profile, e.size);
            for (k, v) in &h.fields {
                if v.len() < 200 && v.iter().all(|b| (0x20..0x7f).contains(b)) {
                    println!("  {k} = {}", String::from_utf8_lossy(v));
                } else {
                    println!("  {k} = <{} bytes sha256 {}>", v.len(), &hash::sha256(v)[..16]);
                }
            }
        }
        "decrypt" => {
            let member = a.pos.get(1).context("usage: decrypt <ipsw> <member> --out <file>")?;
            let outp = a.opt("out").context("--out <file> is required")?;
            let src = open_source(&a.pos[0])?;
            let z = zip::Zip::open(&*src)?;
            let e = z.find(member).context("member not found")?.clone();
            let h = aea::read_header(&mut z.reader(&e)?)?;
            let pem = aea::fetch_key_pem(&h)?;
            let key = aea::archive_key(&h, &pem)?;
            let mut out = BufWriter::with_capacity(4 << 20, File::create(outp)?);
            let mut last = std::time::Instant::now();
            let n = aea::decrypt(&key, &mut z.reader(&e)?, &mut out, &mut |w, t| {
                if last.elapsed() > std::time::Duration::from_secs(2) {
                    eprint!("\rdecrypting {:5.1}%", w as f64 * 100.0 / t as f64);
                    last = std::time::Instant::now();
                }
            })?;
            out.flush()?;
            eprintln!();
            println!("{n} bytes -> {outp}");
        }
        "root-apply" => anathema_rootapply::run(&args[1..])?,
        "volumes" => {
            let img = a.pos.first().context("usage: volumes <image>")?;
            let c = apfs::Container::open(open_source(img)?)?;
            println!("block size {} xid {} volumes {}", c.bs, c.xid, c.volume_count());
            for v in c.volumes()? {
                println!("[{}] {:?} role {:#x} incompat {:#x} sealed {} snapshots {}", v.index, v.name, v.role, v.incompat, v.sealed, v.snapshots.len());
                for s in &v.snapshots {
                    println!("      xid {} {:?}", s.xid, s.name);
                }
            }
        }
        "m27-untar" => {
            // tar (file or - for stdin) -> directory tree as an ordinary user + owner/mode into the meta.json
            use anathema_media::m27_apply as m;
            let src = a.pos.first().context("usage: m27-untar <tar|-> --out DIR [--meta meta.json]")?;
            let out = a.opt("out").context("--out DIR is required")?;
            let mut t = m::Tree::new(Path::new(out));
            if let Some(mp) = a.opt("meta") {
                if Path::new(mp).exists() {
                    t.load_meta(&std::fs::read_to_string(mp)?)?;
                }
            }
            let mut rd: Box<dyn std::io::Read> = if src == "-" { Box::new(std::io::stdin().lock()) } else { Box::new(std::io::BufReader::new(File::open(src)?)) };
            let st = m::untar(&mut *rd, &mut t)?;
            if let Some(mp) = a.opt("meta") {
                std::fs::write(mp, t.meta_json())?;
            }
            println!("{st:?}, {} meta entries", t.meta.len());
        }
        "m27-apply" => {
            // the guest-free replacement for pipeline/guest/apply.sh, on a tree before apfs-mkfs --from-dir
            use anathema_media::m27_apply as m;
            let root = a.pos.first().context("usage: m27-apply <tree> --payload DIR [--meta meta.json] [--donor-dslocal DIR] [--uuid U] [--creation-time SECS] [--autologin]")?;
            let mut t = m::Tree::new(Path::new(root));
            if let Some(mp) = a.opt("meta") {
                if Path::new(mp).exists() {
                    t.load_meta(&std::fs::read_to_string(mp)?)?;
                }
            }
            let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?.as_secs_f64();
            let cfg = m::Cfg {
                payload: a.opt("payload").context("--payload DIR is required")?.into(),
                uid: 501,
                gid: 20,
                uuid: a.opt("uuid").map(Into::into),
                creation_time: a.opt("creation-time").map(str::parse).transpose()?,
                donor_dslocal: a.opt("donor-dslocal").map(Into::into),
                // TEST BUILDS ONLY, off unless asked: --autologin, or M27_AUTOLOGIN=1 in the environment
                autologin: a.switch("autologin") || std::env::var("M27_AUTOLOGIN").is_ok_and(|v| v == "1"),
                bluetoothd: a.switch("bluetoothd") || std::env::var("M27_BLUETOOTHD").is_ok_and(|v| v == "1"),
            };
            m::apply(&mut t, &cfg, now)?;
            if let Some(mp) = a.opt("meta") {
                std::fs::write(mp, t.meta_json())?;
            }
        }
        "m27-trust-cache" => {
            // step 81, after m27-apply: the cdhashes AnathemaAMFI answers AMFI call 95 from (anchor apple)
            use anathema_media::trustcache as tc;
            let usage = "usage: m27-trust-cache <tree | --image DISK|nbd:SOCKET> --uuid UUID --aot-list list.tsv --orig-root DIR --out FILE [--report FILE] [--jobs N]";
            let uuid = tc::parse_uuid(a.opt("uuid").context(usage)?)?;
            let aot = tc::read_aot(Path::new(a.opt("aot-list").context(usage)?))?;
            let out = a.opt("out").context(usage)?;
            let jobs = a.opt("jobs").map(str::parse).transpose()?.unwrap_or(4);
            // the extracted 27.3 system: patched Apple binaries are listed only when it has their original
            let orig = Path::new(a.opt("orig-root").context(usage)?);
            anyhow::ensure!(orig.join("System/Library/CoreServices").is_dir(), "--orig-root {}: not an extracted 27.3 system", orig.display());
            let (entries, rows) = match a.opt("image") {
                // a disk the install guest wrote
                Some(spec) => tc::build(&tc::Written(|| anathema_media::apfs::open_disk(open_source(spec)?)), &aot, Some(orig), jobs)?,
                None => tc::build(Path::new(a.pos.first().context(usage)?), &aot, Some(orig), jobs)?,
            };
            let bytes = tc::encode(&uuid, &entries)?;
            let (_, check) = tc::decode(&bytes)?;
            std::fs::write(out, &bytes)?;
            if let Some(r) = a.opt("report") {
                std::fs::write(r, tc::report(&rows))?;
            }
            let count = |c: tc::Class| rows.iter().filter(|r| r.class == c).count();
            let out_n = rows.iter().filter(|r| matches!(r.class, tc::Class::Out(_))).count();
            println!(
                "trust cache {out}: {} entries, build {}; slices: {} m27aot, {} Apple unchanged, {} Apple patched by us, {out_n} left out",
                check.len(),
                tc::uuid_text(&uuid),
                count(tc::Class::M27aot),
                count(tc::Class::Apple),
                count(tc::Class::ApplePatched)
            );
        }
        "trust-cache-embed" => {
            // step 83: into a kernel collection (or a prebuilt AnathemaAMFI) that was made without a list
            let [f, list] = &a.pos[..] else { anyhow::bail!("usage: trust-cache-embed <xkc.bin | AnathemaAMFI> <list>") };
            let mut image = std::fs::read(f)?;
            anathema_media::trustcache::embed(&mut image, &std::fs::read(list)?).with_context(|| f.clone())?;
            std::fs::write(f, image)?;
            println!("{list} is in {f}");
        }
        "trust-cache-info" => {
            // checks a trust cache file as AnathemaAMFI does; with --uuid also that it belongs to that system
            use anathema_media::trustcache as tc;
            let f = a.pos.first().context("usage: trust-cache-info <file> [--uuid UUID]")?;
            let (uuid, v) = tc::decode(&std::fs::read(f)?).with_context(|| format!("{f}: rejected"))?;
            let n = |fl: u8| v.iter().filter(|e| e.flags & fl != 0).count();
            println!(
                "{f}: ANTC v{} build {} entries {} (m27aot {}, apple {}, apple patched {})",
                tc::VERSION,
                tc::uuid_text(&uuid),
                v.len(),
                n(tc::FLAG_M27AOT),
                n(tc::FLAG_APPLE),
                n(tc::FLAG_APPLE_PATCHED)
            );
            if let Some(want) = a.opt("uuid") {
                anyhow::ensure!(tc::parse_uuid(want)? == uuid, "{f} is for build {}, not {want}", tc::uuid_text(&uuid));
            }
        }
        "m27-headless" => {
            // M27_HEADLESS=1 in 81-install-host.sh, after m27-apply: GUI jobs off, boot marker, optional nocry-adbd
            use anathema_media::m27_apply as m;
            let root = a.pos.first().context("usage: m27-headless <tree> [--meta meta.json] [--adbd BIN --adbd-on /dev/cu.X|ADDR:PORT [--adbd-verbose 1]]")?;
            let mut t = m::Tree::new(Path::new(root));
            if let Some(mp) = a.opt("meta") {
                if Path::new(mp).exists() {
                    t.load_meta(&std::fs::read_to_string(mp)?)?;
                }
            }
            let args = match (a.opt("adbd"), a.opt("adbd-on")) {
                (Some(_), Some(on)) => Some(m::adbd_args(on, a.opt("adbd-verbose") == Some("1"))?),
                (None, None) => None,
                _ => anyhow::bail!("--adbd and --adbd-on go together"),
            };
            let adbd = a.opt("adbd").zip(args.as_deref()).map(|(b, v)| (Path::new(b), v));
            m::headless(&mut t, adbd)?;
            if let Some(mp) = a.opt("meta") {
                std::fs::write(mp, t.meta_json())?;
            }
        }
        "apfs-edit" => anathema_media::apfs_edit::cli::run(&args[1..])?,
        "apfs-mkfs" => {
            use anathema_media::apfs_write as w;
            let out = a.pos.first().context("usage: apfs-mkfs <out.img> [--blocks N] [--name M27] [--uuid U] [--preboot no] [--demo | --from-dir DIR [--owner U:G|keep] [--meta meta.json]]")?;
            let blocks = a.opt("blocks").map(str::parse::<u64>).transpose()?.unwrap_or(w::REF_BLOCKS);
            let time_ns = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?.as_nanos() as u64;
            let uuid = |seed: &str| -> [u8; 16] {
                let h = <sha2::Sha256 as sha2::Digest>::digest(format!("{seed}{time_ns}{}", std::process::id()));
                let mut u = [0u8; 16];
                u.copy_from_slice(&h[..16]);
                u[6] = u[6] & 0x0F | 0x40;
                u[8] = u[8] & 0x3F | 0x80;
                u
            };
            let vol_uuid = match a.opt("uuid") {
                Some(s) => {
                    let hex: String = s.chars().filter(|c| *c != '-').collect();
                    if hex.len() != 32 || !hex.is_ascii() {
                        bail!("--uuid needs 32 hex digits");
                    }
                    let mut u = [0u8; 16];
                    for (i, b) in u.iter_mut().enumerate() {
                        *b = u8::from_str_radix(&hex[2 * i..2 * i + 2], 16)?;
                    }
                    u
                }
                None => uuid("vol"),
            };
            // an empty Preboot volume next to the system, as on every Mac (see Params::preboot), when the container has a
            // second volume slot (from 512 MiB on); --preboot no leaves it out
            let preboot = match a.opt("preboot") {
                Some("no") => None,
                None => (w::Layout::new(blocks)?.max_fs >= 2).then(|| uuid("preboot")),
                Some(x) => anyhow::bail!("--preboot takes only no, not {x:?}"),
            };
            let p = w::Params { blocks, name: a.opt("name").unwrap_or("M27").to_string(), vol_uuid, cont_uuid: uuid("container"), time_ns, sparse: true, preboot };
            let f = File::create(out)?;
            if let Err(e) = anathema_media::sparse::mark(&f) {
                eprintln!("warning: could not mark {out} sparse ({e}); the file may take its full size on NTFS");
            }
            let t0 = std::time::Instant::now();
            let built = (|| -> Result<w::Summary> {
            f.set_len(blocks.checked_mul(w::BS as u64).context("--blocks is too large")?)?; // sparse: only written blocks take space
            let s = if let Some(dir) = a.opt("from-dir") {
                {
                    // --owner U:G forces the owner of everything (default 0:0), --owner keep keeps the host ids
                    let owner = match a.opt("owner").unwrap_or("0:0") {
                        "keep" => None,
                        o => {
                            let (u, g) = o.split_once(':').context("--owner needs U:G or keep")?;
                            Some((u.parse()?, g.parse()?))
                        }
                    };
                    let mut d = w::DirTree::new(Path::new(dir), owner);
                    if let Some(m) = a.opt("meta") {
                        d.load_overrides(&std::fs::read_to_string(m).with_context(|| format!("reading {m}"))?)?;
                    }
                    let (_, s) = w::mkfs(f, &p, &mut d)?;
                    for x in d.skipped.iter().take(20) {
                        eprintln!("skipped (not a file, directory or symlink): {x}");
                    }
                    if d.hardlink_copies > 0 {
                        eprintln!("{} extra hard links stored as independent copies", d.hardlink_copies);
                    }
                    s
                }
            } else if args.iter().any(|x| x == "--demo") {
                w::mkfs(f, &p, &mut w::demo_tree(time_ns))?.1
            } else {
                w::mkfs(f, &p, &mut w::MemTree::new(time_ns))?.1
            };
            Ok(s)
            })();
            // a failed build must not leave a half-written image behind
            let s = match built {
                Ok(s) => s,
                Err(e) => {
                    let _ = std::fs::remove_file(out);
                    return Err(e);
                }
            };
            let u = s.vol_uuid;
            println!(
                "{out}: {blocks} blocks, {} used, {} free, {} files, {} dirs, {} symlinks, {} xattrs ({} streams), {} compressed, {:.1}s, volume UUID {}",
                s.used_blocks,
                s.free_blocks,
                s.stats.files,
                s.stats.dirs,
                s.stats.symlinks,
                s.stats.xattrs,
                s.stats.xattr_streams,
                s.stats.compressed,
                t0.elapsed().as_secs_f64(),
                format!("{:02X}{:02X}{:02X}{:02X}-{:02X}{:02X}-{:02X}{:02X}-{:02X}{:02X}-{:02X}{:02X}{:02X}{:02X}{:02X}{:02X}", u[0], u[1], u[2], u[3], u[4], u[5], u[6], u[7], u[8], u[9], u[10], u[11], u[12], u[13], u[14], u[15])
            );
        }
        "fsls" => {
            let img = a.pos.first().context("usage: fsls <image> [path]")?;
            let c = apfs::Container::open(open_source(img)?)?;
            let v = pick_volume(&c, &a)?;
            let path = a.pos.get(1).map(String::as_str).unwrap_or("/");
            let ino = v.lookup(path, true)?;
            if ino.is_dir() {
                let mut e = v.list_dir(ino.id)?;
                e.sort_by(|x, y| x.name.cmp(&y.name));
                for d in e {
                    let i = v.inode(d.id)?;
                    println!("{} {:>12} {}", d.kind_char(), i.logical_size(), d.name);
                }
            } else {
                println!("{} {} bytes mode {:o}", path, ino.logical_size(), ino.mode);
            }
        }
        "fsmanifest" => {
            let img = a.pos.first().context("usage: fsmanifest <image> [--volume N] [--snapshot live|XID]")?;
            let c = apfs::Container::open(open_source(img)?)?;
            let v = pick_volume(&c, &a)?;
            let out = std::io::stdout();
            let mut out = BufWriter::new(out.lock());
            writeln!(out, "path\ttype\tmode\tsize\tsha256_or_target")?;
            let mut stack = vec![(String::new(), 2u64)];
            while let Some((dir, id)) = stack.pop() {
                for d in v.list_dir(id)? {
                    let path = format!("{dir}/{}", d.name);
                    let i = v.inode(d.id)?;
                    if i.is_dir() {
                        writeln!(out, "{path}\td\t{:o}\t0\t", i.mode & 0o7777)?;
                        stack.push((path, d.id));
                    } else if i.is_symlink() {
                        writeln!(out, "{path}\tl\t{:o}\t0\t{}", i.mode & 0o7777, v.readlink(&i).unwrap_or_default())?;
                    } else if i.is_file() {
                        let mut h = Sha256Sink(<sha2::Sha256 as sha2::Digest>::new());
                        match v.write_file(&i, &mut h, &mut |_| {}) {
                            Ok(n) => writeln!(out, "{path}\tf\t{:o}\t{n}\t{}", i.mode & 0o7777, hash::hex(&sha2::Digest::finalize(h.0)))?,
                            Err(e) => {
                                // not decodable here: hash the stored form (decmpfs header + resource fork) so images still compare exactly
                                let mut raw = Sha256Sink(<sha2::Sha256 as sha2::Digest>::new());
                                for x in ["com.apple.decmpfs", "com.apple.ResourceFork"] {
                                    if let Ok(Some(b)) = v.xattr(i.id, x) {
                                        raw.write_all(&b)?;
                                    }
                                }
                                writeln!(out, "{path}\tf\t{:o}\t{}\tRAW:{} ({e:#})", i.mode & 0o7777, i.logical_size(), hash::hex(&sha2::Digest::finalize(raw.0)))?
                            }
                        }
                    } else {
                        writeln!(out, "{path}\t?\t{:o}\t0\t", i.mode)?;
                    }
                }
            }
            out.flush()?;
        }
        "extract" => {
            let img = a.pos.first().context("usage: extract <image> <path> --out <file>")?;
            let path = a.pos.get(1).context("usage: extract <image> <path> --out <file>")?;
            let outp = a.opt("out").context("--out <file> is required")?;
            let c = apfs::Container::open(open_source(img)?)?;
            let v = pick_volume(&c, &a)?;
            let ino = v.lookup(path, true)?;
            if !ino.is_file() {
                bail!("{path} is not a regular file");
            }
            let mut out = BufWriter::with_capacity(4 << 20, File::create(outp)?);
            let n = v.write_file(&ino, &mut out, &mut progress("extracting"))?;
            out.flush()?;
            eprintln!();
            println!("{n} bytes -> {outp}");
        }
        "m27-index" => {
            // the pinned chunk index of a cryptex patch (crates/anathema-media/index/)
            let usage = "usage: m27-index <InstallAssistant.pkg|SharedSupport.dmg> --build BUILD --out FILE [--member MEMBER] [--skip PREFIX[,...]] [--work DIR]";
            let src = a.pos.first().context(usage)?;
            let member = a.opt("member").unwrap_or("AssetData/payloadv2/image_patches/cryptex-system-rosetta");
            let skip: Vec<String> = a.opt("skip").unwrap_or("System/Library/dyld/aot_shared_cache").split(',').filter(|x| !x.is_empty()).map(str::to_string).collect();
            let work = PathBuf::from(a.opt("work").unwrap_or("."));
            let ix = anathema_media::m27::make_patch_index(src, member, a.opt("build").context(usage)?, &skip, &work)?;
            std::fs::write(a.opt("out").context(usage)?, ix.format())?;
            let need: u64 = ix.chunks.iter().filter(|c| c.need).map(|c| c.stored + 16).sum();
            println!("{} chunks, {} needed ({:.3} GB of {:.3} GB)", ix.chunks.len(), ix.chunks.iter().filter(|c| c.need).count(), need as f64 / 1e9, ix.size as f64 / 1e9);
        }
        "kdk-index" => {
            let usage = "usage: kdk-index <KDK.dmg> --build BUILD --out FILE";
            let dmg = a.pos.first().context(usage)?;
            let ix = anathema_media::kdk::extract::make_index(Path::new(dmg), a.opt("build").context(usage)?)?;
            std::fs::write(a.opt("out").context(usage)?, ix.format())?;
            let plan = anathema_media::kdk::extract::index_plan(&ix);
            println!("{} chunks, {} needed; {:.3} GB of the {:.3} GB dmg in {} ranges", ix.chunks.len(), ix.chunks.iter().filter(|c| c.need).count(), plan.iter().map(|(a, b)| b - a).sum::<u64>() as f64 / 1e9, ix.size as f64 / 1e9, plan.len());
        }
        "kdk-extract-indexed" => {
            // the kernel and kexts through the pinned chunk index (checks an index against a full `kdk extract`)
            let usage = "usage: kdk-extract-indexed <KDK.dmg> <outdir>";
            let (dmg, outp) = (a.pos.first().context(usage)?, a.pos.get(1).context(usage)?);
            let name = Path::new(dmg).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let src: std::sync::Arc<dyn anathema_media::readat::ReadAt + Send + Sync> = std::sync::Arc::new(anathema_media::readat::FileAt::open(Path::new(dmg))?);
            let ix = anathema_media::chunkindex::find("kdk", &name, src.len()).context("no pinned chunk index for this KDK")?;
            let r = anathema_media::kdk::extract::extract_indexed(src, ix, Path::new(outp), &mut |_, _| {})?;
            println!("{} files, {} bytes", r.files, r.bytes);
        }
        "m27-extract" => {
            let usage = "usage: m27-extract <ipsw|url|image> --out DIR [--parts system,cryptex-os,cryptex-rosetta] [--as PART] [--work DIR] [--keep-going 1] [--systemos MEMBER] [--plan 1] [--filter PREFIX[,PREFIX...]] [--skip PART:PREFIX[,...]] [--store tree|blobs|packs] [--full-images 1]";
            let src = a.pos.first().context(usage)?;
            let plan = a.opt("plan").is_some_and(|v| v != "0");
            let outp = match a.opt("out") {
                Some(o) => PathBuf::from(o),
                None if plan => PathBuf::new(),
                None => bail!("{usage}"),
            };
            let opts = anathema_media::m27::ExtractOpts {
                parts: a.opt("parts").map(|p| p.split(',').filter(|x| !x.is_empty()).map(str::to_string).collect()).unwrap_or_default(),
                part_as: a.opt("as").map(str::to_string),
                work: a.opt("work").map(PathBuf::from),
                keep_going: a.opt("keep-going").is_some_and(|v| v != "0"),
                systemos: a.opt("systemos").map(str::to_string),
                plan,
                filter: a.opts.iter().filter(|(k, _)| k == "filter").flat_map(|(_, v)| v.split(',')).filter(|x| !x.is_empty()).map(str::to_string).collect(),
                skip: a.opts.iter().filter(|(k, _)| k == "skip").flat_map(|(_, v)| v.split(',')).filter_map(|x| x.split_once(':')).map(|(p, x)| (p.to_string(), x.to_string())).collect(),
                store: match a.opt("store") {
                    None | Some("tree") => anathema_media::m27::Store::Tree,
                    Some("blobs") => anathema_media::m27::Store::Blobs,
                    Some("packs") => anathema_media::m27::Store::Packs,
                    Some(o) => bail!("--store is tree or blobs, not {o}"),
                },
                full_images: a.opt("full-images").is_some_and(|v| v != "0"),
                cryptexes_first: a.opt("cryptexes-first").is_some_and(|v| v != "0"),
                on_file: None,
                place: None,
            };
            anathema_media::m27::extract(src, &outp, &opts)?;
        }
        "apfs-mkimage" => {
            let usage = "usage: apfs-mkimage <tree> <manifest|-> <out.img> [--size 40G] [--uuid UUID] [--name M27] [--role none|system|data] [--case-sensitive 1] [--container-only 1]";
            let (tree_dir, man, outp) = match (a.pos.first(), a.pos.get(1), a.pos.get(2)) {
                (Some(t), Some(m), Some(o)) => (t, m, o),
                _ => bail!(usage),
            };
            let manifest = if man == "-" { Default::default() } else {
                apfs_tree::parse_manifest(&std::fs::read_to_string(man).with_context(|| format!("reading {man}"))?)?
            };
            let t = std::time::Instant::now();
            let (tree, ls) = apfs_tree::load(Path::new(tree_dir), &manifest)?;
            eprintln!("tree: {} inodes, {} entries ({} with manifest metadata, {} defaulted to root:wheel, {} manifest-only, {} manifest lines for missing paths ignored, {} stored decompressed)",
                tree.inodes.len(), tree.ents.len() + 1, ls.from_manifest, ls.defaulted, ls.manifest_only, ls.ignored, ls.decompressed);
            let size = match a.opt("size") { Some(s) => Some(parse_size(s)?), None => None };
            let vol_uuid = match a.opt("uuid") { Some(u) => apfs_tree_write::parse_uuid(u)?, None => apfs_tree_write::random_uuid(outp.as_bytes()) };
            let role = match a.opt("role").unwrap_or("none") {
                "none" => 0,
                "system" => 1,
                "data" => 0x40,
                r => bail!("unknown role {r}"),
            };
            let opts = apfs_tree_write::Opts {
                size,
                vol_uuid,
                nx_uuid: apfs_tree_write::random_uuid(&vol_uuid),
                volname: a.opt("name").unwrap_or("M27").to_string(),
                case_sensitive: a.opt("case-sensitive").is_some_and(|v| v == "1"),
                role,
                preboot: None,
                gpt: !a.opt("container-only").is_some_and(|v| v == "1"),
                time: None,
            };
            let r = apfs_tree_write::write(&tree, Path::new(outp), &opts)?;
            eprintln!("{} files, {} dirs, {} symlinks, {} other; {:.2} GB data ({:.2} GB sparse); {} of {} blocks used; {:.1}s",
                r.files, r.dirs, r.symlinks, r.other, r.data_bytes as f64 / 1e9, r.sparse_bytes as f64 / 1e9, r.used_blocks, r.container_blocks, t.elapsed().as_secs_f64());
            if r.part_offset > 0 {
                eprintln!("APFS partition at byte offset {}", r.part_offset);
            }
            println!("{}", apfs_tree_write::fmt_uuid(&opts.vol_uuid));
        }
        "apfs-export" => {
            let usage = "usage: apfs-export <image> <outdir> <manifest.jsonl> [--volume N] [--snapshot live|XID]";
            let (img, outd, mf) = (a.pos.first().context(usage)?, a.pos.get(1).context(usage)?, a.pos.get(2).context(usage)?);
            let c = apfs::open_image(Path::new(img))?;
            let v = pick_volume(&c, &a)?;
            apfs_export(&v, Path::new(outd), Path::new(mf))?;
        }
        "prepare" => {
            let src = open_source(&resolve_source(&a)?)?;
            let z = zip::Zip::open(&*src)?;
            let m = load_manifest(&z)?;
            let id = identity(&m, &a)?;
            let dir = out_dir(&a)?.join("images");
            std::fs::create_dir_all(&dir)?;
            for (comp, file) in [("KernelCache", "kernelcache.macho"), ("DeviceTree", "devicetree.bin")] {
                let path = id.path(comp).with_context(|| format!("no {comp} in identity"))?;
                let (_, data) = im4p::decode(&z.read(path)?)?;
                std::fs::write(dir.join(file), &data)?;
                println!("{comp}: {} bytes -> {}", data.len(), dir.join(file).display());
            }
            for (comp, file) in [("OS", "system.img"), ("Cryptex1,SystemOS", "cryptex-system.img"), ("Cryptex1,AppOS", "cryptex-app.img"), ("Cryptex1,RosettaOS", "cryptex-rosetta.img")] {
                let Some(path) = id.path(comp) else { continue };
                let target = dir.join(file);
                if target.exists() {
                    println!("{comp}: {} exists, skipped", target.display());
                    continue;
                }
                let e = z.find(path).with_context(|| format!("{path} missing from the archive"))?.clone();
                let part = dir.join(format!("{file}.part"));
                let mut out = BufWriter::with_capacity(4 << 20, File::create(&part)?);
                if path.ends_with(".aea") {
                    let h = aea::read_header(&mut z.reader(&e)?)?;
                    let key = aea::archive_key(&h, &aea::fetch_key_pem(&h)?)?;
                    let mut last = std::time::Instant::now();
                    aea::decrypt(&key, &mut z.reader(&e)?, &mut out, &mut |w, t| {
                        if last.elapsed() > std::time::Duration::from_secs(2) {
                            eprint!("
{comp}: decrypting {:5.1}%", w as f64 * 100.0 / t as f64);
                            last = std::time::Instant::now();
                        }
                    })?;
                } else {
                    z.copy_to(&e, &mut out, &mut progress("extracting"))?;
                }
                out.flush()?;
                drop(out);
                std::fs::rename(&part, &target)?;
                eprintln!();
                println!("{comp}: -> {}", target.display());
            }
        }
        "dsc-ls" => {
            let dir = a.pos.first().context("usage: dsc-ls <dir> [substring]")?;
            let d = dsc::Dsc::open(Path::new(dir), a.opt("prefix").unwrap_or("dyld_shared_cache_arm64e"))?;
            let needle = a.pos.get(1).map(String::as_str).unwrap_or("");
            for (addr, p) in d.find(needle) {
                println!("{addr:#x} {p}");
            }
        }
        "dsc-text" => {
            let dir = a.pos.first().context("usage: dsc-text <dir> <image substring> --out DIR")?;
            let needle = a.pos.get(1).context("usage: dsc-text <dir> <image substring> --out DIR")?;
            let outd = PathBuf::from(a.opt("out").context("--out DIR is required")?);
            std::fs::create_dir_all(&outd)?;
            let d = dsc::Dsc::open(Path::new(dir), a.opt("prefix").unwrap_or("dyld_shared_cache_arm64e"))?;
            let hit = d.find(needle).into_iter().find(|(_, p)| p.ends_with(needle.as_str())).or_else(|| d.find(needle).into_iter().next()).context("no such image")?;
            let secs = d.sections(hit.0)?;
            let text = secs.iter().find(|s| s.segment == "__TEXT" && s.name == "__text").context("no __text section")?;
            let base = hit.1.rsplit('/').next().unwrap_or("image");
            let bytes = d.read_vm(text.addr, text.size as usize)?;
            std::fs::write(outd.join(format!("{base}.bin")), &bytes)?;
            std::fs::write(outd.join(format!("{base}.addr")), format!("{:#x}
", text.addr))?;
            println!("{} __text {} bytes at {:#x}", hit.1, bytes.len(), text.addr);
        }
        "extract-member" => {
            let member = a.pos.get(1).context("usage: extract-member <ipsw> <member> --out <file>")?;
            let outp = a.opt("out").context("--out <file> is required")?;
            let src = open_source(&a.pos[0])?;
            let z = zip::Zip::open(&*src)?;
            let e = z.find(member).context("member not found")?.clone();
            let mut out = BufWriter::new(File::create(outp)?);
            let n = z.copy_to(&e, &mut out, &mut progress("extracting"))?;
            out.flush()?;
            eprintln!();
            println!("{n} bytes -> {outp}");
        }
        "basesystem-extract" => {
            let usage = "usage: basesystem-extract --dmg <SharedSupport.dmg|InstallAssistant.pkg|Install macOS.app> --out <raw.apfs> [--build 25G342|any]";
            let src = a.opt("dmg").or_else(|| a.opt("src")).context(usage)?;
            let outp = a.opt("out").context(usage)?;
            let build = a.opt("build").unwrap_or("25G342");
            let build = (build != "any").then_some(build);
            let mut last = std::time::Instant::now();
            let n = tahoe::basesystem_extract(Path::new(src), Path::new(outp), build, &mut |n, total| {
                if last.elapsed() > std::time::Duration::from_secs(2) {
                    eprint!("\r{:.2} of {:.2} GB   ", n as f64 / 1e9, total as f64 / 1e9);
                    last = std::time::Instant::now();
                }
            })?;
            eprintln!();
            println!("{n} bytes -> {outp}");
        }
        "m27-peek" => {
            let src = a.pos.first().context("usage: m27-peek <src> <member>... [--len N]")?;
            let len = a.opt("len").map(|v| v.parse()).transpose()?.unwrap_or(256);
            anathema_media::m27::peek(src, &a.pos[1..], len)?;
        }
        "m27-member" => {
            let usage = "usage: m27-member <src> <member> --out FILE [--limit BYTES]";
            let src = a.pos.first().context(usage)?;
            let name = a.pos.get(1).context(usage)?;
            let outp = a.opt("out").context(usage)?;
            let limit = a.opt("limit").map(|v| v.parse()).transpose()?;
            let n = anathema_media::m27::member(src, name, Path::new(outp), limit)?;
            println!("{n} bytes -> {outp}");
        }
        "m27-ls" => {
            let src = a.pos.first().context("usage: m27-ls <pkg|dmg|app|url> [--all 1]")?;
            anathema_media::m27::ls(src, a.opt("all").is_some())?;
        }
        "tahoe-extract" => {
            let usage = "usage: tahoe-extract --dmg <SharedSupport.dmg|InstallAssistant.pkg|Install macOS.app> --manifest-dir DIR --out DIR [--build 25G342]";
            let src = a.opt("dmg").or_else(|| a.opt("src")).context(usage)?;
            let mdir = a.opt("manifest-dir").context(usage)?;
            let outd = a.opt("out").context(usage)?;
            let build = a.opt("build").unwrap_or("25G342");
            let build = (build != "any").then_some(build);
            let t = std::time::Instant::now();
            let mut last = std::time::Instant::now();
            let r = tahoe::extract(Path::new(src), Path::new(mdir), Path::new(outd), build, &mut |n, total| {
                if last.elapsed() > std::time::Duration::from_secs(2) {
                    eprint!("\r{:.2} of {:.2} GB   ", n as f64 / 1e9, total as f64 / 1e9);
                    last = std::time::Instant::now();
                }
            })?;
            println!(
                "{} files, {} symlinks, {:.2} GB written from {} archive entries in {:.0}s; sha256 verified against the manifests{}",
                r.files,
                r.symlinks,
                r.bytes as f64 / 1e9,
                r.entries,
                t.elapsed().as_secs_f64(),
                if r.repeated > 0 { format!(" ({} paths occur more than once, the last one is kept)", r.repeated) } else { String::new() }
            );
        }
        _ => {
            eprintln!(
                "usage: anathema-media <command>\n  list [--product P]\n  products\n  resolve [--product P] [--build B]\n  download [--product P] [--build B] [--out DIR]\n  kdk fetch <25G342|26C60> [--out DIR]\n  kdk extract <dmg> <outdir>\n  ls [ipsw|url]\n  manifest [ipsw|url] [--product P] [--class C] [--variant V]\n  im4p <ipsw|url> <member> [out]\n  aea-info <ipsw|url> <member>\n  decrypt <ipsw|url> <member> --out FILE\n  extract-member <ipsw|url> <member> --out FILE\n  tahoe-extract --dmg <dmg|pkg|app> --manifest-dir DIR --out DIR [--build 25G342|any]\n  basesystem-extract --dmg <dmg|pkg|app> --out FILE [--build 25G342|any]\n  m27-untar <tar|-> --out DIR [--meta meta.json]\n  m27-apply <tree> --payload DIR [--meta meta.json] [--donor-dslocal DIR] [--uuid U] [--creation-time SECS] [--autologin (test builds only)]\n  m27-trust-cache <tree> --uuid UUID --aot-list list.tsv --orig-root DIR --out FILE [--report FILE] [--jobs N]\n  trust-cache-info <file> [--uuid UUID]\n  m27-headless <tree> [--meta meta.json] [--adbd BIN --adbd-on /dev/cu.X|ADDR:PORT [--adbd-verbose 1]]\n  apfs-edit IMAGE[@BYTES|@pN] [--volume NAME|ROLE] [--dry-run] [put|mkdir|rm|chmod|chown|xattr|stat|ls|get ...] (apfs-edit --help)\n  apfs-mkfs <out.img> [--blocks N] [--name M27] [--uuid U] [--preboot no] [--demo | --from-dir DIR [--owner U:G|keep] [--meta meta.json]]\n  volumes <image>\n  fsls <image> [path]\n  fsmanifest <image>\n  m27-extract <ipsw|url|image> --out DIR [--parts system,cryptex-os,cryptex-rosetta] [--as PART] [--work DIR] [--keep-going 1] [--systemos MEMBER] [--plan 1] [--filter PREFIX[,PREFIX...]]\n  apfs-mkimage <tree> <manifest|-> <out.img> [--size 40G] [--uuid UUID] [--name M27] [--role none|system|data] [--container-only 1]\n  apfs-export <image> <outdir> <manifest.jsonl> [--volume N] [--snapshot live|XID]\n  extract <image> <path> --out FILE"
            );
        }
    }
    Ok(())
}

fn parse_size(s: &str) -> Result<u64> {
    let (num, mul) = match s.chars().last() {
        Some('K' | 'k') => (&s[..s.len() - 1], 1u64 << 10),
        Some('M' | 'm') => (&s[..s.len() - 1], 1 << 20),
        Some('G' | 'g') => (&s[..s.len() - 1], 1 << 30),
        Some('T' | 't') => (&s[..s.len() - 1], 1 << 40),
        _ => (s, 1),
    };
    let v: f64 = num.parse().with_context(|| format!("bad size {s}"))?;
    Ok((v * mul as f64) as u64)
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Err(e) = run(args) {
        eprintln!("error: {e:#}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(a: &[&str]) -> Args {
        Args::parse(&a.iter().map(|s| s.to_string()).collect::<Vec<_>>())
    }

    #[test]
    fn autologin_is_a_switch_that_eats_no_other_option() {
        let a = parse(&["tree", "--autologin", "--payload", "pl", "--meta", "m.json"]);
        assert!(a.switch("autologin"));
        assert_eq!((a.opt("payload"), a.opt("meta"), a.pos.as_slice()), (Some("pl"), Some("m.json"), &["tree".to_string()][..]));
        // at the end, and with an explicit value
        assert!(parse(&["tree", "--payload", "pl", "--autologin"]).switch("autologin"));
        assert!(parse(&["tree", "--autologin", "1", "--payload", "pl"]).switch("autologin"));
        let off = parse(&["tree", "--autologin", "0", "--payload", "pl"]);
        assert!(!off.switch("autologin") && off.opt("payload") == Some("pl") && off.pos.len() == 1);
        // not given: off
        assert!(!parse(&["tree", "--payload", "pl"]).switch("autologin"));
    }
}
