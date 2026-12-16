//! Resealing a bundle after its code was replaced.
//!
//! m27aot signs one Mach-O at a time. A bundle's signature also covers its Info.plist and every
//! other file in it (`_CodeSignature/CodeResources`), and without that `SMAppService.register`
//! fails with -67056. This writes what `codesign -s -` writes for the bundles that changed,
//! inside out, and puts the two hashes into the signature m27aot left on the main executable.

use crate::install;
use crate::macho::{self, Kind};
use anathema_media::{hash, plist_io};
use std::collections::BTreeMap;
use std::io::{self, Read};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

const MAGIC_SUPERBLOB: u32 = 0xfade_0cc0;
const MAGIC_CD: u32 = 0xfade_0c02;
const LC_SEGMENT_64: u32 = 0x19;
const LC_CODE_SIGNATURE: u32 = 0x1d;
const PAGE: usize = 4096;

/// Folders whose Mach-Os and bundles are sealed as code (by signature), not as data.
const NESTED: [&str; 8] = ["Frameworks/", "SharedFrameworks/", "PlugIns/", "Plug-ins/", "XPCServices/", "Helpers/", "MacOS/", "Library/LoginItems/"];

/// codesign's own rules for a macOS bundle, stored with the seal and applied when it is checked.
/// The old `files` list (SHA-1) stays empty: everything since 10.9 reads `files2`.
const RULES2: &str = r"<key>files</key><dict/>
<key>rules</key><dict>
<key>^Resources/</key><true/>
<key>^Resources/.*\.lproj/</key><dict><key>optional</key><true/><key>weight</key><real>1000</real></dict>
<key>^Resources/.*\.lproj/locversion.plist$</key><dict><key>omit</key><true/><key>weight</key><real>1100</real></dict>
<key>^Resources/Base\.lproj/</key><dict><key>weight</key><real>1010</real></dict>
<key>^version.plist$</key><true/>
</dict>
<key>rules2</key><dict>
<key>.*\.dSYM($|/)</key><dict><key>weight</key><real>11</real></dict>
<key>^.*</key><true/>
<key>^(.*/)?\.DS_Store$</key><dict><key>omit</key><true/><key>weight</key><real>2000</real></dict>
<key>^(Frameworks|SharedFrameworks|PlugIns|Plug-ins|XPCServices|Helpers|MacOS|Library/(Automator|Spotlight|LoginItems))/</key><dict><key>nested</key><true/><key>weight</key><real>10</real></dict>
<key>^[^/]+$</key><dict><key>nested</key><true/><key>weight</key><real>10</real></dict>
<key>^embedded\.provisionprofile$</key><dict><key>weight</key><real>20</real></dict>
<key>^Info\.plist$</key><dict><key>omit</key><true/><key>weight</key><real>20</real></dict>
<key>^PkgInfo$</key><dict><key>omit</key><true/><key>weight</key><real>20</real></dict>
<key>^Resources/</key><dict><key>weight</key><real>20</real></dict>
<key>^Resources/.*\.lproj/</key><dict><key>optional</key><true/><key>weight</key><real>1000</real></dict>
<key>^Resources/.*\.lproj/locversion.plist$</key><dict><key>omit</key><true/><key>weight</key><real>1100</real></dict>
<key>^Resources/Base\.lproj/</key><dict><key>weight</key><real>1010</real></dict>
<key>^version\.plist$</key><dict><key>weight</key><real>20</real></dict>
</dict>
";

fn bad(what: &str) -> io::Error {
    io::Error::other(format!("signature: {what}"))
}

fn sha256(data: &[u8]) -> io::Result<Vec<u8>> {
    let hex = hash::sha256_reader(data, &mut |_| {})?;
    (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).map_err(|_| bad("hash"))).collect()
}

fn le32(b: &[u8], o: usize) -> io::Result<u32> {
    b.get(o..o + 4).map(|s| u32::from_le_bytes(s.try_into().unwrap())).ok_or_else(|| bad("cut off"))
}

fn be32(b: &[u8], o: usize) -> io::Result<u32> {
    b.get(o..o + 4).map(|s| u32::from_be_bytes(s.try_into().unwrap())).ok_or_else(|| bad("cut off"))
}

