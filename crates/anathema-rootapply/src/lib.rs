//! Host-side port of tools/m27/r273/pipeline/guest/apply.sh (and the cache removal of inst.sh): edits an extracted
//! macOS root tree as an unprivileged user and records the ownership a root run would have produced in a manifest.

mod pl;
mod tree;

use anathema_vtree::{DiskFs, Fs, Kind, ReadFs};
use anyhow::{bail, Context, Result};
use plist::{Dictionary, Value};
use std::collections::HashMap;
use std::path::PathBuf;
use tree::{basename, dirname, join, load_manifest, Meta, Tree};

pub use anathema_vtree;
pub use tree::Meta as TreeMeta;

const NECP: &[u8] = include_bytes!("../data/necp.plist");
const NETDETECT: &[u8] = include_bytes!("../data/netdetect.plist");
const MENUBAR: &[u8] = include_bytes!("../data/MenuBar.plist");
const FEATUREFLAGS: &str = "#!/bin/sh\n/usr/libexec/init_featureflags.real \"$@\"\necho \"m27: init_featureflags exited $? (ignored)\" > /dev/console\nexit 0\n";

const USAGE: &str = "usage: root-apply <TREE> <PAYLOAD> --manifest OUT.jsonl [--base-manifest BASE.jsonl] [--dslocal-src DIR] [--move-cache]";

/// The mode a payload file carries (0644 when it has none).
fn src_mode(fs: &dyn ReadFs, key: &str) -> u32 {
    fs.lstat(key).map(|s| s.mode & 0o7777).unwrap_or(0o644)
}

/// The record `dscl -create /Local/Target/Users/U ...` leaves in the user's dslocal plist, in key order.
/// Edit here once the exact key set is known from a real VM run.
fn dscl_user_record(u: &str, uuid: &str) -> Vec<(&'static str, Vec<String>)> {
    vec![
        ("generateduid", vec![uuid.to_string()]),
        ("name", vec![u.to_string()]),
        ("uid", vec!["501".to_string()]),
        ("gid", vec!["20".to_string()]),
        ("shell", vec!["/bin/zsh".to_string()]),
        ("realname", vec![u.to_string()]),
        ("home", vec![format!("/Users/{u}")]),
    ]
}

fn uuid_v4() -> Result<String> {
    let mut b = [0u8; 16];
    getrandom::getrandom(&mut b).map_err(|e| anyhow::anyhow!("getrandom: {e}"))?;
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let h: String = b.iter().map(|x| format!("{x:02X}")).collect();
    Ok(format!("{}-{}-{}-{}-{}", &h[0..8], &h[8..12], &h[12..16], &h[16..20], &h[20..32]))
}

/// Regular files below `dir` (a payload key), as paths relative to it, folders in sorted order.
fn files_under(fs: &dyn ReadFs, dir: &str, rel: &str, out: &mut Vec<String>) -> Result<()> {
    for n in fs.list(dir).with_context(|| format!("reading {dir}"))? {
        let r = if rel.is_empty() { n.clone() } else { format!("{rel}/{n}") };
        let key = join(dir, &n);
        match fs.lstat(&key).map(|s| s.kind) {
            Some(Kind::Dir) => files_under(fs, &key, &r, out)?,
            Some(Kind::File) => out.push(r),
            _ => {}
        }
    }
    Ok(())
}

struct Opts {
    tree: PathBuf,
    payload: PathBuf,
    manifest: PathBuf,
    base: Option<PathBuf>,
    dslocal: Option<PathBuf>,
    move_cache: bool,
}

