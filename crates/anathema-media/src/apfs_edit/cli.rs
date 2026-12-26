//! `anathema-media apfs-edit`: argument parsing and output.

use super::dev::Fault;
use super::fs::Attrs;
use super::{role_name, transaction, Editor};
use anyhow::{bail, ensure, Context, Result};
use std::path::PathBuf;

pub const USAGE: &str = "usage: apfs-edit IMAGE[@BYTES|@pN] [--volume NAME|ROLE] [--dry-run] [OP ...]
  without OP: list the container's volumes and whether they can be edited
  read-only:  stat PATH | ls DIR | get PATH --out FILE
  edits (all OPs form one transaction):
    put PATH --from FILE [ATTRS]                             replace a file's contents, or create it
    mkdir PATH [ATTRS]
    symlink PATH TARGET [ATTRS]
    mv FROM TO                                               rename or move; TO must not exist
    rm PATH                                                  file, symlink or empty directory
    chflags FLAGS PATH                                       BSD file flags, e.g. 0x8000 (hidden)
    chmod OCTAL PATH
    chown UID:GID PATH
    xattr set PATH NAME (--value TEXT | --hex HEX | --from FILE)
    xattr rm PATH NAME
  ATTRS: [--mode OCTAL] [--owner UID:GID] [--flags FLAGS] [--mtime NS] [--crtime NS] (times in ns since 1970)
  Everything is checked, free space included, before the first write.
  The container must have been cleanly unmounted; the volume must be unencrypted, unsealed and without snapshots.";

enum Op {
    Put(String, PathBuf, Attrs),
    Mkdir(String, Attrs),
    Symlink(String, String, Attrs),
    Mv(String, String),
    Chflags(String, u32),
    Rm(String),
    Chmod(String, u16),
    Chown(String, u32, u32),
    XSet(String, String, Vec<u8>),
    XRm(String, String),
    Stat(String),
    Ls(String),
    Get(String, String),
}

/// The image from `base` on, for the read-only reader.
struct Off(crate::readat::FileAt, u64);
impl crate::readat::ReadAt for Off {
    fn read_at(&self, o: u64, b: &mut [u8]) -> std::io::Result<usize> {
        self.0.read_at(self.1 + o, b)
    }
    fn len(&self) -> u64 {
        self.0.len().saturating_sub(self.1)
    }
}

fn octal(s: &str) -> Result<u16> {
    let m = u16::from_str_radix(s, 8).with_context(|| format!("{s:?} is not an octal mode"))?;
    anyhow::ensure!(m <= 0o7777, "mode {s} has bits beyond 07777");
    Ok(m)
}

fn flags(s: &str) -> Result<u32> {
    match s.strip_prefix("0x") {
        Some(h) => u32::from_str_radix(h, 16),
        None => s.parse(),
    }
    .with_context(|| format!("{s:?} is not a flag value (decimal or 0x hex)"))
}

fn owner(s: &str) -> Result<(u32, u32)> {
    let (u, g) = s.split_once(':').with_context(|| format!("{s:?}: owner needs UID:GID"))?;
    Ok((u.parse()?, g.parse()?))
}

fn hex(s: &str) -> Result<Vec<u8>> {
    anyhow::ensure!(s.len() % 2 == 0 && s.is_ascii(), "bad hex string");
    (0..s.len() / 2).map(|i| u8::from_str_radix(&s[2 * i..2 * i + 2], 16).map_err(Into::into)).collect()
}

