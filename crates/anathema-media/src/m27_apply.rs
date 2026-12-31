//! Host-side replacement for the install-guest steps of the m27 pipeline (tools/m27/r273/pipeline/guest/apply.sh,
//! inst.sh, prep_target.sh): everything works on a directory tree BEFORE `apfs-mkfs --from-dir`, with no macOS
//! tools (diskutil, dscl, plutil, defaults, PlistBuddy, chown, ditto). Owners and modes that a non-root host cannot
//! store go to the writer's meta.json (`{"rel/path": {"uid":..,"gid":..,"mode":..}}`, see apfs_write::DirTree).
//!
//! Convention (see `untar`): on disk every file is at least 0600 and every directory 0700 for the host user, so the
//! tree can be edited and read without root; the TRUE mode lives in the meta whenever it differs. The writer's
//! default owner is 0:0, so only non-root owners need entries.
use crate::plist::Value;
use crate::plist_io::{dict_remove, dict_set, parse_any, write_any};
use anathema_rootapply::home::{HOME_FOLDERS, HOME_MODE};
use anyhow::{bail, ensure, Context, Result};
use serde_json::{Map, Value as J};
use std::fs;
use std::path::{Path, PathBuf};

pub struct Tree {
    pub root: PathBuf,
    /// meta.json contents (merged with whatever the caller loaded)
    pub meta: Map<String, J>,
    pub log: Vec<String>,
}

impl Tree {
    pub fn new(root: &Path) -> Self {
        Tree { root: root.into(), meta: Map::new(), log: vec![] }
    }
    pub fn say(&mut self, s: impl Into<String>) {
        let s = s.into();
        eprintln!("{s}");
        self.log.push(s);
    }
    pub fn p(&self, rel: &str) -> PathBuf {
        self.root.join(rel.trim_start_matches('/'))
    }
    pub fn load_meta(&mut self, json: &str) -> Result<()> {
        let J::Object(m) = serde_json::from_str(json)? else { bail!("meta must be an object") };
        for (k, v) in m {
            let k = k.trim_matches('/').to_string();
            match (self.meta.get_mut(&k), v) {
                (Some(J::Object(a)), J::Object(b)) => a.extend(b),
                (_, v) => {
                    self.meta.insert(k, v);
                }
            }
        }
        Ok(())
    }
    /// Set owner and/or mode of `rel` in the meta (None leaves a field alone).
    pub fn set(&mut self, rel: &str, uid: Option<u32>, gid: Option<u32>, mode: Option<u16>) {
        let e = self.meta.entry(rel.trim_matches('/').to_string()).or_insert_with(|| J::Object(Map::new()));
        let J::Object(o) = e else { return };
        if let Some(u) = uid {
            o.insert("uid".into(), u.into());
        }
        if let Some(g) = gid {
            o.insert("gid".into(), g.into());
        }
        if let Some(m) = mode {
            o.insert("mode".into(), m.into());
        }
    }
    /// The mode `rel` will have on the volume: meta override, else the host mode.
    pub fn mode_of(&self, rel: &str) -> Result<u16> {
        if let Some(m) = self.meta.get(rel.trim_matches('/')).and_then(|o| o.get("mode")).and_then(|m| m.as_u64()) {
            return Ok(m as u16);
        }
        host_mode(&self.p(rel))
    }
    pub fn exists(&self, rel: &str) -> bool {
        fs::symlink_metadata(self.p(rel)).is_ok()
    }
    pub fn mkdir(&mut self, rel: &str) -> Result<()> {
        fs::create_dir_all(self.p(rel)).with_context(|| format!("mkdir {rel}"))
    }
    /// Write a file with its final mode (host copy gets at least 0600).
    pub fn put(&mut self, rel: &str, data: &[u8], mode: u16) -> Result<()> {
        if let Some(d) = self.p(rel).parent() {
            fs::create_dir_all(d)?;
        }
        fs::write(self.p(rel), data).with_context(|| format!("writing {rel}"))?;
        set_host_mode(&self.p(rel), mode | 0o600)?;
        self.set(rel, None, None, Some(mode));
        Ok(())
    }
    /// `inst()` of apply.sh: copy a payload file over the target path with mode (owner root:wheel = default).
    pub fn install(&mut self, src: &Path, rel: &str, mode: u16) -> Result<()> {
        if let Some(d) = self.p(rel).parent() {
            fs::create_dir_all(d)?;
        }
        let _ = fs::remove_file(self.p(rel));
        fs::copy(src, self.p(rel)).with_context(|| format!("copying {} -> {rel}", src.display()))?;
        set_host_mode(&self.p(rel), mode | 0o600)?;
        self.set(rel, None, None, Some(mode));
        self.say(format!("installed {rel}"));
        Ok(())
    }
    /// `off()` of apply.sh: rename to NAME.off if it exists.
    pub fn off(&mut self, rel: &str) -> Result<bool> {
        if !self.exists(rel) {
            return Ok(false);
        }
        self.rename(rel, &format!("{rel}.off"))?;
        self.say(format!("off {rel}"));
        Ok(true)
    }
    /// Rename with the meta entry (and entries below it) following.
    pub fn rename(&mut self, from: &str, to: &str) -> Result<()> {
        if let Some(d) = self.p(to).parent() {
            fs::create_dir_all(d)?;
        }
        if self.p(to).is_dir() {
            fs::remove_dir_all(self.p(to))?;
        } else {
            let _ = fs::remove_file(self.p(to));
        }
        fs::rename(self.p(from), self.p(to)).with_context(|| format!("rename {from} -> {to}"))?;
        let (f, t) = (from.trim_matches('/'), to.trim_matches('/'));
        let keys: Vec<String> = self.meta.keys().filter(|k| *k == f || k.starts_with(&format!("{f}/"))).cloned().collect();
        for k in keys {
            if let Some(v) = self.meta.remove(&k) {
                self.meta.insert(format!("{t}{}", &k[f.len()..]), v);
            }
        }
        Ok(())
    }
    pub fn remove(&mut self, rel: &str) -> Result<bool> {
        let p = self.p(rel);
        let Ok(md) = fs::symlink_metadata(&p) else { return Ok(false) };
        if md.is_dir() {
            fs::remove_dir_all(&p)?;
        } else {
            fs::remove_file(&p)?;
        }
        let r = rel.trim_matches('/');
        self.meta.retain(|k, _| k != r && !k.starts_with(&format!("{r}/")));
        Ok(true)
    }
    pub fn read_plist(&self, rel: &str) -> Result<(Value, bool)> {
        parse_any(&fs::read(self.p(rel)).with_context(|| format!("reading {rel}"))?).with_context(|| format!("parsing {rel}"))
    }
    pub fn write_plist(&mut self, rel: &str, v: &Value, binary: bool, mode: u16) -> Result<()> {
        let mode = if self.exists(rel) { self.mode_of(rel)? } else { mode };
        self.put(rel, &write_any(v, binary)?, mode)
    }
    /// `defaults write FILE KEY VALUE`: binary plist, created (mode `mode`) when missing, mode kept otherwise.
    pub fn defaults_write(&mut self, rel: &str, key: &str, val: Value, mode: u16) -> Result<()> {
        let (mut v, bin) = if self.exists(rel) { self.read_plist(rel)? } else { (Value::Dict(vec![]), true) };
        dict_set(&mut v, key, val)?;
        self.write_plist(rel, &v, bin, mode)
    }
    /// `defaults delete FILE KEY`: true when the key was there. A missing file or key leaves the tree alone.
    pub fn defaults_delete(&mut self, rel: &str, key: &str) -> Result<bool> {
        if !self.exists(rel) {
            return Ok(false);
        }
        let (mut v, bin) = self.read_plist(rel)?;
        if !dict_remove(&mut v, key) {
            return Ok(false);
        }
        self.write_plist(rel, &v, bin, 0o644)?;
        Ok(true)
    }
    /// Make `rel` and everything below it owned by uid:gid (meta entries; modes untouched).
    pub fn chown_tree(&mut self, rel: &str, uid: u32, gid: u32) -> Result<()> {
        let mut stack = vec![rel.trim_matches('/').to_string()];
        while let Some(r) = stack.pop() {
            self.set(&r, Some(uid), Some(gid), None);
            let p = self.p(&r);
            if fs::symlink_metadata(&p)?.is_dir() {
                for e in fs::read_dir(&p)? {
                    stack.push(format!("{r}/{}", e?.file_name().to_string_lossy()));
                }
            }
        }
        Ok(())
    }
    pub fn meta_json(&self) -> String {
        serde_json::to_string_pretty(&self.meta).unwrap()
    }
}

/// Unix hosts keep modes on disk (files >= 0600, dirs 0700); elsewhere every mode goes to the meta.
const HOST_MODES: bool = cfg!(unix);
#[cfg(unix)]
fn host_mode(p: &Path) -> Result<u16> {
    use std::os::unix::fs::PermissionsExt;
    Ok((fs::symlink_metadata(p)?.permissions().mode() & 0o7777) as u16)
}
#[cfg(unix)]
fn set_host_mode(p: &Path, m: u16) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(p, fs::Permissions::from_mode(m as u32 & 0o777)).with_context(|| format!("chmod {}", p.display()))
}
/// No modes on Windows: untar records every mode in the meta (HOST_MODES), so this is only a default.
#[cfg(not(unix))]
fn host_mode(p: &Path) -> Result<u16> {
    Ok(if fs::symlink_metadata(p)?.is_dir() { 0o755 } else { 0o644 })
}
#[cfg(not(unix))]
fn set_host_mode(_: &Path, _: u16) -> Result<()> {
    Ok(())
}

// ------------------------------------------------------------------------------------------------ credentials

const KC_KEY: [u8; 11] = [0x7D, 0x89, 0x52, 0x23, 0xD2, 0xBC, 0xDD, 0xEA, 0xA3, 0xB9, 0x1F];
pub const PBKDF2_ITERATIONS: u32 = 45454;

/// /etc/kcpassword: password, one NUL, padded with NULs to a multiple of 12, XOR Apple's fixed key (gen_credentials.py).
pub fn kcpassword(pw: &[u8]) -> Vec<u8> {
    let mut d = pw.to_vec();
    d.push(0);
    while d.len() % 12 != 0 {
        d.push(0);
    }
    d.iter().enumerate().map(|(i, b)| b ^ KC_KEY[i % KC_KEY.len()]).collect()
}

fn pbkdf2_sha512(pw: &[u8], salt: &[u8], iters: u32, dklen: usize) -> Vec<u8> {
    use hmac::{Hmac, KeyInit, Mac};
    let mut out = vec![];
    let mut block = 1u32;
    while out.len() < dklen {
        let mac = |data: &[u8]| {
            let mut m = Hmac::<sha2::Sha512>::new_from_slice(pw).unwrap();
            m.update(data);
            m.finalize().into_bytes()
        };
        let mut s = salt.to_vec();
        s.extend_from_slice(&block.to_be_bytes());
        let mut u = mac(&s);
        let mut t = u;
        for _ in 1..iters {
            u = mac(&u);
            t.iter_mut().zip(u.iter()).for_each(|(a, b)| *a ^= b);
        }
        out.extend_from_slice(&t);
        block += 1;
    }
    out.truncate(dklen);
    out
}

/// The ShadowHashData blob (a bplist of the SALTED-SHA512-PBKDF2 entry) that opendirectoryd stores for a user.
pub fn shadow_hash_data(pw: &[u8], salt: &[u8; 32], iters: u32) -> Result<Vec<u8>> {
    let inner = Value::Dict(vec![
        ("entropy".into(), Value::Data(pbkdf2_sha512(pw, salt, iters, 128))),
        ("iterations".into(), Value::Int(iters as i64)),
        ("salt".into(), Value::Data(salt.to_vec())),
    ]);
    crate::plist_io::to_binary(&Value::Dict(vec![("SALTED-SHA512-PBKDF2".into(), inner)]))
}

pub struct Creds {
    pub user: String,
    /// the person's name as the login window shows it; empty: the account name
    pub full_name: String,
    /// ShadowHashData of the account password: this is what the login window checks what is typed against
    pub shd: Vec<u8>,
    /// /etc/kcpassword for autologin, empty when the payload has none (only an autologin build needs it)
    pub kcpassword: Vec<u8>,
}

impl Creds {
    /// Load what gen_credentials.py wrote (`user`, `shd.b64`; `kcpassword` only when the payload was made for autologin).
    pub fn load(dir: &Path) -> Result<Self> {
        use base64::Engine;
        let rd = |n: &str| fs::read(dir.join(n)).with_context(|| format!("reading {}/{n}", dir.display()));
        let shd = base64::engine::general_purpose::STANDARD.decode(String::from_utf8(rd("shd.b64")?)?.trim())?;
        let full_name = fs::read_to_string(dir.join("fullname")).unwrap_or_default().trim().to_string();
        Ok(Creds { user: String::from_utf8(rd("user")?)?.trim().to_string(), full_name, shd, kcpassword: fs::read(dir.join("kcpassword")).unwrap_or_default() })
    }
}

/// UUID text (upper case) from 16 random-ish bytes (version 4 bits set).
pub fn uuid_text(mut b: [u8; 16]) -> String {
    b[6] = b[6] & 0x0F | 0x40;
    b[8] = b[8] & 0x3F | 0x80;
    let h: Vec<String> = b.iter().map(|x| format!("{x:02X}")).collect();
    format!("{}-{}-{}-{}-{}", h[0..4].concat(), h[4..6].concat(), h[6..8].concat(), h[8..10].concat(), h[10..16].concat())
}