fn parse_args(args: &[String]) -> Result<Opts> {
    let mut pos = Vec::new();
    let (mut manifest, mut base, mut dslocal, mut move_cache) = (None, None, None, false);
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        let mut val = |name: &str| -> Result<PathBuf> {
            i += 1;
            args.get(i).map(PathBuf::from).with_context(|| format!("{name} needs a value\n{USAGE}"))
        };
        match a {
            "--manifest" => manifest = Some(val(a)?),
            "--base-manifest" => base = Some(val(a)?),
            "--dslocal-src" => dslocal = Some(val(a)?),
            "--move-cache" => move_cache = true,
            _ if a.starts_with("--") => bail!("unknown option {a}\n{USAGE}"),
            _ => pos.push(PathBuf::from(a)),
        }
        i += 1;
    }
    if pos.len() != 2 {
        bail!("{USAGE}");
    }
    let payload = pos.pop().unwrap();
    let tree = pos.pop().unwrap();
    Ok(Opts { tree, payload, manifest: manifest.with_context(|| format!("--manifest is required\n{USAGE}"))?, base, dslocal, move_cache })
}

pub fn run(args: &[String]) -> Result<()> {
    let o = parse_args(args)?;
    if !o.tree.is_dir() {
        bail!("{} is not a directory", o.tree.display());
    }
    let base = match &o.base {
        Some(b) => load_manifest(b)?,
        None => Default::default(),
    };
    let mut fs = DiskFs::new(&o.tree);
    let pay = DiskFs::new(&o.payload);
    let dslocal = o.dslocal.as_deref().map(DiskFs::new);
    let (lines, n) = apply(&mut fs, &pay, dslocal.as_ref().map(|d| d as &dyn ReadFs), base, o.move_cache)?;
    let tmp = o.manifest.with_file_name(format!("{}.tmp", o.manifest.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default()));
    std::fs::write(&tmp, lines).with_context(|| format!("writing {}", tmp.display()))?;
    std::fs::rename(&tmp, &o.manifest).with_context(|| format!("renaming into {}", o.manifest.display()))?;
    println!("rootapply done: {n} manifest entries -> {}", o.manifest.display());
    Ok(())
}

/// Applies the payload (a tree: creds/, cache/, aot/, Index.plist) to the root in `fs`. `base` is the ownership the
/// root arrived with ([`parse_base`]). Returns the manifest lines for what changed and how many there are.
pub fn apply(fs: &mut dyn Fs, pay: &dyn ReadFs, dslocal: Option<&dyn ReadFs>, base: HashMap<String, Meta>, move_cache: bool) -> Result<(String, usize)> {
    let u = String::from_utf8(pay.read("/creds/user").context("reading creds/user")?).context("creds/user")?.trim().to_string();
    if u.is_empty() {
        bail!("creds/user is empty");
    }
    let mut a = Applier {
        t: Tree::new(fs, base),
        pay,
        uh: format!("/Users/{u}"),
        u,
        n: "/private/var/db/dslocal/nodes/Default".to_string(),
        ld: "/System/Library/LaunchDaemons".to_string(),
        la: "/System/Library/LaunchAgents".to_string(),
        cs: "/System/Library/CoreServices".to_string(),
        dslocal,
        move_cache,
    };
    let opened = a.t.open_up()?;
    if opened > 0 {
        println!("opened up {opened} paths on the host (u+rwx dirs, u+rw files; real modes stay in the manifest)");
    }
    a.go()?;
    a.t.manifest()
}

/// The ownership manifest (JSON lines, as `assemble` writes it) as the table `apply` wants.
pub fn parse_base(text: &str) -> Result<HashMap<String, Meta>> {
    tree::parse_manifest(text)
}

struct Applier<'a> {
    t: Tree<'a>,
    pay: &'a dyn ReadFs,
    u: String,
    uh: String,
    n: String,
    ld: String,
    la: String,
    cs: String,
    dslocal: Option<&'a dyn ReadFs>,
    move_cache: bool,
}

fn say(s: &str) {
    println!("{s}");
}

fn rel(p: &str) -> &str {
    p.trim_start_matches('/')
}

