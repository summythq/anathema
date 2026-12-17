//! Installer self-update (apps/shared/CONTRACT.md, "Installer updates"). The rules are the macOS app's: GitHub releases
//! tagged `installer-vX.Y.Z`, a 6 hour cache, silent failures, a signed SHA256SUMS and a sha256 check against it. On Linux the new
//! program replaces the running one in place (an AppImage replaces the AppImage); anything that cannot be done here
//! ends in "open the release page".

use base64::{engine::general_purpose::STANDARD, Engine};
use ed25519_dalek::{Signature, VerifyingKey};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

pub const RELEASES_URL: &str = "https://api.github.com/repos/summythq/anathema/releases?per_page=100";
pub const PLATFORM: &str = "linux";
pub const MANIFEST_NAME: &str = "installer-manifest.json";
pub const SUMS_NAME: &str = "SHA256SUMS";
pub const SIG_NAME: &str = "SHA256SUMS.sig";
/// The project's Ed25519 public key, raw 32 bytes in base64: the one system updates are signed with.
pub const PROJECT_KEY: &str = "bo++Osqea+ROdaIokT0764V8K63te7v+SF35kVCUTZw=";
pub const TTL_SECS: u64 = 6 * 3600;
pub const TIMEOUT_SECS: u32 = 5;
pub const UNKNOWN: &str = "unknown";

/// major.minor.patch, nothing else.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub struct SemVer(pub u64, pub u64, pub u64);

impl SemVer {
    pub fn parse(s: &str) -> Option<SemVer> {
        let p: Vec<&str> = s.split('.').collect();
        if p.len() != 3 || p.iter().any(|x| x.is_empty() || !x.bytes().all(|b| b.is_ascii_digit())) {
            return None;
        }
        Some(SemVer(p[0].parse().ok()?, p[1].parse().ok()?, p[2].parse().ok()?))
    }

    pub fn from_tag(tag: &str) -> Option<SemVer> {
        SemVer::parse(tag.strip_prefix("installer-v")?)
    }