fn random_uuid() -> String {
    let mut b = [0u8; 16];
    let ok = fs::File::open("/dev/urandom").and_then(|mut f| std::io::Read::read_exact(&mut f, &mut b)).is_ok();
    if !ok {
        let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
        let h = <sha2::Sha256 as sha2::Digest>::digest(format!("{t}{}", std::process::id()));
        b.copy_from_slice(&h[..16]);
    }
    uuid_text(b)
}

fn arr(s: &str) -> Value {
    Value::Array(vec![Value::Str(s.into())])
}

/// The record `dscl . -create /Users/NAME ...` plus fix37 produce (key set identical to the reference's), as plist.
pub fn user_record(c: &Creds, uid: u32, gid: u32, uuid: &str, creation_time: f64) -> Value {
    let policy = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\">\n<dict>\n\t<key>creationTime</key>\n\t<real>{creation_time:.6}</real>\n</dict>\n</plist>\n"
    );
    Value::Dict(vec![
        ("ShadowHashData".into(), Value::Array(vec![Value::Data(c.shd.clone())])),
        ("accountPolicyData".into(), Value::Array(vec![Value::Data(policy.into_bytes())])),
        ("authentication_authority".into(), arr(";ShadowHash;HASHLIST:<SALTED-SHA512-PBKDF2>")),
        ("generateduid".into(), arr(uuid)),
        ("gid".into(), arr(&gid.to_string())),
        ("home".into(), arr(&format!("/Users/{}", c.user))),
        ("name".into(), arr(&c.user)),
        ("passwd".into(), arr("********")),
        ("realname".into(), arr(if c.full_name.is_empty() { &c.user } else { &c.full_name })),
        ("shell".into(), arr("/bin/zsh")),
        ("uid".into(), arr(&uid.to_string())),
    ])
}

// ------------------------------------------------------------------------------------------------ the steps

pub const DSLOCAL: &str = "private/var/db/dslocal/nodes/Default";
const LD: &str = "System/Library/LaunchDaemons";
const LA: &str = "System/Library/LaunchAgents";
const CS: &str = "System/Library/CoreServices";

pub struct Cfg {
    /// payload directory (creds/, cache/, bin/, aot/, Index.plist), the layout 50-payload.sh makes
    pub payload: PathBuf,
    pub uid: u32,
    pub gid: u32,
    /// generateduid of the new user (random when None)
    pub uuid: Option<String>,
    /// creationTime of the new user's accountPolicyData (now when None)
    pub creation_time: Option<f64>,
    /// optional dslocal/nodes/Default of a donor system: records missing in the tree are copied (fix273b)
    pub donor_dslocal: Option<PathBuf>,
    /// TEST BUILDS ONLY: log the user in without a password (autoLoginUser + /etc/kcpassword + no lock screen after
    /// an auto-login). Off for every shipped build: boots stop at the login window and the user types the password.
    pub autologin: bool,
}

/// inst.sh: the stock x86_64 dyld caches go before the payload's patched ones come in.
pub const CACHES: [&str; 9] = [
    "System/Library/dyld/dyld_shared_cache_x86_64",
    "System/Library/dyld/dyld_shared_cache_x86_64.01",
    "System/Library/dyld/dyld_shared_cache_x86_64.02",
    "System/Library/dyld/dyld_shared_cache_x86_64.03",
    "System/Library/dyld/dyld_shared_cache_x86_64.04",
    "System/Library/dyld/dyld_shared_cache_x86_64.05",
    "System/Library/dyld/dyld_shared_cache_x86_64.06",
    "System/DriverKit/System/Library/dyld/dyld_shared_cache_x86_64",
    "System/DriverKit/System/Library/dyld/dyld_shared_cache_x86_64.symbols",
];

fn files_below(dir: &Path) -> Result<Vec<PathBuf>> {
    let mut out = vec![];
    let mut st = vec![dir.to_path_buf()];
    while let Some(d) = st.pop() {
        for e in fs::read_dir(&d)? {
            let e = e?;
            if e.file_type()?.is_dir() {
                st.push(e.path());
            } else {
                out.push(e.path());
            }
        }
    }
    out.sort();
    Ok(out)
}

fn glob_dir(t: &Tree, dir: &str, prefix: &str, suffix: &str) -> Vec<String> {
    let mut v: Vec<String> = fs::read_dir(t.p(dir))
        .map(|d| d.filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n.starts_with(prefix) && n.ends_with(suffix)).collect())
        .unwrap_or_default();
    v.sort();
    v.into_iter().map(|n| format!("{dir}/{n}")).collect()
}

/// dyld caches (11 patches, made by gen_cache.py): payload/cache/** over the tree, mode 755.
pub fn install_caches(t: &mut Tree, payload: &Path) -> Result<usize> {
    for c in CACHES {
        t.remove(c)?;
    }
    let base = payload.join("cache");
    let mut n = 0;
    for f in files_below(&base)? {
        let rel = f.strip_prefix(&base)?.to_string_lossy().replace('\\', "/");
        t.install(&f, &rel, 0o755)?;
        n += 1;
    }
    Ok(n)
}

/// Check that the patched bytes of gen_cache.py's PATCHES are in an installed cache (read-only).
pub fn check_patch(file: &Path, offset: u64, new: &[u8]) -> Result<bool> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = fs::File::open(file)?;
    f.seek(SeekFrom::Start(offset))?;
    let mut b = vec![0u8; new.len()];
    f.read_exact(&mut b)?;
    Ok(b == new)
}

/// fix273b: copy records the tree lacks from a donor dslocal, skip users with uid >= 500. Returns files copied.
pub fn copy_missing_dslocal(t: &mut Tree, donor: &Path) -> Result<usize> {
    let mut n = 0;
    for d in fs::read_dir(donor)? {
        let d = d?;
        if !d.file_type()?.is_dir() {
            continue;
        }
        let name = d.file_name().to_string_lossy().into_owned();
        for f in fs::read_dir(d.path())? {
            let f = f?;
            let fname = f.file_name().to_string_lossy().into_owned();
            if !fname.ends_with(".plist") {
                continue;
            }
            let rel = format!("{DSLOCAL}/{name}/{fname}");
            if t.exists(&rel) {
                continue;
            }
            let bytes = fs::read(f.path())?;
            if name == "users" {
                let (v, _) = parse_any(&bytes)?;
                let uid = v.get("uid").and_then(|a| a.as_array()).and_then(|a| a.first()).and_then(|s| s.as_str()).and_then(|s| s.parse::<i64>().ok()).unwrap_or(0);
                if uid >= 500 {
                    t.say(format!("dslocal: skipped the donor's user {fname} (uid {uid})"));
                    continue;
                }
            }
            t.put(&rel, &bytes, 0o600)?;
            n += 1;
        }
    }
    Ok(n)
}

/// `chmod -R go-rwx` + root:wheel on the dslocal tree.
pub fn lock_dslocal(t: &mut Tree) -> Result<()> {
    let mut st = vec![DSLOCAL.to_string()];
    while let Some(r) = st.pop() {
        let m = t.mode_of(&r)? & 0o700;
        t.set(&r, Some(0), Some(0), Some(m));
        if t.p(&r).is_dir() {
            for e in fs::read_dir(t.p(&r))? {
                st.push(format!("{r}/{}", e?.file_name().to_string_lossy()));
            }
        }
    }
    Ok(())
}

/// fix273b tail + fix37: admin group reset to [root], then the login user added (users list only, like dscl -append).
pub fn admin_group(t: &mut Tree, user: &str) -> Result<()> {
    let rel = format!("{DSLOCAL}/groups/admin.plist");
    let (mut v, bin) = t.read_plist(&rel)?;
    dict_set(&mut v, "users", Value::Array(vec![Value::Str("root".into())]))?;
    dict_set(&mut v, "groupmembers", Value::Array(vec![]))?;
    if let Some(Value::Array(u)) = v.get("users").cloned().as_ref() {
        let mut u = u.clone();
        u.push(Value::Str(user.into()));
        dict_set(&mut v, "users", Value::Array(u))?;
    }
    t.write_plist(&rel, &v, bin, 0o600)
}

/// The system loginwindow preferences (autoLoginUser lives here).
pub const LOGINWINDOW: &str = "Library/Preferences/com.apple.loginwindow.plist";

/// inst.sh login user + fix37 + fix89: dslocal record (with the password hash), home, and autologin only when
/// `cfg.autologin` is set. Without it nothing in the tree logs the user in: a leftover `autoLoginUser` or
/// `kcpassword` (an earlier apply, a donor) is taken out.
pub fn login_user(t: &mut Tree, c: &Creds, cfg: &Cfg, now: f64) -> Result<String> {
    let uuid = cfg.uuid.clone().unwrap_or_else(random_uuid);
    let rec = user_record(c, cfg.uid, cfg.gid, &uuid, cfg.creation_time.unwrap_or(now));
    t.put(&format!("{DSLOCAL}/users/{}.plist", c.user), &crate::plist_io::to_binary(&rec)?, 0o600)?;
    admin_group(t, &c.user)?;
    let home = format!("Users/{}", c.user);
    t.mkdir(&home)?;
    t.set(&home, Some(cfg.uid), Some(cfg.gid), Some(HOME_MODE as u16));
    if cfg.autologin {
        t.say("== autologin ON (test build): the account is logged in without its password");
        t.defaults_write(LOGINWINDOW, "autoLoginUser", Value::Str(c.user.clone()), 0o644)?;
    } else {
        t.say("== autologin off: the boot stops at the login window");
        for k in ["autoLoginUser", "autoLoginUserScreenLocked"] {
            if t.defaults_delete(LOGINWINDOW, k)? {
                t.say(format!("removed a stale {k}"));
            }
        }
        if t.remove("private/etc/kcpassword")? {
            t.say("removed a stale private/etc/kcpassword");
        }
    }
    t.say(format!("user {} uid {} uuid {uuid}", c.user, cfg.uid));
    Ok(uuid)
}

/// A new home's folders and modes: Photos needs Pictures for its library, the modes keep the other accounts out.
/// Everything below becomes the user's.
fn new_home(t: &mut Tree, home: &str, uid: u32, gid: u32) -> Result<()> {
    for f in HOME_FOLDERS {
        let dp = format!("{home}/{}", f.path);
        t.mkdir(&dp)?;
        if f.localized {
            t.put(&format!("{dp}/.localized"), b"", 0o644)?;
        }
        t.set(&dp, None, None, Some(f.mode as u16));
    }
    t.chown_tree(home, uid, gid)?;
    t.set(home, None, None, Some(HOME_MODE as u16));
    Ok(())
}

/// fix2: `_PanicOnCrash` out of every LaunchDaemon plist (text edit for XML, so nothing else in the file changes).
pub fn remove_panic_on_crash(t: &mut Tree) -> Result<usize> {
    let mut n = 0;
    for rel in glob_dir(t, LD, "", ".plist") {
        let b = fs::read(t.p(&rel))?;
        if !contains(&b, b"_PanicOnCrash") {
            continue;
        }
        if crate::plist_io::is_binary(&b) {
            let mut v = crate::plist_io::parse_binary(&b)?;
            if dict_remove(&mut v, "_PanicOnCrash") {
                let mode = t.mode_of(&rel)?;
                t.put(&rel, &crate::plist_io::to_binary(&v)?, mode)?;
                n += 1;
            }
        } else {
            let s = String::from_utf8(b)?;
            let Some(a) = s.find("<key>_PanicOnCrash</key>") else { continue };
            let after = &s[a + "<key>_PanicOnCrash</key>".len()..];
            let rest = after.trim_start();
            let vlen = xml_value_len(rest).with_context(|| format!("{rel}: _PanicOnCrash value"))?;
            let end = a + "<key>_PanicOnCrash</key>".len() + (after.len() - rest.len()) + vlen;
            // also drop the line's leading whitespace and trailing newline
            let start = s[..a].rfind('\n').map(|i| i + 1).filter(|&i| s[i..a].trim().is_empty()).unwrap_or(a);
            let end = if s[end..].starts_with('\n') { end + 1 } else { end };
            let mode = t.mode_of(&rel)?;
            t.put(&rel, format!("{}{}", &s[..start], &s[end..]).as_bytes(), mode)?;
            n += 1;
        }
    }
    t.say(format!("removed _PanicOnCrash from {n} plists"));
    Ok(n)
}

/// Length of the first complete XML plist value in `s` (a scalar element, or a dict/array with its nested content).
fn xml_value_len(s: &str) -> Result<usize> {
    let mut depth = 0usize;
    let mut i = 0;
    loop {
        let lt = s[i..].find('<').context("unterminated value")? + i;
        let gt = s[lt..].find('>').context("unterminated tag")? + lt;
        let tag = &s[lt + 1..gt];
        i = gt + 1;
        if tag.ends_with('/') {
            if depth == 0 {
                return Ok(i);
            }
        } else if let Some(c) = tag.strip_prefix('/') {
            depth = depth.checked_sub(1).context("unbalanced")?;
            if depth == 0 {
                return Ok(i);
            }
            let _ = c;
        } else if tag == "dict" || tag == "array" {
            depth += 1;
        } else {
            // scalar element: skip to its closing tag
            let name = tag.split_whitespace().next().unwrap_or("");
            let close = format!("</{name}>");
            i = s[i..].find(&close).context("missing close tag")? + i + close.len();
            if depth == 0 {
                return Ok(i);
            }
        }
    }
}

