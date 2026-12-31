//! Host-side port of tools/m27/r273/pipeline/guest/apply.sh (and the cache removal of inst.sh): edits an extracted
//! macOS root tree as an unprivileged user and records the ownership a root run would have produced in a manifest.

mod pl;
pub mod iconqueue;
pub mod region;
pub mod tree;

use anyhow::{bail, Context, Result};
use plist::{Dictionary, Value};
use std::fs;
use std::path::{Path, PathBuf};
use tree::{basename, dirname, join, load_manifest, Content};
pub mod home;
pub use tree::{Data, Inode, MemFs, Meta, Node, Tree};

const NECP: &[u8] = include_bytes!("../data/necp.plist");
const NETDETECT: &[u8] = include_bytes!("../data/netdetect.plist");
const FUSEBOARD: &[u8] = include_bytes!("../data/FuseBoard.plist");
const KEYBOARDS: &str = include_str!("../data/keyboards.tsv");
const HYBRIDSEARCH: &[u8] = include_bytes!("../data/GenerativeLearningPlatform.plist");
// apply.sh takes these two from next to itself (see anathema-bootfix.sh for what the job does at boot)
const BOOTFIX_SH: &str = include_str!("../../../tools/m27/r273/pipeline/guest/anathema-bootfix.sh");
const DATAVOL_SH: &str = include_str!("../../../tools/m27/r273/pipeline/guest/anathema-datavol.sh");
const BOOTFIX_PLIST: &str = include_str!("../../../tools/m27/r273/pipeline/guest/com.anathema.bootfix.plist");
// OpenCL's CPU engine for Mac Catalyst programs (tools/m27/r273/clcat has the source and the build).
const CLCAT: &[u8] = include_bytes!("../../../tools/m27/r273/pipeline/guest/libxldcpuengine.dylib");
// Holds bluetoothd's service name while bluetoothd is off (tools/m27/r273/btstub has the source and the build).
const BTSTUB: &[u8] = include_bytes!("../../../tools/m27/r273/pipeline/guest/anathema-btstub");
const BTSTUB_PLIST: &str = include_str!("../../../tools/m27/r273/pipeline/guest/com.anathema.btstub.plist");
// Answers in softwareupdated's place while that is off (tools/m27/r273/sustub has the source and the build).
const SUSTUB: &[u8] = include_bytes!("../../../tools/m27/r273/pipeline/guest/anathema-sustub");
const SUSTUB_PLIST: &str = include_str!("../../../tools/m27/r273/pipeline/guest/com.anathema.sustub.plist");
// a boot task is done before the first daemon starts, so it also mounts the Data volume: mds aborts without it
const FEATUREFLAGS: &str = "#!/bin/sh\n/usr/libexec/init_featureflags.real \"$@\"\necho \"m27: init_featureflags exited $? (ignored)\" > /dev/console\n/usr/bin/timeout -k 5 30 /usr/local/sbin/anathema-datavol early\nexit 0\n";

// the on-stick disk installer (the app comes with the payload), as tools/m27/r273/usb/fix-usb/pay/apply.sh installs it
const INSTALL_SH: &str = include_str!("../../../tools/m27/r273/usb/agent/install-to-disk.sh");
const AGENT_SH: &str = include_str!("../../../tools/m27/r273/usb/agent/m27-installer-agent.sh");
const AGENT_PLIST: &str = include_str!("../../../tools/m27/r273/usb/agent/m27.installer.plist");
/// The embedded installer files, for build stamps.
pub const INSTALLER_SCRIPTS: [&str; 3] = [INSTALL_SH, AGENT_SH, AGENT_PLIST];

// Anathema.app, the companion every install ships (docs/companion-app.md), as pipeline/45-companion.sh installs it.
// The root update helper is a plain launch daemon: SMAppService needs a valid signature and the translated app has
// none. launchd starts it whenever a request lands in the spool, and once at boot.
const UPDATER_PLIST: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key><string>net.summyt.anathema.updater</string>
  <key>ProgramArguments</key>
  <array><string>/Library/Anathema/anathema-update-helper</string></array>
  <key>QueueDirectories</key>
  <array><string>/Library/Anathema/Updates/requests</string></array>
  <key>RunAtLoad</key><true/>
  <key>StandardErrorPath</key><string>/Library/Logs/Anathema/updater.err</string>
  <key>StandardOutPath</key><string>/Library/Logs/Anathema/updater.log</string>
</dict>
</plist>
"#;
/// The driver manager (crates/anathema-driver): launchd starts it for whoever connects to its socket, and once at every
/// start to see what became of a driver on trial. Everybody may connect; it asks for an administrator itself.
const DRIVER_PLIST: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key><string>net.summyt.anathema.driver</string>
  <key>ProgramArguments</key>
  <array><string>/Library/Anathema/anathema-driver</string><string>serve</string></array>
  <key>RunAtLoad</key><true/>
  <key>Sockets</key>
  <dict>
    <key>Listener</key>
    <dict>
      <key>SockPathName</key><string>/var/run/net.summyt.anathema.driver.sock</string>
      <key>SockPathMode</key><integer>438</integer>
    </dict>
  </dict>
  <key>StandardErrorPath</key><string>/Library/Logs/Anathema/driver.err</string>
</dict>
</plist>
"#;
/// The version of the whole system, written into every new installation. This is its only place: the pipeline
/// (45-companion.sh), the companion app (generate-xcodeproj.py) and the release scripts read it here. A release is an
/// installer with this very version (installer-release.yml, pack-from-bundle.sh). An older number would offer a fresh
/// installation an older update; a newer one, and it would never be offered the next.
pub const SYSTEM_VERSION: &str = "0.1.5";
/// The first version whose kext collection has the list of system programs (#269). It stays when SYSTEM_VERSION goes on.
/// Loaders from then on refuse a collection without the list, so updates with boot files are not for older
/// installations: tools/release/system-update.sh takes its floor for --min-from from here. It is also the first version
/// whose volume is made for AnathemaSandbox and Apple's Quarantine.kext (libsecinit unpatched, siriactionsd on); an older
/// volume was made for the stand-ins in xcp3.bin, which newer boot files no longer bring.
pub const FIRST_WITH_LIST: &str = "0.1.3";
const LOADER_MANIFEST: &str = include_str!("../../anathema-xboot/Cargo.toml");

/// YYYY-MM-DD (UTC) of a Unix time.
fn utc_date(secs: i64) -> String {
    let z = secs.div_euclid(86_400) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    format!("{:04}-{month:02}-{:02}", yoe + era * 400 + i64::from(month <= 2), doy - (153 * mp + 2) / 5 + 1)
}