pub fn run(args: &[String]) -> Result<()> {
    let mut it = args.to_vec().into_iter().peekable();
    let mut image = None;
    let mut volume = None;
    let mut dry = false;
    let mut ops = vec![];
    let need = |it: &mut std::iter::Peekable<std::vec::IntoIter<String>>, what: &str| it.next().with_context(|| format!("{what} is missing\n{USAGE}"));
    // per-op options right after the op's positional arguments
    let attrs = |it: &mut std::iter::Peekable<std::vec::IntoIter<String>>, from: &mut Option<PathBuf>| -> Result<Attrs> {
        let mut a = Attrs::default();
        while let Some(o) = it.peek().cloned() {
            match o.as_str() {
                "--mode" => {
                    it.next();
                    a.mode = Some(octal(&it.next().context("--mode needs a value")?)?);
                }
                "--owner" => {
                    it.next();
                    a.owner = Some(owner(&it.next().context("--owner needs UID:GID")?)?);
                }
                "--flags" => {
                    it.next();
                    a.flags = Some(flags(&it.next().context("--flags needs a value")?)?);
                }
                "--mtime" => {
                    it.next();
                    a.mtime = Some(it.next().context("--mtime needs a value")?.parse()?);
                }
                "--crtime" => {
                    it.next();
                    a.crtime = Some(it.next().context("--crtime needs a value")?.parse()?);
                }
                "--from" => {
                    it.next();
                    *from = Some(it.next().context("--from needs a file")?.into());
                }
                _ => break,
            }
        }
        Ok(a)
    };
    while let Some(a) = it.next() {
        match a.as_str() {
            "--volume" => volume = Some(need(&mut it, "--volume value")?),
            "--dry-run" => dry = true,
            "-h" | "--help" => {
                println!("{USAGE}");
                return Ok(());
            }
            "put" => {
                let p = need(&mut it, "put PATH")?;
                let mut from = None;
                let at = attrs(&mut it, &mut from)?;
                ops.push(Op::Put(p, from.context("put needs --from FILE")?, at));
            }
            "mkdir" => {
                let p = need(&mut it, "mkdir PATH")?;
                let mut from = None;
                let at = attrs(&mut it, &mut from)?;
                anyhow::ensure!(from.is_none(), "mkdir takes no --from");
                ops.push(Op::Mkdir(p, at));
            }
            "symlink" => {
                let p = need(&mut it, "symlink PATH")?;
                let t = need(&mut it, "symlink TARGET")?;
                let mut from = None;
                let at = attrs(&mut it, &mut from)?;
                ensure!(from.is_none(), "symlink takes no --from");
                ops.push(Op::Symlink(p, t, at));
            }
            "mv" => {
                let from = need(&mut it, "mv FROM")?;
                ops.push(Op::Mv(from, need(&mut it, "mv TO")?));
            }
            "chflags" => {
                let f = flags(&need(&mut it, "chflags FLAGS")?)?;
                ops.push(Op::Chflags(need(&mut it, "chflags PATH")?, f));
            }
            "rm" => ops.push(Op::Rm(need(&mut it, "rm PATH")?)),
            "chmod" => {
                let m = octal(&need(&mut it, "chmod MODE")?)?;
                ops.push(Op::Chmod(need(&mut it, "chmod PATH")?, m));
            }
            "chown" => {
                let (u, g) = owner(&need(&mut it, "chown UID:GID")?)?;
                ops.push(Op::Chown(need(&mut it, "chown PATH")?, u, g));
            }
            "xattr" => {
                let sub = need(&mut it, "xattr set|rm")?;
                let p = need(&mut it, "xattr PATH")?;
                let n = need(&mut it, "xattr NAME")?;
                match sub.as_str() {
                    "set" => {
                        let how = need(&mut it, "--value, --hex or --from")?;
                        let val = need(&mut it, "xattr value")?;
                        let data = match how.as_str() {
                            "--value" => val.into_bytes(),
                            "--hex" => hex(&val)?,
                            "--from" => std::fs::read(&val).with_context(|| format!("reading {val}"))?,
                            x => bail!("xattr set: {x}: expected --value, --hex or --from"),
                        };
                        ops.push(Op::XSet(p, n, data));
                    }
                    "rm" => ops.push(Op::XRm(p, n)),
                    x => bail!("xattr {x}: expected set or rm"),
                }
            }
            "stat" => ops.push(Op::Stat(need(&mut it, "stat PATH")?)),
            "ls" => ops.push(Op::Ls(need(&mut it, "ls DIR")?)),
            "get" => {
                let p = need(&mut it, "get PATH")?;
                anyhow::ensure!(it.next().as_deref() == Some("--out"), "get PATH --out FILE");
                ops.push(Op::Get(p, need(&mut it, "get --out FILE")?));
            }
            x if image.is_none() && !x.starts_with('-') => image = Some(x.to_string()),
            x => bail!("unexpected argument {x:?}\n{USAGE}"),
        }
    }
    let image = image.context(USAGE)?;
    let edits = ops.iter().any(|o| !matches!(o, Op::Stat(_) | Op::Ls(_) | Op::Get(..)));
    if ops.is_empty() {
        let ed = Editor::open(&image, false)?;
        println!("container: transaction {}, {} blocks of {} bytes, {} free", ed.ck.xid, ed.dev.blocks(), ed.dev.bs, ed.free_blocks());
        match ed.container_refusal() {
            Some(r) => println!("  not editable: {r}"),
            None => println!("  cleanly unmounted"),
        }
        for v in &ed.vols {
            println!("  volume {:?} role {} {}", v.name, role_name(v.role), v.refusal.as_deref().map_or("editable".to_string(), |r| format!("not editable: {r}")));
        }
        return Ok(());
    }
    let which = volume.context("--volume NAME|ROLE is required")?;
    if !edits {
        let mut ed = Editor::open(&image, false)?;
        ed.select_read(&which)?;
        for op in &ops {
            run_op(&mut ed, &image, op, true)?;
        }
        return Ok(());
    }
    let (r, ed) = transaction(&image, &which, dry, Fault::default(), &mut |ed| {
        // the rehearsal of a real run stays quiet
        let show = dry || ed.dev.writable();
        ops.iter().try_for_each(|op| run_op(ed, &image, op, show))
    })?;
    for l in &ed.log {
        println!("{l}");
    }
    if dry {
        println!("dry run: nothing written (transaction {} would become {})", r.old_xid, r.new_xid);
    } else {
        println!("written: transaction {} -> {}", r.old_xid, r.new_xid);
    }
    Ok(())
}