/// Offset and size of one thin Mach-O's LC_CODE_SIGNATURE command and of __LINKEDIT's.
fn load_commands(m: &[u8]) -> io::Result<(Option<usize>, Option<usize>)> {
    let (mut sig, mut linkedit, mut at) = (None, None, 32);
    for _ in 0..le32(m, 16)? {
        let (cmd, size) = (le32(m, at)?, le32(m, at + 4)? as usize);
        if cmd == LC_CODE_SIGNATURE {
            sig = Some(at);
        } else if cmd == LC_SEGMENT_64 && m.get(at + 8..at + 19) == Some(b"__LINKEDIT\0") {
            linkedit = Some(at);
        }
        at += size.max(8);
    }
    Ok((sig, linkedit))
}

/// The blobs of a thin image's signature, by slot.
fn blobs(m: &[u8]) -> io::Result<Vec<(u32, &[u8])>> {
    let at = load_commands(m)?.0.ok_or_else(|| bad("unsigned"))?;
    let (off, len) = (le32(m, at + 8)? as usize, le32(m, at + 12)? as usize);
    let sb = m.get(off..off + len).ok_or_else(|| bad("cut off"))?;
    if be32(sb, 0)? != MAGIC_SUPERBLOB {
        return Err(bad("not a signature"));
    }
    (0..be32(sb, 8)? as usize)
        .map(|i| {
            let (slot, o) = (be32(sb, 12 + 8 * i)?, be32(sb, 16 + 8 * i)? as usize);
            let l = be32(sb, o + 4)? as usize;
            Ok((slot, sb.get(o..o + l).ok_or_else(|| bad("cut off"))?))
        })
        .collect()
}

/// The thin images in a file, x86_64 first.
fn slices(data: &[u8]) -> io::Result<Vec<&[u8]>> {
    let magic = be32(data, 0)?;
    if magic != 0xcafe_babe && magic != 0xcafe_babf {
        return Ok(vec![data]);
    }
    let wide = magic == 0xcafe_babf;
    let mut out = vec![];
    for i in 0..be32(data, 4)? as usize {
        let at = 8 + i * if wide { 32 } else { 20 };
        let (off, size) = if wide {
            (be32(data, at + 12)? as usize, be32(data, at + 20)? as usize)
        } else {
            (be32(data, at + 8)? as usize, be32(data, at + 12)? as usize)
        };
        let s = data.get(off..off + size).ok_or_else(|| bad("cut off"))?;
        if be32(data, at)? == 0x0100_0007 {
            out.insert(0, s);
        } else {
            out.push(s);
        }
    }
    Ok(out)
}

/// The cdhash of every slice, x86_64 first.
fn cdhashes(data: &[u8]) -> io::Result<Vec<Vec<u8>>> {
    slices(data)?
        .into_iter()
        .map(|s| {
            let cd = blobs(s)?.into_iter().find(|b| b.0 == 0).ok_or_else(|| bad("no code directory"))?.1;
            Ok(sha256(cd)?[..20].to_vec())
        })
        .collect()
}