impl Applier<'_> {
    fn glob(&self, dir: &str, prefix: &str, suffix: &str) -> Vec<String> {
        self.t
            .list(dir)
            .into_iter()
            .filter(|n| !n.starts_with('.') && n.len() >= prefix.len() + suffix.len() && n.starts_with(prefix) && n.ends_with(suffix))
            .map(|n| join(dir, &n))
            .collect()
    }

    fn off(&mut self, p: &str) -> Result<()> {
        if self.t.is_file(p) {
            self.t.mv(p, &format!("{p}.off"))?;
            say(&format!("off {}", rel(p)));
        }
        Ok(())
    }

    /// install a file over the existing one: new inode, given mode and owner
    fn inst(&mut self, src: &str, dst: &str, mode: u32, uid: u32, gid: u32) -> Result<()> {
        let data = self.pay.data(src).with_context(|| format!("payload file {src}"))?;
        self.t.place(dst, mode, uid, Some(gid), data, false)?;
        say(&format!("installed {}", rel(dst)));
        Ok(())
    }

    /// plutil/PlistBuddy style edit of the top-level dict, in the file's own format. True if `f` changed something.
    fn edit(&mut self, p: &str, f: impl FnOnce(&mut Dictionary) -> bool) -> Result<bool> {
        let bytes = self.t.read(p)?;
        let (mut v, bin) = pl::load(&bytes).with_context(|| format!("parsing {p}"))?;
        let d = pl::dict_mut(&mut v).with_context(|| format!("{p}: top level is not a dict"))?;
        if !f(d) {
            return Ok(false);
        }
        let out = pl::dump(&v, bin)?;
        self.t.rewrite(p, &out)?;
        Ok(true)
    }

    /// `defaults write BASE KEY value`: binary result, existing meta kept, new files 0644
    fn defaults(&mut self, base: &str, key: &str, val: Value) -> Result<()> {
        let p = format!("{base}.plist");
        let mut v = if self.t.is_file(&p) {
            let bytes = self.t.read(&p)?;
            match pl::load(&bytes) {
                Ok((v, _)) if v.as_dictionary().is_some() => v,
                _ => pl::empty_dict(),
            }
        } else {
            pl::empty_dict()
        };
        if let Some(d) = pl::dict_mut(&mut v) {
            d.insert(key.to_string(), val);
        }
        let out = pl::dump(&v, true)?;
        if self.t.is_file(&p) {
            self.t.rewrite(&p, &out)
        } else {
            self.t.write_bytes(&p, &out, 0o644, 0, None).map(|_| ())
        }
    }

    fn copy_tree(&mut self, src: &str, dst: &str) -> Result<()> {
        for n in self.pay.list(src)? {
            let s = join(src, &n);
            let d = join(dst, &n);
            let Some(st) = self.pay.lstat(&s) else { continue };
            match st.kind {
                Kind::Dir => {
                    self.t.mkdir_p(&d)?;
                    self.copy_tree(&s, &d)?;
                }
                Kind::Symlink => {
                    let target = self.pay.read_link(&s)?;
                    self.t.symlink(&d, &target)?;
                }
                Kind::File => {
                    let bytes = self.pay.read(&s)?;
                    self.t.write_bytes(&d, &bytes, (st.mode & 0o7777) & !0o022, 0, None)?;
                }
                Kind::Special(_) => {}
            }
        }
        Ok(())
    }

    fn go(&mut self) -> Result<()> {
        let (u, uh, n, ld, la, cs) = (self.u.clone(), self.uh.clone(), self.n.clone(), self.ld.clone(), self.la.clone(), self.cs.clone());
        let pay = self.pay;
        let ll = "/Library/Preferences/com.apple.loginwindow";

        // inst.sh: the stock x86 caches go before the patched ones arrive
        say("== inst.sh: stock dyld caches");
        let mut stock = vec!["/System/Library/dyld/dyld_shared_cache_x86_64".to_string()];
        for i in 1..=6 {
            stock.push(format!("/System/Library/dyld/dyld_shared_cache_x86_64.0{i}"));
        }
        stock.push("/System/DriverKit/System/Library/dyld/dyld_shared_cache_x86_64".to_string());
        stock.push("/System/DriverKit/System/Library/dyld/dyld_shared_cache_x86_64.symbols".to_string());
        for c in &stock {
            if self.t.rm_file(c) {
                say(&format!("removed {}", rel(c)));
            }
        }

        say("== dyld caches (11 patches, 4 KiB signatures, made on the host)");
        let mut cache = Vec::new();
        if pay.lstat("/cache").is_some_and(|s| s.kind == Kind::Dir) {
            files_under(pay, "/cache", "", &mut cache)?;
        }
        for r in cache {
            let data = pay.data(&format!("/cache/{r}"))?;
            let dst = format!("/{r}");
            self.t.place(&dst, 0o755, 0, Some(0), data, self.move_cache)?;
            let size = self.t.size(&dst);
            say(&format!("installed {r} ({size} B)"));
        }

        say("== inst.sh: no Bluetooth controller in QEMU (bluetoothd hangs the session)");
        self.off(&format!("{ld}/com.apple.bluetoothd.plist"))?;

        say("== fix273b: system users and groups from the helper's dslocal");
        if let Some(s) = self.dslocal {
            // Unreadable source entries are hard errors: a silent skip would leave the target without system users.
            let mut total = 0;
            for d in s.list("/").context("--dslocal-src: cannot read the folder")? {
                if !s.lstat(&join("/", &d)).is_some_and(|m| m.kind == Kind::Dir) {
                    continue;
                }
                let nd = join(&n, &d);
                self.t.mkdir_p(&nd)?;
                let mut count = 0;
                for b in s.list(&join("/", &d)).with_context(|| format!("--dslocal-src: cannot read {d}"))? {
                    let f = join(&join("/", &d), &b);
                    if b.starts_with('.') || !b.ends_with(".plist") || !s.lstat(&f).is_some_and(|m| m.kind == Kind::File) {
                        continue;
                    }
                    let dst = join(&nd, &b);
                    if self.t.is_file(&dst) {
                        total += 1; // already there (a re-run): the source was readable
                        continue;
                    }
                    if d == "users" {
                        let uid = s
                            .read(&f)
                            .ok()
                            .and_then(|bytes| pl::load(&bytes).ok())
                            .and_then(|(v, _)| v.as_dictionary().and_then(|d| pl::first_string(d, "uid")))
                            .and_then(|s| s.trim().parse::<i64>().ok())
                            .unwrap_or(0);
                        if uid >= 500 {
                            say(&format!("dslocal: skipped the helper's user {b} (uid {uid})"));
                            continue;
                        }
                    }
                    let mode = src_mode(s, &f);
                    let data = s.data(&f)?;
                    self.t.place(&dst, mode, 0, Some(0), data, false)?;
                    count += 1;
                }
                total += count;
                say(&format!("dslocal {d}: +{count}"));
            }
            if total == 0 {
                bail!("--dslocal-src: no records copied (wrong directory? it should hold users/ and groups/)");
            }
        }
        let g = format!("{n}/groups/admin.plist");
        if self.t.is_file(&g) {
            self.edit(&g, |d| {
                d.insert("users".to_string(), pl::strings(&["root"]));
                d.insert("groupmembers".to_string(), Value::Array(Vec::new()));
                true
            })?;
        }
        if self.t.exists(&n) {
            self.t.chown_r(&n, 0, 0);
            self.t.chmod_r(&n, |m| m & !0o077);
        }

        say(&format!("== inst.sh: the login user ({u}, uid 501, admin)"));
        let p = format!("{n}/users/{u}.plist");
        let fresh = uuid_v4()?;
        if self.t.is_file(&p) {
            self.edit(&p, |d| {
                for (k, vals) in dscl_user_record(&u, &fresh) {
                    if k == "generateduid" && d.get(k).is_some() {
                        continue;
                    }
                    d.insert(k.to_string(), Value::Array(vals.into_iter().map(Value::String).collect()));
                }
                true
            })?;
        } else {
            let mut d = Dictionary::new();
            for (k, vals) in dscl_user_record(&u, &fresh) {
                d.insert(k.to_string(), Value::Array(vals.into_iter().map(Value::String).collect()));
            }
            let bytes = pl::dump(&Value::Dictionary(d), true)?;
            self.t.write_bytes(&p, &bytes, 0o644, 0, None)?;
        }
        // opendirectoryd stamps a new record with accountPolicyData {creationTime}; keep an existing one
        let mut pol = Dictionary::new();
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0);
        pol.insert("creationTime".to_string(), Value::Real(now));
        let pol = pl::dump(&Value::Dictionary(pol), false)?;
        self.edit(&p, |d| {
            if d.get("accountPolicyData").is_some() {
                return false;
            }
            d.insert("accountPolicyData".to_string(), Value::Array(vec![Value::Data(pol.clone())]));
            true
        })?;
        self.t.chown(&p, 0, 0);
        self.t.chmod(&p, 0o600);
        if self.t.is_file(&g) {
            let un = u.clone();
            self.edit(&g, |d| {
                let a = pl::array_mut(d, "users");
                if !a.iter().any(|v| v.as_string() == Some(un.as_str())) {
                    a.push(Value::String(un));
                }
                true
            })?;
        } else {
            say("dscl: no admin group record to append to");
        }
        self.t.mkdir_p(&uh)?;
        self.t.chown(&uh, 501, 20);

        say("== fix2: daemon crashes are logged, not kernel panics");
        let mut removed = 0;
        for p in self.glob(&ld, "", ".plist") {
            if !self.t.is_file(&p) {
                continue;
            }
            let bytes = self.t.read(&p)?;
            if !bytes.windows(13).any(|w| w == b"_PanicOnCrash") {
                continue;
            }
            if let Ok(true) = self.edit(&p, |d| pl::remove_key(d, "_PanicOnCrash")) {
                removed += 1;
            }
        }
        say(&format!("removed _PanicOnCrash from {removed} plists"));

        say("== fix5/fix68: daemons that crash in QEMU and the crash reporters");
        for j in [
            "com.apple.AirPlayXPCHelper",
            "com.apple.ReportCrash.Root",
            "com.apple.analyticsd",
            "com.apple.audioanalyticsd",
            "com.apple.ecosystemanalyticsd",
            "com.apple.icloud.searchpartyd",
            "com.apple.mobileassetd",
            "com.apple.osanalytics.osanalyticshelper",
            "com.apple.security.cryptexd",
            "com.apple.watchdogd",
            "com.apple.wifianalyticsd",
        ] {
            self.off(&format!("{ld}/{j}.plist"))?;
        }
        for f in self.glob(&la, "com.apple.ReportCrash", ".plist") {
            self.off(&f)?;
        }

        say("== fix7: mediaremoted/mediaremoteagent (the exception path crashes the kernel)");
        for d in [&ld, &la] {
            let mut list = self.glob(d, "com.apple.mediaremoted", ".plist");
            list.extend(self.glob(d, "com.apple.mediaremoteagent", ".plist"));
            for f in list {
                self.off(&f)?;
            }
        }

        say("== fix37");
        let un = u.clone();
        let shd = pl::b64_decode(&String::from_utf8(pay.read("/creds/shd.b64").context("reading creds/shd.b64")?).context("creds/shd.b64")?)?;
        self.edit(&p, |d| {
            d.insert("ShadowHashData".to_string(), Value::Array(vec![Value::Data(shd)]));
            d.insert("authentication_authority".to_string(), pl::strings(&[";ShadowHash;HASHLIST:<SALTED-SHA512-PBKDF2>"]));
            d.insert("passwd".to_string(), pl::strings(&["********"]));
            true
        })?;
        let uuid = {
            let v = self.read_dict(&p)?;
            v.as_dictionary().and_then(|d| pl::first_string(d, "generateduid")).unwrap_or_default()
        };
        if self.t.is_file(&g) {
            let uu = uuid.clone();
            self.edit(&g, |d| {
                if pl::array_has(d, "users", &un) {
                    return false;
                }
                pl::array_mut(d, "users").insert(0, Value::String(un.clone()));
                if !uu.is_empty() {
                    pl::array_mut(d, "groupmembers").insert(0, Value::String(uu));
                }
                true
            })?;
            self.t.chown(&g, 0, 0);
        } else {
            say("fix37: no admin group record");
        }
        self.t.chown(&p, 0, 0);
        self.t.chmod(&p, 0o600);
        say(&format!("fix37: {u} password set, uuid {uuid}"));

        say("== fix39: CoreDisplay IOPresentment off");
        let cd = "/Library/Preferences/com.apple.CoreDisplay";
        self.defaults(cd, "useIOP", Value::Boolean(false))?;
        self.defaults(cd, "useIOP_onIG", Value::Boolean(false))?;
        self.t.chmod(&format!("{cd}.plist"), 0o644);
        self.t.chown(&format!("{cd}.plist"), 0, 0);

        // .AppleSetupDone stays removed: WindowServer then lets windows order in before login, and
        // loginwindow still finds the local user, so no Setup Assistant runs
        say("== fix56: no .AppleSetupDone, no /System/Installation");
        if self.t.rmdir("/System/Installation") {
            say("removed System/Installation");
        }
        if self.t.exists("/var/db/.AppleSetupDone") && self.t.rm_file(&self.t.resolve("/var/db/.AppleSetupDone", true)) {
            say("removed .AppleSetupDone");
        }

        say("== fix65: WindowServer QuartzCore switches");
        let ws = format!("{ld}/com.apple.WindowServer.plist");
        if self.t.is_file(&ws) {
            self.edit(&ws, |d| {
                pl::remove_key(d, "EnvironmentVariables");
                let mut env = Dictionary::new();
                for v in ["CA_DISABLE_DIRTY_REGIONS", "CA_DISABLE_BACKDROP_CACHE", "CA_DISABLE_WINDOW_FLATTENING", "CA_DISABLE_OCCLUSION_CULLING", "CA_ALWAYS_RENDER"] {
                    env.insert(v.to_string(), Value::String("1".to_string()));
                }
                d.insert("EnvironmentVariables".to_string(), Value::Dictionary(env));
                true
            })?;
        } else {
            say("fix65: com.apple.WindowServer.plist is missing, skipped");
        }

        say("== fix67: Installer Progress off");
        self.off(&format!("{ld}/com.apple.InstallerProgress.plist"))?;

        // installed systems stop at the login window; autologin is only for test VMs (--test-autologin)
        if pay.lstat("/creds/kcpassword").is_some_and(|s| s.kind == Kind::File) {
            say("== fix89: autologin (test VM)");
            self.defaults(ll, "autoLoginUser", Value::String(u.clone()))?;
            self.inst("/creds/kcpassword", "/private/etc/kcpassword", 0o600, 0, 0)?;
        }

        say("== fix93/fix273f/fix273g: UserAccountUpdater plugins that never return");
        self.t.mkdir_p(&format!("{cs}/UAUPlugins.off"))?;
        for b in ["ScreenTimeUAU", "CalendarMigrationUserAccountUpdaterPlugin", "MiniLauncherPlugin"] {
            let bp = format!("{cs}/UAUPlugins/{b}.bundle");
            if self.t.is_dir(&bp) {
                self.t.mv(&bp, &format!("{cs}/UAUPlugins.off/"))?;
                say(&format!("off {b}"));
            }
        }

        say("== fix104: BTAudioHALPlugin");
        self.t.mkdir_p("/usr/local/disabled")?;
        let mut found = Vec::new();
        for start in ["/System/Library/Audio", "/Library/Audio"] {
            self.find_bt(start, 0, &mut found);
        }
        for f in found {
            if !self.t.lexists(&f) {
                continue; // an ancestor already went
            }
            match self.t.mv(&f, "/usr/local/disabled/") {
                Ok(_) => say(&format!("moved {}", rel(&f))),
                Err(e) => eprintln!("warning: moving {f}: {e:#}"),
            }
        }

        say("== fix105/fix273g: MiniBuddyLaunch = false");
        self.t.mkdir_p(&format!("{uh}/Library/Preferences"))?;
        let uhl = format!("{uh}/Library/Preferences/com.apple.loginwindow");
        self.defaults(&uhl, "MiniBuddyLaunch", Value::Boolean(false))?;
        self.defaults(ll, "MiniBuddyLaunch", Value::Boolean(false))?;
        self.t.chown(&format!("{uhl}.plist"), 501, 20);
        self.t.chmod(&format!("{uhl}.plist"), 0o600);
        self.t.chmod(&format!("{ll}.plist"), 0o600);

        say("== fix273h..wv: m27aot builds of the 27.3 arm64e-only binaries");
        self.t.mkdir_p("/usr/local/aot")?;
        let m = format!("{cs}/MenuBarAgent.app");
        if !self.t.is_dir(&m) {
            self.t.mkdir_p(&m)?;
            self.copy_tree("/aot/MenuBarAgent.app", &m)?;
            self.t.chown_r(&m, 0, 0);
            say("added MenuBarAgent.app");
        }
        let list = String::from_utf8(pay.read("/aot/list.tsv").context("reading aot/list.tsv")?).context("aot/list.tsv")?;
        for line in list.split('\n') {
            let line = line.trim_end_matches('\r');
            if line.trim().is_empty() {
                continue;
            }
            let Some((r, file)) = line.split_once('\t') else {
                eprintln!("warning: list.tsv line without a tab: {line:?}");
                continue;
            };
            self.inst(&format!("/aot/{}", file.trim()), &format!("/{}", r.trim().trim_start_matches('/')), 0o755, 0, 0)?;
        }

        say("== fix273c: init_featureflags: run the 27.3 build, exit 0");
        // after the aot step, which installs the 27.3 build at this path; `mv -f` replaces an existing .real
        let f = "/usr/libexec/init_featureflags";
        if self.t.lexists(f) {
            self.t.mv(f, &format!("{f}.real"))?;
        }
        self.t.write_bytes(f, FEATUREFLAGS.as_bytes(), 0o755, 0, Some(0))?;

        say("== fix273wn: wallpaper = Golden Gate still");
        let s = format!("{uh}/Library/Application Support/com.apple.wallpaper/Store");
        self.t.mkdir_p(&s)?;
        let idx = pay.read("/Index.plist").context("reading Index.plist")?;
        self.t.write_bytes(&format!("{s}/Index.plist"), &idx, 0o644, 0, None)?;

        say("== fix273t: the home belongs to the user; container roots exist");
        self.t.chown_r(&uh, 501, 20);
        for d in ["Containers", "Group Containers", "Daemon Containers", "Application Support", "Caches", "Preferences"] {
            let dp = format!("{uh}/Library/{d}");
            self.t.mkdir_p(&dp)?;
            self.t.chown(&dp, 501, 20);
        }
        self.t.chmod(&uh, 0o755);
        for d in ["Containers", "Group Containers", "Daemon Containers"] {
            self.t.chmod(&format!("{uh}/Library/{d}"), 0o700);
        }

        say("== no Apple software updates");
        let su = "/Library/Preferences/com.apple.SoftwareUpdate";
        for k in ["AutomaticCheckEnabled", "AutomaticDownload", "AutomaticallyInstallMacOSUpdates", "CriticalUpdateInstall", "ConfigDataInstall"] {
            self.defaults(su, k, Value::Boolean(false))?;
        }
        self.defaults(su, "CatalogURL", Value::String("http://127.0.0.1:9/m27-updates-disabled".to_string()))?;
        self.defaults("/Library/Preferences/com.apple.commerce", "AutoUpdate", Value::Boolean(false))?;
        self.t.chmod(&format!("{su}.plist"), 0o644);
        self.t.chmod("/Library/Preferences/com.apple.commerce.plist", 0o644);
        let dp = "/private/var/db/com.apple.xpc.launchd/disabled.plist";
        self.t.mkdir_p(&dirname(dp))?;
        for j in ["com.apple.softwareupdated", "com.apple.mobile.softwareupdated", "com.apple.softwareupdate_firstrun_tasks", "com.apple.modelmanagerd"] {
            self.defaults(dp.trim_end_matches(".plist"), j, Value::Boolean(true))?;
        }
        self.t.chown(dp, 0, 0);
        self.t.chmod(dp, 0o644);
        say("updates blocked");

        say("== networking: NECP management drop off");
        self.t.mkdir_p("/Library/LaunchDaemons")?;
        let np = "/Library/LaunchDaemons/com.anathema.necp.plist";
        self.t.write_bytes(np, NECP, 0o644, 0, Some(0))?;
        say(&format!("installed {}", rel(np)));

        say("== networking: network services for new Ethernet ports");
        let np = "/Library/LaunchDaemons/com.anathema.netdetect.plist";
        self.t.write_bytes(np, NETDETECT, 0o644, 0, Some(0))?;
        say(&format!("installed {}", rel(np)));

        say("== fix273mb: legacy menu bar");
        let ff = "/Library/Preferences/FeatureFlags/Domain";
        self.t.mkdir_p(ff)?;
        self.t.write_bytes(&format!("{ff}/MenuBar.plist"), MENUBAR, 0o644, 0, Some(0))?;
        say(&format!("installed {}/MenuBar.plist", rel(ff)));

        say("== fix273ksa: Keyboard Setup Assistant can't start");
        let ksa = format!("{cs}/KeyboardSetupAssistant.app");
        if self.t.is_dir(&ksa) {
            self.t.mv(&ksa, &format!("{ksa}.disabled-by-anathema"))?;
        }
        say(&format!("KeyboardSetupAssistant: {}", self.t.list(&cs).into_iter().filter(|x| x.starts_with("KeyboardSetupAssistant.app")).collect::<Vec<_>>().join(" ")));

        say("== fix273sa: siriactionsd off for the user");
        let du = "/private/var/db/com.apple.xpc.launchd/disabled.501.plist";
        let dub = du.trim_end_matches(".plist");
        self.defaults(dub, "com.apple.siriactionsd", Value::Boolean(true))?;
        for j in [
            "com.apple.identityservicesd",
            "com.apple.imagent",
            "com.apple.findmy.findmylocateagent",
            "com.apple.icloud.searchpartyuseragent",
            "com.apple.SoftwareUpdateNotificationManager",
            "com.apple.AirPlayUIAgent",
            "com.apple.sirittsd",
        ] {
            self.defaults(dub, j, Value::Boolean(true))?;
        }
        self.t.chown(du, 0, 0);
        self.t.chmod(du, 0o644);

        say("apply done");
        Ok(())
    }

    fn read_dict(&self, p: &str) -> Result<Value> {
        let bytes = self.t.read(p)?;
        Ok(pl::load(&bytes).with_context(|| format!("parsing {p}"))?.0)
    }

    /// `find START -maxdepth 4 -name 'BTAudioHALPlugin*'`: START is depth 0, symlinks are not followed
    fn find_bt(&self, p: &str, depth: u32, out: &mut Vec<String>) {
        let key = self.t.resolve(p, false);
        if !self.t.key_exists(&key) {
            return;
        }
        if basename(&key).starts_with("BTAudioHALPlugin") {
            out.push(key.clone());
        }
        if self.t.key_dir(&key) && depth < 4 {
            for n in self.t.list(&key) {
                self.find_bt(&join(&key, &n), depth + 1, out);
            }
        }
    }
}
