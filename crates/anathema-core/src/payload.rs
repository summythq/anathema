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
const PATCHES: [Patch; 16] = [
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
    // SECURITY, an accepted relaxed check (PROGRESS.md 2026-12-16): nothing is sandboxed here (fix273m), so no app extension
    // has a container and all of them died with "plugin has invalid sandbox or container: error 22". A missing container is
    // accepted only when the extension's own program is under /System (not /System/Volumes), where only root can put one.
    // Every other extension is refused as before. gen_cache.py explains the code.
    patch!("", 268039595, [0xbf, 0x04, 0x00, 0x00, 0x00, 0xe8, 0xa5, 0xfe, 0x10, 0x00, 0x48, 0x89, 0xc7, 0xe8, 0x0d, 0xfe, 0x10, 0x00, 0x49, 0x89, 0xc6, 0x48, 0x89, 0xc7, 0xbe, 0x10, 0x00, 0x00, 0x00, 0xe8, 0x4b, 0xfe, 0x10, 0x00, 0x84, 0xc0, 0x0f, 0x85, 0x67, 0x01, 0x00, 0x00, 0x4c, 0x89, 0xf7, 0xff, 0x15, 0x12, 0x5f, 0x0b, 0x30, 0x31, 0xdb, 0xeb, 0x13], [0xe8, 0x80, 0xa9, 0x69, 0xf3, 0x99, 0xb6, 0x04, 0x97, 0x4c, 0x89, 0xf6, 0xe8, 0x1e, 0xbc, 0x69, 0xf3, 0x91, 0xe3, 0x17, 0x48, 0xb8, 0x2f, 0x53, 0x79, 0x73, 0x74, 0x65, 0x6d, 0x2f, 0x49, 0x39, 0x06, 0x0f, 0x94, 0xc3, 0x41, 0x80, 0x7e, 0x08, 0x56, 0x75, 0x02, 0x31, 0xdb, 0xeb, 0x1b, 0x90, 0x90, 0x90, 0x90, 0x90, 0x90, 0x90, 0x90], "fix273pk ExtensionFoundation /System extension without a sandbox container accepted"),
    patch!("", 403782298, [0xbf, 0x04, 0x00, 0x00, 0x00, 0xe8, 0x7c, 0xe5, 0xfd, 0xff, 0x48, 0x89, 0xc7, 0xe8, 0xc2, 0x7a, 0x01, 0x00, 0x49, 0x89, 0xc6, 0x48, 0x89, 0xc7, 0xbe, 0x10, 0x00, 0x00, 0x00, 0xe8, 0xf4, 0x7a, 0x01, 0x00, 0x84, 0xc0, 0x0f, 0x85, 0x6b, 0x01, 0x00, 0x00, 0x4c, 0x89, 0xf7, 0xff, 0x15, 0x23, 0x1a, 0xf4, 0x27, 0x45, 0x31, 0xe4, 0xeb, 0x14], [0xe8, 0x91, 0x64, 0x52, 0xeb, 0x99, 0xb6, 0x04, 0x97, 0x4c, 0x8d, 0xb5, 0xd0, 0xfb, 0xff, 0xff, 0x4c, 0x89, 0xf6, 0xe8, 0x28, 0x77, 0x52, 0xeb, 0x91, 0xe3, 0x18, 0x48, 0xb8, 0x2f, 0x53, 0x79, 0x73, 0x74, 0x65, 0x6d, 0x2f, 0x49, 0x39, 0x06, 0x41, 0x0f, 0x94, 0xc4, 0x41, 0x80, 0x7e, 0x08, 0x56, 0x75, 0x03, 0x45, 0x31, 0xe4, 0xeb, 0x14], "fix273pk PlugInKit /System extension without a sandbox container accepted"),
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
    resign(&mut f).with_context(|| format!("signing {rel}"))
}

fn be32(b: &[u8], at: usize) -> Result<u32> {
    Ok(u32::from_be_bytes(b.get(at..at + 4).context("signature blob is cut short")?.try_into()?))
}