const USAGE: &str = "usage: root-apply <TREE> <PAYLOAD> --manifest OUT.jsonl [--base-manifest BASE.jsonl] [--dslocal-src DIR] [--move-cache]";

#[cfg(unix)]
fn src_mode(p: &Path) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    fs::metadata(p).map(|m| m.permissions().mode() & 0o7777).unwrap_or(0o644)
}
#[cfg(not(unix))]
fn src_mode(p: &Path) -> u32 {
    if p.is_dir() {
        0o755
    } else {
        0o644
    }
}

/// The record `dscl -create /Local/Target/Users/U ...` leaves in the user's dslocal plist, in key order.
/// Edit here once the exact key set is known from a real VM run.
/// `real` is the person's name as the login window shows it; when empty it is the account name.
fn dscl_user_record(u: &str, real: &str, uuid: &str) -> Vec<(&'static str, Vec<String>)> {
    vec![
        ("generateduid", vec![uuid.to_string()]),
        ("name", vec![u.to_string()]),
        ("uid", vec!["501".to_string()]),
        ("gid", vec!["20".to_string()]),
        ("shell", vec!["/bin/zsh".to_string()]),
        ("realname", vec![if real.is_empty() { u } else { real }.to_string()]),
        ("home", vec![format!("/Users/{u}")]),
    ]
}

/// macOS's own layout for one of the installer's (data/keyboards.tsv): input source, layout name, layout number.
pub fn mac_layout(id: &str) -> Option<(&'static str, &'static str, i64)> {
    KEYBOARDS.lines().find_map(|l| {
        let mut f = l.trim_end().split('\t');
        (f.next()? == id).then_some(())?;
        Some((f.next()?, f.next()?, f.next()?.parse().ok()?))
    })
}

/// Values a run would otherwise draw at random or from the clock (the user's generated uid, the account creation
/// time): fixed ones make two runs comparable.
#[derive(Clone, Debug, Default)]
pub struct Fixed {
    pub uuid: Option<String>,
    pub now: Option<f64>,
}

fn uuid_v4() -> Result<String> {
    let mut b = [0u8; 16];
    getrandom::getrandom(&mut b).map_err(|e| anyhow::anyhow!("getrandom: {e}"))?;
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let h: String = b.iter().map(|x| format!("{x:02X}")).collect();
    Ok(format!("{}-{}-{}-{}-{}", &h[0..8], &h[8..12], &h[12..16], &h[16..20], &h[20..32]))
}