fn contains(h: &[u8], n: &[u8]) -> bool {
    h.windows(n.len()).any(|w| w == n)
}

/// fix65: WindowServer's launchd plist gets two QuartzCore switches as its EnvironmentVariables. Without the first the
/// software renderer crashes in prepare_layers_roi; the four others it came with only forced full redraws (#314). Without
/// the second screen sharing ended the session of a PC without a graphics driver.
pub fn windowserver_env(t: &mut Tree) -> Result<()> {
    let rel = format!("{LD}/com.apple.WindowServer.plist");
    let (mut v, bin) = t.read_plist(&rel)?;
    dict_remove(&mut v, "EnvironmentVariables");
    let on = |k: &str| (k.to_string(), Value::Str("1".into()));
    dict_set(&mut v, "EnvironmentVariables", Value::Dict(vec![on("CA_DISABLE_OCCLUSION_CULLING"), on("CA_DISABLE_WINDOW_FLATTENING")]))?;
    t.write_plist(&rel, &v, bin, 0o644)
}

const NECP: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\">\n<dict>\n\t<key>Label</key>\n\t<string>com.anathema.necp</string>\n\t<key>ProgramArguments</key>\n\t<array>\n\t\t<string>/usr/sbin/sysctl</string>\n\t\t<string>-w</string>\n\t\t<string>net.necp.drop_management_level=0</string>\n\t</array>\n\t<key>RunAtLoad</key>\n\t<true/>\n\t<key>KeepAlive</key>\n\t<false/>\n</dict>\n</plist>\n";
const NETDETECT: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\">\n<dict>\n\t<key>Label</key>\n\t<string>com.anathema.netdetect</string>\n\t<key>ProgramArguments</key>\n\t<array>\n\t\t<string>/usr/sbin/networksetup</string>\n\t\t<string>-detectnewhardware</string>\n\t</array>\n\t<key>RunAtLoad</key>\n\t<true/>\n\t<key>WatchPaths</key>\n\t<array>\n\t\t<string>/Library/Preferences/SystemConfiguration/NetworkInterfaces.plist</string>\n\t</array>\n</dict>\n</plist>\n";
const FUSEBOARD_FF: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\">\n<dict>\n\t<key>enable_skybridge</key>\n\t<dict>\n\t\t<key>Enabled</key>\n\t\t<false/>\n\t</dict>\n</dict>\n</plist>\n";
const HYBRIDSEARCH_FF: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\">\n<dict>\n\t<key>MailIndexing</key>\n\t<dict>\n\t\t<key>Enabled</key>\n\t\t<false/>\n\t</dict>\n\t<key>ObservationIndexing</key>\n\t<dict>\n\t\t<key>Enabled</key>\n\t\t<false/>\n\t</dict>\n\t<key>PlatformDaemons</key>\n\t<dict>\n\t\t<key>Enabled</key>\n\t\t<false/>\n\t</dict>\n</dict>\n</plist>\n";
pub const KSA: &str = "System/Library/CoreServices/KeyboardSetupAssistant.app";

// ------------------------------------------------------------------------------------------------ headless
/// launchd jobs the headless variant turns off. Overrides in launchd's disabled.plist, nothing is removed:
/// `launchctl enable system/LABEL` (or deleting the key) brings each back. Without loginwindow there is no console
/// user, so no Aqua session and none of the per-user GUI agents (Dock, Finder, SystemUIServer, ControlCenter ...).
pub const HEADLESS_OFF: &[&str] = &[
    "com.apple.WindowServer",
    "com.apple.loginwindow",
];
/// The line the headless image prints on the serial console once launchd runs jobs and the root volume is writable,
/// with the seconds since the kernel started and the serial ttys there are (one of them is the daemon's line).
pub const BOOTMARK: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\">\n<dict>\n\t<key>Label</key>\n\t<string>com.anathema.bootmark</string>\n\t<key>ProgramArguments</key>\n\t<array>\n\t\t<string>/bin/sh</string>\n\t\t<string>-c</string>\n\t\t<string>b=$(/usr/sbin/sysctl -n kern.boottime | /usr/bin/sed 's/^{ sec = \\([0-9]*\\).*/\\1/'); n=$(/bin/date +%s); w=no; /usr/bin/touch /private/var/db/.anathema-rw 2&gt;/dev/null &amp;&amp; w=yes; echo \"anathema-booted: $((n-b))s after kernel start, root rw ${w}, ttys: $(/bin/ls /dev/cu.* 2&gt;/dev/null | /usr/bin/tr '\\n' ' ')\" &gt; /dev/console</string>\n\t</array>\n\t<key>RunAtLoad</key>\n\t<true/>\n</dict>\n</plist>\n";

/// How nocry-adbd is reached, as `ProgramArguments`: a comma-separated list of serial lines (`/dev/cu.X`, its
/// `--tty`) and addresses (`ADDR:PORT`, its `--tcp`). One serial line may be a glob (`/dev/cu.pci-serial*`): the job
/// then serves the first device that matches, whatever PCI slot the port is in. Every endpoint is an unauthenticated
/// root shell for whoever reaches it.
pub fn adbd_args(on: &str, verbose: bool) -> Result<Vec<String>> {
    const BIN: &str = "/usr/local/sbin/nocry-adbd";
    let mut opts = Vec::new();
    let mut glob = None;
    for e in on.split(',') {
        ensure!(!e.is_empty() && e.chars().all(|c| c.is_ascii_alphanumeric() || "/._:-*[]".contains(c)), "bad adbd endpoint {e:?}");
        if e.starts_with("/dev/") {
            if e.contains(['*', '[']) {
                ensure!(glob.replace(e).is_none(), "only one serial glob in {on:?}");
                continue;
            }
            opts.extend(["--tty".to_string(), e.to_string()]);
        } else {
            ensure!(!e.contains(['*', '[']) && e.rsplit_once(':').is_some_and(|(_, p)| p.parse::<u16>().is_ok()),
                    "adbd endpoint {e:?} is neither /dev/X nor ADDR:PORT");
            opts.extend(["--tcp".to_string(), e.to_string()]);
        }
    }
    if verbose {
        opts.extend(["-v".to_string(), "-v".to_string()]);
    }
    let Some(g) = glob else {
        return Ok([vec![BIN.to_string()], opts].concat());
    };
    // no match yet: exit after a pause, and KeepAlive starts the job again
    let script = format!("for d in {g}; do [ -e \"$d\" ] && exec {BIN} --tty \"$d\" {}; done; sleep 10", opts.join(" "));
    Ok(vec!["/bin/sh".into(), "-c".into(), script])
}

fn xml_text(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// The nocry-adbd job, run by launchd at boot and restarted when it exits; its stderr goes to /var/log/nocry-adbd.log.
/// ProcessType Interactive, as Apple's own sshd job (POSIXSpawnType Interactive): a daemon without it runs clamped
/// to utility QoS, its shells inherit the clamp, and xnu then gives their timers latency tier 3 coalescing (up to 4x
/// the interval, 75 ms, doubled while no one types), so usleep(16 ms) took 140 ms in anything started over adb.
pub fn adbd_plist(args: &[String]) -> String {
    let a: String = args.iter().map(|x| format!("\t\t<string>{}</string>\n", xml_text(x))).collect();
    format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\">\n<dict>\n\t<key>Label</key>\n\t<string>com.anathema.nocry-adbd</string>\n\t<key>ProgramArguments</key>\n\t<array>\n{a}\t</array>\n\t<key>RunAtLoad</key>\n\t<true/>\n\t<key>KeepAlive</key>\n\t<true/>\n\t<key>ProcessType</key>\n\t<string>Interactive</string>\n\t<key>StandardErrorPath</key>\n\t<string>/private/var/log/nocry-adbd.log</string>\n</dict>\n</plist>\n")
}

/// M27_HEADLESS / `m27-headless`: no GUI stack, a boot marker on the console, and optionally nocry-adbd
/// (`adbd` = the binary and the arguments from [`adbd_args`]).
pub fn headless(t: &mut Tree, adbd: Option<(&Path, &[String])>) -> Result<()> {
    t.say("== headless: GUI jobs off, boot marker");
    for j in HEADLESS_OFF {
        t.defaults_write("private/var/db/com.apple.xpc.launchd/disabled.plist", j, Value::Bool(true), 0o644)?;
    }
    t.put("Library/LaunchDaemons/com.anathema.bootmark.plist", BOOTMARK.as_bytes(), 0o644)?;
    if let Some((bin, args)) = adbd {
        t.say(format!("== headless: nocry-adbd job {:?} (unauthenticated root shell there)", args.join(" ")));
        t.install(bin, "usr/local/sbin/nocry-adbd", 0o755)?;
        t.put("Library/LaunchDaemons/com.anathema.nocry-adbd.plist", adbd_plist(args).as_bytes(), 0o644)?;
    }
    Ok(())
}

/// The part of [`system_fixes`] that has to be done on the running system. launchd runs it at boot, again
/// whenever loginwindow's preferences change, and every five minutes. Every part checks first and does nothing when it is already done.
pub const BOOTFIX_SH: &str = include_str!("../../../tools/m27/r273/pipeline/guest/anathema-bootfix.sh");

/// Mounts the Data stand-in volume, from [`FEATUREFLAGS`] before any daemon starts and from [`BOOTFIX_SH`] if that failed.
pub const DATAVOL_SH: &str = include_str!("../../../tools/m27/r273/pipeline/guest/anathema-datavol.sh");

pub const BOOTFIX_PLIST: &str = include_str!("../../../tools/m27/r273/pipeline/guest/com.anathema.bootfix.plist");

/// OpenCL's CPU engine for Mac Catalyst programs alone, under the name that opencl273 gave it in the shared cache. Core Image
/// has no other renderer in them without Metal, and Maps ended within a minute. Source and build: tools/m27/r273/clcat.
pub const CLCAT: &[u8] = include_bytes!("../../../tools/m27/r273/pipeline/guest/libxldcpuengine.dylib");

/// Puts [`CLCAT`] where dyld looks first for a Catalyst program's libraries, and for no other program's.
pub fn catalyst_opencl(t: &mut Tree) -> Result<()> {
    t.say("== OpenCL's CPU engine for Mac Catalyst programs");
    let dir = "System/iOSSupport/System/Library/Frameworks/OpenCL.framework";
    t.put(&format!("{dir}/Libraries/libxldcpuengine.dylib"), CLCAT, 0o755)?;
    for d in [dir.to_string(), format!("{dir}/Libraries")] {
        t.set(&d, None, None, Some(0o755)); // root's mkdir -p, not the host umask
    }
    Ok(())
}

/// Holds bluetoothd's service name while bluetoothd is off, so that its clients ask once instead of thousands of times a
/// second; it answers "nothing here". Source and build: tools/m27/r273/btstub.
pub const BTSTUB: &[u8] = include_bytes!("../../../tools/m27/r273/pipeline/guest/anathema-btstub");

pub const BTSTUB_PLIST: &str = include_str!("../../../tools/m27/r273/pipeline/guest/com.anathema.btstub.plist");

/// bluetoothd off, [`BTSTUB`] in its place. In /System, so that the name is there before WindowServer first asks.
pub fn bluetooth_off(t: &mut Tree) -> Result<()> {
    t.say("== inst.sh: no Bluetooth controller in QEMU");
    t.off(&format!("{LD}/com.apple.bluetoothd.plist"))?;
    t.put("usr/local/sbin/anathema-btstub", BTSTUB, 0o755)?;
    t.put(&format!("{LD}/com.anathema.btstub.plist"), BTSTUB_PLIST.replace("\r\n", "\n").as_bytes(), 0o644)
}

/// Answers in softwareupdated's place while that is off, so that Safari and System Settings don't ask 10 times a second how
/// far the scan is. It can't start an update. Source and build: tools/m27/r273/sustub.
pub const SUSTUB: &[u8] = include_bytes!("../../../tools/m27/r273/pipeline/guest/anathema-sustub");

pub const SUSTUB_PLIST: &str = include_str!("../../../tools/m27/r273/pipeline/guest/com.anathema.sustub.plist");

/// Apple's updater off (its updates would overwrite the recompiled system), [`SUSTUB`] in its place.
pub fn updates_off(t: &mut Tree) -> Result<()> {
    t.say("== no Apple software updates");
    let su = "Library/Preferences/com.apple.SoftwareUpdate.plist";
    for k in ["AutomaticCheckEnabled", "AutomaticDownload", "AutomaticallyInstallMacOSUpdates", "CriticalUpdateInstall", "ConfigDataInstall"] {
        t.defaults_write(su, k, Value::Bool(false), 0o644)?;
    }
    t.defaults_write(su, "CatalogURL", Value::Str("http://127.0.0.1:9/m27-updates-disabled".into()), 0o644)?;
    t.defaults_write("Library/Preferences/com.apple.commerce.plist", "AutoUpdate", Value::Bool(false), 0o644)?;
    // as root-apply: the Software Update page says where updates come from (breaks that file's resource seal)
    let su_text = anathema_rootapply::SOFTWARE_UPDATE_STRINGS;
    if t.exists(su_text) {
        if let Some(out) = anathema_rootapply::software_update_strings(&fs::read(t.p(su_text))?)? {
            t.put(su_text, &out, 0o644)?;
        }
    }
    for j in ["com.apple.softwareupdated", "com.apple.mobile.softwareupdated", "com.apple.softwareupdate_firstrun_tasks"] {
        t.defaults_write(DISABLED, j, Value::Bool(true), 0o644)?;
    }
    t.put("usr/local/sbin/anathema-sustub", SUSTUB, 0o755)?;
    t.put(&format!("{LD}/com.anathema.sustub.plist"), SUSTUB_PLIST.replace("\r\n", "\n").as_bytes(), 0o644)
}