/// Puts the hashes of the bundle's Info.plist (slot 1) and CodeResources (slot 3) into an
/// ad-hoc signed thin Mach-O, which grows the signature, and rehashes the pages.
fn bind(m: &[u8], info: &[u8], resources: &[u8]) -> io::Result<Vec<u8>> {
    let old = blobs(m)?;
    let cd = old.iter().find(|b| b.0 == 0).ok_or_else(|| bad("no code directory"))?.1;
    if be32(cd, 0)? != MAGIC_CD || cd.get(36..38) != Some(&[32, 2]) || cd.get(39) != Some(&12) {
        return Err(bad("not the kind m27aot writes"));
    }
    let (hash_off, nspecial, ncode, limit) = (be32(cd, 16)? as usize, be32(cd, 24)? as usize, be32(cd, 28)? as usize, be32(cd, 32)? as usize);
    let kept = hash_off.checked_sub(nspecial * 32).and_then(|end| cd.get(..end)).ok_or_else(|| bad("cut off"))?;
    let n = nspecial.max(3);
    // special slots sit below hashOffset, highest number first
    let mut special = vec![0u8; (n - nspecial) * 32];
    special.extend_from_slice(cd.get(kept.len()..hash_off).ok_or_else(|| bad("cut off"))?);
    special[(n - 1) * 32..].copy_from_slice(&sha256(info)?);
    special[(n - 3) * 32..(n - 2) * 32].copy_from_slice(&sha256(resources)?);

    let cd_len = kept.len() + special.len() + ncode * 32;
    let lens: Vec<usize> = old.iter().map(|(s, b)| if *s == 0 { cd_len } else { b.len() }).collect();
    let head = 12 + 8 * old.len();
    let sb_len = head + lens.iter().sum::<usize>();
    let sig_size = ((sb_len + 7) & !15) + 16;

    let (sig_cmd, linkedit) = load_commands(m)?;
    let (sig_cmd, linkedit) = (sig_cmd.ok_or_else(|| bad("unsigned"))?, linkedit.ok_or_else(|| bad("no __LINKEDIT"))?);
    let data_off = le32(m, sig_cmd + 8)? as usize;
    if data_off != limit || ncode != limit.div_ceil(PAGE) {
        return Err(bad("unexpected layout"));
    }
    let mut out = m.get(..data_off).ok_or_else(|| bad("cut off"))?.to_vec();
    out[sig_cmd + 12..sig_cmd + 16].copy_from_slice(&(sig_size as u32).to_le_bytes());
    let fileoff = u64::from(le32(m, linkedit + 40)?) | u64::from(le32(m, linkedit + 44)?) << 32;
    let filesize = (data_off + sig_size) as u64 - fileoff;
    out[linkedit + 48..linkedit + 56].copy_from_slice(&filesize.to_le_bytes());
    out[linkedit + 32..linkedit + 40].copy_from_slice(&filesize.next_multiple_of(0x4000).to_le_bytes());

    let mut new_cd = kept.to_vec();
    new_cd[4..8].copy_from_slice(&(cd_len as u32).to_be_bytes());
    new_cd[16..20].copy_from_slice(&((kept.len() + special.len()) as u32).to_be_bytes());
    new_cd[24..28].copy_from_slice(&(n as u32).to_be_bytes());
    new_cd.extend(special);
    for page in out.chunks(PAGE) {
        new_cd.extend(sha256(page)?);
    }

    let mut sb: Vec<u8> = [MAGIC_SUPERBLOB, sb_len as u32, old.len() as u32].iter().flat_map(|x| x.to_be_bytes()).collect();
    let mut at = head;
    for ((slot, _), len) in old.iter().zip(&lens) {
        sb.extend(slot.to_be_bytes());
        sb.extend((at as u32).to_be_bytes());
        at += len;
    }
    for (slot, b) in &old {
        sb.extend_from_slice(if *slot == 0 { &new_cd } else { b });
    }
    sb.resize(sig_size, 0);
    out.extend(sb);
    Ok(out)
}

struct Bundle {
    /// the folder that holds `_CodeSignature`: `Contents`, or a framework's current version
    root: PathBuf,
    info: PathBuf,
    exe: PathBuf,
}

/// A file's contents, read without following a link anywhere on the way.
fn read(path: &Path) -> io::Result<Vec<u8>> {
    let mut data = vec![];
    install::open_read(path)?.read_to_end(&mut data)?;
    Ok(data)
}

/// Whether `path` is what it looks like: inside `dir`, with no link anywhere in it.
fn plain(dir: &Path, path: &Path) -> bool {
    path.canonicalize().is_ok_and(|c| c == path && c.starts_with(dir))
}

/// A folder that is signed as one piece of code. Resource-only bundles are not.
fn bundle(dir: &Path) -> Option<Bundle> {
    let ext = dir.extension()?.to_str()?;
    let (root, info, exe_dir) = if ext == "framework" {
        let root = dir.join("Versions/Current").canonicalize().ok()?;
        (root.clone(), root.join("Resources/Info.plist"), root)
    } else if ["app", "xpc", "appex", "plugin", "bundle"].contains(&ext) {
        let root = dir.join("Contents");
        (root.clone(), root.join("Info.plist"), root.join("MacOS"))
    } else {
        return None;
    };
    // no link may lead the seal outside the bundle: a framework's Current, Contents, MacOS
    if !plain(dir, &root) || !plain(dir, &info) {
        return None;
    }
    let (plist, _) = plist_io::parse_any(&read(&info).ok()?).ok()?;
    let name = match plist.get("CFBundleExecutable").and_then(|n| n.as_str()) {
        Some(n) if !n.contains('/') => n.to_string(),
        Some(_) => return None,
        None => dir.file_stem()?.to_str()?.to_string(),
    };
    let exe = exe_dir.join(name);
    (plain(dir, &exe) && exe.is_file()).then_some(Bundle { root, info, exe })
}