fn files_under(dir: &Path, rel: &str, out: &mut Vec<String>) -> Result<()> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .with_context(|| format!("reading {}", dir.display()))?
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    for n in names {
        let r = if rel.is_empty() { n.clone() } else { format!("{rel}/{n}") };
        let md = fs::symlink_metadata(dir.join(&n))?;
        if md.is_dir() {
            files_under(&dir.join(&n), &r, out)?;
        } else if md.is_file() {
            out.push(r);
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
    let mut t = Tree::new(&o.tree, base);
    let opened = t.open_up()?;
    if opened > 0 {
        println!("opened up {opened} paths on the host (u+rwx dirs, u+rw files; real modes stay in the manifest)");
    }
    let t = apply(t, &o.payload, o.dslocal.as_deref(), o.move_cache, &Fixed::default())?;
    let n = t.write_manifest(&o.manifest)?;
    println!("rootapply done: {n} manifest entries -> {}", o.manifest.display());
    Ok(())
}

/// Runs the whole script on `t` (a host tree or a memory tree) and returns it. The payload folder supplies the
/// account, the dyld caches and the m27aot builds; a memory tree refers to those files instead of copying them, so
/// they must stay until the image is written.
pub fn apply(t: Tree, payload: &Path, dslocal: Option<&Path>, move_cache: bool, fixed: &Fixed) -> Result<Tree> {
    let u = fs::read_to_string(payload.join("creds/user")).context("reading creds/user")?.trim().to_string();
    if u.is_empty() {
        bail!("creds/user is empty");
    }
    // optional: the person's own name ("Ada Lovelace") beside the account name ("ada")
    let real = fs::read_to_string(payload.join("creds/fullname")).unwrap_or_default().trim().to_string();
    // optional: the keyboard layout chosen in the installer ("de")
    let keyboard = fs::read_to_string(payload.join("creds/keyboard")).unwrap_or_default().trim().to_string();
    // optional: time zone, country and language chosen in the installer, a line each (region.rs)
    let region = fs::read_to_string(payload.join("creds/region")).unwrap_or_default();
    let mut lines = region.lines().map(str::trim).chain(std::iter::repeat(""));
    let (z, c, l) = (lines.next().unwrap_or(""), lines.next().unwrap_or(""), lines.next().unwrap_or(""));
    let region = region::choice(z, c, l);
    let mut a = Applier {
        t,
        pay: payload.to_path_buf(),
        uh: format!("/Users/{u}"),
        u,
        real,
        keyboard,
        region,
        n: "/private/var/db/dslocal/nodes/Default".to_string(),
        ld: "/System/Library/LaunchDaemons".to_string(),
        la: "/System/Library/LaunchAgents".to_string(),
        cs: "/System/Library/CoreServices".to_string(),
        dslocal: dslocal.map(Path::to_path_buf),
        move_cache,
        fixed: fixed.clone(),
    };
    a.go()?;
    Ok(a.t)
}

struct Applier {
    t: Tree,
    pay: PathBuf,
    u: String,
    real: String,
    keyboard: String,
    region: region::Choice,
    uh: String,
    n: String,
    ld: String,
    la: String,
    cs: String,
    dslocal: Option<PathBuf>,
    move_cache: bool,
    fixed: Fixed,
}

fn say(s: &str) {
    println!("{s}");
}

/// The strings table of System Settings' Software Update page.
pub const SOFTWARE_UPDATE_STRINGS: &str = "System/Library/ExtensionKit/Extensions/SoftwareUpdateSettingsExtension.appex/Contents/Resources/Localizable.loctable";

/// Apple's software updates are off, so the page said "Unable to check for updates" with a system error and a Retry link.
/// These two strings say where updates come from instead, in every language of the table (in English: a wrong statement
/// in the person's language is worse). The second one drops the error (`%@`) and the link. None: nothing to change.
pub fn software_update_strings(table: &[u8]) -> Result<Option<Vec<u8>>> {
    const TEXT: [(&str, &str); 2] = [
        ("Unable to check for updates", "macOS updates come with Anathema."),
        ("%@ [Retry…](https://support.apple.com/HT206996)", "Open the Anathema app to check for updates."),
    ];
    let (mut v, bin) = pl::load(table)?;
    let mut changed = false;
    for language in pl::dict_mut(&mut v).context("the strings table is not a dict")?.values_mut() {
        let Some(strings) = language.as_dictionary_mut() else { continue };
        for (key, text) in TEXT {
            if strings.get(key).is_some_and(|have| have.as_string() != Some(text)) {
                strings.insert(key.to_string(), Value::String(text.to_string()));
                changed = true;
            }
        }
    }
    Ok(if changed { Some(pl::dump(&v, bin)?) } else { None })
}

fn rel(p: &str) -> &str {
    p.trim_start_matches('/')
}

impl Applier {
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
    fn inst(&mut self, src: &Path, dst: &str, mode: u32, uid: u32, gid: u32) -> Result<()> {
        self.t.place(dst, mode, uid, Some(gid), Content::Copy(src.to_path_buf()))?;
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

    fn copy_tree(&mut self, src: &Path, dst: &str) -> Result<()> {
        let mut names: Vec<String> = fs::read_dir(src)?.filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        names.sort();
        for n in names {
            let s = src.join(&n);
            let d = join(dst, &n);
            let md = fs::symlink_metadata(&s)?;
            if md.is_dir() {
                self.t.mkdir_p(&d)?;
                self.copy_tree(&s, &d)?;
            } else if md.file_type().is_symlink() {
                let target = fs::read_link(&s)?.to_string_lossy().into_owned();
                self.t.symlink(&d, &target)?;
            } else {
                self.t.write_bytes(&d, &fs::read(&s)?, src_mode(&s) & !0o022, 0, None)?;
            }
        }
        Ok(())
    }

    fn go(&mut self) -> Result<()> {
        let real = self.real.clone();
        let (u, uh, n, ld, la, cs) = (self.u.clone(), self.uh.clone(), self.n.clone(), self.ld.clone(), self.la.clone(), self.cs.clone());
        let pay = self.pay.clone();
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
        let cdir = pay.join("cache");
        if cdir.is_dir() {
            files_under(&cdir, "", &mut cache)?;
        }
        for r in cache {
            let src = cdir.join(&r);
            // a described cache (the stock one with its patches and new signature laid over it) is never copied
            if let Some(name) = r.strip_suffix(tree::Patched::SUFFIX) {
                let p = tree::Patched::decode(&fs::read(&src)?).with_context(|| format!("reading {}", src.display()))?;
                let dst = format!("/{name}");
                self.t.place(&dst, 0o755, 0, Some(0), Content::Patched(std::sync::Arc::new(p)))?;
                let size = self.t.size(&dst);
                say(&format!("installed {name} ({size} B, patched in place)"));
                continue;
            }
            let dst = format!("/{r}");
            let content = if self.move_cache { Content::Move(src) } else { Content::Copy(src) };
            self.t.place(&dst, 0o755, 0, Some(0), content)?;
            let size = self.t.size(&dst);
            say(&format!("installed {r} ({size} B)"));
        }

        // With opencl273 in the caches Core Image had no renderer left in them without Metal, and Maps ended.
        say("== OpenCL's CPU engine for Mac Catalyst programs");
        let engine = "/System/iOSSupport/System/Library/Frameworks/OpenCL.framework/Libraries/libxldcpuengine.dylib";
        self.t.mkdir_p("/System/iOSSupport/System/Library/Frameworks/OpenCL.framework/Libraries")?;
        self.t.write_bytes(engine, CLCAT, 0o755, 0, Some(0))?;
        say(&format!("installed {}", rel(engine)));

        say("== inst.sh: no Bluetooth controller in QEMU (bluetoothd hangs the session)");
        self.off(&format!("{ld}/com.apple.bluetoothd.plist"))?;
        // With nobody behind its name, ContextStoreAgent and sharingd look it up thousands of times a second, for good.
        // In /System, so that the name is there before WindowServer first asks.
        say("== a stub that answers \"nothing here\" in bluetoothd's place");
        for (p, b, mode) in [
            ("/usr/local/sbin/anathema-btstub".to_string(), BTSTUB, 0o755),
            (format!("{ld}/com.anathema.btstub.plist"), BTSTUB_PLIST.replace("\r\n", "\n").as_bytes(), 0o644),
        ] {
            self.t.write_bytes(&p, b, mode, 0, Some(0))?;
            say(&format!("installed {}", rel(&p)));
        }

        say("== fix273b: system users and groups from the helper's dslocal");
        if let Some(s) = self.dslocal.clone() {
            // Unreadable source entries are hard errors: a silent skip would leave the target without system users.
            let ctx = |p: &Path| format!("--dslocal-src: cannot read {}", p.display());
            let mut dirs: Vec<String> = Vec::new();
            for e in fs::read_dir(&s).with_context(|| ctx(&s))? {
                dirs.push(e.with_context(|| ctx(&s))?.file_name().to_string_lossy().into_owned());
            }
            dirs.sort();
            let mut total = 0;
            for d in dirs {
                if !fs::metadata(s.join(&d)).with_context(|| ctx(&s.join(&d)))?.is_dir() {
                    continue;
                }
                let nd = join(&n, &d);
                self.t.mkdir_p(&nd)?;
                let mut files: Vec<String> = Vec::new();
                for e in fs::read_dir(s.join(&d)).with_context(|| ctx(&s.join(&d)))? {
                    files.push(e.with_context(|| ctx(&s.join(&d)))?.file_name().to_string_lossy().into_owned());
                }
                files.sort();
                let mut count = 0;
                for b in files {
                    let f = s.join(&d).join(&b);
                    if b.starts_with('.') || !b.ends_with(".plist") || !fs::metadata(&f).with_context(|| ctx(&f))?.is_file() {
                        continue;
                    }
                    let dst = join(&nd, &b);
                    if self.t.is_file(&dst) {
                        total += 1; // already there (a re-run): the source was readable
                        continue;
                    }
                    if d == "users" {
                        let uid = fs::read(&f)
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
                    let mode = src_mode(&f);
                    self.t.place(&dst, mode, 0, Some(0), Content::Copy(f.clone()))?;
                    count += 1;
                }
                total += count;
                say(&format!("dslocal {d}: +{count}"));
            }
            if total == 0 {
                bail!("--dslocal-src {}: no records copied (wrong directory? it should hold users/ and groups/)", s.display());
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
        let fresh = match &self.fixed.uuid {
            Some(u) => u.clone(),
            None => uuid_v4()?,
        };
        if self.t.is_file(&p) {
            self.edit(&p, |d| {
                for (k, vals) in dscl_user_record(&u, &real, &fresh) {
                    if k == "generateduid" && d.get(k).is_some() {
                        continue;
                    }
                    d.insert(k.to_string(), Value::Array(vals.into_iter().map(Value::String).collect()));
                }
                true
            })?;
        } else {
            let mut d = Dictionary::new();
            for (k, vals) in dscl_user_record(&u, &real, &fresh) {
                d.insert(k.to_string(), Value::Array(vals.into_iter().map(Value::String).collect()));
            }
            let bytes = pl::dump(&Value::Dictionary(d), true)?;
            self.t.write_bytes(&p, &bytes, 0o644, 0, None)?;
        }
        // opendirectoryd stamps a new record with accountPolicyData {creationTime}; keep an existing one
        let mut pol = Dictionary::new();
        let now = self.fixed.now.unwrap_or_else(|| std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0));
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

        say("== fix5/fix68: daemons that crash in QEMU (the crash reporters stay on)");
        for j in [
            "com.apple.AirPlayXPCHelper",
            "com.apple.analyticsd",
            "com.apple.audioanalyticsd",
            "com.apple.ecosystemanalyticsd",
            "com.apple.security.cryptexd",
            "com.apple.watchdogd",
            "com.apple.wifianalyticsd",
        ] {
            self.off(&format!("{ld}/{j}.plist"))?;
        }

        // both end when they don't find its driver, and launchd started them again every 30 and 10 seconds for good
        say("== no EndpointSecurity kext: endpointsecurityd and xprotectd only fail to start");
        for j in ["com.apple.endpointsecurity.endpointsecurityd", "com.apple.security.xprotectd"] {
            self.off(&format!("{ld}/{j}.plist"))?;
        }

        let h = "/System/Library/Audio/Plug-Ins/HAL/MacAudio.driver";
        if self.t.is_dir(h) {
            say("== MacAudio.driver aside (coreaudiod dies with it)");
            self.t.mv(h, &format!("{h}.disabled-by-anathema"))?;
        }
        say("== boot-time fixes (anathema-bootfix)");
        // a Windows checkout may hold both files with CRLF line ends, and /bin/sh would not run that
        let np = "/usr/local/sbin/anathema-bootfix";
        self.t.write_bytes(np, BOOTFIX_SH.replace("\r\n", "\n").as_bytes(), 0o755, 0, Some(0))?;
        say(&format!("installed {}", rel(np)));
        let np = "/usr/local/sbin/anathema-datavol";
        self.t.write_bytes(np, DATAVOL_SH.replace("\r\n", "\n").as_bytes(), 0o755, 0, Some(0))?;
        say(&format!("installed {}", rel(np)));
        let np = "/Library/LaunchDaemons/com.anathema.bootfix.plist";
        self.t.write_bytes(np, BOOTFIX_PLIST.replace("\r\n", "\n").as_bytes(), 0o644, 0, Some(0))?;
        say(&format!("installed {}", rel(np)));

        say("== no SMC: PerfPowerServices spins");
        self.off(&format!("{ld}/com.apple.PerfPowerServices.plist"))?;
        say("== no Apple silicon hardware: its daemons");
        for j in ["centaurid", "corerepaird", "iomfb_bics_daemon", "iomfb_fdr_loader", "appleh13camerad", "peakpowermanagerd"] {
            self.off(&format!("{ld}/com.apple.{j}.plist"))?;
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
        let shd = pl::b64_decode(&fs::read_to_string(pay.join("creds/shd.b64")).context("reading creds/shd.b64")?)?;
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

        // a --gpu payload (gpu/iop): IOPresentment stays on, for the display pipe
        if self.pay.join("gpu/iop").is_file() {
            say("== fix39 left out (--gpu: IOPresentment stays on)");
        } else {
            say("== fix39: CoreDisplay IOPresentment off");
            let cd = "/Library/Preferences/com.apple.CoreDisplay";
            self.defaults(cd, "useIOP", Value::Boolean(false))?;
            self.defaults(cd, "useIOP_onIG", Value::Boolean(false))?;
            self.t.chmod(&format!("{cd}.plist"), 0o644);
            self.t.chown(&format!("{cd}.plist"), 0, 0);
        }

        // At the login window nobody's session is open, so there is nothing to lock, and its saver is Apple's video, which
        // keeps two cores busy without a GPU. In a session the saver stays on, it is the only idle lock.
        say("== no screen saver at the login window");
        let ss = "/Library/Preferences/com.apple.screensaver";
        self.defaults(ss, "loginWindowIdleTime", Value::Integer(0.into()))?;
        self.t.chmod(&format!("{ss}.plist"), 0o644);
        self.t.chown(&format!("{ss}.plist"), 0, 0);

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
                // the software renderer crashes in prepare_layers_roi without it (#314)
                env.insert("CA_DISABLE_OCCLUSION_CULLING".to_string(), Value::String("1".to_string()));
                // screen sharing ended the session without a graphics driver. In every image: whether a card draws is decided at
                // each start, and with Metal dragging windows is faster with it
                env.insert("CA_DISABLE_WINDOW_FLATTENING".to_string(), Value::String("1".to_string()));
                d.insert("EnvironmentVariables".to_string(), Value::Dictionary(env));
                true
            })?;
        } else {
            say("fix65: com.apple.WindowServer.plist is missing, skipped");
        }

        say("== fix67: Installer Progress off");
        self.off(&format!("{ld}/com.apple.InstallerProgress.plist"))?;

        // installed systems stop at the login window; autologin is only for test VMs (--test-autologin)
        if pay.join("creds/kcpassword").is_file() {
            say("== fix89: autologin (test VM)");
            self.defaults(ll, "autoLoginUser", Value::String(u.clone()))?;
            self.defaults(ll, "autoLoginUserScreenLocked", Value::Boolean(false))?;
            self.inst(&pay.join("creds/kcpassword"), "/private/etc/kcpassword", 0o600, 0, 0)?;
        } else {
            // nothing logs the user in: no stale value or kcpassword (an earlier apply, a donor) survives either
            say("== autologin off: the boot stops at the login window");
            let llp = format!("{ll}.plist");
            if self.t.is_file(&llp) {
                for k in ["autoLoginUser", "autoLoginUserScreenLocked"] {
                    if self.edit(&llp, |d| pl::remove_key(d, k))? {
                        say(&format!("removed a stale {k}"));
                    }
                }
            }
            if self.t.rm_file("/private/etc/kcpassword") {
                say("removed a stale private/etc/kcpassword");
            }
        }

        // The login window and every new session read this file until the user picks a layout. Without it macOS starts
        // with U.S., and a password typed on another layout can't be typed again.
        if let Some((source, name, number)) = mac_layout(&self.keyboard) {
            say(&format!("== keyboard layout: {name}"));
            let hi = "/Library/Preferences/com.apple.HIToolbox";
            let mut layout = Dictionary::new();
            layout.insert("InputSourceKind".to_string(), Value::String("Keyboard Layout".to_string()));
            layout.insert("KeyboardLayout ID".to_string(), Value::Integer(number.into()));
            layout.insert("KeyboardLayout Name".to_string(), Value::String(name.to_string()));
            let list = Value::Array(vec![Value::Dictionary(layout)]);
            self.defaults(hi, "AppleCurrentKeyboardLayoutInputSourceID", Value::String(format!("com.apple.keylayout.{source}")))?;
            self.defaults(hi, "AppleEnabledInputSources", list.clone())?;
            self.defaults(hi, "AppleSelectedInputSources", list)?;
            self.t.chmod(&format!("{hi}.plist"), 0o644);
            self.t.chown(&format!("{hi}.plist"), 0, 0);
        }

        // Setup Assistant never asks, so without this macOS has the installer image's zone and U.S. formats
        if let Some(zone) = self.region.zone.clone() {
            say(&format!("== time zone: {zone}"));
            self.t.symlink("/private/etc/localtime", &format!("/var/db/timezone/zoneinfo/{zone}"))?;
        }
        if let Some((language, country)) = self.region.locale.clone() {
            say(&format!("== language and region: {}", region::locale(&language, &country)));
            let gp = "/Library/Preferences/.GlobalPreferences";
            for (key, value) in region::preferences(&language, &country) {
                self.defaults(gp, key, value)?;
            }
            self.t.chmod(&format!("{gp}.plist"), 0o644);
            self.t.chown(&format!("{gp}.plist"), 0, 0);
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
            self.copy_tree(&pay.join("aot/MenuBarAgent.app"), &m)?;
            self.t.chown_r(&m, 0, 0);
            say("added MenuBarAgent.app");
        }
        let list = fs::read_to_string(pay.join("aot/list.tsv")).context("reading aot/list.tsv")?;
        for line in list.split('\n') {
            let line = line.trim_end_matches('\r');
            if line.trim().is_empty() {
                continue;
            }
            let Some((r, file)) = line.split_once('\t') else {
                eprintln!("warning: list.tsv line without a tab: {line:?}");
                continue;
            };
            self.inst(&pay.join("aot").join(file.trim()), &format!("/{}", r.trim().trim_start_matches('/')), 0o755, 0, 0)?;
        }

        say("== icons for new containers after everybody else's");
        let done = iconqueue::install(&mut self.t)?;
        say(&done);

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
        let idx = fs::read(pay.join("Index.plist")).context("reading Index.plist")?;
        self.t.write_bytes(&format!("{s}/Index.plist"), &idx, 0o644, 0, None)?;
        // macOS copies this folder into every new home: without it a later account gets the moving wallpaper, which
        // needs a GPU and stays white here
        let s = "/Library/User Template/Non_localized/Library/Application Support/com.apple.wallpaper/Store";
        self.t.mkdir_p(s)?;
        self.t.write_bytes(&format!("{s}/Index.plist"), &idx, 0o644, 0, Some(0))?;

        say("== fix273t: the home belongs to the user; container roots exist");
        // the folders macOS copies from its user template into a new home. The login makes Desktop, Documents and Downloads
        // itself, but not the others, and without Pictures Photos has no place for its library ("cannot find the System
        // Photo Library"). Their modes are what keeps the other accounts out.
        for f in home::HOME_FOLDERS {
            let dp = format!("{uh}/{}", f.path);
            self.t.mkdir_p(&dp)?;
            if f.localized {
                self.t.write_bytes(&format!("{dp}/.localized"), b"", 0o644, 0, Some(0))?;
            }
            self.t.chmod(&dp, f.mode);
        }
        self.t.chown_r(&uh, 501, 20);
        self.t.chmod(&uh, home::HOME_MODE);

        say("== no Apple software updates");
        let su = "/Library/Preferences/com.apple.SoftwareUpdate";
        for k in ["AutomaticCheckEnabled", "AutomaticDownload", "AutomaticallyInstallMacOSUpdates", "CriticalUpdateInstall", "ConfigDataInstall"] {
            self.defaults(su, k, Value::Boolean(false))?;
        }
        self.defaults(su, "CatalogURL", Value::String("http://127.0.0.1:9/m27-updates-disabled".to_string()))?;
        self.defaults("/Library/Preferences/com.apple.commerce", "AutoUpdate", Value::Boolean(false))?;
        // the page says where updates come from. SECURITY: this breaks the appex's resource seal for this one file
        let p = format!("/{SOFTWARE_UPDATE_STRINGS}");
        if self.t.is_file(&p) {
            if let Some(out) = software_update_strings(&self.t.read(&p)?).context("Software Update's strings")? {
                self.t.rewrite(&p, &out)?;
                say("Software Update page: says that updates come with Anathema");
            }
        }
        self.t.chmod(&format!("{su}.plist"), 0o644);
        self.t.chmod("/Library/Preferences/com.apple.commerce.plist", 0o644);
        let dp = "/private/var/db/com.apple.xpc.launchd/disabled.plist";
        self.t.mkdir_p(&dirname(dp))?;
        for j in ["com.apple.softwareupdated", "com.apple.mobile.softwareupdated", "com.apple.softwareupdate_firstrun_tasks", "com.apple.modelmanagerd"] {
            self.defaults(dp.trim_end_matches(".plist"), j, Value::Boolean(true))?;
        }
        self.t.chown(dp, 0, 0);
        self.t.chmod(dp, 0o644);
        // With nobody behind its name, Safari and System Settings ask about 10 times a second how far the scan is, and
        // log every try. The stub can't start an update: see its source.
        for (p, b, mode) in [
            ("/usr/local/sbin/anathema-sustub".to_string(), SUSTUB, 0o755),
            (format!("{ld}/com.anathema.sustub.plist"), SUSTUB_PLIST.replace("\r\n", "\n").as_bytes(), 0o644),
        ] {
            self.t.write_bytes(&p, b, mode, 0, Some(0))?;
            say(&format!("installed {}", rel(&p)));
        }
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

        let ff = "/Library/Preferences/FeatureFlags/Domain";
        self.t.mkdir_p(ff)?;
        // 27.3 turns enable_skybridge on, so WindowServer calls FUSBBeginTrackingProcess on its main thread for every
        // new client, blocking on a synchronous runningboardd lookup (up to 6.8 s stalls on real hardware).
        say("== fix273sb: SkyBridge off (FuseBoard/enable_skybridge)");
        self.t.write_bytes(&format!("{ff}/FuseBoard.plist"), FUSEBOARD, 0o644, 0, Some(0))?;
        say(&format!("installed {}/FuseBoard.plist", rel(ff)));
        // the x86_64 hybridsearchd stops at every indexing request ("Not supported on non-Apple silicon device"); its
        // launchd job is off when these three features are: see guest/apply.sh
        say("== hybridsearchd off (GenerativeLearningPlatform)");
        self.t.write_bytes(&format!("{ff}/GenerativeLearningPlatform.plist"), HYBRIDSEARCH, 0o644, 0, Some(0))?;
        say(&format!("installed {}/GenerativeLearningPlatform.plist", rel(ff)));

        say("== fix273ksa: Keyboard Setup Assistant can't start");
        let ksa = format!("{cs}/KeyboardSetupAssistant.app");
        if self.t.is_dir(&ksa) {
            self.t.mv(&ksa, &format!("{ksa}.disabled-by-anathema"))?;
        }
        say(&format!("KeyboardSetupAssistant: {}", self.t.list(&cs).into_iter().filter(|x| x.starts_with("KeyboardSetupAssistant.app")).collect::<Vec<_>>().join(" ")));

        // off for every account, not only uid 501: see guest/apply.sh
        say("== fix273dd: user services that can't work here, off for every account");
        for j in [
            "com.apple.identityservicesd",
            "com.apple.imagent",
            "com.apple.findmy.findmylocateagent",
            "com.apple.SoftwareUpdateNotificationManager",
            "com.apple.AirPlayUIAgent",
            "com.apple.sirittsd",
            "com.apple.mobilerepaird",
        ] {
            self.off(&format!("{la}/{j}.plist"))?;
        }
        // both call into it, and only the arm64e cache has it: step 40 of the pipeline translates it, the core doesn't
        if !list.contains("/SPMirrorEntities\t") {
            say("== Find My's searchpartyd and searchpartyuseragent off: this build has no SPMirrorEntities");
            self.off(&format!("{ld}/com.apple.icloud.searchpartyd.plist"))?;
            self.off(&format!("{la}/com.apple.icloud.searchpartyuseragent.plist"))?;
        }

        // Control Center (clock, icons) waits for it through calaccessd and communicationtrustd, and it waits for dasd for
        // good. Why this one and not dasd or ospredictiond: see guest/apply.sh.
        say("== CMFSyncAgent off: Control Center waits for it");
        self.off(&format!("{la}/com.apple.cmfsyncagent.plist"))?;

        // dasd asks ospredictiond once and waits without a limit; Apple's Sandbox refuses it that lookup, ours doesn't.
        // cloudd waits for dasd, and every iCloud question for cloudd. The 0 is what dasd stores itself: see guest/apply.sh.
        say("== dasd: no question to ospredictiond");
        let das = "/private/var/root/Library/Preferences/com.apple.duetactivityscheduler";
        self.t.mkdir_p(&dirname(das))?;
        self.defaults(das, "pluggedInPredictionInterval", Value::Real(0.0))?;
        self.t.chown(&format!("{das}.plist"), 0, 0);
        self.t.chmod(&format!("{das}.plist"), 0o600);

        // A PC's Linux or Windows disks raise "The disk you attached was not readable" at every login, and the alert
        // takes SkyLight's secure cursor assertion (fix273cs). Only that alert goes: eject and repair notices stay.
        say("== fix273du: no 'disk not readable' alert");
        let da = "/Library/Preferences/SystemConfiguration/com.apple.DiskArbitration.diskarbitrationd";
        self.defaults(da, "DADisableUnreadableNotification", Value::Boolean(true))?;
        self.t.chown(&format!("{da}.plist"), 0, 0);
        self.t.chmod(&format!("{da}.plist"), 0o644);

        let app = pay.join("installer/M27Installer.app");
        if app.is_dir() {
            say("== on-stick disk installer");
            let m = "/usr/local/m27";
            self.t.mkdir_p(m)?;
            let mut files = Vec::new();
            files_under(&app, "", &mut files)?;
            for r in files {
                // not the source's mode: a Windows host has none
                let mode = if r.starts_with("Contents/MacOS/") { 0o755 } else { 0o644 };
                self.t.place(&format!("{m}/M27Installer.app/{r}"), mode, 0, Some(0), Content::Copy(app.join(&r)))?;
            }
            for (name, text) in [("install-to-disk.sh", INSTALL_SH), ("m27-installer-agent.sh", AGENT_SH)] {
                self.t.write_bytes(&format!("{m}/{name}"), text.replace("\r\n", "\n").as_bytes(), 0o755, 0, Some(0))?;
            }
            self.t.write_bytes("/Library/LaunchDaemons/m27.installer.plist", AGENT_PLIST.replace("\r\n", "\n").as_bytes(), 0o644, 0, Some(0))?;
            self.t.write_bytes(&format!("{m}/installer-mode"), b"", 0o644, 0, Some(0))?;
            self.t.chown_r(m, 0, 0);
            self.t.chmod(m, 0o755);
            // the blank target disk must not raise "not readable" behind the installer; install-to-disk.sh
            // takes this key out of the installed copy
            let du = "/private/var/db/com.apple.xpc.launchd/disabled.501.plist";
            self.defaults(du.trim_end_matches(".plist"), "com.apple.DiskArbitrationAgent", Value::Boolean(true))?;
            self.t.chown(du, 0, 0);
            self.t.chmod(du, 0o644);
            say(&format!("installed {}/M27Installer.app and its agent", rel(m)));
        }

        let app = pay.join("companion/Anathema.app");
        if app.is_dir() {
            say("== companion app");
            self.companion(&app)?;
        }
        // after the companion app: it is only pinned when it is there
        self.dock_pin()?;

        // --test-vm (test machines only): the boot marker and nocry-adbd, an UNAUTHENTICATED root shell on the VirtIO
        // console and a TCP port, as the engine's m27-vm does
        let vm = pay.join("vm");
        if vm.join("nocry-adbd").is_file() {
            say("== test vm: boot marker, nocry-adbd (unauthenticated root shell)");
            self.t.mkdir_p("/usr/local/sbin")?;
            self.inst(&vm.join("nocry-adbd"), "/usr/local/sbin/nocry-adbd", 0o755, 0, 0)?;
            for p in ["com.anathema.bootmark.plist", "com.anathema.nocry-adbd.plist"] {
                self.inst(&vm.join(p), &format!("/Library/LaunchDaemons/{p}"), 0o644, 0, 0)?;
            }
        }

        // the Metal layer: the Vulkan package (Venus, lavapipe, the Khronos loader and its manifests in
        // /usr/local/share/vulkan, where the loader looks) and the Metal bundle, root-owned
        let gpu = pay.join("gpu");
        if gpu.join("vulkan.tar").is_file() {
            say("== metal: the Vulkan package and the Metal layer (AnathemaMetal.bundle)");
            let n = self.untar_root(&gpu.join("vulkan.tar"))?;
            say(&format!("metal: {n} entries of the Vulkan package"));
            let b = gpu.join("AnathemaMetal.bundle");
            let dir = "/System/Library/Extensions/AnathemaMetal.bundle";
            let mut files = Vec::new();
            files_under(&b, "", &mut files)?;
            for r in files {
                let exec = r.starts_with("Contents/MacOS/") || r.ends_with(".dylib");
                self.t.place(&format!("{dir}/{r}"), if exec { 0o755 } else { 0o644 }, 0, Some(0), Content::Copy(b.join(&r)))?;
            }
            self.t.chown_r(dir, 0, 0);
        }

        // firmware the person fetched under its maker's licence (anathema-core firmware): the drivers read it from there
        for n in 0.. {
            let fw = pay.join("firmware").join(n.to_string());
            if !fw.join("dir").is_file() {
                break;
            }
            let dir = std::fs::read_to_string(fw.join("dir"))?;
            let mut files = Vec::new();
            files_under(&fw.join("files"), "", &mut files)?;
            say(&format!("== firmware: {} files to {dir}", files.len()));
            self.t.mkdir_p(&dir)?;
            for r in files {
                self.t.place(&format!("{dir}/{r}"), 0o644, 0, Some(0), Content::Copy(fw.join("files").join(&r)))?;
            }
            self.t.chown_r(&dir, 0, 0);
        }

        say("apply done");
        Ok(())
    }

    /// A tar (ustar, GNU long names) unpacked at /: files and directories root:wheel with the archive's modes,
    /// symbolic links as they are. The number of entries.
    fn untar_root(&mut self, tar: &Path) -> Result<usize> {
        let d = fs::read(tar).with_context(|| format!("reading {}", tar.display()))?;
        let oct = |b: &[u8]| -> Result<u64> {
            let s = std::str::from_utf8(b)?.trim_matches(|c: char| c == '\0' || c == ' ');
            Ok(if s.is_empty() { 0 } else { u64::from_str_radix(s, 8)? })
        };
        let cstr = |b: &[u8]| String::from_utf8_lossy(&b[..b.iter().position(|&c| c == 0).unwrap_or(b.len())]).into_owned();
        let (mut at, mut n, mut long) = (0usize, 0usize, None::<String>);
        while at + 512 <= d.len() && d[at..at + 512].iter().any(|&c| c != 0) {
            let h = &d[at..at + 512];
            let size = oct(&h[124..136])? as usize;
            let body = d.get(at + 512..at + 512 + size).context("tar entry runs past the end")?;
            at += 512 + size.div_ceil(512) * 512;
            let name = match long.take() {
                Some(l) => l,
                None if &h[257..262] == b"ustar" && h[345] != 0 => format!("{}/{}", cstr(&h[345..500]), cstr(&h[..100])),
                None => cstr(&h[..100]),
            };
            let p = format!("/{}", name.trim_start_matches("./").trim_end_matches('/'));
            let mode = (oct(&h[100..108])? & 0o7777) as u32;
            match h[156] {
                b'L' => long = Some(cstr(body)),
                // a folder the system already has (/Library, /usr) keeps its own owner and mode
                b'5' if p != "/" && !self.t.is_dir(&p) => {
                    self.t.mkdir_p(&p)?;
                    self.t.chmod(&p, mode);
                    self.t.chown(&p, 0, 0);
                }
                b'5' => {}
                b'2' => self.t.symlink(&p, &cstr(&h[157..257]))?,
                b'0' | 0 => {
                    self.t.place(&p, mode, 0, Some(0), Content::Bytes(body.to_vec()))?;
                }
                t => bail!("{}: tar entry type {:?} is not unpacked here", tar.display(), t as char),
            }
            if h[156] != b'L' {
                n += 1;
            }
        }
        Ok(n)
    }

    /// The bundle (its translated programs are already in from the aot list), install.json, the updater's folders
    /// and its launch daemon.
    fn companion(&mut self, app: &Path) -> Result<()> {
        let dir = "/Applications/Anathema.app";
        let mut files = Vec::new();
        files_under(app, "", &mut files)?;
        for r in files {
            self.t.place(&format!("{dir}/{r}"), 0o644, 0, Some(0), Content::Copy(app.join(&r)))?;
        }
        // folders made under /Applications take its group
        self.t.chown_r(dir, 0, 0);

        let build = fs::read_to_string(self.pay.join("companion/build")).context("reading companion/build")?;
        let now = match self.fixed.now {
            Some(t) => t as i64,
            None => std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?.as_secs() as i64,
        };
        let loader = LOADER_MANIFEST.lines().find_map(|l| l.strip_prefix("version = \"")?.split('"').next()).context("the loader's version")?;
        let kernel = self
            .read_dict("/System/Library/CoreServices/SystemVersion.plist")
            .ok()
            .and_then(|v| {
                let d = v.as_dictionary()?;
                let get = |k: &str| d.get(k).and_then(Value::as_string);
                Some(format!("{} ({})", get("ProductVersion")?, get("ProductBuildVersion")?))
            })
            .unwrap_or_else(|| "27.3".to_string());
        let info = format!(
            r#"{{
  "format": 1,
  "system": "{SYSTEM_VERSION}",
  "build": "{}",
  "built": "{}",
  "components": {{
    "loader": "{loader}",
    "kexts": "{SYSTEM_VERSION}",
    "kernel": "{kernel}"
  }},
  "previous": null,
  "updated": null
}}
"#,
            build.trim(),
            utc_date(now),
        );

        // Applications is root:admin 0775 on a Mac; admins drop update requests into the spool
        for (d, gid, mode) in [
            ("/Applications", 80, 0o775),
            ("/Library", 0, 0o755),
            ("/Library/LaunchDaemons", 0, 0o755),
            ("/Library/Anathema", 0, 0o755),
            ("/Library/Anathema/Updates", 0, 0o755),
            ("/Library/Anathema/Updates/requests", 80, 0o1770),
            ("/Library/Logs", 0, 0o755),
            ("/Library/Logs/Anathema", 0, 0o755),
        ] {
            self.t.mkdir_p(d)?;
            self.t.chown(d, 0, gid);
            self.t.chmod(d, mode);
        }
        // launchd runs the helper from a root-only folder: any admin process can swap an app under /Applications
        let helper = format!("{dir}/Contents/MacOS/anathema-update-helper");
        let key = self.t.resolve(&helper, false);
        if self.t.key_exists(&key) {
            let bytes = self.t.read(&helper)?;
            self.t.write_bytes("/Library/Anathema/anathema-update-helper", &bytes, 0o755, 0, Some(0))?;
        }
        let driver = format!("{dir}/Contents/MacOS/anathema-driver");
        let key = self.t.resolve(&driver, false);
        if self.t.key_exists(&key) {
            let bytes = self.t.read(&driver)?;
            self.t.write_bytes("/Library/Anathema/anathema-driver", &bytes, 0o755, 0, Some(0))?;
            self.t.write_bytes("/Library/LaunchDaemons/net.summyt.anathema.driver.plist", DRIVER_PLIST.replace("\r\n", "\n").as_bytes(), 0o644, 0, Some(0))?;
            for d in ["/usr/local", "/usr/local/bin"] {
                self.t.mkdir_p(d)?;
                self.t.chown(d, 0, 0);
                self.t.chmod(d, 0o755);
            }
            self.t.symlink("/usr/local/bin/anathema-driver", "/Library/Anathema/anathema-driver")?;
        }
        // what the kernel collection was linked from: with it the driver manager can link it again with one more driver
        let parts = self.pay.join("drivers");
        if parts.is_dir() {
            for d in ["/Library/Anathema/Drivers", "/Library/Anathema/Drivers/parts"] {
                self.t.mkdir_p(d)?;
                self.t.chown(d, 0, 0);
                self.t.chmod(d, 0o755);
            }
            for f in ["parts.tgz", "parts.json"] {
                self.t.place(&format!("/Library/Anathema/Drivers/parts/{f}"), 0o644, 0, Some(0), Content::Copy(parts.join(f)))?;
            }
        }
        self.t.write_bytes("/Library/Anathema/install.json", info.as_bytes(), 0o644, 0, Some(0))?;
        self.t.write_bytes("/Library/LaunchDaemons/net.summyt.anathema.updater.plist", UPDATER_PLIST.replace("\r\n", "\n").as_bytes(), 0o644, 0, Some(0))?;
        say("installed Applications/Anathema.app, install.json and the updater daemon");
        Ok(())
    }

    /// A new account's Dock comes from Dock.app's default.plist: Anathema.app goes first there, right after Finder.
    /// Accounts that have a Dock keep it. Breaks the resource seal of Dock.app. See guest/apply.sh.
    fn dock_pin(&mut self) -> Result<()> {
        const APP: &str = "/Applications/Anathema.app";
        if !self.t.is_dir(APP) {
            return Ok(());
        }
        say("== Anathema.app in the Dock of new accounts");
        let p = format!("{}/Dock.app/Contents/Resources/default.plist", self.cs);
        if !self.t.is_file(&p) {
            say("no Dock default.plist: the Dock stays as it is");
            return Ok(());
        }
        let Ok((mut v, bin)) = pl::load(&self.t.read(&p)?) else {
            say("the Dock default.plist is not a plist: the Dock stays as it is");
            return Ok(());
        };
        let Some(apps) = v.as_dictionary_mut().and_then(|d| d.get_mut("persistent-apps")).and_then(Value::as_array_mut) else {
            say("the Dock default.plist has no persistent-apps list: the Dock stays as it is");
            return Ok(());
        };
        let path = |e: &Value| e.as_dictionary()?.get("tile-data")?.as_dictionary()?.get("file-data")?.as_dictionary()?.get("_CFURLString")?.as_string().map(str::to_string);
        if apps.iter().any(|e| path(e).as_deref() == Some(APP)) {
            return Ok(());
        }
        let mut file = Dictionary::new();
        file.insert("_CFURLString".into(), Value::String(APP.into()));
        file.insert("_CFURLStringType".into(), Value::Integer(0.into()));
        let mut tile = Dictionary::new();
        tile.insert("file-data".into(), Value::Dictionary(file));
        let mut entry = Dictionary::new();
        entry.insert("tile-data".into(), Value::Dictionary(tile));
        apps.insert(0, Value::Dictionary(entry));
        let out = pl::dump(&v, bin)?;
        self.t.rewrite(&p, &out)?;
        say("pinned Anathema.app");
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
        let is_dir = self.t.key_is_dir(&key);
        if is_dir && depth < 4 {
            for n in self.t.list(&key) {
                self.find_bt(&join(&key, &n), depth + 1, out);
            }
        }
    }
}