/// launchd's list of switched-off jobs.
const DISABLED: &str = "private/var/db/com.apple.xpc.launchd/disabled.plist";

/// coreaudiod only stayed up with this HAL plug-in out of the way (it is for Apple's own audio hardware).
pub const VM_MACAUDIO: &str = "System/Library/Audio/Plug-Ins/HAL/MacAudio.driver";

/// What every image gets from apply so the desktop works without hand fixes: coreaudiod stays up, and
/// [`BOOTFIX_SH`] runs at boot (Data stand-in volume for Spotlight, the dyld cache link, no sleep). With `autologin`
/// (test builds) an auto-login does not land on the lock screen either; without it the lock screen and the login
/// window keep Apple's behaviour. The crash reporter jobs are simply no longer turned off. No login keychain is
/// shipped: loginwindow makes one with the account's password at the first login.
pub fn system_fixes(t: &mut Tree, autologin: bool) -> Result<()> {
    if t.exists(VM_MACAUDIO) {
        t.say("== MacAudio.driver aside (coreaudiod dies with it)");
        t.rename(VM_MACAUDIO, &format!("{VM_MACAUDIO}.disabled-by-anathema"))?;
    }
    if autologin {
        t.say("== no lock screen at auto-login");
        t.defaults_write(LOGINWINDOW, "autoLoginUserScreenLocked", Value::Bool(false), 0o644)?;
    }
    t.say("== boot-time fixes (anathema-bootfix)");
    // a Windows checkout of this repository may hold both files with CRLF line ends, and /bin/sh would not run that
    t.put("usr/local/sbin/anathema-bootfix", BOOTFIX_SH.replace("\r\n", "\n").as_bytes(), 0o755)?;
    t.put("usr/local/sbin/anathema-datavol", DATAVOL_SH.replace("\r\n", "\n").as_bytes(), 0o755)?;
    t.put("Library/LaunchDaemons/com.anathema.bootfix.plist", BOOTFIX_PLIST.replace("\r\n", "\n").as_bytes(), 0o644)
}

/// fix273sb, fix273ksa of apply.sh: what keeps the menu bar (apps' menus, clock, Control Center)
/// from drawing or lets a slow runningboardd stall WindowServer.
pub fn menu_bar(t: &mut Tree) -> Result<()> {
    for d in ["Library/Preferences/FeatureFlags", "Library/Preferences/FeatureFlags/Domain"] {
        if !t.exists(d) {
            t.mkdir(d)?;
            t.set(d, None, None, Some(0o755)); // root's mkdir -p, not the host umask
        }
    }
    // 27.3 turns enable_skybridge on, so WindowServer calls FUSBBeginTrackingProcess on its main thread for every new
    // client, blocking on a synchronous runningboardd lookup (up to 6.8 s stalls on real hardware).
    t.say("== fix273sb: SkyBridge off (FuseBoard/enable_skybridge)");
    t.put("Library/Preferences/FeatureFlags/Domain/FuseBoard.plist", FUSEBOARD_FF.as_bytes(), 0o644)?;
    // the x86_64 hybridsearchd stops at every indexing request ("Not supported on non-Apple silicon device"); its
    // launchd job is off when these three features are (see guest/apply.sh)
    t.say("== hybridsearchd off (GenerativeLearningPlatform)");
    t.put("Library/Preferences/FeatureFlags/Domain/GenerativeLearningPlatform.plist", HYBRIDSEARCH_FF.as_bytes(), 0o644)?;
    // It opens for any keyboard macOS can't identify (QEMU's, most PC keyboards), takes the front without taking the
    // activation and leaves the session with no active app: no menu bar. Moved aside, keyboards stay ANSI.
    t.say("== fix273ksa: Keyboard Setup Assistant can't start");
    if t.exists(KSA) {
        t.rename(KSA, &format!("{KSA}.disabled-by-anathema"))?;
        t.say(format!("moved {KSA} aside"));
    }
    // siriactionsd stays on (fix273sa is gone): it exits unless its sandbox denies its own profile cache, and
    // AnathemaSandbox enforces its profile (kext/AnathemaSandbox calls.h anx_self_checker). With it off, Control
    // Center's controls crashed (no VoiceShortcuts service).
    // fix273dd's Tahoe stand-ins (identityservicesd, sirittsd, AirPlayUIAgent, ...) are not here: this image has
    // m27aot builds of the 27.3 binaries in their place. modelmanagerd's m27aot build crashes too: off in apply.
    // the same wait by another way: Control Center, calaccessd, communicationtrustd, CMFSyncAgent, dasd (see guest/apply.sh)
    t.say("== CMFSyncAgent off: Control Center waits for it");
    t.off(&format!("{LA}/com.apple.cmfsyncagent.plist"))?;
    // Apple's updates are blocked (above in apply): with softwareupdated off it asked launchd for it twice a second for good
    t.say("== SoftwareUpdateNotificationManager off for every account");
    t.off(&format!("{LA}/com.apple.SoftwareUpdateNotificationManager.plist"))?;
    // dasd asks ospredictiond once and waits for good, cloudd waits for dasd and every iCloud question for cloudd: the
    // answer dasd stores itself on a Mac, where Apple's Sandbox refuses it the lookup (see guest/apply.sh)
    t.say("== dasd: no question to ospredictiond");
    t.defaults_write(DAS_PREFS, "pluggedInPredictionInterval", Value::Real(0.0), 0o600)?;
    t.set(DAS_PREFS, Some(0), Some(0), Some(0o600));
    // it needs Apple's repair frameworks, which no x86 cache has, and called a NULL import at every login
    t.say("== mobilerepaird off for every account");
    t.off(&format!("{LA}/com.apple.mobilerepaird.plist"))?;
    // A PC's Linux or Windows disks raise "The disk you attached was not readable" at every login, and the alert
    // takes SkyLight's secure cursor assertion (fix273cs). Only that alert goes: eject and repair notices stay.
    t.say("== fix273du: no 'disk not readable' alert");
    t.defaults_write(DA_PREFS, "DADisableUnreadableNotification", Value::Bool(true), 0o644)?;
    t.set(DA_PREFS, Some(0), Some(0), Some(0o644));
    Ok(())
}

const DAS_PREFS: &str = "private/var/root/Library/Preferences/com.apple.duetactivityscheduler.plist";
const DA_PREFS: &str = "Library/Preferences/SystemConfiguration/com.apple.DiskArbitration.diskarbitrationd.plist";

/// A new account's Dock comes from Dock.app's default.plist: Anathema.app goes first there, right after Finder, when
/// the app is in the tree. Accounts that have a Dock keep it. Breaks the resource seal of Dock.app. See guest/apply.sh.
pub fn dock_pin(t: &mut Tree) -> Result<()> {
    const APP: &str = "/Applications/Anathema.app";
    if !t.p(APP).is_dir() {
        return Ok(());
    }
    t.say("== Anathema.app in the Dock of new accounts");
    let p = format!("{CS}/Dock.app/Contents/Resources/default.plist");
    if !t.p(&p).is_file() {
        t.say("no Dock default.plist: the Dock stays as it is");
        return Ok(());
    }
    let Ok((mut v, bin)) = t.read_plist(&p) else {
        t.say("the Dock default.plist is not a plist: the Dock stays as it is");
        return Ok(());
    };
    let apps = match &mut v {
        Value::Dict(d) => d.iter_mut().find(|(k, _)| k == "persistent-apps"),
        _ => None,
    };
    let Some((_, Value::Array(apps))) = apps else {
        t.say("the Dock default.plist has no persistent-apps list: the Dock stays as it is");
        return Ok(());
    };
    if apps.iter().any(|e| e.path(&["tile-data", "file-data", "_CFURLString"]).and_then(Value::as_str) == Some(APP)) {
        return Ok(());
    }
    let file = Value::Dict(vec![("_CFURLString".into(), Value::Str(APP.into())), ("_CFURLStringType".into(), Value::Int(0))]);
    let tile = Value::Dict(vec![("file-data".into(), file)]);
    apps.insert(0, Value::Dict(vec![("tile-data".into(), tile)]));
    t.write_plist(&p, &v, bin, 0o644)?;
    t.say("pinned Anathema.app");
    Ok(())
}

/// launchd daemons of Apple silicon hardware a PC does not have (see apply), mirrored in guest/apply.sh.
pub const AS_HW_DAEMONS: [&str; 6] = ["centaurid", "corerepaird", "iomfb_bics_daemon", "iomfb_fdr_loader", "appleh13camerad", "peakpowermanagerd"];

const FEATUREFLAGS: &str = "#!/bin/sh\n/usr/libexec/init_featureflags.real \"$@\"\necho \"m27: init_featureflags exited $? (ignored)\" > /dev/console\n/usr/bin/timeout -k 5 30 /usr/local/sbin/anathema-datavol early\nexit 0\n";

/// fix273c: put init_featureflags behind an exit-0 wrapper. A second run must not move the wrapper itself to
/// `.real`: it would then call itself forever at boot.
pub fn featureflags_wrapper(t: &mut Tree) -> Result<()> {
    const F: &str = "usr/libexec/init_featureflags";
    t.say("== fix273c: init_featureflags wrapper (run the 27.3 build, exit 0)");
    // an older wrapper has other text: replace it, but never move it to .real, where it would call itself
    if !fs::read(t.p(F)).map(|b| b.starts_with(b"#!/bin/sh\n/usr/libexec/init_featureflags.real ")).unwrap_or(false) {
        t.rename(F, &format!("{F}.real"))?;
    }
    t.put(F, FEATUREFLAGS.as_bytes(), 0o755)
}

/// The icons secinitd asks for wait behind everybody else's (tools/m27/r273/iconqueue): library and patched agent, or
/// neither when the agent isn't the expected one.
pub fn icon_queue(t: &mut Tree) -> Result<()> {
    t.say("== icons for new containers after everybody else's");
    let done = anathema_rootapply::iconqueue::install(t)?;
    t.say(done);
    Ok(())
}

impl anathema_rootapply::iconqueue::Files for Tree {
    fn read(&self, path: &str) -> Result<Vec<u8>> {
        fs::read(self.p(path)).with_context(|| format!("reading {path}"))
    }
    fn meta(&self, path: &str) -> Option<(u32, u32, u32)> {
        let owner = |k: &str| self.meta.get(path.trim_matches('/')).and_then(|o| o.get(k)).and_then(|v| v.as_u64()).unwrap_or(0) as u32;
        let file = fs::symlink_metadata(self.p(path)).ok()?.is_file();
        file.then_some((self.mode_of(path).ok()?.into(), owner("uid"), owner("gid")))
    }
    fn write(&mut self, path: &str, data: &[u8]) -> Result<()> {
        let new = format!("{path}.new");
        self.put(&new, data, 0o755)?;
        self.set(&new, Some(0), Some(0), None);
        self.rename(&new, path)
    }
    fn remove(&mut self, path: &str) -> Result<()> {
        Tree::remove(self, path).map(drop)
    }
}