    pub fn text(&self) -> String {
        format!("{}.{}.{}", self.0, self.1, self.2)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Asset {
    pub name: String,
    pub url: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Release {
    pub tag: String,
    pub draft: bool,
    pub prerelease: bool,
    pub page: String,
    pub assets: Vec<Asset>,
}

impl Release {
    pub fn from_json(v: &Value) -> Option<Release> {
        let s = |k: &str| v.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string();
        let b = |k: &str| v.get(k).and_then(|x| x.as_bool()).unwrap_or(false);
        let tag = v.get("tag_name")?.as_str()?.to_string();
        let assets = v.get("assets").and_then(|a| a.as_array()).map(|a| a.iter().filter_map(|x| Some(Asset { name: x.get("name")?.as_str()?.into(), url: x.get("browser_download_url")?.as_str()?.into() })).collect()).unwrap_or_default();
        Some(Release { tag, draft: b("draft"), prerelease: b("prerelease"), page: s("html_url"), assets })
    }

    pub fn asset(&self, name: &str) -> Option<&Asset> {
        self.assets.iter().find(|a| a.name == name)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Manifest {
    pub installer: String,
    pub core: String,
    pub assets: String,
    pub notes: Option<String>,
}

impl Manifest {
    pub fn from_json(b: &[u8]) -> Option<Manifest> {
        let v: Value = serde_json::from_slice(b).ok()?;
        let s = |k: &str| v.get(k)?.as_str().map(String::from);
        Some(Manifest { installer: s("installer")?, core: s("core")?, assets: s("assets")?, notes: s("notes") })
    }
}

/// What this program was built with: set at build time, "unknown" when not known.
#[derive(Clone, Debug, PartialEq)]
pub struct BundleInfo {
    pub installer: String,
    pub core: String,
    pub assets: String,
}

impl BundleInfo {
    pub fn built() -> BundleInfo {
        BundleInfo {
            installer: env!("CARGO_PKG_VERSION").into(),
            core: option_env!("ANATHEMA_CORE_VERSION").unwrap_or(UNKNOWN).into(),
            assets: option_env!("ANATHEMA_ASSETS_VERSION").unwrap_or(UNKNOWN).into(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct AvailableUpdate {
    pub version: String,
    pub page: String,
    pub asset_name: String,
    pub asset_url: Option<String>,
    pub sums_url: Option<String>,
    pub sig_url: Option<String>,
    pub notes: Option<String>,
}

impl AvailableUpdate {
    fn to_json(&self) -> Value {
        json!({"version": self.version, "page": self.page, "asset_name": self.asset_name, "asset_url": self.asset_url, "sums_url": self.sums_url, "sig_url": self.sig_url, "notes": self.notes})
    }

    fn from_json(v: &Value) -> Option<AvailableUpdate> {
        let s = |k: &str| v.get(k).and_then(|x| x.as_str()).map(String::from);
        Some(AvailableUpdate { version: s("version")?, page: s("page")?, asset_name: s("asset_name")?, asset_url: s("asset_url"), sums_url: s("sums_url"), sig_url: s("sig_url"), notes: s("notes") })
    }
}

/// The newest release that is not a draft or a prerelease and has an `installer-vX.Y.Z` tag.
pub fn newest(releases: &[Release]) -> Option<(&Release, SemVer)> {
    releases.iter().filter(|r| !r.draft && !r.prerelease).filter_map(|r| Some((r, SemVer::from_tag(&r.tag)?))).max_by_key(|(_, v)| *v)
}

/// Offer only a newer installer version: installing refuses anything else, so a new core or assets need a version bump.
pub fn should_offer(app: SemVer, tag: SemVer, manifest: Option<&Manifest>) -> bool {
    let announced = manifest.and_then(|m| SemVer::parse(&m.installer)).unwrap_or(tag);
    announced > app && tag > app
}

pub fn asset_name(version: &str) -> String {
    format!("Anathema-{PLATFORM}-{version}.tar.gz")
}

/// Only https links to GitHub are followed.
pub fn is_trusted(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://") else { return false };
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    if host.contains('@') || host.contains(':') {
        return false;
    }
    let host = host.to_ascii_lowercase();
    host == "github.com" || host.ends_with(".github.com") || host.ends_with(".githubusercontent.com")
}

/// `<hex>  <name>` lines (a `*` before the name is the binary marker). Bad lines are skipped.
pub fn parse_sums(text: &str) -> HashMap<String, String> {
    let mut out = HashMap::new();
    for line in text.lines() {
        let line = line.trim_start();
        let Some((hex, name)) = line.split_once(' ') else { continue };
        if hex.len() != 64 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            continue;
        }
        let name = name.trim();
        let name = name.strip_prefix('*').unwrap_or(name);
        if !name.is_empty() {
            out.insert(name.to_string(), hex.to_ascii_lowercase());
        }
    }
    out
}

/// Line 1 of SHA256SUMS: `version: X.Y.Z` and LF. Only worth something once the file's signature has been verified.
pub fn sums_version(sums: &[u8]) -> Option<SemVer> {
    let end = sums.iter().position(|&b| b == b'\n')?;
    SemVer::parse(std::str::from_utf8(&sums[..end]).ok()?.strip_prefix("version: ")?)
}

fn project_key() -> [u8; 32] {
    STANDARD.decode(PROJECT_KEY).ok().and_then(|k| k.try_into().ok()).unwrap_or([0; 32])
}

/// SHA256SUMS comes from the same release as the download, so only the project's signature on it says who made it.
/// `signature` is base64 of the raw 64 byte signature over exactly `sums`.
pub fn signed_by(sums: &[u8], signature: &[u8], key: &[u8; 32]) -> bool {
    let Ok(raw) = std::str::from_utf8(signature).map(str::trim) else { return false };
    let Some(raw) = STANDARD.decode(raw).ok().and_then(|s| <[u8; 64]>::try_from(s).ok()) else { return false };
    VerifyingKey::from_bytes(key).is_ok_and(|k| k.verify_strict(sums, &Signature::from_bytes(&raw)).is_ok())
}

#[derive(Debug, PartialEq)]
pub enum SumError {
    MissingLine,
    Mismatch,
}

pub fn verify(hash: &str, asset: &str, sums: &HashMap<String, String>) -> Result<(), SumError> {
    let expected = sums.get(asset).ok_or(SumError::MissingLine)?;
    if *expected == hash.to_ascii_lowercase() {
        Ok(())
    } else {
        Err(SumError::Mismatch)
    }
}

pub fn sha256_hex(file: &Path) -> std::io::Result<String> {
    use std::io::Read;
    let mut f = std::fs::File::open(file)?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// When the banner may show and when an Update click is accepted.
pub fn show_banner(available: bool, later: bool, busy: bool) -> bool {
    available && !later && !busy
}

pub fn can_start(busy: bool, working: bool) -> bool {
    !busy && !working
}

// ---------------------------------------------------------------- looking for an update

/// url, Accept header -> the body when the answer was 200.
pub type Get = Arc<dyn Fn(&str, &str) -> Option<Vec<u8>> + Send + Sync>;

/// A plain `curl` with a short timeout: no new dependency, and every failure is just None.
pub fn curl_get() -> Get {
    Arc::new(|url, accept| {
        let out = std::process::Command::new("curl")
            .args(["-fsSL", "--max-time", &TIMEOUT_SECS.to_string(), "-H", &format!("Accept: {accept}"), "-A", &format!("Anathema-Installer/{}", env!("CARGO_PKG_VERSION")), "--", url])
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .output()
            .ok()?;
        out.status.success().then_some(out.stdout)
    })
}

pub fn default_cache_file() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CACHE_HOME").map(PathBuf::from).or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))?;
    Some(base.join("anathema").join("update-check.json"))
}

fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

#[derive(Clone)]
pub struct Checker {
    pub app_version: String,
    pub bundle: BundleInfo,
    pub get: Get,
    pub now: Arc<dyn Fn() -> u64 + Send + Sync>,
    pub cache_file: Option<PathBuf>,
}

impl Checker {
    pub fn new(app_version: &str, bundle: BundleInfo, get: Get, cache_file: Option<PathBuf>) -> Checker {
        Checker { app_version: app_version.into(), bundle, get, now: Arc::new(now_secs), cache_file }
    }

    fn cached(&self) -> Option<Option<AvailableUpdate>> {
        let v: Value = serde_json::from_slice(&std::fs::read(self.cache_file.as_ref()?).ok()?).ok()?;
        let at = v.get("checked_at")?.as_u64()?;
        let now = (self.now)();
        if v.get("app_version")?.as_str()? != self.app_version || now < at || now - at >= TTL_SECS {
            return None;
        }
        Some(v.get("update").filter(|u| !u.is_null()).and_then(AvailableUpdate::from_json))
    }

    fn store(&self, update: &Option<AvailableUpdate>) {
        let Some(f) = &self.cache_file else { return };
        let v = json!({"checked_at": (self.now)(), "app_version": self.app_version, "update": update.as_ref().map(|u| u.to_json())});
        if let Some(d) = f.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        let _ = std::fs::write(f, v.to_string());
    }

    /// Every problem is silent: the answer is then "nothing to offer".
    pub fn check(&self) -> Option<AvailableUpdate> {
        if let Some(c) = self.cached() {
            return c;
        }
        let app = SemVer::parse(&self.app_version)?;
        let body = (self.get)(RELEASES_URL, "application/vnd.github+json")?;
        let list: Value = serde_json::from_slice(&body).ok()?;
        let releases: Vec<Release> = list.as_array()?.iter().filter_map(Release::from_json).collect();
        let Some((release, tag)) = newest(&releases) else {
            self.store(&None);
            return None;
        };
        let manifest = release.asset(MANIFEST_NAME).filter(|a| is_trusted(&a.url)).and_then(|a| (self.get)(&a.url, "application/octet-stream")).and_then(|b| Manifest::from_json(&b));
        if !should_offer(app, tag, manifest.as_ref()) || !is_trusted(&release.page) {
            self.store(&None);
            return None;
        }
        let name = asset_name(&tag.text());
        let link = |n: &str| release.asset(n).filter(|a| is_trusted(&a.url)).map(|a| a.url.clone());
        let update = Some(AvailableUpdate { version: tag.text(), page: release.page.clone(), asset_name: name.clone(), asset_url: link(&name), sums_url: link(SUMS_NAME), sig_url: link(SIG_NAME), notes: manifest.and_then(|m| m.notes) });
        self.store(&update);
        update
    }
}

/// `--mock-update`: a canned newer release with no network.
pub mod mock {
    use super::*;

    pub const APP_VERSION: &str = "0.1.0";

    const RELEASES: &str = r#"[{"tag_name":"installer-v9.9.9","draft":false,"prerelease":false,"html_url":"https://github.com/summythq/anathema/releases/tag/installer-v9.9.9",
      "assets":[{"name":"Anathema-linux-9.9.9.tar.gz","browser_download_url":"https://github.com/summythq/anathema/releases/download/installer-v9.9.9/Anathema-linux-9.9.9.tar.gz"},
                {"name":"SHA256SUMS","browser_download_url":"https://github.com/summythq/anathema/releases/download/installer-v9.9.9/SHA256SUMS"},
                {"name":"installer-manifest.json","browser_download_url":"https://github.com/summythq/anathema/releases/download/installer-v9.9.9/installer-manifest.json"}]},
     {"tag_name":"installer-v10.0.0-rc1","draft":false,"prerelease":true,"html_url":"https://github.com/summythq/anathema/releases/tag/x","assets":[]}]"#;
    const MANIFEST: &str = r#"{"installer":"9.9.9","core":"mock","assets":"mock","notes":"A canned release for testing."}"#;

    pub fn get() -> Get {
        Arc::new(|url, _| {
            if url.ends_with("/releases?per_page=100") || url.contains("/releases?") {
                Some(RELEASES.as_bytes().to_vec())
            } else if url.ends_with(MANIFEST_NAME) {
                Some(MANIFEST.as_bytes().to_vec())
            } else {
                None
            }
        })
    }

    pub fn checker() -> Checker {
        Checker::new(APP_VERSION, BundleInfo { installer: APP_VERSION.into(), core: UNKNOWN.into(), assets: UNKNOWN.into() }, get(), None)
    }
}

// ---------------------------------------------------------------- installing it

#[derive(Debug, PartialEq)]
pub enum Outcome {
    /// The new program is in place: start it and quit.
    Relaunch(PathBuf),
    /// It could not be done here: open this page.
    OpenPage(String, String),
    /// The release has no good signature, or its signed version is missing, not newer than this program or not the
    /// one offered. Nothing was installed; the banner offers the release page.
    Unsigned,
}

pub struct Installer {
    pub download: Box<dyn Fn(&str, &Path) -> bool + Send + Sync>,
    pub run: Box<dyn Fn(&str, &[String]) -> bool + Send + Sync>,
    pub temp_root: PathBuf,
    /// The raw Ed25519 public key SHA256SUMS must be signed with.
    pub key: [u8; 32],
    /// The running program's version: an update must be newer.
    pub app_version: String,
}

impl Installer {
    pub fn real() -> Installer {
        Installer {
            download: Box::new(|url, dest| {
                std::process::Command::new("curl").args(["-fsSL", "--max-time", "120", "-o"]).arg(dest).arg("--").arg(url).stdin(std::process::Stdio::null()).stderr(std::process::Stdio::null()).status().map(|s| s.success()).unwrap_or(false)
            }),
            run: Box::new(|exe, args| std::process::Command::new(exe).args(args).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).status().map(|s| s.success()).unwrap_or(false)),
            temp_root: std::env::temp_dir(),
            key: project_key(),
            app_version: env!("CARGO_PKG_VERSION").into(),
        }
    }

    /// The file an update replaces: the AppImage when run from one, else the running program.
    pub fn target() -> Option<PathBuf> {
        std::env::var_os("APPIMAGE").map(PathBuf::from).filter(|p| p.is_file()).or_else(|| std::env::current_exe().ok())
    }

    /// Why this program cannot replace itself, or None when it can: the folder must be writable.
    pub fn cannot_replace(target: &Path) -> Option<&'static str> {
        let Some(dir) = target.parent() else { return Some("the program has no folder") };
        let probe = dir.join(format!(".anathema-write-test-{}", std::process::id()));
        match std::fs::File::create(&probe) {
            Ok(_) => {
                let _ = std::fs::remove_file(&probe);
                None
            }
            Err(_) => Some("the folder is not writable"),
        }
    }

    fn is_elf(p: &Path) -> bool {
        use std::io::Read;
        let mut b = [0u8; 4];
        std::fs::File::open(p).and_then(|mut f| f.read_exact(&mut b)).is_ok() && b == [0x7f, b'E', b'L', b'F']
    }

    fn find(stage: &Path, appimage: bool) -> Option<PathBuf> {
        let mut dirs = vec![stage.to_path_buf()];
        if let Ok(rd) = std::fs::read_dir(stage) {
            dirs.extend(rd.flatten().map(|e| e.path()).filter(|p| p.is_dir()));
        }
        for d in dirs {
            let Ok(rd) = std::fs::read_dir(&d) else { continue };
            for e in rd.flatten() {
                let (p, n) = (e.path(), e.file_name().to_string_lossy().to_string());
                if p.is_file() && if appimage { n.ends_with(".AppImage") } else { n == "anathema-installer" } {
                    return Some(p);
                }
            }
        }
        None
    }

    pub fn install(&self, u: &AvailableUpdate, target: &Path) -> Outcome {
        let page = |why: &str| Outcome::OpenPage(u.page.clone(), why.to_string());
        let (Some(asset), Some(sums)) = (u.asset_url.as_deref(), u.sums_url.as_deref()) else { return page("the release has no file for this PC") };
        if let Some(why) = Self::cannot_replace(target) {
            return page(why);
        }
        let Some(sig) = u.sig_url.as_deref() else { return Outcome::Unsigned };
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.subsec_nanos()).unwrap_or(0);
        let work = self.temp_root.join(format!("anathema-update-{}-{nanos}", std::process::id()));
        if std::fs::create_dir_all(&work).is_err() {
            return page("the update could not be prepared");
        }
        let out = self.install_in(u, target, [asset, sums, sig], &work);
        let _ = std::fs::remove_dir_all(&work);
        match out {
            Ok(o) => o,
            Err(why) => page(why),
        }
    }

    fn install_in(&self, u: &AvailableUpdate, target: &Path, [asset, sums, sig]: [&str; 3], work: &Path) -> Result<Outcome, &'static str> {
        let (archive, sums_file, sig_file) = (work.join(&u.asset_name), work.join(SUMS_NAME), work.join(SIG_NAME));
        if !(self.download)(sums, &sums_file) || !(self.download)(sig, &sig_file) {
            return Err("the download failed");
        }
        let read = |f: &Path| std::fs::read(f).map_err(|_| "the download failed");
        let sums = read(&sums_file)?;
        if !signed_by(&sums, &read(&sig_file)?, &self.key) {
            return Ok(Outcome::Unsigned);
        }
        // an older release has a good signature too: the signed version says which one this is
        let newer = sums_version(&sums).filter(|v| SemVer::parse(&self.app_version).is_some_and(|app| *v > app));
        if newer.is_none() || newer != SemVer::parse(&u.version) {
            return Ok(Outcome::Unsigned);
        }
        if !(self.download)(asset, &archive) {
            return Err("the download failed");
        }
        let table = parse_sums(&String::from_utf8_lossy(&sums));
        let hash = sha256_hex(&archive).map_err(|_| "the download failed")?;
        verify(&hash, &u.asset_name, &table).map_err(|_| "the download did not match its checksum")?;

        let stage = work.join("stage");
        std::fs::create_dir_all(&stage).map_err(|_| "the update could not be prepared")?;
        if !(self.run)("tar", &["-xzf".into(), archive.display().to_string(), "-C".into(), stage.display().to_string()]) {
            return Err("the download could not be unpacked");
        }
        let appimage = target.extension().is_some_and(|e| e == "AppImage");
        let new = Self::find(&stage, appimage).ok_or("the download had no program in it")?;
        if !Self::is_elf(&new) {
            return Err("the download is not a program");
        }
        // next to the target, so the final rename stays on one filesystem and is atomic: the old file stays until then
        let dir = target.parent().ok_or("the program has no folder")?;
        let name = target.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        let next = dir.join(format!(".{name}.new-{}", std::process::id()));
        // the package is a folder: the core and its files travel with the program
        let extras: Vec<&str> = match new.parent() {
            Some(from) if !appimage => ["anathema-core", "assets"].into_iter().filter(|n| from.join(n).exists()).collect(),
            _ => Vec::new(),
        };
        let swap = Swap::new(dir, &extras);
        if swap.put(new.parent().unwrap_or(&stage)).is_err() {
            swap.undo();
            return Err("the update could not be put in place");
        }
        let result = (|| -> std::io::Result<()> {
            std::fs::copy(&new, &next)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&next, std::fs::Permissions::from_mode(0o755))?;
            }
            std::fs::rename(&next, target)
        })();
        if result.is_err() {
            let _ = std::fs::remove_file(&next);
            swap.undo();
            return Err("the update could not be put in place");
        }
        swap.done();
        Ok(Outcome::Relaunch(target.to_path_buf()))
    }
}