/// Replaces the 16 KiB-page ad hoc code directory with a 4 KiB-page one (the x86_64 kernel rejects the former).
fn resign(f: &mut fs::File) -> Result<()> {
    const PAGE: u64 = 4096;
    let mut header = vec![0u8; 0x1000];
    f.seek(SeekFrom::Start(0))?;
    f.read_exact(&mut header)?;
    let q = |at: usize| u64::from_le_bytes(header[at..at + 8].try_into().unwrap());
    let (sig_off, sig_size) = (q(0x28), q(0x30));
    ensure!(sig_size > 12 && sig_size < 64 << 20, "implausible code signature size {sig_size}");
    let mut sb = vec![0u8; sig_size as usize];
    f.seek(SeekFrom::Start(sig_off))?;
    f.read_exact(&mut sb)?;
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
    f.seek(SeekFrom::Start(0))?;
    let mut done = 0;
    while done < limit {
        let n = (limit - done).min(buf.len() as u64) as usize;
        f.read_exact(&mut buf[..n])?;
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
    f.seek(SeekFrom::Start(sig_off))?;
    f.write_all(&out)?;
    f.seek(SeekFrom::Start(0x30))?;
    f.write_all(&padded.to_le_bytes())?;
    Ok(())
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
pub fn credentials(dir: &Path, user: &str, full_name: &str, password: &str, autologin: bool) -> Result<String> {
    let ok = user.starts_with(|c: char| c.is_ascii_alphabetic()) && user.len() <= 31 && user.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    ensure!(ok, "the user name must be ascii letters, digits or _, starting with a letter");
    ensure!(password.chars().count() >= 4 && !password.chars().any(char::is_control), "the password must be at least 4 characters");
    ensure!(full_name.chars().count() <= 80 && !full_name.chars().any(char::is_control), "the full name must be one line of at most 80 characters");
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
    // the name the login window shows; without one it is the account name, as before
    let full = dir.join("fullname");
    if full_name.trim().is_empty() {
        let _ = fs::remove_file(&full);
    } else {
        fs::write(&full, format!("{}\n", full_name.trim()))?;
    }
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
    // the stamp of an account without a full name is what it was before there were full names
    let named = if full_name.trim().is_empty() { String::new() } else { format!(" {}", full_name.trim()) };
    let digest = Sha256::digest(format!("{user} {autologin} {blob}{named}"));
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

/// The Metal layer every system ships when the assets have it: the Vulkan package (tools/m27/virtio3d/build-vulkan.sh's
/// tarball: Venus, lavapipe, the Khronos loader, /Library/Anathema/Vulkan and the loader's manifests in
/// /usr/local/share/vulkan) and the Metal bundle (tools/m27/metal/build-macos.sh). With a hardware Vulkan device the
/// gate gives processes Metal; on a CPU device or none it turns Metal and the display pipes off for the boot.
pub const GPU_VULKAN: &str = "anathema-vulkan-macos-x86_64.tar.gz";
pub const GPU_METAL: &str = "AnathemaMetal.bundle";
/// fix40's site (CoreDisplay::UseIOPresentment, 26C62): `--gpu` gives it its own code back
const FIX40_AT: u64 = 127225696;
/// The CoreDisplay vendor byte (26C62): CoreDisplay classifies each framebuffer by its class name and keeps
/// IOPresentment off when none is Intel, AMD, NVIDIA or Apple's paravirtual one. The byte is the constant its
/// classifier answers for "none of them" (1, unknown); 2 makes that the integrated-GPU answer, so IOPresentment and
/// display-pipe info follow CoreDisplay's preferences for an integrated GPU, without naming our classes after a GPU
/// maker. Checked against the bytes around it, which are unique in the file.
const VENDOR_AT: u64 = 128084084;
const VENDOR_BEFORE: [u8; 8] = [0x48, 0x83, 0xf8, 0xff, 0x0f, 0x94, 0xc0, 0xb9];
const VENDOR_AFTER: [u8; 13] = [0x00, 0x00, 0x00, 0x41, 0xbf, 0x08, 0x00, 0x00, 0x00, 0x44, 0x0f, 0x44, 0xf9];

/// `--gpu` on the main cache `make` wrote: fix40 out, the vendor byte in, signed again. Changes Apple's signed code.
fn gpu_cache(f: &mut fs::File) -> Result<()> {
    gpu_bytes(f)?;
    resign(f)
}

fn gpu_bytes(f: &mut fs::File) -> Result<()> {
    let fix40 = PATCHES.iter().find(|p| p.file.is_empty() && p.at == FIX40_AT).context("fix40 is not in the patch list")?;
    let mut have = vec![0u8; fix40.old.len()];
    f.seek(SeekFrom::Start(FIX40_AT))?;
    f.read_exact(&mut have)?;
    ensure!(have == fix40.new || have == fix40.old, "main cache+{FIX40_AT}: unexpected bytes for fix40");
    let mut ctx = [0u8; 22];
    f.seek(SeekFrom::Start(VENDOR_AT - 8))?;
    f.read_exact(&mut ctx)?;
    ensure!(ctx[..8] == VENDOR_BEFORE && ctx[9..] == VENDOR_AFTER, "main cache+{VENDOR_AT}: not CoreDisplay's vendor classifier");
    ensure!(ctx[8] == 1 || ctx[8] == 2, "main cache+{VENDOR_AT}: unexpected vendor byte {:#x}", ctx[8]);
    // both sites checked before either is written
    f.seek(SeekFrom::Start(FIX40_AT))?;
    f.write_all(fix40.old)?;
    f.seek(SeekFrom::Start(VENDOR_AT))?;
    f.write_all(&[2])?;
    Ok(())
}

/// Whether the assets hold the Metal layer (both parts); a build without it still works, without Metal.
pub fn has_metal_layer(assets: &Path) -> bool {
    assets.join(GPU_VULKAN).is_file() && assets.join(GPU_METAL).join("Contents/Info.plist").is_file()
}

/// For root-apply: the Vulkan package, unpacked from its gzip into gpu/vulkan.tar, and the Metal bundle
/// (gpu/AnathemaMetal.bundle).
pub fn metal_layer(out: &Path, assets: &Path) -> Result<()> {
    let g = out.join("gpu");
    let _ = fs::remove_dir_all(&g);
    fs::create_dir_all(&g)?;
    let gz = fs::File::open(assets.join(GPU_VULKAN)).with_context(|| format!("assets/{GPU_VULKAN}"))?;
    let mut tar = fs::File::create(g.join("vulkan.tar"))?;
    std::io::copy(&mut flate2::read::GzDecoder::new(gz), &mut tar).with_context(|| format!("unpacking assets/{GPU_VULKAN}"))?;
    copy_dir(&assets.join(GPU_METAL), &g.join(GPU_METAL))?;
    Ok(())
}

/// `--gpu`: the main cache for the GPU display path (`gpu_cache`), and the mark (gpu/iop) that has root-apply leave
/// fix39 out.
pub fn gpu(out: &Path) -> Result<()> {
    ev::log("--gpu: IOPresentment left on, CoreDisplay vendor byte patch (the shared cache is signed again ad hoc)");
    let mut f = OpenOptions::new().read(true).write(true).open(out.join("cache").join(MAIN)).context("the payload's main cache")?;
    gpu_cache(&mut f)?;
    fs::create_dir_all(out.join("gpu"))?;
    fs::write(out.join("gpu/iop"), "")?;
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
pub fn make(inputs: &Path, aot_dir: &Path, out: &Path, account: &Path, app: Option<&Path>, companion: &Path, build: &str) -> Result<()> {
    let _ = fs::remove_dir_all(out);
    fs::create_dir_all(out)?;
    fs::create_dir_all(out.join("creds"))?;
    for name in ["user", "fullname", "shd.b64", "kcpassword"] {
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
        cache(&src, &out.join("cache").join(&rel), &rel)?;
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
    /// The Metal layer goes into the payload only when the assets have both parts: the package as an uncompressed tar
    /// for root-apply and the bundle as it is; no gpu/iop without --gpu.
    #[test]
    fn metal_layer_from_the_assets() {
        use std::io::Write;
        let d = std::env::temp_dir().join(format!("anathema-metal-layer-{}", std::process::id()));
        let (assets, out) = (d.join("assets"), d.join("pay"));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(assets.join("AnathemaMetal.bundle/Contents/MacOS")).unwrap();
        assert!(!super::has_metal_layer(&assets));
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        gz.write_all(b"tar bytes").unwrap();
        fs::write(assets.join(super::GPU_VULKAN), gz.finish().unwrap()).unwrap();
        assert!(!super::has_metal_layer(&assets), "a bundle without Info.plist counted");
        fs::write(assets.join("AnathemaMetal.bundle/Contents/Info.plist"), b"info").unwrap();
        fs::write(assets.join("AnathemaMetal.bundle/Contents/MacOS/AnathemaMetal"), b"gate").unwrap();
        assert!(super::has_metal_layer(&assets));
        super::metal_layer(&out, &assets).unwrap();
        assert_eq!(fs::read(out.join("gpu/vulkan.tar")).unwrap(), b"tar bytes");
        assert_eq!(fs::read(out.join("gpu/AnathemaMetal.bundle/Contents/MacOS/AnathemaMetal")).unwrap(), b"gate");
        assert!(!out.join("gpu/iop").exists());
        let _ = fs::remove_dir_all(&d);
    }

    /// `--gpu`'s two bytes, on a sparse file with only those sites: fix40 back to CoreDisplay's code, the vendor byte
    /// 1 -> 2; a second run changes nothing; a file without CoreDisplay's classifier there is refused untouched.
    #[test]
    fn gpu_bytes_restore_fix40_and_set_the_vendor_byte() {
        use std::io::{Read, Seek, SeekFrom, Write};
        let p = std::env::temp_dir().join(format!("anathema-gpu-bytes-{}", std::process::id()));
        let mut f = fs::OpenOptions::new().read(true).write(true).create(true).truncate(true).open(&p).unwrap();
        f.set_len(super::VENDOR_AT + 64).unwrap();
        f.seek(SeekFrom::Start(super::FIX40_AT)).unwrap();
        f.write_all(&[0x31, 0xc0, 0xc3]).unwrap();
        f.seek(SeekFrom::Start(super::VENDOR_AT - 8)).unwrap();
        f.write_all(&super::VENDOR_BEFORE).unwrap();
        f.write_all(&[1]).unwrap();
        f.write_all(&super::VENDOR_AFTER).unwrap();
        let read = |f: &mut fs::File, at: u64, n: usize| {
            let mut b = vec![0u8; n];
            f.seek(SeekFrom::Start(at)).unwrap();
            f.read_exact(&mut b).unwrap();
            b
        };
        for _ in 0..2 {
            super::gpu_bytes(&mut f).unwrap();
            assert_eq!(read(&mut f, super::FIX40_AT, 3), [0x80, 0x3d, 0x16]);
            assert_eq!(read(&mut f, super::VENDOR_AT, 1), [2]);
        }
        f.seek(SeekFrom::Start(super::VENDOR_AT - 8)).unwrap();
        f.write_all(&[0x90; 8]).unwrap();
        f.seek(SeekFrom::Start(super::FIX40_AT)).unwrap();
        f.write_all(&[0x31, 0xc0, 0xc3]).unwrap();
        assert!(super::gpu_bytes(&mut f).is_err());
        assert_eq!(read(&mut f, super::FIX40_AT, 3), [0x31, 0xc0, 0xc3], "nothing written when a site is wrong");
        drop(f);
        let _ = fs::remove_file(&p);
    }

    #[test]
    fn no_autologin_unless_asked() {
        let d = std::env::temp_dir().join(format!("anathema-creds-{}", std::process::id()));
        let a = super::credentials(&d, "alice", "", "correct horse", false).unwrap();
        assert!(!d.join("kcpassword").exists());
        assert_eq!(super::credentials(&d, "alice", "", "correct horse", false).unwrap(), a);
        assert_ne!(super::credentials(&d, "alice", "", "other pass", false).unwrap(), a);
        super::credentials(&d, "alice", "", "correct horse", true).unwrap();
        assert!(d.join("kcpassword").exists());
        super::credentials(&d, "alice", "", "correct horse", false).unwrap();
        assert!(!d.join("kcpassword").exists());
        assert!(super::credentials(&d, "alice", "", "abc", false).is_err());
        // a full name is kept beside the account name and changes the stamp; taking it away removes it again
        let named = super::credentials(&d, "alice", "Alice Liddell", "correct horse", false).unwrap();
        assert_ne!(named, a);
        assert_eq!(fs::read_to_string(d.join("fullname")).unwrap(), "Alice Liddell\n");
        assert_eq!(super::credentials(&d, "alice", "", "correct horse", false).unwrap(), a);
        assert!(!d.join("fullname").exists());
        assert!(super::credentials(&d, "alice", "two\nlines", "correct horse", false).is_err());
        // names are counted in characters, not bytes: 80 two-byte letters pass, 81 do not; nothing is cut or changed
        for name in ["Zoë O’Brien-Núñez", "D'Arcy O'Neil", "李小龍", &"é".repeat(80)] {
            super::credentials(&d, "alice", name, "correct horse", false).unwrap();
            assert_eq!(fs::read_to_string(d.join("fullname")).unwrap(), format!("{name}\n"));
        }
        assert!(super::credentials(&d, "alice", &"é".repeat(81), "correct horse", false).is_err());
        // spaces around the name are not part of it
        super::credentials(&d, "alice", "  Ada Lovelace ", "correct horse", false).unwrap();
        assert_eq!(fs::read_to_string(d.join("fullname")).unwrap(), "Ada Lovelace\n");
        let _ = std::fs::remove_dir_all(&d);
    }

    use super::*;

    /// This list and the one of the image builders' pipeline (gen_cache.py) patch the same cache. fix273pk was in that one
    /// only, and every app extension died on installed systems. Places differ in kind (a file offset here, a function
    /// there), so the names and the bytes are compared.
    #[test]
    fn the_cache_patches_are_those_of_gen_cache_py() {
        let py = include_str!("../../../tools/m27/r273/pipeline/gen_cache.py");
        let list = py.split_once("\nPATCHES = [").unwrap().1.split_once("\n]").unwrap().0;
        let code: String = list.lines().filter(|l| !l.trim_start().starts_with('#')).collect::<Vec<_>>().join("\n");
        let quoted: Vec<&str> = code.split('\'').skip(1).step_by(2).collect();
        let name = |what: &str| what.split(' ').next().unwrap().to_string();
        let mut theirs: Vec<(String, String, String)> = (2..quoted.len()).filter(|&i| quoted[i].starts_with("fix")).map(|i| (name(quoted[i]), quoted[i - 2].into(), quoted[i - 1].into())).collect();
        assert!(theirs.len() >= 15 && py.contains("what = 'unwind273 "), "gen_cache.py is written differently now");
        let hex = |b: &[u8]| b.iter().map(|x| format!("{x:02x}")).collect::<String>();
        // gen_cache.py works unwind273's bytes out from the cache
        let mut ours: Vec<(String, String, String)> = PATCHES.iter().filter(|p| name(p.what) != "unwind273").map(|p| (name(p.what), hex(p.old), hex(p.new))).collect();
        assert_eq!(ours.len() + 1, PATCHES.len());
        theirs.sort();
        ours.sort();
        assert_eq!(ours, theirs);
        assert!(PATCHES.iter().all(|p| p.old.len() == p.new.len()));
    }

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
            // one of the two accounts has a full name: it must reach the record the login window reads
            // with an accent, an apostrophe and a letter outside Latin-1, which the record must keep as they are
            let full = if autologin { "" } else { "Zoë O’Brien-Núñez Šimić" };
            credentials(&account, "mallory", full, "correct horse", autologin).unwrap();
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
            assert!(make(&work.join("no-inputs"), &work, &pay, &account, Some(&app), &companion, "0123abcd").is_err());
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
            let text = |k: &str| rec.as_dictionary().unwrap().get(k).unwrap().as_array().unwrap()[0].as_string().unwrap().to_string();
            assert_eq!(text("name"), "mallory");
            assert_eq!(text("realname"), if full.is_empty() { "mallory" } else { full }, "the login window's name");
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
}