#[cfg(test)]
mod embedded_tests {
    // these go into the volume byte for byte; a CRLF checkout on Windows changed the image (see .gitattributes)
    #[test]
    fn utc_dates() {
        for (t, d) in [(0, "1970-01-01"), (951_782_400, "2000-02-29"), (1_796_594_400, "2026-12-06"), (1_798_761_599, "2026-12-31")] {
            assert_eq!(super::utc_date(t), d);
        }
    }

    #[test]
    fn embedded_files_have_unix_line_endings() {
        for b in [super::NECP, super::NETDETECT, super::FUSEBOARD, super::HYBRIDSEARCH] {
            assert!(!b.contains(&b'\r'));
        }
    }
}

#[cfg(test)]
mod software_update_text {
    use super::*;

    #[test]
    fn every_language_gets_the_two_lines_and_nothing_else_changes() {
        let table = |title: &str, retry: &str| {
            let mut d = Dictionary::new();
            d.insert("Unable to check for updates".into(), Value::String(title.into()));
            d.insert("%@ [Retry…](https://support.apple.com/HT206996)".into(), Value::String(retry.into()));
            d.insert("Update Now".into(), Value::String(format!("{title} other")));
            Value::Dictionary(d)
        };
        let mut all = Dictionary::new();
        all.insert("LocProvenance".into(), Value::Dictionary(Dictionary::new()));
        all.insert("en".into(), table("Unable to check for updates", "%@ [Retry…](x)"));
        all.insert("de".into(), table("Suche nicht möglich", "%@ [Wiederholen…](x)"));
        let mut bytes = Vec::new();
        Value::Dictionary(all).to_writer_binary(&mut bytes).unwrap();
        let out = software_update_strings(&bytes).unwrap().unwrap();
        assert!(out.starts_with(b"bplist00"));
        let v = Value::from_reader(std::io::Cursor::new(&out)).unwrap();
        for (lang, other) in [("en", "Unable to check for updates other"), ("de", "Suche nicht möglich other")] {
            let s = v.as_dictionary().unwrap()[lang].as_dictionary().unwrap();
            assert_eq!(s["Unable to check for updates"].as_string(), Some("macOS updates come with Anathema."));
            assert_eq!(s["%@ [Retry…](https://support.apple.com/HT206996)"].as_string(), Some("Open the Anathema app to check for updates."));
            assert_eq!(s["Update Now"].as_string(), Some(other));
        }
        assert_eq!(software_update_strings(&out).unwrap(), None, "a second run changes nothing");
    }
}