/// Replaces files and folders next to the program, keeping the old ones until everything is in place.
struct Swap<'a> {
    dir: &'a Path,
    names: &'a [&'a str],
}

impl<'a> Swap<'a> {
    fn new(dir: &'a Path, names: &'a [&'a str]) -> Swap<'a> {
        Swap { dir, names }
    }

    fn side(&self, name: &str, what: &str) -> PathBuf {
        self.dir.join(format!(".{name}.{what}-{}", std::process::id()))
    }

    fn put(&self, from: &Path) -> std::io::Result<()> {
        // copy everything first, then only renames on one filesystem
        for n in self.names {
            copy_tree(&from.join(n), &self.side(n, "new"))?;
        }
        for n in self.names {
            let at = self.dir.join(n);
            if at.exists() {
                std::fs::rename(&at, self.side(n, "old"))?;
            }
            std::fs::rename(self.side(n, "new"), &at)?;
        }
        Ok(())
    }

    fn undo(&self) {
        for n in self.names {
            let old = self.side(n, "old");
            if old.exists() {
                remove(&self.dir.join(n));
                let _ = std::fs::rename(old, self.dir.join(n));
            }
            remove(&self.side(n, "new"));
        }
    }

    fn done(&self) {
        for n in self.names {
            remove(&self.side(n, "old"));
        }
    }
}

fn remove(p: &Path) {
    let _ = if p.is_dir() { std::fs::remove_dir_all(p) } else { std::fs::remove_file(p) };
}

/// Permissions come with the files.
fn copy_tree(from: &Path, to: &Path) -> std::io::Result<()> {
    if from.is_dir() {
        std::fs::create_dir_all(to)?;
        for e in std::fs::read_dir(from)? {
            let e = e?;
            copy_tree(&e.path(), &to.join(e.file_name()))?;
        }
    } else {
        std::fs::copy(from, to)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};
    use std::sync::Mutex;

    fn sv(s: &str) -> SemVer {
        SemVer::parse(s).unwrap()
    }

    fn rel(tag: &str, draft: bool, pre: bool) -> Release {
        Release { tag: tag.into(), draft, prerelease: pre, page: "https://github.com/summythq/anathema/releases/tag/x".into(), assets: vec![] }
    }

    fn bundle(core: &str, assets: &str) -> BundleInfo {
        BundleInfo { installer: "1.0.0".into(), core: core.into(), assets: assets.into() }
    }

    #[test]
    fn parsing_is_strict_and_comparison_numeric() {
        for bad in ["", "1", "1.2", "1.2.3.4", "1.2.x", "v1.2.3", "1.2.3-rc1", "1..3", "+1.2.3", " 1.2.3"] {
            assert!(SemVer::parse(bad).is_none(), "{bad}");
        }
        assert_eq!(SemVer::from_tag("installer-v1.2.3"), Some(SemVer(1, 2, 3)));
        assert!(SemVer::from_tag("v1.2.3").is_none() && SemVer::from_tag("installer-v1.2").is_none());
        assert!(sv("1.10.0") > sv("1.9.0") && sv("2.0.0") > sv("1.99.99") && sv("1.0.10") > sv("1.0.9"));
    }

    #[test]
    fn selection_skips_drafts_prereleases_and_odd_tags_in_any_order() {
        let a = vec![rel("installer-v1.0.0", false, false), rel("installer-v3.0.0", true, false), rel("installer-v2.0.0", false, true), rel("v9.0.0", false, false), rel("installer-v1.10.0", false, false), rel("installer-v1.9.0", false, false)];
        assert_eq!(newest(&a).unwrap().1, SemVer(1, 10, 0));
        let mut b = a.clone();
        b.reverse();
        assert_eq!(newest(&b).unwrap().1, SemVer(1, 10, 0));
        assert!(newest(&[rel("nightly", false, false)]).is_none());
    }

    #[test]
    fn sums_parsing_and_verification() {
        let h = "a".repeat(64);
        let t = format!("{h}  Anathema-linux-1.0.0.tar.gz\n{}  *Other\nnot a line\n{} short\n\n", "B".repeat(64), "c".repeat(10));
        let m = parse_sums(&t);
        assert_eq!(m.len(), 2);
        assert_eq!(m["Other"], "b".repeat(64));
        assert_eq!(verify(&h, "Anathema-linux-1.0.0.tar.gz", &m), Ok(()));
        assert_eq!(verify(&"d".repeat(64), "Anathema-linux-1.0.0.tar.gz", &m), Err(SumError::Mismatch));
        assert_eq!(verify(&h, "missing", &m), Err(SumError::MissingLine));
    }

    #[test]
    fn decision() {
        let m = |i: &str, c: &str, a: &str| Manifest { installer: i.into(), core: c.into(), assets: a.into(), notes: None };
        assert!(should_offer(sv("1.0.0"), sv("1.1.0"), None));
        assert!(should_offer(sv("1.0.0"), sv("1.1.0"), Some(&m("1.1.0", "c1", "a1"))));
        assert!(!should_offer(sv("1.0.0"), sv("1.0.0"), Some(&m("1.0.0", "c1", "a1"))));
        // same version, new core or assets: needs a version bump
        assert!(!should_offer(sv("1.0.0"), sv("1.0.0"), Some(&m("1.0.0", "c2", "a2"))));
        // a manifest that says newer on a tag that is not would be refused at install
        assert!(!should_offer(sv("1.0.0"), sv("1.0.0"), Some(&m("1.1.0", "c1", "a1"))));
        // an older release never wins
        assert!(!should_offer(sv("2.0.0"), sv("1.0.0"), Some(&m("1.0.0", "c2", "a2"))));
        assert!(!should_offer(sv("1.0.0"), sv("1.0.0"), None));
    }

    #[test]
    fn only_github_https_links_are_followed() {
        assert!(is_trusted("https://github.com/summythq/anathema/releases/tag/x"));
        assert!(is_trusted("https://objects.githubusercontent.com/a"));
        assert!(is_trusted("https://api.github.com/x"));
        for bad in ["http://github.com/x", "https://evil.com/github.com", "https://github.com.evil.com/x", "https://user@github.com/x", "https://github.com:8443/x", "ftp://github.com/x", "github.com/x", "https://notgithub.com/x"] {
            assert!(!is_trusted(bad), "{bad}");
        }
    }

    #[test]
    fn names_gate_and_bundle() {
        assert_eq!(asset_name("1.2.3"), "Anathema-linux-1.2.3.tar.gz");
        assert!(show_banner(true, false, false));
        assert!(!show_banner(false, false, false) && !show_banner(true, true, false) && !show_banner(true, false, true));
        assert!(can_start(false, false) && !can_start(true, false) && !can_start(false, true));
        assert_eq!(BundleInfo::built().installer, env!("CARGO_PKG_VERSION"));
    }

    fn fake(releases: &str, manifest: Option<&str>, calls: Arc<Mutex<u32>>) -> Get {
        let (r, m) = (releases.to_string(), manifest.map(String::from));
        Arc::new(move |url, _| {
            *calls.lock().unwrap() += 1;
            if url.contains("/releases?") {
                Some(r.clone().into_bytes())
            } else if url.ends_with("m.json") {
                m.clone().map(String::into_bytes)
            } else {
                None
            }
        })
    }

    fn release_json(tag: &str, page: &str) -> String {
        format!(r#"[{{"tag_name":"{tag}","html_url":"{page}","assets":[{{"name":"Anathema-linux-9.9.9.tar.gz","browser_download_url":"https://github.com/o/r/a.tar.gz"}},{{"name":"SHA256SUMS","browser_download_url":"https://github.com/o/r/SHA256SUMS"}},{{"name":"installer-manifest.json","browser_download_url":"https://github.com/o/r/m.json"}}]}}]"#)
    }

    fn checker(app: &str, get: Get, cache: Option<PathBuf>) -> Checker {
        Checker::new(app, bundle("c1", "a1"), get, cache)
    }

    #[test]
    fn finds_a_newer_release_and_nothing_when_current() {
        let n = Arc::new(Mutex::new(0));
        let g = fake(&release_json("installer-v9.9.9", "https://github.com/o/r/releases/tag/installer-v9.9.9"), None, n.clone());
        let u = checker("1.0.0", g.clone(), None).check().unwrap();
        assert_eq!((u.version.as_str(), u.asset_name.as_str()), ("9.9.9", "Anathema-linux-9.9.9.tar.gz"));
        assert!(u.asset_url.is_some() && u.sums_url.is_some());
        assert!(checker("9.9.9", g.clone(), None).check().is_none());
        assert!(checker("10.0.0", g, None).check().is_none());
    }

    #[test]
    fn every_kind_of_failure_is_silent() {
        let n = Arc::new(Mutex::new(0));
        let none: Get = Arc::new(|_, _| None);
        assert!(checker("1.0.0", none, None).check().is_none());
        assert!(checker("1.0.0", fake("not json", None, n.clone()), None).check().is_none());
        assert!(checker("1.0.0", fake("{}", None, n.clone()), None).check().is_none());
        // an app without a usable version never offers anything
        assert!(checker("dev", fake(&release_json("installer-v9.9.9", "https://github.com/o/r"), None, n.clone()), None).check().is_none());
        // a page that is not GitHub is dropped
        assert!(checker("1.0.0", fake(&release_json("installer-v9.9.9", "https://evil.example/x"), None, n), None).check().is_none());
    }

    #[test]
    fn a_bad_manifest_does_not_block_an_offer_by_tag() {
        let n = Arc::new(Mutex::new(0));
        let g = fake(&release_json("installer-v9.9.9", "https://github.com/o/r/releases/x"), Some("{broken"), n);
        assert!(checker("1.0.0", g, None).check().is_some());
    }

    #[test]
    fn new_core_in_the_same_version_is_not_offered() {
        let n = Arc::new(Mutex::new(0));
        let m = r#"{"installer":"1.0.0","core":"c2","assets":"a1"}"#;
        let g = fake(&release_json("installer-v1.0.0", "https://github.com/o/r/releases/x"), Some(m), n);
        assert!(checker("1.0.0", g, None).check().is_none());
    }

    #[test]
    fn cache_lasts_six_hours_and_is_per_app_version() {
        let dir = std::env::temp_dir().join(format!("anathema-cache-test-{}", std::process::id()));
        let file = dir.join("c.json");
        let n = Arc::new(Mutex::new(0));
        let g = fake(&release_json("installer-v9.9.9", "https://github.com/o/r/releases/x"), None, n.clone());
        let clock = Arc::new(Mutex::new(1_000_000u64));
        let mk = |app: &str| {
            let mut c = checker(app, g.clone(), Some(file.clone()));
            let k = clock.clone();
            c.now = Arc::new(move || *k.lock().unwrap());
            c
        };
        assert!(mk("1.0.0").check().is_some());
        let after_first = *n.lock().unwrap();
        assert!(mk("1.0.0").check().is_some());
        assert_eq!(*n.lock().unwrap(), after_first, "second check came from the cache");
        *clock.lock().unwrap() += TTL_SECS - 1;
        assert!(mk("1.0.0").check().is_some());
        assert_eq!(*n.lock().unwrap(), after_first);
        // another app version asks again
        assert!(mk("1.0.1").check().is_some());
        assert!(*n.lock().unwrap() > after_first);
        let again = *n.lock().unwrap();
        *clock.lock().unwrap() += TTL_SECS;
        assert!(mk("1.0.1").check().is_some());
        assert!(*n.lock().unwrap() > again, "expired cache asks again");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn nothing_is_cached_on_errors() {
        let dir = std::env::temp_dir().join(format!("anathema-cache-err-{}", std::process::id()));
        let file = dir.join("c.json");
        let none: Get = Arc::new(|_, _| None);
        assert!(checker("1.0.0", none, Some(file.clone())).check().is_none());
        assert!(!file.exists());
    }

    #[test]
    fn mock_update_replays_a_canned_release() {
        let u = mock::checker().check().unwrap();
        assert_eq!(u.version, "9.9.9");
        assert_eq!(u.notes.as_deref(), Some("A canned release for testing."));
    }

    // ---- installing

    fn tmp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("anathema-inst-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// An archive with one fake program (an ELF header and a marker) and its SHA256SUMS line.
    fn archive(dir: &Path, name: &str, inner: &str, elf: bool) -> (PathBuf, String) {
        let src = dir.join("src");
        std::fs::create_dir_all(&src).unwrap();
        let mut body = if elf { vec![0x7f, b'E', b'L', b'F'] } else { b"#!/bin/sh\n".to_vec() };
        body.extend_from_slice(b"NEW");
        std::fs::write(src.join(inner), body).unwrap();
        let tar = dir.join(name);
        assert!(std::process::Command::new("tar").args(["-czf"]).arg(&tar).arg("-C").arg(&src).arg(inner).status().unwrap().success());
        let sum = sha256_hex(&tar).unwrap();
        (tar, sum)
    }

    fn update() -> AvailableUpdate {
        AvailableUpdate { version: "9.9.9".into(), page: "https://github.com/o/r/releases/x".into(), asset_name: "Anathema-linux-9.9.9.tar.gz".into(), asset_url: Some("https://github.com/o/r/a".into()), sums_url: Some("https://github.com/o/r/s".into()), sig_url: Some("https://github.com/o/r/g".into()), notes: None }
    }

    /// A throwaway keypair for this test run.
    fn test_key() -> &'static SigningKey {
        static KEY: std::sync::OnceLock<SigningKey> = std::sync::OnceLock::new();
        KEY.get_or_init(|| {
            use std::io::Read;
            let mut seed = [0u8; 32];
            std::fs::File::open("/dev/urandom").unwrap().read_exact(&mut seed).unwrap();
            SigningKey::from_bytes(&seed)
        })
    }

    fn signature(text: &str) -> String {
        format!("{}\n", STANDARD.encode(test_key().sign(text.as_bytes()).to_bytes()))
    }

    /// The signed list as the release script writes it: the version line, then the sums.
    fn installer(tar: PathBuf, sums_text: String, root: PathBuf) -> Installer {
        signed(tar, format!("version: 9.9.9\n{sums_text}"), root)
    }

    fn signed(tar: PathBuf, sums_text: String, root: PathBuf) -> Installer {
        let sig = signature(&sums_text);
        Installer {
            key: test_key().verifying_key().to_bytes(),
            download: Box::new(move |url, dest| {
                if url.ends_with("/a") {
                    std::fs::copy(&tar, dest).is_ok()
                } else if url.ends_with("/g") {
                    std::fs::write(dest, &sig).is_ok()
                } else {
                    std::fs::write(dest, &sums_text).is_ok()
                }
            }),
            run: Box::new(|exe, args| std::process::Command::new(exe).args(args).status().map(|s| s.success()).unwrap_or(false)),
            temp_root: root,
            app_version: "1.0.0".into(),
        }
    }

    #[test]
    fn the_core_and_assets_are_replaced_with_the_program() {
        let d = tmp("folder");
        let (from, to) = (d.join("new"), d.join("app"));
        std::fs::create_dir_all(from.join("assets/rt")).unwrap();
        std::fs::create_dir_all(to.join("assets")).unwrap();
        std::fs::write(from.join("anathema-core"), "NEW").unwrap();
        std::fs::write(from.join("assets/rt/aot.h"), "NEW").unwrap();
        std::fs::write(to.join("anathema-core"), "OLD").unwrap();
        std::fs::write(to.join("assets/stale"), "OLD").unwrap();
        let names = ["anathema-core", "assets"];
        let swap = Swap::new(&to, &names);
        swap.put(&from).unwrap();
        swap.done();
        assert_eq!(std::fs::read_to_string(to.join("anathema-core")).unwrap(), "NEW");
        assert_eq!(std::fs::read_to_string(to.join("assets/rt/aot.h")).unwrap(), "NEW");
        assert!(!to.join("assets/stale").exists());
        assert_eq!(std::fs::read_dir(&to).unwrap().count(), 2);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_good_update_replaces_the_program_in_place() {
        let d = tmp("good");
        let (tar, sum) = archive(&d, "a.tar.gz", "anathema-installer", true);
        let target = d.join("anathema-installer");
        std::fs::write(&target, b"OLD").unwrap();
        let i = installer(tar, format!("{sum}  Anathema-linux-9.9.9.tar.gz\n"), d.clone());
        assert_eq!(i.install(&update(), &target), Outcome::Relaunch(target.clone()));
        assert!(std::fs::read(&target).unwrap().ends_with(b"NEW"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&target).unwrap().permissions().mode() & 0o111, 0o111);
        }
        // nothing left behind next to it
        let left: Vec<_> = std::fs::read_dir(&d).unwrap().flatten().map(|e| e.file_name().to_string_lossy().to_string()).filter(|n| n.starts_with('.') || n.starts_with("anathema-update")).collect();
        assert!(left.is_empty(), "{left:?}");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn an_appimage_target_takes_the_appimage() {
        let d = tmp("appimage");
        let (tar, sum) = archive(&d, "a.tar.gz", "Anathema.AppImage", true);
        let target = d.join("Anathema-x86_64.AppImage");
        std::fs::write(&target, b"OLD").unwrap();
        let i = installer(tar, format!("{sum}  Anathema-linux-9.9.9.tar.gz\n"), d.clone());
        assert_eq!(i.install(&update(), &target), Outcome::Relaunch(target.clone()));
        assert!(std::fs::read(&target).unwrap().ends_with(b"NEW"));
        let _ = std::fs::remove_dir_all(&d);
    }

    fn refused(i: &Installer, target: &Path, why: &str) {
        match i.install(&update(), target) {
            Outcome::OpenPage(p, w) => {
                assert_eq!(p, update().page);
                assert!(w.contains(why), "{w}");
            }
            o => panic!("expected the page, got {o:?}"),
        }
        assert!(std::fs::read(target).unwrap() == b"OLD", "the old program must stay");
    }

    #[test]
    fn checksum_mismatch_missing_line_and_wrong_contents_refuse() {
        let d = tmp("refuse");
        let target = d.join("anathema-installer");
        std::fs::write(&target, b"OLD").unwrap();
        let (tar, sum) = archive(&d, "a.tar.gz", "anathema-installer", true);
        refused(&installer(tar.clone(), format!("{}  Anathema-linux-9.9.9.tar.gz\n", "0".repeat(64)), d.clone()), &target, "checksum");
        refused(&installer(tar.clone(), format!("{sum}  other-file\n"), d.clone()), &target, "checksum");
        refused(&installer(tar, String::new(), d.clone()), &target, "checksum");
        // right checksum but the program is not an ELF file
        let d2 = tmp("refuse2");
        let (tar2, sum2) = archive(&d2, "a.tar.gz", "anathema-installer", false);
        refused(&installer(tar2, format!("{sum2}  Anathema-linux-9.9.9.tar.gz\n"), d.clone()), &target, "not a program");
        // right checksum but the archive has no program
        let d3 = tmp("refuse3");
        let (tar3, sum3) = archive(&d3, "a.tar.gz", "readme.txt", true);
        refused(&installer(tar3, format!("{sum3}  Anathema-linux-9.9.9.tar.gz\n"), d.clone()), &target, "no program");
        for x in [d, d2, d3] {
            let _ = std::fs::remove_dir_all(x);
        }
    }

    #[test]
    fn missing_files_read_only_folders_and_download_failures_open_the_page() {
        let d = tmp("page");
        let target = d.join("anathema-installer");
        std::fs::write(&target, b"OLD").unwrap();
        let (tar, sum) = archive(&d, "a.tar.gz", "anathema-installer", true);
        let good = format!("{sum}  Anathema-linux-9.9.9.tar.gz\n");
        // the release has no file for this platform
        let mut u = update();
        u.asset_url = None;
        assert!(matches!(installer(tar.clone(), good.clone(), d.clone()).install(&u, &target), Outcome::OpenPage(..)));
        // a download that fails
        let failing = Installer { download: Box::new(|_, _| false), run: Box::new(|_, _| true), temp_root: d.clone(), key: [0; 32], app_version: "1.0.0".into() };
        refused(&failing, &target, "download failed");
        // a folder that cannot be written
        assert!(Installer::cannot_replace(&PathBuf::from("/proc/anathema-installer")).is_some());
        // a tar that fails
        let bad_tar = Installer { run: Box::new(|_, _| false), ..installer(tar, good, d.clone()) };
        refused(&bad_tar, &target, "unpacked");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn only_a_good_signature_on_the_sums_installs() {
        let d = tmp("signature");
        let target = d.join("anathema-installer");
        std::fs::write(&target, b"OLD").unwrap();
        let (tar, sum) = archive(&d, "a.tar.gz", "anathema-installer", true);
        let good = format!("{sum}  Anathema-linux-9.9.9.tar.gz\n");
        let unsigned = |i: &Installer, u: &AvailableUpdate| {
            assert_eq!(i.install(u, &target), Outcome::Unsigned);
            assert_eq!(std::fs::read(&target).unwrap(), b"OLD");
        };
        // the release has no signature
        let mut u = update();
        u.sig_url = None;
        unsigned(&installer(tar.clone(), good.clone(), d.clone()), &u);
        // signed by someone else
        let mut i = installer(tar.clone(), good.clone(), d.clone());
        i.key = SigningKey::from_bytes(&[9; 32]).verifying_key().to_bytes();
        unsigned(&i, &update());
        let good_file = format!("version: 9.9.9\n{good}");
        // the list changed after it was signed, and a signature that is not one
        for bad in [signature("something else"), "not base64".to_string(), String::new()] {
            let mut i = installer(tar.clone(), good.clone(), d.clone());
            let text = good_file.clone();
            i.download = Box::new(move |url, dest| std::fs::write(dest, if url.ends_with("/g") { &bad } else { &text }).is_ok());
            unsigned(&i, &update());
        }
        // the list edited after it was signed, with its real signature still beside it
        let mut i = installer(tar.clone(), good.clone(), d.clone());
        let (sig, edited) = (signature(&good_file), format!("{good_file}0000  extra.tar.gz\n"));
        i.download = Box::new(move |url, dest| std::fs::write(dest, if url.ends_with("/g") { &sig } else { &edited }).is_ok());
        unsigned(&i, &update());
        // and the good one, so the refusals above are about the signature
        assert_eq!(installer(tar, good.clone(), d.clone()).install(&update(), &target), Outcome::Relaunch(target.clone()));
        assert!(signed_by(good.as_bytes(), signature(&good).as_bytes(), &test_key().verifying_key().to_bytes()));
        assert!(VerifyingKey::from_bytes(&project_key()).is_ok() && project_key() != [0; 32]);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_signed_version_must_be_there_newer_and_the_offered_one() {
        let d = tmp("version");
        let target = d.join("anathema-installer");
        std::fs::write(&target, b"OLD").unwrap();
        let (tar, sum) = archive(&d, "a.tar.gz", "anathema-installer", true);
        let line = format!("{sum}  Anathema-linux-9.9.9.tar.gz\n");
        let refused = |sums: String, app: &str| {
            let mut i = signed(tar.clone(), sums.clone(), d.clone());
            i.app_version = app.into();
            assert_eq!(i.install(&update(), &target), Outcome::Unsigned, "{sums:?} on {app}");
            assert_eq!(std::fs::read(&target).unwrap(), b"OLD");
        };
        // no version line, or not on line 1
        refused(line.clone(), "1.0.0");
        refused(format!("{line}version: 9.9.9\n"), "1.0.0");
        for bad in ["version: 9.9.9-test\n", "version: 9.9\n", "version: v9.9.9\n", "version:9.9.9\n", "Version: 9.9.9\n", "version:  9.9.9\n", "version: 9.9.9 \n", "version: 9.9.9\r\n", "version: \n"] {
            refused(format!("{bad}{line}"), "1.0.0");
        }
        refused("version: 9.9.9".into(), "1.0.0");
        // not newer than the running program
        refused(format!("version: 9.9.9\n{line}"), "9.9.9");
        refused(format!("version: 9.9.9\n{line}"), "10.0.0");
        refused(format!("version: 9.9.9\n{line}"), UNKNOWN);
        // newer, but not the release that was offered
        refused(format!("version: 9.9.8\n{line}"), "1.0.0");
        refused(format!("version: 10.0.0\n{line}"), "1.0.0");
        // the version line is not a checksum line
        let good = format!("version: 9.9.9\n{line}");
        assert_eq!(parse_sums(&good), parse_sums(&line));
        assert_eq!(sums_version(good.as_bytes()), Some(SemVer(9, 9, 9)));
        assert_eq!(signed(tar, good, d.clone()).install(&update(), &target), Outcome::Relaunch(target.clone()));
        let _ = std::fs::remove_dir_all(&d);
    }

    /// What tools/release/sign-sums.sh writes (`openssl pkeyutl -sign -rawin`, one line of base64 and a newline),
    /// made with a throwaway key.
    #[test]
    fn the_release_scripts_signature_is_accepted_with_its_trailing_newline() {
        let key: [u8; 32] = STANDARD.decode("mO61iSUtkgTMwbqDB+ptdMAoz72hfr7YJH1x6PT/+JA=").unwrap().try_into().unwrap();
        let sums = b"2d711642b726b04401627ca9fbac32f5c8530fb1903cc4db02258717921a4881  Anathema-macos-9.9.9.zip\n";
        let sig = "F8tA46VGx3QUCpaVBbTjKvvFyDz5L1XvxksJg0LuMdql0kt+blqJggeHmrT2Ls89JgvNahEvs8mI6GUiFuERDg==";
        assert!(signed_by(sums, format!("{sig}\n").as_bytes(), &key));
        assert!(signed_by(sums, sig.as_bytes(), &key));
        assert!(!signed_by(&[&sums[..], b"\n"].concat(), format!("{sig}\n").as_bytes(), &key));
    }

    #[test]
    fn hashing_matches_sha256() {
        let d = tmp("hash");
        let f = d.join("x");
        std::fs::write(&f, b"abc").unwrap();
        assert_eq!(sha256_hex(&f).unwrap(), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        let _ = std::fs::remove_dir_all(&d);
    }
}