/// Everything of apply.sh after the dyld caches, in its order. `now` = creation time for the new user.
pub fn apply(t: &mut Tree, cfg: &Cfg, now: f64) -> Result<()> {
    let c = Creds::load(&cfg.payload.join("creds"))?;
    ensure!(c.user.chars().all(|x| x.is_ascii_alphanumeric() || x == '_'), "bad user name");
    ensure!(!cfg.autologin || !c.kcpassword.is_empty(), "autologin needs creds/kcpassword in the payload (make the payload with M27_AUTOLOGIN=1)");
    let pay = |r: &str| cfg.payload.join(r);
    let ld = |n: &str| format!("{LD}/{n}");

    t.say("== dyld caches");
    install_caches(t, &cfg.payload)?;
    catalyst_opencl(t)?;
    bluetooth_off(t)?;
    if let Some(d) = &cfg.donor_dslocal {
        t.say("== fix273b: system users and groups from the donor dslocal");
        let n = copy_missing_dslocal(t, d)?;
        t.say(format!("dslocal: +{n}"));
    }
    t.say("== login user");
    login_user(t, &c, cfg, now)?;
    t.say("== fix2");
    remove_panic_on_crash(t)?;
    t.say("== fix5/fix68, fix7");
    // the crash reporters (ReportCrash, ReportCrash.Root, osanalyticshelper) used to be in this list: they stay on
    for j in ["AirPlayXPCHelper", "analyticsd", "audioanalyticsd", "ecosystemanalyticsd", "security.cryptexd", "watchdogd", "wifianalyticsd"] {
        t.off(&ld(&format!("com.apple.{j}.plist")))?;
    }
    t.say("== no EndpointSecurity kext: endpointsecurityd and xprotectd only fail to start");
    // both end when they don't find its driver, and launchd started them again every 30 and 10 seconds for good. On again
    // once the kext collection has EndpointSecurity.kext
    for j in ["endpointsecurity.endpointsecurityd", "security.xprotectd"] {
        t.off(&ld(&format!("com.apple.{j}.plist")))?;
    }
    system_fixes(t, cfg.autologin)?;
    t.say("== no SMC: PerfPowerServices spins");
    // with no SMC (seen in QEMU; PCs have none either) it loops in PowerlogLiteOperators/libSMC and holds a whole CPU at the desktop;
    // KeepAlive would relaunch it, so take it out. Costs the power and energy history in Settings.
    t.off(&ld("com.apple.PerfPowerServices.plist"))?;
    t.say("== no Apple silicon hardware: its daemons");
    // 27 runs only on Apple silicon Macs, so these start unconditionally. On a PC the hardware they drive is not there:
    // centaurid (Centauri wireless chip, CentauriController is missing from the x86 cache: calls through a null import,
    // KeepAlive relaunches it forever), corerepaird (parts pairing, CoreRepairCore missing: same), the IOMFB display
    // daemons (CFDataGetLength(NULL) on the absent IOMFB node, "Failed to connect to IOMFB"), the H13 ISP camera
    // assistant (exit 78) and peakpowermanagerd (exit 1 every 30 min).
    for j in AS_HW_DAEMONS {
        t.off(&ld(&format!("com.apple.{j}.plist")))?;
    }
    for d in [LD, LA] {
        for f in glob_dir(t, d, "com.apple.mediaremoted", ".plist").into_iter().chain(glob_dir(t, d, "com.apple.mediaremoteagent", ".plist")) {
            t.off(&f)?;
        }
    }
    // fix21/61, fix74, fix88 (Tahoe WindowServer, logind, diskarbitrationd) are gone: 50-payload no longer ships
    // bin/, and m27aot builds of all three come in through aot/list.tsv below (aot_targets.txt NO_TAHOE 1-3)
    t.say("== fix37: password hash (ShadowHashData already in the record)");
    if cfg.autologin {
        t.say("== fix89: kcpassword (autologin, test build)");
        t.put("private/etc/kcpassword", &c.kcpassword, 0o600)?;
    }
    t.say("== fix39: CoreDisplay IOPresentment off");
    for k in ["useIOP", "useIOP_onIG"] {
        t.defaults_write("Library/Preferences/com.apple.CoreDisplay.plist", k, Value::Bool(false), 0o644)?;
    }
    t.say("== fix56");
    if t.remove("System/Installation")? {
        t.say("removed System/Installation");
    }
    if t.remove("private/var/db/.AppleSetupDone")? {
        t.say("removed .AppleSetupDone");
    }
    t.say("== fix65, fix67");
    windowserver_env(t)?;
    t.off(&ld("com.apple.InstallerProgress.plist"))?;
    t.say("== fix93: UserAccountUpdater plugins");
    for b in ["ScreenTimeUAU", "CalendarMigrationUserAccountUpdaterPlugin", "MiniLauncherPlugin"] {
        if t.exists(&format!("{CS}/UAUPlugins/{b}.bundle")) {
            t.rename(&format!("{CS}/UAUPlugins/{b}.bundle"), &format!("{CS}/UAUPlugins.off/{b}.bundle"))?;
            t.say(format!("off {b}"));
        }
    }
    t.mkdir(&format!("{CS}/UAUPlugins.off"))?;
    t.say("== fix104: BTAudioHALPlugin");
    t.mkdir("usr/local/disabled")?;
    for base in ["System/Library/Audio", "Library/Audio"] {
        let mut found = vec![];
        let mut st = vec![(base.to_string(), 0)];
        while let Some((d, depth)) = st.pop() {
            let Ok(rd) = fs::read_dir(t.p(&d)) else { continue };
            for e in rd.flatten() {
                let n = e.file_name().to_string_lossy().into_owned();
                let r = format!("{d}/{n}");
                if n.starts_with("BTAudioHALPlugin") {
                    found.push(r);
                } else if depth < 3 && e.file_type().map(|f| f.is_dir()).unwrap_or(false) {
                    st.push((r, depth + 1));
                }
            }
        }
        for r in found {
            let n = r.rsplit('/').next().unwrap().to_string();
            t.rename(&r, &format!("usr/local/disabled/{n}"))?;
            t.say(format!("moved {r}"));
        }
    }
    t.say("== fix105: MiniBuddyLaunch = false");
    let home = format!("Users/{}", c.user);
    t.mkdir(&format!("{home}/Library/Preferences"))?;
    t.defaults_write(&format!("{home}/Library/Preferences/com.apple.loginwindow.plist"), "MiniBuddyLaunch", Value::Bool(false), 0o600)?;
    t.defaults_write("Library/Preferences/com.apple.loginwindow.plist", "MiniBuddyLaunch", Value::Bool(false), 0o600)?;
    t.set("Library/Preferences/com.apple.loginwindow.plist", None, None, Some(0o600));
    t.say("== fix273h..wv: m27aot builds");
    t.mkdir("usr/local/aot")?;
    let app = pay("aot/MenuBarAgent.app");
    if !t.exists(&format!("{CS}/MenuBarAgent.app")) && app.is_dir() {
        for f in files_below(&app)? {
            let rel = format!("{CS}/MenuBarAgent.app/{}", f.strip_prefix(&app)?.to_string_lossy());
            t.install(&f, &rel, host_mode(&f)?)?;
        }
    }
    let list = fs::read_to_string(pay("aot/list.tsv")).context("aot/list.tsv")?;
    for l in list.lines().filter(|l| !l.trim().is_empty()) {
        let (r, f) = l.split_once('\t').with_context(|| format!("bad list.tsv line {l:?}"))?;
        t.install(&pay(&format!("aot/{f}")), r, 0o755)?;
    }
    icon_queue(t)?;
    // after the aot builds, as guest/apply.sh does: the 27.3 init_featureflags (installed just above) still aborts in
    // CarbonCore FSNode_VolumeMounted and launchd panics on that boot task, so it runs behind an exit-0 wrapper
    featureflags_wrapper(t)?;
    t.say("== fix273wn: wallpaper");
    let idx = format!("{home}/Library/Application Support/com.apple.wallpaper/Store/Index.plist");
    let still = fs::read(pay("Index.plist"))?;
    t.put(&idx, &still, 0o644)?;
    // macOS copies this folder into every new home: without it a later account gets the moving wallpaper, which needs a
    // GPU and stays white here
    t.put("Library/User Template/Non_localized/Library/Application Support/com.apple.wallpaper/Store/Index.plist", &still, 0o644)?;
    t.say("== fix273t: home ownership, container roots");
    new_home(t, &home, cfg.uid, cfg.gid)?;
    updates_off(t)?;
    // modelmanagerd as in guest/apply.sh: its m27aot build segfaults in ModelManagerServices on every start (C4),
    // launchd respawns it on demand, 20+ crash reports per boot
    t.defaults_write(DISABLED, "com.apple.modelmanagerd", Value::Bool(true), 0o644)?;
    t.say("== networking");
    t.put("Library/LaunchDaemons/com.anathema.necp.plist", NECP.as_bytes(), 0o644)?;
    t.put("Library/LaunchDaemons/com.anathema.netdetect.plist", NETDETECT.as_bytes(), 0o644)?;
    menu_bar(t)?;
    // Anathema.app is unpacked before this program runs (81-install-host.sh)
    dock_pin(t)?;
    if pay("anathema-bootlog").is_file() {
        t.install(&pay("anathema-bootlog"), "usr/local/bin/anathema-bootlog", 0o755)?;
        t.install(&pay("com.anathema.bootlog.plist"), "Library/LaunchDaemons/com.anathema.bootlog.plist", 0o644)?;
    }
    lock_dslocal(t)?;
    t.say("apply done");
    Ok(())
}

// ------------------------------------------------------------------------------------------------ tar -> tree

fn oct(b: &[u8]) -> Result<u64> {
    if b.first().is_some_and(|x| x & 0x80 != 0) {
        return Ok(b.iter().enumerate().fold(0u64, |a, (i, x)| a << 8 | if i == 0 { (x & 0x7F) as u64 } else { *x as u64 }));
    }
    let s: String = b.iter().take_while(|x| **x != 0).map(|x| *x as char).collect();
    let s = s.trim();
    if s.is_empty() {
        return Ok(0);
    }
    u64::from_str_radix(s, 8).with_context(|| format!("bad octal field {s:?}"))
}

fn cstr(b: &[u8]) -> String {
    String::from_utf8_lossy(&b[..b.iter().position(|x| *x == 0).unwrap_or(b.len())]).into_owned()
}

#[derive(Default, Debug)]
pub struct UntarStats {
    pub files: u64,
    pub dirs: u64,
    pub symlinks: u64,
    pub hardlinks: u64,
    pub skipped: u64,
}

