//! The install payload `root-apply` consumes (port of pipeline/50-payload.sh, gen_cache.py, resign_cache.py,
//! gen_credentials.py and gen_wallpaper_index.py).

use crate::ev;
use anyhow::{ensure, Context, Result};
use hmac::{Hmac, Mac};
use plist::{Dictionary, Value};
use sha2::{Digest, Sha256, Sha512};
use std::fs::{self, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;

const MAIN: &str = "System/Library/dyld/dyld_shared_cache_x86_64";
const DRIVERKIT: &str = "System/DriverKit/System/Library/dyld/dyld_shared_cache_x86_64";

struct Patch {
    /// suffix on the main cache ("", ".02" or ".06")
    file: &'static str,
    at: u64,
    old: &'static [u8],
    new: &'static [u8],
    what: &'static str,
}

macro_rules! patch {
    ($file:expr, $at:expr, $old:expr, $new:expr, $what:expr) => {
        Patch { file: $file, at: $at, old: &$old, new: &$new, what: $what }
    };
}

/// 27.3 26C62 (cache 2faf0e8b-2109-3e8d-a587-e0885e369d8f): the file offsets gen_cache.py's symbol lookup gives for its
/// sites, with the same expected bytes (tools/m27/r273/PORT-26C62.md). A new build needs new offsets here.
const PATCHES: [Patch; 14] = [
    patch!("", 127225696, [0x80, 0x3d, 0x16], [0x31, 0xc0, 0xc3], "fix40 CoreDisplay UseIOPresentment() -> false"),
    patch!("", 127452752, [0x80, 0xb8, 0x4c, 0x01, 0x00, 0x00, 0x01, 0x74, 0x0a], [0x80, 0xb8, 0x4c, 0x01, 0x00, 0x00, 0x01, 0x90, 0x90], "fix42 MetalDevice assert"),
    patch!("", 96375315, [0xe8, 0xc0, 0x30, 0xfa, 0xff, 0x41, 0x80, 0x7c, 0x24, 0x34, 0x01], [0x0f, 0x1f, 0x44, 0x00, 0x00, 0x41, 0x80, 0x7c, 0x24, 0x34, 0x01], "fix43 SkyLight display-state header decode"),
    patch!("", 96377426, [0x83, 0xbd, 0xf0, 0xfc, 0xff, 0xff, 0x05], [0x83, 0xbd, 0xf0, 0xfc, 0xff, 0xff, 0x7f], "fix45 mode gate"),
    patch!("", 96378826, [0x83, 0xbd, 0xd0, 0xfd, 0xff, 0xff, 0x04], [0x83, 0xbd, 0xd0, 0xfd, 0xff, 0xff, 0x7f], "fix45 record gate"),
    patch!("", 287489933, [0x0f, 0x84, 0x7b, 0x0f, 0x00, 0x00], [0x66, 0x0f, 0x1f, 0x44, 0x00, 0x00], "fix63 ogl prepare_layers_roi assert"),
    patch!(".06", 546241127, [0x84, 0xc0, 0x74, 0x1c], [0x84, 0xc0, 0xeb, 0x1c], "fix273m libsecinit skip AppSandbox"),
    patch!("", 355342340, [0x55, 0x48, 0x89, 0xe5], [0x31, 0xc0, 0xc3, 0x90], "fix273m sandbox_init_with_parameters -> 0"),
    patch!("", 355353202, [0x55, 0x48, 0x89, 0xe5], [0x31, 0xc0, 0xc3, 0x90], "fix273m sandbox_apply_bytecode -> 0"),
    patch!("", 239422004, [0x55, 0x48, 0x89, 0xe5], [0xc3, 0x48, 0x89, 0xe5], "fix273o TCCAccessLaunchDisclosurePromptIfNeeded -> ret"),
    patch!("", 133768188, [0x85, 0xc0, 0x75, 0x10], [0x85, 0xc0, 0xeb, 0x10], "fix273y libxpc _xpc_objc_main sandbox_check trap skipped"),
    patch!("", 99429317, [0x84, 0xc0, 0x74, 0x2e], [0x84, 0xc0, 0xeb, 0x2e], "fix273cs SkyLight XSecureCursorPositionTakeAssertion refused"),
    patch!(".02", 8369072, [0x41, 0xff, 0xd7, 0x48, 0x89, 0x83, 0x70, 0x01, 0x00, 0x00], [0x31, 0xc0, 0x90, 0x48, 0x89, 0x83, 0x70, 0x01, 0x00, 0x00], "fix273sq SpotlightDaemon unimplemented compiledRankingFactsConfiguration send -> nil"),
    patch!("", 144140761, [0x9b, 0x04, 0x00, 0x00, 0x00], [0x1b, 0x48, 0x1b, 0xbc, 0xfa], "unwind273 libdispatch CIE personality -> ___objc_personality_v0"),
];

fn caches() -> Vec<String> {
    let mut v = vec![MAIN.to_string()];
    v.extend((1..=6).map(|i| format!("{MAIN}.0{i}")));
    v.push(DRIVERKIT.to_string());
    v.push(format!("{DRIVERKIT}.symbols"));
    v
}

/// Copies the cache, applies the patches that belong to it and re-signs it.
fn cache(src: &crate::inputs::Loc, dst: &Path, rel: &str) -> Result<()> {
    fs::create_dir_all(dst.parent().context("no parent")?)?;
    src.copy_to(dst)?;
    let mut perms = fs::metadata(dst)?.permissions();
    #[allow(clippy::permissions_set_readonly_false)]
    perms.set_readonly(false);
    fs::set_permissions(dst, perms)?;
    let mut f = OpenOptions::new().read(true).write(true).open(dst)?;
    for p in PATCHES.iter().filter(|p| format!("{MAIN}{}", p.file) == rel) {
        let mut have = vec![0u8; p.old.len()];
        f.seek(SeekFrom::Start(p.at))?;
        f.read_exact(&mut have)?;
        if have == p.new {
            continue;
        }
        ensure!(have == p.old, "{rel}+{}: unexpected bytes ({}); this is not the 27.3 {} cache", p.at, p.what, crate::fetch::BUILD);
        f.seek(SeekFrom::Start(p.at))?;
        f.write_all(p.new)?;
    }
    let len = f.metadata()?.len();
    let mut read = |at: u64, buf: &mut [u8]| -> Result<()> {
        f.seek(SeekFrom::Start(at))?;
        f.read_exact(buf)?;
        Ok(())
    };
    let (sig_off, sig, header) = resign(len, &mut read).with_context(|| format!("signing {rel}"))?;
    f.seek(SeekFrom::Start(sig_off))?;
    f.write_all(&sig)?;
    f.seek(SeekFrom::Start(0x30))?;
    f.write_all(&header)?;
    Ok(())
}

/// The same cache as [`cache`] makes, described instead of copied: the stock file in the inputs with the patches,
/// the new signature size and the new signature laid over it. root-apply places it from the description, and the
/// volume writer reads the stock bytes and the edits as it goes, so the 9.8 GB of patched copies never exist.
fn cache_described(src: &crate::inputs::Loc, dst: &Path, rel: &str) -> Result<()> {
    use anathema_rootapply::tree::Patched;
    let base_len = src.len()?;
    let f = crate::root::open_readable(&src.path)?;
    let mut p = Patched { base: src.path.clone(), base_off: src.off, base_len, len: base_len, edits: Vec::new() };
    for x in PATCHES.iter().filter(|x| format!("{MAIN}{}", x.file) == rel) {
        let mut have = vec![0u8; x.old.len()];
        p.read_at(&f, x.at, &mut have)?;
        if have == x.new {
            continue;
        }
        ensure!(have == x.old, "{rel}+{}: unexpected bytes ({}); this is not the 27.3 {} cache", x.at, x.what, crate::fetch::BUILD);
        p.edits.push((x.at, x.new.to_vec()));
    }
    p.edits.sort();
    let (sig_off, sig, header) = {
        let mut read = |at: u64, buf: &mut [u8]| p.read_at(&f, at, buf);
        resign(base_len, &mut read).with_context(|| format!("signing {rel}"))?
    };
    for (at, b) in [(0x30, header.to_vec()), (sig_off, sig)] {
        let end = at + b.len() as u64;
        ensure!(p.edits.iter().all(|(o, e)| o + e.len() as u64 <= at || *o >= end), "{rel}: a patch overlaps the signature");
        p.len = p.len.max(end);
        p.edits.push((at, b));
    }
    p.edits.sort();
    fs::create_dir_all(dst.parent().context("no parent")?)?;
    let name = format!("{}{}", dst.file_name().context("no name")?.to_string_lossy(), Patched::SUFFIX);
    fs::write(dst.with_file_name(name), p.encode())?;
    Ok(())
}

fn be32(b: &[u8], at: usize) -> Result<u32> {
    Ok(u32::from_be_bytes(b.get(at..at + 4).context("signature blob is cut short")?.try_into()?))
}

/// The 4 KiB-page ad hoc code directory that replaces the 16 KiB-page one (the x86_64 kernel rejects the latter):
/// returns where the signature goes, the signature (padded) and the new signature size for the header at 0x30.
/// `read` gives the cache's bytes (already patched).
fn resign(len: u64, read: &mut dyn FnMut(u64, &mut [u8]) -> Result<()>) -> Result<(u64, Vec<u8>, [u8; 8])> {
    const PAGE: u64 = 4096;
    let mut header = vec![0u8; 0x1000];
    read(0, &mut header)?;
    let q = |at: usize| u64::from_le_bytes(header[at..at + 8].try_into().unwrap());
    let (sig_off, sig_size) = (q(0x28), q(0x30));
    ensure!(sig_size > 12 && sig_size < 64 << 20, "implausible code signature size {sig_size}");
    ensure!(sig_off + sig_size <= len, "the code signature runs past the end of the file");
    let mut sb = vec![0u8; sig_size as usize];
    read(sig_off, &mut sb)?;
    ensure!(be32(&sb, 0)? == 0xFADE_0CC0, "no embedded signature");
    let mut cd = None;
    let mut other: Vec<(u32, Vec<u8>)> = Vec::new();
    for i in 0..be32(&sb, 8)? as usize {
        let (slot, off) = (be32(&sb, 12 + 8 * i)?, be32(&sb, 16 + 8 * i)? as usize);
        let len = be32(&sb, off + 4)? as usize;
        let blob = sb.get(off..off + len).context("blob runs past the signature")?.to_vec();
        if slot == 0 {
            cd = Some(blob);
        } else {
            other.push((slot, blob));
        }
    }
    let cd = cd.context("no code directory")?;
    let hash_off = be32(&cd, 16)? as usize;
    let limit = be32(&cd, 32)? as u64;
    ensure!(cd[36] == 32 && cd[37] == 2, "the code directory is not sha256");
    ensure!(limit == sig_off, "code limit {limit} is not the signature offset {sig_off}");
    let pages = limit.div_ceil(PAGE);
    let mut head = cd[..hash_off].to_vec();
    let cd_len = hash_off as u64 + pages * 32;
    let count = 1 + other.len();
    let sb_len = 12 + 8 * count as u64 + cd_len + other.iter().map(|(_, b)| b.len() as u64).sum::<u64>();
    let padded = sb_len.div_ceil(16384) * 16384;
    // page 0 holds the header, so it is hashed with the size already in place
    header[0x30..0x38].copy_from_slice(&padded.to_le_bytes());
    let mut hashes = Vec::with_capacity((pages * 32) as usize);
    let mut buf = vec![0u8; 1 << 20];
    let mut done = 0;
    while done < limit {
        let n = (limit - done).min(buf.len() as u64) as usize;
        read(done, &mut buf[..n])?;
        if done == 0 {
            let h = n.min(header.len());
            buf[..h].copy_from_slice(&header[..h]);
        }
        for page in buf[..n].chunks(PAGE as usize) {
            hashes.extend_from_slice(&Sha256::digest(page));
        }
        done += n as u64;
    }
    head[4..8].copy_from_slice(&(cd_len as u32).to_be_bytes());
    head[28..32].copy_from_slice(&(pages as u32).to_be_bytes());
    head[39] = 12;
    head.extend(hashes);
    let mut index = Vec::new();
    let mut body = Vec::new();
    let start = 12 + 8 * count as u32;
    for (slot, blob) in std::iter::once((0u32, &head)).chain(other.iter().map(|(s, b)| (*s, b))) {
        index.extend_from_slice(&slot.to_be_bytes());
        index.extend_from_slice(&(start + body.len() as u32).to_be_bytes());
        body.extend_from_slice(blob);
    }
    let mut out = Vec::with_capacity(padded as usize);
    for w in [0xFADE_0CC0u32, sb_len as u32, count as u32] {
        out.extend_from_slice(&w.to_be_bytes());
    }
    out.extend(index);
    out.extend(body);
    ensure!(out.len() as u64 == sb_len, "signature length mismatch");
    out.resize(padded as usize, 0);
    Ok((sig_off, out, padded.to_le_bytes()))
}

const KC_KEY: [u8; 11] = [0x7D, 0x89, 0x52, 0x23, 0xD2, 0xBC, 0xDD, 0xEA, 0xA3, 0xB9, 0x1F];
const ITERATIONS: u32 = 45454;

fn random<const N: usize>() -> Result<[u8; N]> {
    let mut b = [0u8; N];
    getrandom::getrandom(&mut b).map_err(|e| anyhow::anyhow!("random: {e}"))?;
    Ok(b)
}

fn kcpassword(pw: &[u8]) -> Vec<u8> {
    let mut d = pw.to_vec();
    d.push(0);
    while d.len() % 12 != 0 {
        d.push(0);
    }
    d.iter().enumerate().map(|(i, b)| b ^ KC_KEY[i % KC_KEY.len()]).collect()
}

fn pbkdf2_sha512(pw: &[u8], salt: &[u8], rounds: u32, len: usize) -> Vec<u8> {
    let key = Hmac::<Sha512>::new_from_slice(pw).expect("any key length");
    let mut out = Vec::with_capacity(len + 64);
    for block in 1u32.. {
        let mut m = key.clone();
        m.update(salt);
        m.update(&block.to_be_bytes());
        let mut u = m.finalize().into_bytes();
        let mut t = u;
        for _ in 1..rounds {
            let mut m = key.clone();
            m.update(&u);
            u = m.finalize().into_bytes();
            t.iter_mut().zip(&u).for_each(|(a, b)| *a ^= b);
        }
        out.extend_from_slice(&t);
        if out.len() >= len {
            break;
        }
    }
    out.truncate(len);
    out
}

fn bplist(v: &Value) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    v.to_writer_binary(&mut out)?;
    Ok(out)
}