/// One operation; `show` prints what the read-only ones find.
fn run_op(ed: &mut Editor, image: &str, op: &Op, show: bool) -> Result<()> {
    match op {
        Op::Put(p, from, a) => ed.put_path(p, from, *a)?,
        Op::Mkdir(p, a) => ed.mkdir(p, *a)?,
        Op::Symlink(p, t, a) => ed.symlink(p, t, *a)?,
        Op::Mv(from, to) => ed.rename(from, to)?,
        Op::Chflags(p, f) => ed.chflags(p, *f)?,
        Op::Rm(p) => ed.rm(p).with_context(|| format!("rm {p}"))?,
        Op::Chmod(p, m) => ed.chmod(p, *m)?,
        Op::Chown(p, u, g) => ed.chown(p, *u, *g)?,
        Op::XSet(p, n, d) => ed.xattr_set(p, n, d)?,
        Op::XRm(p, n) => ed.xattr_rm(p, n)?,
        Op::Stat(p) if show => println!("{}", ed.stat(p)?),
        Op::Get(p, out) if show => {
            // through the reader, so compressed files come out decompressed
            let (path, base, _) = super::dev::locate(image)?;
            let c = crate::apfs::Container::open(Box::new(Off(crate::readat::FileAt::open(&path)?, base)))?;
            let pos = ed.vols.iter().position(|v| Some(v.oid) == ed.vol.as_ref().map(|x| x.info.oid)).context("volume")?;
            let v = c.open_volume(pos)?;
            let ino = v.lookup(p, true)?;
            let data = v.read_file(&ino)?;
            std::fs::write(out, &data).with_context(|| format!("writing {out}"))?;
            println!("{p}: {} bytes -> {out}", data.len());
        }
        Op::Ls(p) if show => {
            for (name, id, kind) in ed.ls(p)? {
                println!("{kind} {id:>10} {name}");
            }
        }
        Op::Stat(_) | Op::Get(..) | Op::Ls(_) => {}
    }
    Ok(())
}