/// Unpack a tar stream (ustar, pax `path`/`linkpath`/`uid`/`gid`, GNU long names) into `out` as an ordinary user and put
/// owner/mode into `t.meta`. Files get at least 0600 and directories 0700 on disk; the real mode goes to the meta
/// when it differs, the owner when it is not 0:0. Hard links become copies (like the writer does anyway).
pub fn untar(rd: &mut dyn std::io::Read, t: &mut Tree) -> Result<UntarStats> {
    let mut st = UntarStats::default();
    let mut blk = [0u8; 512];
    let (mut long_name, mut long_link): (Option<String>, Option<String>) = (None, None);
    let mut pax: std::collections::HashMap<String, String> = Default::default();
    loop {
        if rd.read_exact(&mut blk).is_err() || blk.iter().all(|x| *x == 0) {
            break;
        }
        let want: u64 = blk.iter().enumerate().map(|(i, x)| if (148..156).contains(&i) { 32 } else { *x as u64 }).sum();
        ensure!(oct(&blk[148..156])? == want, "tar header checksum mismatch");
        let size = oct(&blk[124..136])?;
        let typ = blk[156];
        let skip = |rd: &mut dyn std::io::Read, n: u64| -> Result<()> {
            let n = n.div_ceil(512) * 512;
            std::io::copy(&mut std::io::Read::take(&mut *rd, n), &mut std::io::sink())?;
            Ok(())
        };
        let read_all = |rd: &mut dyn std::io::Read| -> Result<Vec<u8>> {
            let mut v = vec![0u8; size as usize];
            rd.read_exact(&mut v)?;
            let pad = (size.div_ceil(512) * 512 - size) as usize;
            std::io::copy(&mut std::io::Read::take(&mut *rd, pad as u64), &mut std::io::sink())?;
            Ok(v)
        };
        match typ {
            b'x' => {
                let v = read_all(rd)?;
                let mut p = &v[..];
                while !p.is_empty() {
                    let sp = p.iter().position(|x| *x == b' ').context("bad pax record")?;
                    let len: usize = std::str::from_utf8(&p[..sp])?.parse()?;
                    ensure!(len > sp + 1 && len <= p.len(), "bad pax length");
                    let rec = &p[sp + 1..len - 1];
                    if let Some(eq) = rec.iter().position(|x| *x == b'=') {
                        pax.insert(String::from_utf8_lossy(&rec[..eq]).into_owned(), String::from_utf8_lossy(&rec[eq + 1..]).into_owned());
                    }
                    p = &p[len..];
                }
                continue;
            }
            b'g' => {
                read_all(rd)?;
                continue;
            }
            b'L' => {
                long_name = Some(cstr(&read_all(rd)?));
                continue;
            }
            b'K' => {
                long_link = Some(cstr(&read_all(rd)?));
                continue;
            }
            _ => {}
        }
        let mut name = pax.remove("path").or(long_name.take()).unwrap_or_else(|| {
            let pre = cstr(&blk[345..500]);
            let n = cstr(&blk[..100]);
            if pre.is_empty() { n } else { format!("{pre}/{n}") }
        });
        let link = pax.remove("linkpath").or(long_link.take()).unwrap_or_else(|| cstr(&blk[157..257]));
        let uid = pax.remove("uid").map(|s| s.parse()).transpose()?.unwrap_or(oct(&blk[108..116])?) as u32;
        let gid = pax.remove("gid").map(|s| s.parse()).transpose()?.unwrap_or(oct(&blk[116..124])?) as u32;
        pax.clear();
        let mode = (oct(&blk[100..108])? & 0o7777) as u16;
        name = name.trim_start_matches("./").trim_end_matches('/').to_string();
        if name.is_empty() || name == "." {
            skip(rd, size)?;
            continue;
        }
        ensure!(!name.split('/').any(|c| c == ".."), "unsafe path in tar: {name}");
        let dst = t.p(&name);
        if let Some(d) = dst.parent() {
            fs::create_dir_all(d)?;
        }
        match typ {
            b'5' => {
                fs::create_dir_all(&dst)?;
                set_host_mode(&dst, 0o700)?;
                st.dirs += 1;
            }
            b'0' | 0 | b'7' => {
                let _ = fs::remove_file(&dst);
                let mut f = fs::File::create(&dst).with_context(|| format!("creating {name}"))?;
                std::io::copy(&mut std::io::Read::take(&mut *rd, size), &mut f)?;
                std::io::copy(&mut std::io::Read::take(&mut *rd, size.div_ceil(512) * 512 - size), &mut std::io::sink())?;
                set_host_mode(&dst, mode | 0o600)?;
                st.files += 1;
            }
            b'2' => {
                let _ = fs::remove_file(&dst);
                #[cfg(unix)]
                std::os::unix::fs::symlink(&link, &dst)?;
                #[cfg(not(unix))]
                bail!("cannot create the symlink {name} on this platform");
                st.symlinks += 1;
            }
            b'1' => {
                let _ = fs::remove_file(&dst);
                let src = t.p(link.trim_start_matches("./"));
                fs::copy(&src, &dst).with_context(|| format!("hard link {name} -> {link}"))?;
                set_host_mode(&dst, mode | 0o600)?;
                st.hardlinks += 1;
            }
            _ => {
                st.skipped += 1;
                skip(rd, size)?;
                continue;
            }
        }
        // owner and (for non-0600/0700 entries) mode go to the meta
        let disk = (mode & 0o777) | if typ == b'5' { 0o700 } else { 0o600 };
        let same = HOST_MODES && disk == mode;
        let sym = typ == b'2';
        let o = (uid != 0 || gid != 0).then_some((uid, gid));
        if o.is_some() || (!sym && !same) {
            t.set(&name, o.map(|x| x.0), o.map(|x| x.1), (!sym && !same).then_some(mode));
        }
        if typ == b'5' && (uid != 0 || gid != 0 || mode != 0o700 || !HOST_MODES) {
            t.set(&name, o.map(|x| x.0), o.map(|x| x.1), Some(mode));
        }
    }
    Ok(st)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plist_io::normalize;

    pub struct Tmp(pub PathBuf);
    impl Tmp {
        pub fn new(tag: &str) -> Tmp {
            let p = std::env::temp_dir().join(format!("m27apply-{tag}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&p);
            fs::create_dir_all(&p).unwrap();
            Tmp(p)
        }
    }
    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn work_creds() -> Option<PathBuf> {
        let d = PathBuf::from(std::env::var("M27_WORK").ok()?).join("credentials");
        d.join("password").exists().then_some(d)
    }

    #[test]
    fn kcpassword_matches_generated_file() {
        let Some(d) = work_creds() else { return eprintln!("skip: M27_WORK/credentials not found") };
        let pw = fs::read_to_string(d.join("password")).unwrap();
        assert_eq!(kcpassword(pw.trim().as_bytes()), fs::read(d.join("kcpassword")).unwrap());
        // layout: 16 password chars + NUL -> padded to 24
        assert_eq!(kcpassword(b"0123456789abcdef").len(), 24);
    }

    #[test]
    fn shadow_hash_recomputed_from_stored_salt() {
        let Some(d) = work_creds() else { return eprintln!("skip: M27_WORK/credentials not found") };
        let pw = fs::read_to_string(d.join("password")).unwrap();
        let stored = Creds::load(&d).unwrap().shd;
        let v = crate::plist_io::parse_binary(&stored).unwrap();
        let e = v.get("SALTED-SHA512-PBKDF2").unwrap();
        let salt: [u8; 32] = e.get("salt").unwrap().as_data().unwrap().try_into().unwrap();
        let iters = e.get("iterations").unwrap().as_int().unwrap() as u32;
        assert_eq!(iters, PBKDF2_ITERATIONS);
        let mine = shadow_hash_data(pw.trim().as_bytes(), &salt, iters).unwrap();
        // same entropy; container bytes may differ from Python's plistlib, so compare as plists
        assert_eq!(normalize(&crate::plist_io::parse_binary(&mine).unwrap()), normalize(&v));
    }

    #[test]
    fn pbkdf2_known_vector() {
        // RFC 6070-style check for SHA-512 (password/salt, 2 iterations), first 16 bytes
        let k = pbkdf2_sha512(b"password", b"salt", 2, 64);
        assert_eq!(&k[..8], &[0xe1, 0xd9, 0xc1, 0x6a, 0xa6, 0x81, 0x70, 0x8a]);
    }

    fn fixture(t: &mut Tree) {
        let ld = t.p(LD);
        fs::create_dir_all(&ld).unwrap();
        fs::write(ld.join("com.apple.logd.plist"), "<?xml version=\"1.0\"?>\n<plist version=\"1.0\">\n<dict>\n\t<key>Label</key>\n\t<string>x</string>\n\t<key>_PanicOnCrash</key>\n\t<dict>\n\t\t<key>PanicOnConsecutiveCrash</key>\n\t\t<true/>\n\t\t<key>N</key>\n\t\t<dict/>\n\t</dict>\n\t<key>B</key>\n\t<integer>1</integer>\n</dict>\n</plist>\n").unwrap();
    }

    #[test]
    fn panic_on_crash_removed_textually() {
        let tmp = Tmp::new("panic");
        let mut t = Tree::new(&tmp.0);
        fixture(&mut t);
        assert_eq!(remove_panic_on_crash(&mut t).unwrap(), 1);
        let s = fs::read_to_string(t.p(&format!("{LD}/com.apple.logd.plist"))).unwrap();
        assert!(!s.contains("Panic") && s.contains("<key>B</key>") && s.contains("<key>Label</key>"), "{s}");
        assert_eq!(remove_panic_on_crash(&mut t).unwrap(), 0);
    }

    /// A tree with the admin group record login_user edits.
    fn user_tree(tag: &str) -> (Tmp, Tree) {
        let tmp = Tmp::new(tag);
        let t = Tree::new(&tmp.0);
        let g = t.p(&format!("{DSLOCAL}/groups"));
        fs::create_dir_all(&g).unwrap();
        let admin = Value::Dict(vec![("name".into(), arr("admin")), ("users".into(), arr("root")), ("groupmembers".into(), arr("FFFF"))]);
        fs::write(g.join("admin.plist"), crate::plist_io::to_binary(&admin).unwrap()).unwrap();
        (tmp, t)
    }

    fn cfg(autologin: bool) -> Cfg {
        Cfg { payload: PathBuf::new(), uid: 501, gid: 20, uuid: Some("U-U".into()), creation_time: Some(1.5), donor_dslocal: None, autologin }
    }

    #[test]
    fn user_record_and_admin_group() {
        let (_tmp, mut t) = user_tree("user");
        let c = Creds { user: "anathema".into(), full_name: String::new(), shd: vec![1, 2, 3], kcpassword: vec![] };
        login_user(&mut t, &c, &cfg(false), 0.0).unwrap();
        let (u, bin) = t.read_plist(&format!("{DSLOCAL}/users/anathema.plist")).unwrap();
        assert!(bin);
        assert_eq!(u.get("uid").unwrap().as_array().unwrap()[0].as_str(), Some("501"));
        assert_eq!(normalize(u.get("generateduid").unwrap()), normalize(&arr("U-U")));
        let (a, _) = t.read_plist(&format!("{DSLOCAL}/groups/admin.plist")).unwrap();
        assert_eq!(normalize(a.get("users").unwrap()), normalize(&Value::Array(vec![Value::Str("root".into()), Value::Str("anathema".into())])));
        assert_eq!(normalize(a.get("groupmembers").unwrap()), "[]");
        assert_eq!(t.meta["Users/anathema"]["uid"], 501);
        assert_eq!(t.mode_of("Users/anathema").unwrap(), 0o750);
    }

    /// Modes read off a new account on macOS 27.3: other accounts reach Public and nothing else.
    #[test]
    fn a_new_home_is_closed_to_others() {
        let (_tmp, mut t) = user_tree("home");
        // the steps before it have written into Library already
        t.put("Users/ada/Library/Preferences/x.plist", b"x", 0o600).unwrap();
        new_home(&mut t, "Users/ada", 501, 20).unwrap();
        for (p, mode) in [
            ("Users/ada", 0o750),
            ("Users/ada/Library", 0o700),
            ("Users/ada/Library/Preferences", 0o700),
            ("Users/ada/Library/Containers", 0o700),
            ("Users/ada/Library/Application Support", 0o755),
            ("Users/ada/Documents", 0o700),
            ("Users/ada/Pictures", 0o700),
            ("Users/ada/Public", 0o755),
            ("Users/ada/Public/Drop Box", 0o733),
            ("Users/ada/Pictures/.localized", 0o644),
            ("Users/ada/Library/Preferences/x.plist", 0o600),
        ] {
            assert_eq!(t.mode_of(p).unwrap(), mode, "{p}");
            assert_eq!((&t.meta[p]["uid"], &t.meta[p]["gid"]), (&501.into(), &20.into()), "{p}");
        }
    }

    #[test]
    fn no_autologin_by_default() {
        let (_tmp, mut t) = user_tree("noauto");
        let c = Creds { user: "anathema".into(), full_name: String::new(), shd: vec![1, 2, 3], kcpassword: vec![9; 12] };
        login_user(&mut t, &c, &cfg(false), 0.0).unwrap();
        // nothing wrote the loginwindow preferences at all, and there is no kcpassword
        assert!(!t.exists(LOGINWINDOW), "loginwindow plist was made without autologin");
        assert!(!t.exists("private/etc/kcpassword"));
    }

    #[test]
    fn autologin_off_removes_stale_values_and_keeps_the_rest() {
        let (_tmp, mut t) = user_tree("stale");
        t.defaults_write(LOGINWINDOW, "autoLoginUser", Value::Str("someone".into()), 0o644).unwrap();
        t.defaults_write(LOGINWINDOW, "autoLoginUserScreenLocked", Value::Bool(false), 0o644).unwrap();
        t.defaults_write(LOGINWINDOW, "GuestEnabled", Value::Bool(false), 0o644).unwrap();
        t.put("private/etc/kcpassword", b"old", 0o600).unwrap();
        let c = Creds { user: "anathema".into(), full_name: String::new(), shd: vec![1, 2, 3], kcpassword: vec![] };
        login_user(&mut t, &c, &cfg(false), 0.0).unwrap();
        let (l, _) = t.read_plist(LOGINWINDOW).unwrap();
        assert!(l.get("autoLoginUser").is_none() && l.get("autoLoginUserScreenLocked").is_none());
        assert!(matches!(l.get("GuestEnabled"), Some(Value::Bool(false))));
        assert!(!t.exists("private/etc/kcpassword") && !t.meta.contains_key("private/etc/kcpassword"));
        // a second run changes nothing
        login_user(&mut t, &c, &cfg(false), 0.0).unwrap();
        assert!(t.read_plist(LOGINWINDOW).unwrap().0.get("autoLoginUser").is_none());
    }

    #[test]
    fn autologin_flag_writes_the_user() {
        let (_tmp, mut t) = user_tree("auto");
        let c = Creds { user: "anathema".into(), full_name: String::new(), shd: vec![1, 2, 3], kcpassword: vec![] };
        login_user(&mut t, &c, &cfg(true), 0.0).unwrap();
        let (l, _) = t.read_plist(LOGINWINDOW).unwrap();
        assert_eq!(l.get("autoLoginUser").unwrap().as_str(), Some("anathema"));
    }

    #[test]
    fn the_login_window_name_is_the_full_name_when_there_is_one() {
        let name = |rec: &Value| match rec.get("realname") {
            Some(Value::Array(a)) => match &a[0] {
                Value::Str(s) => s.clone(),
                _ => panic!("realname is not text"),
            },
            _ => panic!("no realname"),
        };
        let mut c = Creds { user: "ada".into(), full_name: String::new(), shd: vec![1], kcpassword: vec![] };
        assert_eq!(name(&user_record(&c, 501, 20, "U-U", 1.5)), "ada");
        c.full_name = "Ada Lovelace".into();
        let rec = user_record(&c, 501, 20, "U-U", 1.5);
        assert_eq!(name(&rec), "Ada Lovelace");
        // the account itself keeps its short name
        assert!(matches!(rec.get("name"), Some(Value::Array(a)) if matches!(&a[0], Value::Str(s) if s == "ada")));
    }

    #[test]
    fn user_record_carries_the_password_hash() {
        let salt = [7u8; 32];
        let shd = shadow_hash_data(b"correct horse", &salt, 1000).unwrap();
        let c = Creds { user: "anathema".into(), full_name: String::new(), shd: shd.clone(), kcpassword: vec![] };
        let rec = user_record(&c, 501, 20, "U-U", 1.5);
        // what loginwindow and opendirectoryd read: ShadowHashData[0] is the SALTED-SHA512-PBKDF2 plist of the password
        let Some(Value::Array(a)) = rec.get("ShadowHashData") else { panic!("no ShadowHashData") };
        assert_eq!(a.len(), 1);
        assert_eq!(a[0].as_data().unwrap(), &shd[..]);
        let inner = crate::plist_io::parse_binary(a[0].as_data().unwrap()).unwrap();
        let e = inner.get("SALTED-SHA512-PBKDF2").unwrap();
        assert_eq!(e.get("entropy").unwrap().as_data().unwrap(), &pbkdf2_sha512(b"correct horse", &salt, 1000, 128)[..]);
        assert_ne!(e.get("entropy").unwrap().as_data().unwrap(), &pbkdf2_sha512(b"wrong horse", &salt, 1000, 128)[..]);
        assert_eq!(e.get("salt").unwrap().as_data().unwrap(), &salt[..]);
        assert_eq!(e.get("iterations").unwrap().as_int(), Some(1000));
        assert_eq!(rec.get("authentication_authority").unwrap().as_array().unwrap()[0].as_str(), Some(";ShadowHash;HASHLIST:<SALTED-SHA512-PBKDF2>"));
        assert_eq!(rec.get("passwd").unwrap().as_array().unwrap()[0].as_str(), Some("********"));
    }

    #[test]
    fn creds_load_needs_only_the_hash_and_autologin_needs_kcpassword() {
        use base64::Engine;
        let tmp = Tmp::new("creds");
        let cd = tmp.0.join("creds");
        fs::create_dir_all(&cd).unwrap();
        fs::write(cd.join("user"), "anathema\n").unwrap();
        fs::write(cd.join("shd.b64"), base64::engine::general_purpose::STANDARD.encode([1u8, 2, 3])).unwrap();
        let c = Creds::load(&cd).unwrap();
        assert_eq!((c.user.as_str(), c.shd.as_slice(), c.kcpassword.len()), ("anathema", &[1u8, 2, 3][..], 0));
        // apply refuses an autologin build whose payload has no kcpassword before it touches the tree
        let mut t = Tree::new(&tmp.0.join("root"));
        let mut cf = cfg(true);
        cf.payload = tmp.0.clone();
        let e = apply(&mut t, &cf, 0.0).unwrap_err().to_string();
        assert!(e.contains("kcpassword"), "{e}");
        fs::write(cd.join("kcpassword"), [5u8; 12]).unwrap();
        assert_eq!(Creds::load(&cd).unwrap().kcpassword, [5u8; 12]);
    }

    #[test]
    fn off_rename_moves_meta_and_windowserver_env() {
        let tmp = Tmp::new("off");
        let mut t = Tree::new(&tmp.0);
        t.put(&format!("{LD}/com.apple.bluetoothd.plist"), b"x", 0o644).unwrap();
        assert!(t.off(&format!("{LD}/com.apple.bluetoothd.plist")).unwrap());
        assert!(!t.exists(&format!("{LD}/com.apple.bluetoothd.plist")) && t.exists(&format!("{LD}/com.apple.bluetoothd.plist.off")));
        assert!(t.meta.contains_key(&format!("{LD}/com.apple.bluetoothd.plist.off")));
        assert!(!t.off("nope").unwrap());
        let ws = Value::Dict(vec![("Label".into(), arr("w")), ("EnvironmentVariables".into(), Value::Dict(vec![("OLD".into(), Value::Str("1".into()))]))]);
        t.put(&format!("{LD}/com.apple.WindowServer.plist"), crate::plist_io::to_xml(&ws).as_bytes(), 0o644).unwrap();
        windowserver_env(&mut t).unwrap();
        let (v, bin) = t.read_plist(&format!("{LD}/com.apple.WindowServer.plist")).unwrap();
        assert!(!bin);
        let Some(Value::Dict(e)) = v.get("EnvironmentVariables") else { panic!() };
        assert_eq!(e.iter().map(|(k, _)| k.as_str()).collect::<Vec<_>>(), ["CA_DISABLE_OCCLUSION_CULLING", "CA_DISABLE_WINDOW_FLATTENING"]);
        assert!(v.get("Label").is_some());
    }

    #[test]
    fn anathema_app_is_first_in_a_new_dock() {
        let tmp = Tmp::new("dock");
        let mut t = Tree::new(&tmp.0);
        let plist = format!("{CS}/Dock.app/Contents/Resources/default.plist");
        let tile = |p: &str| Value::Dict(vec![("tile-data".into(), Value::Dict(vec![("file-data".into(), Value::Dict(vec![("_CFURLString".into(), Value::Str(p.into())), ("_CFURLStringType".into(), Value::Int(0))]))]))]);
        let apps = |t: &Tree| -> Vec<String> {
            let (v, _) = t.read_plist(&plist).unwrap();
            v.get("persistent-apps").and_then(Value::as_array).unwrap().iter().map(|e| e.path(&["tile-data", "file-data", "_CFURLString"]).and_then(Value::as_str).unwrap().to_string()).collect()
        };
        let stock = Value::Dict(vec![("persistent-apps".into(), Value::Array(vec![tile("/a.app"), tile("/b.app")])), ("other".into(), Value::Int(1))]);
        for binary in [false, true] {
            t.put(&plist, &crate::plist_io::write_any(&stock, binary).unwrap(), 0o644).unwrap();
            // no app, no entry
            t.remove("Applications").unwrap();
            dock_pin(&mut t).unwrap();
            assert_eq!(apps(&t), ["/a.app", "/b.app"]);
            t.put("Applications/Anathema.app/Contents/Info.plist", b"x", 0o644).unwrap();
            dock_pin(&mut t).unwrap();
            assert_eq!(apps(&t), ["/Applications/Anathema.app", "/a.app", "/b.app"]);
            let (v, bin) = t.read_plist(&plist).unwrap();
            assert_eq!(bin, binary);
            assert!(matches!(v.get("other"), Some(Value::Int(1))));
            assert_eq!(t.mode_of(&plist).unwrap(), 0o644);
            let once = fs::read(t.p(&plist)).unwrap();
            dock_pin(&mut t).unwrap();
            assert_eq!(fs::read(t.p(&plist)).unwrap(), once);
        }
        // another shape stays as it is, a missing file is no error
        t.put(&plist, b"not a plist", 0o644).unwrap();
        dock_pin(&mut t).unwrap();
        assert_eq!(fs::read(t.p(&plist)).unwrap(), b"not a plist");
        t.remove(&plist).unwrap();
        dock_pin(&mut t).unwrap();
        assert!(!t.exists(&plist));
    }

    #[test]
    fn menu_bar_flags_ksa_and_cmfsyncagent() {
        let tmp = Tmp::new("menubar");
        let mut t = Tree::new(&tmp.0);
        t.put(&format!("{KSA}/Contents/MacOS/KeyboardSetupAssistant"), b"x", 0o755).unwrap();
        let cmf = format!("{LA}/com.apple.cmfsyncagent.plist");
        t.put(&cmf, b"x", 0o644).unwrap();
        let siri = format!("{LA}/com.apple.siriactionsd.plist");
        t.put(&siri, b"x", 0o644).unwrap();
        let updates = format!("{LA}/com.apple.SoftwareUpdateNotificationManager.plist");
        t.put(&updates, b"x", 0o644).unwrap();
        let repair = format!("{LA}/com.apple.mobilerepaird.plist");
        t.put(&repair, b"x", 0o644).unwrap();
        menu_bar(&mut t).unwrap();
        assert!(!t.exists(&updates) && t.exists(&format!("{updates}.off")));
        assert!(!t.exists(&cmf) && t.exists(&format!("{cmf}.off")));
        assert!(!t.exists(&repair) && t.exists(&format!("{repair}.off")));
        // MenuBarAgent draws the menu bar: its feature flags stay Apple's
        assert!(!t.exists("Library/Preferences/FeatureFlags/Domain/MenuBar.plist"));
        let (sb, sb_bin) = t.read_plist("Library/Preferences/FeatureFlags/Domain/FuseBoard.plist").unwrap();
        assert!(!sb_bin);
        assert!(matches!(sb.get("enable_skybridge").and_then(|d| d.get("Enabled")), Some(Value::Bool(false))));
        assert_eq!(t.mode_of("Library/Preferences/FeatureFlags/Domain/FuseBoard.plist").unwrap(), 0o644);
        assert_eq!(t.mode_of("Library/Preferences/FeatureFlags").unwrap(), 0o755);
        let (glp, _) = t.read_plist("Library/Preferences/FeatureFlags/Domain/GenerativeLearningPlatform.plist").unwrap();
        for k in ["PlatformDaemons", "ObservationIndexing", "MailIndexing"] {
            assert!(matches!(glp.get(k).and_then(|d| d.get("Enabled")), Some(Value::Bool(false))), "{k}");
        }
        assert!(!t.exists(KSA) && t.exists(&format!("{KSA}.disabled-by-anathema/Contents/MacOS/KeyboardSetupAssistant")));
        assert_eq!(t.meta[&format!("{KSA}.disabled-by-anathema/Contents/MacOS/KeyboardSetupAssistant")]["mode"], 0o755);
        // siriactionsd stays on (its sandbox is enforced by AnathemaSandbox), nothing kept per user
        assert!(t.exists(&siri) && !t.exists(&format!("{siri}.off")));
        assert!(!t.exists("private/var/db/com.apple.xpc.launchd/disabled.501.plist"));
        let (da, _) = t.read_plist(DA_PREFS).unwrap();
        assert!(matches!(da.get("DADisableUnreadableNotification"), Some(Value::Bool(true))));
        let das = parse_any(&fs::read(t.p(DAS_PREFS)).unwrap()).unwrap().0;
        assert!(matches!(das.get("pluggedInPredictionInterval"), Some(Value::Real(x)) if *x == 0.0));
        assert_eq!(t.mode_of(DAS_PREFS).unwrap(), 0o600);
        assert_eq!(t.meta[DA_PREFS]["mode"].as_u64(), Some(0o644));
        // a second pass (KSA and cmfsyncagent already moved) changes nothing and doesn't fail
        menu_bar(&mut t).unwrap();
        assert!(t.exists(&siri) && !t.exists(&format!("{cmf}")) && t.exists(&format!("{cmf}.off")));
    }

    #[test]
    fn apple_silicon_daemons_match_apply_sh() {
        let sh = include_str!("../../../tools/m27/r273/pipeline/guest/apply.sh");
        let line = sh.lines().find(|l| l.contains("iomfb_bics_daemon") && l.starts_with("for j in")).expect("apply.sh loop");
        let list: Vec<&str> = line["for j in ".len()..line.find("; do").unwrap()].split(' ').collect();
        assert_eq!(list, AS_HW_DAEMONS);
    }

    #[test]
    fn featureflags_wrapper_twice_keeps_the_real_binary() {
        let tmp = Tmp::new("ffwrap");
        let mut t = Tree::new(&tmp.0);
        t.put("usr/libexec/init_featureflags", b"real", 0o755).unwrap();
        featureflags_wrapper(&mut t).unwrap();
        let old = "#!/bin/sh\n/usr/libexec/init_featureflags.real \"$@\"\nexit 0\n";
        t.put("usr/libexec/init_featureflags", old.as_bytes(), 0o755).unwrap();
        featureflags_wrapper(&mut t).unwrap();
        assert_eq!(fs::read(t.p("usr/libexec/init_featureflags.real")).unwrap(), b"real");
        assert_eq!(fs::read(t.p("usr/libexec/init_featureflags")).unwrap(), FEATUREFLAGS.as_bytes());
    }

    #[test]
    fn dslocal_donor_skips_helper_users_and_locks() {
        let tmp = Tmp::new("donor");
        let mut t = Tree::new(&tmp.0.join("root"));
        let donor = tmp.0.join("donor");
        fs::create_dir_all(donor.join("users")).unwrap();
        fs::create_dir_all(donor.join("config")).unwrap();
        let mk = |uid: &str| crate::plist_io::to_binary(&Value::Dict(vec![("uid".into(), arr(uid))])).unwrap();
        fs::write(donor.join("users/_x.plist"), mk("100")).unwrap();
        fs::write(donor.join("users/helper.plist"), mk("501")).unwrap();
        fs::write(donor.join("config/KerberosKDC.plist"), mk("0")).unwrap();
        assert_eq!(copy_missing_dslocal(&mut t, &donor).unwrap(), 2);
        assert!(t.exists(&format!("{DSLOCAL}/users/_x.plist")) && !t.exists(&format!("{DSLOCAL}/users/helper.plist")));
        t.set(&format!("{DSLOCAL}/users/_x.plist"), None, None, Some(0o644));
        lock_dslocal(&mut t).unwrap();
        assert_eq!(t.meta[&format!("{DSLOCAL}/users/_x.plist")]["mode"], 0o600);
    }

    fn tar_entry(name: &str, typ: u8, mode: u32, uid: u32, gid: u32, data: &[u8], link: &str) -> Vec<u8> {
        let mut h = [0u8; 512];
        h[..name.len()].copy_from_slice(name.as_bytes());
        let put = |h: &mut [u8; 512], o: usize, l: usize, v: u64| h[o..o + l].copy_from_slice(format!("{:0w$o}\0", v, w = l - 1).as_bytes());
        put(&mut h, 100, 8, mode as u64);
        put(&mut h, 108, 8, uid as u64);
        put(&mut h, 116, 8, gid as u64);
        put(&mut h, 124, 12, data.len() as u64);
        h[156] = typ;
        h[157..157 + link.len()].copy_from_slice(link.as_bytes());
        h[257..263].copy_from_slice(b"ustar\0");
        h[148..156].copy_from_slice(b"        ");
        let sum: u64 = h.iter().map(|x| *x as u64).sum();
        h[148..156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
        let mut v = h.to_vec();
        v.extend_from_slice(data);
        v.resize(512 + data.len().div_ceil(512) * 512, 0);
        v
    }

    #[test]
    fn untar_puts_owner_and_mode_in_meta() {
        let tmp = Tmp::new("untar");
        let mut tar = vec![];
        tar.extend(tar_entry("d/", b'5', 0o555, 0, 0, b"", ""));
        tar.extend(tar_entry("d/a", b'0', 0o4755, 0, 0, b"hello", ""));
        tar.extend(tar_entry("d/b", b'0', 0o400, 308, 308, b"x", ""));
        tar.extend(tar_entry("d/l", b'2', 0o755, 0, 0, b"", "a"));
        tar.extend(tar_entry("d/h", b'1', 0o644, 0, 0, b"", "d/a"));
        tar.extend(vec![0u8; 1024]);
        let mut t = Tree::new(&tmp.0);
        let s = untar(&mut &tar[..], &mut t).unwrap();
        assert_eq!((s.files, s.dirs, s.symlinks, s.hardlinks), (2, 1, 1, 1));
        assert_eq!(fs::read(t.p("d/a")).unwrap(), b"hello");
        assert_eq!(t.meta["d"]["mode"], 0o555);
        assert_eq!(t.meta["d/a"]["mode"], 0o4755);
        assert_eq!((t.meta["d/b"]["uid"].as_u64(), t.meta["d/b"]["gid"].as_u64(), t.meta["d/b"]["mode"].as_u64()), (Some(308), Some(308), Some(0o400)));
        // unix hosts keep link modes on disk; elsewhere every mode goes to the meta (HOST_MODES)
        if HOST_MODES {
            assert!(!t.meta.contains_key("d/l") && !t.meta.contains_key("d/h"));
        }
        assert_eq!(fs::read_link(t.p("d/l")).unwrap().to_str(), Some("a"));
        assert_eq!(t.mode_of("d").unwrap(), 0o555);
    }

    #[test]
    fn payload_caches_carry_the_patches() {
        // gen_cache.py PATCHES (new bytes); read-only check of the pipeline's finished caches
        let base = PathBuf::from(std::env::var("M27_WORK").unwrap_or_default()).join("payload/cache/System/Library/dyld");
        let main = base.join("dyld_shared_cache_x86_64");
        if !main.exists() {
            return eprintln!("skip: M27_WORK/payload/cache not found");
        }
        let h = |s: &str| (0..s.len() / 2).map(|i| u8::from_str_radix(&s[2 * i..2 * i + 2], 16).unwrap()).collect::<Vec<u8>>();
        let p: [(&str, u64, &str); 9] = [
            ("", 127225696, "31c0c3"), ("", 127452759, "9090"), ("", 96375315, "0f1f440000"), ("", 96377432, "7f"), ("", 96378832, "7f"),
            ("", 287489933, "660f1f440000"),
            ("", 239422004, "c3"), ("", 133768190, "eb10"), ("", 84627536, "0f1f840000000000"),
        ];
        for (suffix, off, new) in p {
            let f = PathBuf::from(format!("{}{suffix}", main.display()));
            assert!(check_patch(&f, off, &h(new)).unwrap(), "{} @ {off}", f.display());
            assert!(!check_patch(&f, off, &[0xAA, 0xBB]).unwrap());
        }
        // libsystem_secinit and libsystem_sandbox as Apple wrote them (were fix273m)
        for (suffix, off, old) in [(".06", 546241129, "741c"), ("", 355342340, "554889e5"), ("", 355353202, "554889e5")] {
            assert!(check_patch(&PathBuf::from(format!("{}{suffix}", main.display())), off, &h(old)).unwrap(), "{suffix} @ {off}");
        }
    }

    #[test]
    fn meta_json_roundtrip_merges() {
        let tmp = Tmp::new("meta");
        let mut t = Tree::new(&tmp.0);
        t.load_meta(r#"{"a":{"uid":5,"xattrs":{"n":"00"}}}"#).unwrap();
        t.set("a", None, Some(7), Some(0o600));
        assert_eq!(t.meta["a"]["uid"], 5);
        assert_eq!(t.meta["a"]["gid"], 7);
        assert!(t.meta["a"].get("xattrs").is_some());
        let mut d = crate::apfs_write::DirTree::new(&tmp.0, Some((0, 0)));
        d.load_overrides(&t.meta_json()).unwrap();
        assert_eq!(d.overrides["a"].gid, Some(7));
    }

    #[test]
    fn catalyst_programs_get_opencls_engine_under_its_new_name() {
        let tmp = Tmp::new("clcat");
        let mut t = Tree::new(&tmp.0.join("root"));
        let dir = "System/iOSSupport/System/Library/Frameworks/OpenCL.framework";
        for _ in 0..2 {
            catalyst_opencl(&mut t).unwrap();
            assert_eq!(fs::read(t.p(&format!("{dir}/Libraries/libxldcpuengine.dylib"))).unwrap(), CLCAT);
            for p in ["", "/Libraries", "/Libraries/libxldcpuengine.dylib"] {
                assert_eq!(t.mode_of(&format!("{dir}{p}")).unwrap(), 0o755, "{p}");
            }
        }
    }

    // an agent that names a library which isn't there would not start at all
    #[test]
    fn the_icon_queue_stays_out_with_an_unknown_agent() {
        use anathema_rootapply::iconqueue::{AGENT, LIBRARY};
        let tmp = Tmp::new("iconqueue");
        let mut t = Tree::new(&tmp.0.join("root"));
        icon_queue(&mut t).unwrap();
        assert!(!t.exists(AGENT) && !t.exists(LIBRARY));
        t.put(&AGENT[1..], b"another agent", 0o755).unwrap();
        icon_queue(&mut t).unwrap();
        assert_eq!(fs::read(t.p(AGENT)).unwrap(), b"another agent");
        assert!(!t.exists(LIBRARY));
        assert!(t.log.iter().any(|l| l.contains("icon queue: left out")));
    }

    // m27aot's agent is Apple's code and not in the repo: the tests of anathema-rootapply have a made one
    #[test]
    fn the_icon_librarys_file_is_read_back_as_written() {
        use anathema_rootapply::iconqueue::{Files, LIBRARY, LIBRARY_BYTES};
        let tmp = Tmp::new("iconfile");
        let mut t = Tree::new(&tmp.0.join("root"));
        assert_eq!(Files::meta(&t, LIBRARY), None);
        t.put(&LIBRARY[1..], b"an older one", 0o600).unwrap();
        t.set(LIBRARY, Some(501), Some(20), None);
        assert_eq!(Files::meta(&t, LIBRARY), Some((0o600, 501, 20)));
        Files::write(&mut t, LIBRARY, LIBRARY_BYTES).unwrap();
        assert_eq!(Files::meta(&t, LIBRARY), Some((0o755, 0, 0)));
        assert!(Files::read(&t, LIBRARY).unwrap() == LIBRARY_BYTES && !t.exists(&format!("{LIBRARY}.new")));
        Files::remove(&mut t, LIBRARY).unwrap();
        assert!(!t.exists(LIBRARY) && !t.meta.contains_key(&LIBRARY[1..]));
    }

    #[test]
    fn bluetooth_off_leaves_the_stub_behind_the_name() {
        let tmp = Tmp::new("btstub");
        let mut t = Tree::new(&tmp.0.join("root"));
        let bt = format!("{LD}/com.apple.bluetoothd.plist");
        t.put(&bt, b"x", 0o644).unwrap();
        for _ in 0..2 {
            bluetooth_off(&mut t).unwrap();
            assert!(!t.exists(&bt) && t.exists(&format!("{bt}.off")));
            assert_eq!(fs::read(t.p("usr/local/sbin/anathema-btstub")).unwrap(), BTSTUB);
            assert_eq!(t.mode_of("usr/local/sbin/anathema-btstub").unwrap(), 0o755);
            assert_eq!(t.mode_of(&format!("{LD}/com.anathema.btstub.plist")).unwrap(), 0o644);
        }
    }

    #[test]
    fn updates_off_leaves_the_stub_behind_softwareupdated() {
        let tmp = Tmp::new("sustub");
        let mut t = Tree::new(&tmp.0.join("root"));
        let pl = |t: &Tree, rel: &str| parse_any(&fs::read(t.p(rel)).unwrap()).unwrap().0;
        for _ in 0..2 {
            updates_off(&mut t).unwrap();
            // Apple's updater stays off, and so do its settings
            assert!(matches!(pl(&t, DISABLED).get("com.apple.softwareupdated"), Some(Value::Bool(true))));
            assert!(matches!(pl(&t, "Library/Preferences/com.apple.SoftwareUpdate.plist").get("AutomaticDownload"), Some(Value::Bool(false))));
            assert_eq!(fs::read(t.p("usr/local/sbin/anathema-sustub")).unwrap(), SUSTUB);
            assert_eq!(t.mode_of("usr/local/sbin/anathema-sustub").unwrap(), 0o755);
            assert_eq!(t.mode_of(&format!("{LD}/com.anathema.sustub.plist")).unwrap(), 0o644);
        }
    }

    #[test]
    fn system_fixes_twice() {
        let tmp = Tmp::new("sysfix");
        let r = tmp.0.join("root");
        fs::create_dir_all(r.join(VM_MACAUDIO)).unwrap();
        let mut t = Tree::new(&r);
        let pl = |rel: &str| parse_any(&fs::read(r.join(rel)).unwrap()).unwrap().0;
        // a second run changes nothing
        for _ in 0..2 {
            system_fixes(&mut t, true).unwrap();
            assert!(!r.join(VM_MACAUDIO).exists() && r.join(format!("{VM_MACAUDIO}.disabled-by-anathema")).is_dir());
        }
        assert!(matches!(pl("Library/Preferences/com.apple.loginwindow.plist").get("autoLoginUserScreenLocked"), Some(Value::Bool(false))));
        let w = pl("Library/LaunchDaemons/com.anathema.bootfix.plist");
        assert!(matches!(w.get("RunAtLoad"), Some(Value::Bool(true))));
        assert!(w.get("StartInterval").is_some(), "WebKit's switch follows a driver that gives up after the login");
        let Some(Value::Array(wp)) = w.get("WatchPaths") else { panic!("no WatchPaths") };
        assert!(matches!(&wp[0], Value::Str(s) if s == "/Library/Preferences/com.apple.loginwindow.plist"));
        let sh = fs::read_to_string(r.join("usr/local/sbin/anathema-bootfix")).unwrap();
        assert!(sh.starts_with("#!/bin/sh\n") && sh.contains("autoLoginUserScreenLocked"));
        // the volume is mounted by a boot task, before mds can ask for it; bootfix only repeats it
        assert!(sh.contains("\n/usr/local/sbin/anathema-datavol\n") && FEATUREFLAGS.contains("/usr/local/sbin/anathema-datavol early\n"));
        assert_eq!(t.mode_of("usr/local/sbin/anathema-datavol").unwrap(), 0o755);
        assert!(!sh.contains('\r'));
        assert_eq!(t.mode_of("usr/local/sbin/anathema-bootfix").unwrap(), 0o755);
    }

    #[test]
    fn system_fixes_without_autologin_leave_the_lock_screen_alone() {
        let tmp = Tmp::new("sysfix-noauto");
        let mut t = Tree::new(&tmp.0.join("root"));
        system_fixes(&mut t, false).unwrap();
        // no loginwindow preference is written, so nothing changes what happens at the login window or after a lock
        assert!(!t.exists(LOGINWINDOW));
        assert!(t.exists("usr/local/sbin/anathema-bootfix") && t.exists("Library/LaunchDaemons/com.anathema.bootfix.plist"));
        // and the boot-time script only clears the lock flag of a machine that has an auto-login user
        let sh = fs::read_to_string(t.p("usr/local/sbin/anathema-bootfix")).unwrap();
        assert!(sh.contains("read $P autoLoginUser "), "bootfix must check autoLoginUser before it touches the lock flag");
    }

    #[test]
    fn headless_disables_gui_and_installs_adbd() {
        let tmp = Tmp::new("headless");
        let bin = tmp.0.join("adbd.bin");
        fs::write(&bin, b"\xcf\xfa\xed\xfe").unwrap();
        let mut t = Tree::new(&tmp.0.join("root"));
        let args = adbd_args("/dev/cu.serial1", true).unwrap();
        assert_eq!(args[1..], ["--tty", "/dev/cu.serial1", "-v", "-v"]);
        assert_eq!(adbd_args("127.0.0.1:5555", false).unwrap()[1..], ["--tcp", "127.0.0.1:5555"]);
        let g = adbd_args("/dev/cu.pci-serial*,0.0.0.0:5555", false).unwrap();
        assert_eq!(g[..2], ["/bin/sh", "-c"]);
        assert_eq!(g[2], "for d in /dev/cu.pci-serial*; do [ -e \"$d\" ] && exec /usr/local/sbin/nocry-adbd --tty \"$d\" --tcp 0.0.0.0:5555; done; sleep 10");
        assert!(adbd_plist(&g).contains("&amp;&amp; exec"));
        assert!(adbd_args("/dev/a*,/dev/b*", false).is_err());
        assert!(adbd_args("cu.serial1", false).is_err());
        assert!(adbd_args("/dev/x<y", false).is_err());
        assert!(adbd_args("/dev/x;reboot", false).is_err());
        headless(&mut t, Some((&bin, &args))).unwrap();
        let r = tmp.0.join("root");
        let pl = |rel: &str| parse_any(&fs::read(r.join(rel)).unwrap()).unwrap().0;
        let d = pl("private/var/db/com.apple.xpc.launchd/disabled.plist");
        for j in HEADLESS_OFF {
            assert!(matches!(d.get(j), Some(Value::Bool(true))), "{j}");
        }
        let p = pl("Library/LaunchDaemons/com.anathema.nocry-adbd.plist");
        let Some(Value::Array(pa)) = p.get("ProgramArguments") else { panic!("no ProgramArguments") };
        let pa: Vec<_> = pa.iter().map(|v| match v { Value::Str(s) => s.as_str(), _ => panic!() }).collect();
        assert_eq!(pa, args.iter().map(String::as_str).collect::<Vec<_>>());
        assert!(matches!(p.get("KeepAlive"), Some(Value::Bool(true))));
        // shells over adb must not inherit a daemon's utility clamp (timers then run up to 9x long)
        assert!(matches!(p.get("ProcessType"), Some(Value::Str(s)) if s == "Interactive"));
        assert_eq!(fs::read(r.join("usr/local/sbin/nocry-adbd")).unwrap(), b"\xcf\xfa\xed\xfe");
        assert!(pl("Library/LaunchDaemons/com.anathema.bootmark.plist").get("RunAtLoad").is_some());
    }
}