fn dict<const N: usize>(kv: [(&str, Value); N]) -> Value {
    Value::Dictionary(kv.into_iter().map(|(k, v)| (k.to_string(), v)).collect::<Dictionary>())
}

/// Writes the login account into `dir`: the name, the PBKDF2 blob loginwindow checks the password against and, only
/// for test machines, the autologin `kcpassword`. The salt is kept, so the same password gives the same blob and the
/// returned stamp only changes when the account does. The password itself is not written anywhere.
pub fn credentials(dir: &Path, user: &str, password: &str, autologin: bool) -> Result<String> {
    let ok = user.starts_with(|c: char| c.is_ascii_alphabetic()) && user.len() <= 31 && user.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    ensure!(ok, "the user name must be ascii letters, digits or _, starting with a letter");
    ensure!(password.chars().count() >= 4 && !password.chars().any(char::is_control), "the password must be at least 4 characters");
    fs::create_dir_all(dir)?;
    let salt = match fs::read(dir.join("salt")) {
        Ok(s) if s.len() == 32 => s,
        _ => {
            let s = random::<32>()?.to_vec();
            fs::write(dir.join("salt"), &s)?;
            s
        }
    };
    let shadow = dict([(
        "SALTED-SHA512-PBKDF2",
        dict([
            ("entropy", Value::Data(pbkdf2_sha512(password.as_bytes(), &salt, ITERATIONS, 128))),
            ("iterations", Value::Integer((ITERATIONS as u64).into())),
            ("salt", Value::Data(salt)),
        ]),
    )]);
    let blob = base64(&bplist(&shadow)?);
    fs::write(dir.join("user"), format!("{user}\n"))?;
    fs::write(dir.join("shd.b64"), &blob)?;
    let kc = dir.join("kcpassword");
    let _ = fs::remove_file(&kc);
    if autologin {
        let mut o = OpenOptions::new();
        o.write(true).create(true).truncate(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
        o.open(&kc)?.write_all(&kcpassword(password.as_bytes()))?;
    }
    let digest = Sha256::digest(format!("{user} {autologin} {blob}"));
    Ok(digest.iter().take(8).map(|b| format!("{b:02x}")).collect())
}

fn base64(d: &[u8]) -> String {
    const T: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut s = String::new();
    for c in d.chunks(3) {
        let n = c.iter().enumerate().fold(0u32, |n, (i, &b)| n | (b as u32) << (16 - 8 * i));
        for i in 0..4 {
            s.push(if i <= c.len() { T[(n >> (18 - 6 * i)) as usize & 63] as char } else { '=' });
        }
    }
    s
}

/// A still picture through the wallpaper image extension: no GPU for aerials (gen_wallpaper_index.py).
fn wallpaper_index() -> Result<Vec<u8>> {
    const PICTURE: &str = "file:///System/Library/Wallpapers/.default/DefaultAerial.jpg";
    let s = |v: &str| Value::String(v.into());
    let color = Value::Array([0.2549019607843137, 0.4117647058823529, 0.6666666666666666, 1.0].map(Value::Real).to_vec());
    let config = bplist(&dict([
        ("placement", Value::Integer(4u64.into())),
        ("backgroundColor", dict([("components", color), ("colorSpace", Value::Data(bplist(&s("kCGColorSpaceGenericRGB"))?))])),
    ]))?;
    let options = bplist(&dict([("values", dict([("placement", dict([("picker", dict([("_0", dict([("id", s("FillScreen"))]))]))]))]))]))?;
    // 2026-12-06 22:00 UTC
    let when = Value::Date((std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_796_594_400)).into());
    let content = || {
        dict([
            (
                "Linked",
                dict([
                    (
                        "Content",
                        dict([
                            (
                                "Choices",
                                Value::Array(vec![dict([
                                    ("Configuration", Value::Data(config.clone())),
                                    ("Files", Value::Array(vec![dict([("relative", s(PICTURE))])])),
                                    ("Provider", s("com.apple.wallpaper.extension.image")),
                                ])]),
                            ),
                            ("EncodedOptionValues", Value::Data(options.clone())),
                            ("Shuffle", s("$null")),
                        ]),
                    ),
                    ("LastSet", when.clone()),
                    ("LastUse", when.clone()),
                ]),
            ),
            ("Type", s("linked")),
        ])
    };
    bplist(&dict([("AllSpacesAndDisplays", content()), ("Displays", dict([])), ("Spaces", dict([])), ("SystemDefault", content())]))
}