fn xml(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

fn base64(data: &[u8]) -> String {
    const T: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for c in data.chunks(3) {
        let v = c.iter().enumerate().fold(0u32, |v, (i, b)| v | u32::from(*b) << (16 - 8 * i));
        for i in 0..4 {
            out.push(if i <= c.len() { T[(v >> (18 - 6 * i)) as usize & 63] as char } else { '=' });
        }
    }
    out
}

/// The `files2` entry for nested code: its cdhash and a requirement any of its slices meets.
fn code_entry(exe: &Path) -> io::Result<String> {
    let all = cdhashes(&read(exe)?)?;
    let requirement: Vec<String> =
        all.iter().map(|h| format!("cdhash H\"{}\"", h.iter().map(|b| format!("{b:02x}")).collect::<String>())).collect();
    Ok(format!("<dict><key>cdhash</key><data>{}</data><key>requirement</key><string>{}</string></dict>", base64(&all[0]), requirement.join(" or ")))
}

struct Seal<'a> {
    changed: &'a [PathBuf],
    files: BTreeMap<String, String>,
}

impl Seal<'_> {
    /// Adds everything under `dir` to the seal of the bundle whose content root is `root`.
    fn walk(&mut self, root: &Path, dir: &Path, main: &Path) -> io::Result<()> {
        for e in std::fs::read_dir(dir)? {
            let path = e?.path();
            let rel = path.strip_prefix(root).map_err(|_| bad("outside the bundle"))?.to_str().ok_or_else(|| bad("file name"))?.to_string();
            let name = path.file_name().unwrap_or_default();
            let omitted = matches!(rel.as_str(), "_CodeSignature" | "Info.plist" | "PkgInfo" | "CodeResources")
                || name == ".DS_Store"
                || (rel.starts_with("Resources/") && rel.ends_with(".lproj/locversion.plist"));
            if omitted || path == main {
                continue;
            }
            let kind = std::fs::symlink_metadata(&path)?.file_type();
            let nested = !rel.contains('/') || NESTED.iter().any(|n| rel.starts_with(n));
            if kind.is_symlink() {
                let to = std::fs::read_link(&path)?;
                let to = to.to_str().ok_or_else(|| bad("link"))?;
                self.files.insert(rel, format!("<dict><key>symlink</key><string>{}</string></dict>", xml(to)));
            } else if kind.is_dir() {
                match bundle(&path).filter(|_| nested) {
                    Some(b) => {
                        seal_bundle(&b, self.changed)?;
                        self.files.insert(rel, code_entry(&b.exe)?);
                    }
                    None => self.walk(root, &path, main)?,
                }
            } else if nested && macho::read(&path).is_ok_and(|m| m.kind != Kind::Other) {
                self.files.insert(rel, code_entry(&path)?);
            } else {
                let hex = hash::sha256_reader(install::open_read(&path)?, &mut |_| {})?;
                let sum: Vec<u8> = (0..32).map(|i| u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).unwrap_or(0)).collect();
                self.files.insert(rel, format!("<dict><key>hash2</key><data>{}</data></dict>", base64(&sum)));
            }
        }
        Ok(())
    }
}

/// Reseals `b` if anything in it changed. Nested bundles go first: its seal names their hashes.
fn seal_bundle(b: &Bundle, changed: &[PathBuf]) -> io::Result<()> {
    if !changed.iter().any(|c| c.starts_with(&b.root)) {
        return Ok(());
    }
    let mut seal = Seal { changed, files: BTreeMap::new() };
    seal.walk(&b.root, &b.root, &b.exe)?;
    let mut plist = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\"><dict>\n<key>files2</key><dict>\n",
    );
    for (rel, entry) in &seal.files {
        plist += &format!("<key>{}</key>{entry}\n", xml(rel));
    }
    plist += "</dict>\n";
    plist += RULES2;
    plist += "</dict></plist>\n";

    let exe = read(&b.exe)?;
    // a universal main executable keeps its developer's signature and can't be given a new seal
    if slices(&exe)?.len() != 1 {
        eprintln!("not resealed, its main program was not translated: {}", b.exe.display());
        return Ok(());
    }
    let signed = bind(&exe, &read(&b.info)?, plist.as_bytes())?;
    let old = install::open_read(&b.exe)?.metadata()?;
    let dir = b.root.join("_CodeSignature");
    install::make_dir(&dir, old.uid(), old.gid())?;
    install::write_new(&dir.join("CodeResources"), plist.as_bytes(), old.uid(), old.gid(), 0o644)?;
    install::write_new(&b.exe, &signed, old.uid(), old.gid(), old.mode())
}

/// Reseals `app` and the bundles inside it that hold any of the `changed` files. `app` and
/// `changed` must be canonical.
pub fn reseal(app: &Path, changed: &[PathBuf]) -> io::Result<()> {
    match bundle(app) {
        Some(b) => seal_bundle(&b, changed),
        None => Err(bad("the app has no main executable")),
    }
}