/// The engine's boot marker (tools m27_apply BOOTMARK): one console line once launchd runs jobs, saying whether the
/// root volume is writable and which serial ttys there are.
const BOOTMARK: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\">\n<dict>\n\t<key>Label</key>\n\t<string>com.anathema.bootmark</string>\n\t<key>ProgramArguments</key>\n\t<array>\n\t\t<string>/bin/sh</string>\n\t\t<string>-c</string>\n\t\t<string>b=$(/usr/sbin/sysctl -n kern.boottime | /usr/bin/sed 's/^{ sec = \\([0-9]*\\).*/\\1/'); n=$(/bin/date +%s); w=no; /usr/bin/touch /private/var/db/.anathema-rw 2&gt;/dev/null &amp;&amp; w=yes; echo \"anathema-booted: $((n-b))s after kernel start, root rw ${w}, ttys: $(/bin/ls /dev/cu.* 2&gt;/dev/null | /usr/bin/tr '\\n' ' ')\" &gt; /dev/console</string>\n\t</array>\n\t<key>RunAtLoad</key>\n\t<true/>\n</dict>\n</plist>\n";

/// nocry-adbd on the VirtIO console Anthem names `adb` and on port 5555, restarted when it exits.
const ADBD_PLIST: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\">\n<dict>\n\t<key>Label</key>\n\t<string>com.anathema.nocry-adbd</string>\n\t<key>ProgramArguments</key>\n\t<array>\n\t\t<string>/usr/local/sbin/nocry-adbd</string>\n\t\t<string>--tty</string>\n\t\t<string>/dev/cu.adb</string>\n\t\t<string>--tcp</string>\n\t\t<string>0.0.0.0:5555</string>\n\t</array>\n\t<key>RunAtLoad</key>\n\t<true/>\n\t<key>KeepAlive</key>\n\t<true/>\n\t<key>StandardErrorPath</key>\n\t<string>/private/var/log/nocry-adbd.log</string>\n</dict>\n</plist>\n";

/// `--test-vm`: what root-apply installs for a test machine (see rootapply's "test vm").
pub fn test_vm(out: &Path, adbd: &Path) -> Result<()> {
    let vm = out.join("vm");
    fs::create_dir_all(&vm)?;
    fs::copy(adbd, vm.join("nocry-adbd")).with_context(|| format!("copying {}", adbd.display()))?;
    fs::write(vm.join("com.anathema.bootmark.plist"), BOOTMARK)?;
    fs::write(vm.join("com.anathema.nocry-adbd.plist"), ADBD_PLIST)?;
    Ok(())
}

fn copy_dir(from: &Path, to: &Path) -> Result<()> {
    fs::create_dir_all(to)?;
    for e in fs::read_dir(from).with_context(|| format!("reading {}", from.display()))? {
        let e = e?;
        let dst = to.join(e.file_name());
        if e.file_type()?.is_dir() {
            copy_dir(&e.path(), &dst)?;
        } else {
            fs::copy(e.path(), &dst).with_context(|| format!("copying {}", e.path().display()))?;
        }
    }
    Ok(())
}

/// `app` is the on-stick disk installer (assets/M27Installer.app) and `companion` the companion app
/// (assets/Anathema.app), built from commit `build`. `app` is None for a volume written straight to its disk
/// (`build --installed`), which gets no disk installer.
/// `describe_caches`: the dyld caches go in as descriptions over the stock files in `inputs` (see [`cache_described`]);
/// only for a root put together in memory, while `inputs` stays where it is until the volume is written.
#[allow(clippy::too_many_arguments)]
pub fn make(inputs: &Path, aot_dir: &Path, out: &Path, account: &Path, app: Option<&Path>, companion: &Path, build: &str, describe_caches: bool) -> Result<()> {
    let _ = fs::remove_dir_all(out);
    fs::create_dir_all(out)?;
    fs::create_dir_all(out.join("creds"))?;
    for name in ["user", "shd.b64", "kcpassword"] {
        if account.join(name).exists() {
            fs::copy(account.join(name), out.join("creds").join(name))?;
        }
    }
    // before anything read from Apple's files: the test runs `make` this far without them
    if let Some(app) = app {
        copy_dir(app, &out.join("installer/M27Installer.app"))?;
    }
    let bundle = out.join("companion/Anathema.app");
    copy_dir(companion, &bundle)?;
    // the programs come translated, through aot/list.tsv, and the arm64 signature no longer describes them
    for d in ["Contents/MacOS", "Contents/_CodeSignature"] {
        let _ = fs::remove_dir_all(bundle.join(d));
    }
    fs::write(out.join("companion/build"), build)?;
    // by the entry list, so a blob store works too; symlinks are followed inside the cryptex
    let rosetta = crate::inputs::Part::load(inputs, "cryptex-rosetta")?;
    for rel in caches() {
        ev::log(format!("dyld cache: {rel}"));
        let src = rosetta.file(&rel).with_context(|| format!("{rel} is not in the Rosetta cryptex"))?;
        if describe_caches {
            cache_described(&src, &out.join("cache").join(&rel), &rel)?;
        } else {
            cache(&src, &out.join("cache").join(&rel), &rel)?;
        }
    }
    // root-apply reads aot/list.tsv and the files it names; MenuBarAgent.app is already in the root
    let aot = out.join("aot");
    fs::create_dir_all(&aot)?;
    let list = fs::read_to_string(aot_dir.join("list.tsv"))?;
    for line in list.lines() {
        let (_, file) = line.split_once('\t').context("list.tsv line without a tab")?;
        let (from, to) = (aot_dir.join(file), aot.join(file));
        if fs::hard_link(&from, &to).is_err() {
            fs::copy(&from, &to).with_context(|| format!("copying {}", from.display()))?;
        }
    }
    fs::write(aot.join("list.tsv"), list)?;
    fs::write(out.join("Index.plist"), wallpaper_index()?)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn no_autologin_unless_asked() {
        let d = std::env::temp_dir().join(format!("anathema-creds-{}", std::process::id()));
        let a = super::credentials(&d, "alice", "correct horse", false).unwrap();
        assert!(!d.join("kcpassword").exists());
        assert_eq!(super::credentials(&d, "alice", "correct horse", false).unwrap(), a);
        assert_ne!(super::credentials(&d, "alice", "other pass", false).unwrap(), a);
        super::credentials(&d, "alice", "correct horse", true).unwrap();
        assert!(d.join("kcpassword").exists());
        super::credentials(&d, "alice", "correct horse", false).unwrap();
        assert!(!d.join("kcpassword").exists());
        assert!(super::credentials(&d, "alice", "abc", false).is_err());
        let _ = std::fs::remove_dir_all(&d);
    }

    use super::*;

    /// `build --password-stdin --user NAME` as far as it can run without Apple's packages: the account the build
    /// writes (creds/user, creds/shd.b64) is copied into the payload like `make` does, and root-apply puts the hash
    /// into the user record. Only `--test-autologin` (a kcpassword) turns autologin on; otherwise nothing logs in.
    #[test]
    fn the_password_reaches_the_user_record_and_only_tests_autologin() {
        let work = std::env::temp_dir().join(format!("anathema-creds-chain-{}", std::process::id()));
        let _ = fs::remove_dir_all(&work);
        let ll = "Library/Preferences/com.apple.loginwindow.plist";
        for autologin in [false, true] {
            let (account, pay, tree) = (work.join(format!("account-{autologin}")), work.join(format!("pay-{autologin}")), work.join(format!("tree-{autologin}")));
            credentials(&account, "mallory", "correct horse", autologin).unwrap();
            assert_eq!(fs::read_to_string(account.join("user")).unwrap(), "mallory\n");
            assert!(!fs::read_to_string(account.join("shd.b64")).unwrap().is_empty());
            assert_eq!(account.join("kcpassword").exists(), autologin);

            // `make` copies the account and the two apps, then stops for want of Apple's files; the rest of the
            // payload root-apply reads is made up here
            let app = work.join("M27Installer.app");
            fs::create_dir_all(app.join("Contents/MacOS")).unwrap();
            fs::write(app.join("Contents/MacOS/M27Installer"), b"program").unwrap();
            fs::write(app.join("Contents/Info.plist"), b"info").unwrap();
            let companion = work.join("Anathema.app");
            for (f, text) in [("Contents/MacOS/Anathema", "arm64"), ("Contents/_CodeSignature/CodeResources", "arm64"), ("Contents/Info.plist", "info")] {
                fs::create_dir_all(companion.join(f).parent().unwrap()).unwrap();
                fs::write(companion.join(f), text).unwrap();
            }
            assert!(make(&work.join("no-inputs"), &work, &pay, &account, Some(&app), &companion, "0123abcd", false).is_err());
            assert!(!pay.join("companion/Anathema.app/Contents/MacOS").exists());
            fs::create_dir_all(pay.join("aot/MenuBarAgent.app/Contents")).unwrap();
            fs::write(pay.join("aot/MenuBarAgent.app/Contents/Info.plist"), b"info").unwrap();
            let mut list = String::new();
            for name in crate::build::COMPANION_PROGRAMS {
                list += &format!("Applications/Anathema.app/Contents/MacOS/{name}\t{name}.x86\n");
                fs::write(pay.join(format!("aot/{name}.x86")), b"x86").unwrap();
            }
            fs::write(pay.join("aot/list.tsv"), list).unwrap();
            fs::write(pay.join("Index.plist"), b"idx").unwrap();
            // a tree an earlier test build left behind
            fs::create_dir_all(tree.join("Library/Preferences")).unwrap();
            let mut stale = Dictionary::new();
            stale.insert("autoLoginUser".into(), Value::String("old".into()));
            stale.insert("autoLoginUserScreenLocked".into(), Value::Boolean(false));
            Value::Dictionary(stale).to_file_binary(tree.join(ll)).unwrap();
            fs::create_dir_all(tree.join("private/etc")).unwrap();
            fs::write(tree.join("private/etc/kcpassword"), b"stale").unwrap();

            let manifest = work.join(format!("apply-{autologin}.jsonl"));
            let args: Vec<String> = [tree.display().to_string(), pay.display().to_string(), "--manifest".into(), manifest.display().to_string()].into();
            anathema_rootapply::run(&args).unwrap();
            assert!(tree.join("usr/local/m27/M27Installer.app/Contents/MacOS/M27Installer").is_file());
            assert!(tree.join("usr/local/m27/installer-mode").is_file());
            for f in ["Contents/Info.plist", "Contents/MacOS/Anathema", "Contents/MacOS/anathema-update-helper"] {
                assert!(tree.join("Applications/Anathema.app").join(f).is_file(), "{f}");
            }
            assert!(!tree.join("Applications/Anathema.app/Contents/_CodeSignature").exists());
            let info = fs::read_to_string(tree.join("Library/Anathema/install.json")).unwrap();
            assert!(info.contains(r#""build": "0123abcd""#), "{info}");

            // the record carries the PBKDF2 blob of exactly this password and salt
            let rec = Value::from_file(tree.join("private/var/db/dslocal/nodes/Default/users/mallory.plist")).unwrap();
            let shd = rec.as_dictionary().unwrap().get("ShadowHashData").unwrap().as_array().unwrap()[0].as_data().unwrap().to_vec();
            let shd = Value::from_reader(std::io::Cursor::new(shd)).unwrap();
            let p = shd.as_dictionary().unwrap().get("SALTED-SHA512-PBKDF2").unwrap().as_dictionary().unwrap();
            assert_eq!(p.get("iterations").unwrap().as_unsigned_integer(), Some(ITERATIONS as u64));
            let salt = p.get("salt").unwrap().as_data().unwrap();
            assert_eq!(p.get("entropy").unwrap().as_data().unwrap(), pbkdf2_sha512(b"correct horse", salt, ITERATIONS, 128));

            let lw = Value::from_file(tree.join(ll)).unwrap();
            let lw = lw.as_dictionary().unwrap();
            if autologin {
                assert_eq!(lw.get("autoLoginUser").unwrap().as_string(), Some("mallory"));
                assert!(tree.join("private/etc/kcpassword").exists());
            } else {
                assert!(lw.get("autoLoginUser").is_none() && lw.get("autoLoginUserScreenLocked").is_none());
                assert!(!tree.join("private/etc/kcpassword").exists());
            }
        }
        let _ = fs::remove_dir_all(&work);
    }

    #[test]
    fn credentials_match_python() {
        // gen_credentials.py: kcpassword(b"hunter2") and hashlib.pbkdf2_hmac('sha512', b"password", b"salt", 2, 64)
        assert_eq!(kcpassword(b"hunter2").len(), 12);
        assert_eq!(kcpassword(b"hunter2")[0], b'h' ^ 0x7D);
        assert_eq!(&pbkdf2_sha512(b"password", b"salt", 2, 64)[..8], &[0xe1, 0xd9, 0xc1, 0x6a, 0xa6, 0x81, 0x70, 0x8a]);
        assert_eq!(base64(b"ab"), "YWI=");
        assert_eq!(base64(b"abc"), "YWJj");
        assert!(wallpaper_index().unwrap().starts_with(b"bplist00"));
    }

    /// A small cache with a 16 KiB-page signature, laid out as the real ones are (signature at the end).
    fn fake_cache(path: &std::path::Path) {
        let (body, cd_hash_off) = (3 * 4096 + 123u64, 88u32);
        let mut f = vec![0u8; body as usize];
        for (i, b) in f.iter_mut().enumerate() {
            *b = (i * 7 % 251) as u8;
        }
        let mut cd = vec![0u8; cd_hash_off as usize];
        cd[0..4].copy_from_slice(&0xFADE_0C02u32.to_be_bytes());
        cd[16..20].copy_from_slice(&cd_hash_off.to_be_bytes());
        cd[32..36].copy_from_slice(&(body as u32).to_be_bytes());
        cd[36] = 32;
        cd[37] = 2;
        cd[39] = 14;
        cd.extend(vec![0xAB; 32]);
        let cd_len = cd.len() as u32;
        cd[4..8].copy_from_slice(&cd_len.to_be_bytes());
        let mut other = vec![0u8; 20];
        other[0..4].copy_from_slice(&0xFADE_0C01u32.to_be_bytes());
        other[4..8].copy_from_slice(&20u32.to_be_bytes());
        let mut sb = Vec::new();
        let total = 12 + 16 + cd.len() + other.len();
        for w in [0xFADE_0CC0u32, total as u32, 2, 0, 28, 0x10000, 28 + cd.len() as u32] {
            sb.extend(w.to_be_bytes());
        }
        sb.extend(&cd);
        sb.extend(&other);
        f[0x28..0x30].copy_from_slice(&body.to_le_bytes());
        f[0x30..0x38].copy_from_slice(&(sb.len() as u64).to_le_bytes());
        f.extend(sb);
        std::fs::write(path, f).unwrap();
    }

    #[test]
    fn described_cache_reads_as_the_copied_one() {
        let d = std::env::temp_dir().join(format!("anathema-dcache-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let stock = d.join("stock");
        fake_cache(&stock);
        let rel = super::DRIVERKIT;
        let src = crate::inputs::Loc::whole(stock.clone());
        super::cache(&src, &d.join("copied"), rel).unwrap();
        super::cache_described(&src, &d.join("described"), rel).unwrap();
        let desc = std::fs::read(d.join(format!("described{}", anathema_rootapply::tree::Patched::SUFFIX))).unwrap();
        let p = std::sync::Arc::new(anathema_rootapply::tree::Patched::decode(&desc).unwrap());
        assert_eq!(p.encode(), desc);
        let made = anathema_rootapply::Data::Patched(p.clone()).read().unwrap();
        let copied = std::fs::read(d.join("copied")).unwrap();
        assert_ne!(copied, std::fs::read(&stock).unwrap(), "the signature was replaced");
        assert_eq!(made, copied);
        // reads that start and end inside edits and inside the stock bytes
        let f = std::fs::File::open(&stock).unwrap();
        for (at, n) in [(0x2c, 9), (0, 4096), (12000, 1000), (copied.len() as u64 - 77, 77)] {
            let mut b = vec![0u8; n];
            p.read_at(&f, at, &mut b).unwrap();
            assert_eq!(b, copied[at as usize..at as usize + n], "at {at}");
        }
        let _ = std::fs::remove_dir_all(&d);
    }
}
