//! Gets the signed sums and the image of a release. The image is resumable (`<name>.part` plus a Range request), hashed
//! while it arrives, and kept only when its SHA-256 is the one in the signed sums.
//!
//! A source is an https base URL, or a folder (a path or `file://`), which the tests and an offline copy use. Both
//! give the same bytes and go through the same checks.

use crate::event::{Event, Sink};
use crate::sums::{self, Sums};
use sha2::{Digest, Sha256};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Where the releases of the installer are listed, with those of everything else and in no order to rely on.
pub const RELEASES_API: &str = "https://api.github.com/repos/summythq/anathema/releases";
const PER_PAGE: usize = 100;
/// The version of the installer this program is a part of. The release workflow checks it against the tag.
pub const OWN_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const TAG_PREFIX: &str = "installer-v";

/// The raw GPT/ESP image, zstd compressed; `write` unpacks it on the fly.
pub fn image_name(version: &str) -> String {
    format!("anathema-online-installer-{version}-x86_64.img.zst")
}

pub fn release_base(version: &str) -> String {
    format!("https://github.com/summythq/anathema/releases/download/{TAG_PREFIX}{version}/")
}

#[derive(Debug, Clone)]
pub struct Source {
    /// `https://…/` or a folder
    pub base: String,
    pub version: String,
    pub image: String,
}

impl Source {
    pub fn release(version: &str) -> Source {
        Source { base: release_base(version), version: version.to_string(), image: image_name(version) }
    }
}

fn is_http(base: &str) -> bool {
    base.starts_with("https://") || base.starts_with("http://")
}

fn local_dir(base: &str) -> PathBuf {
    PathBuf::from(base.strip_prefix("file://").unwrap_or(base))
}

/// How long an answer may stand still: for each wait, not for a whole download, so a slow line that moves is left alone.
/// Nothing ever tells a connection that its network went away.
const SILENCE: Duration = Duration::from_secs(if cfg!(test) { 2 } else { 60 });
/// Attempts in a row that bring nothing before the download gives up.
const ATTEMPTS: u32 = 4;

fn client() -> Result<reqwest::blocking::Client, String> {
    reqwest::blocking::Client::builder()
        .user_agent("anathema-flash")
        .connect_timeout(Duration::from_secs(20))
        .timeout(SILENCE)
        .build()
        .map_err(|e| format!("starting the download: {e}"))
}

/// The installer version to fetch, without the `installer-v` prefix.
#[derive(Debug, Clone, PartialEq)]
pub struct Choice {
    pub version: String,
    /// this program's own version, when that would have been the one to take and is not published
    pub instead_of: Option<String>,
}

/// Asks GitHub which installer to fetch (see [`pick_version`]).
pub fn latest_version() -> Result<Choice, String> {
    let c = client()?;
    let all = all_pages(|page| {
        c.get(RELEASES_API)
            .query(&[("per_page", PER_PAGE), ("page", page)])
            .header("Accept", "application/vnd.github+json")
            .send()
            .and_then(|r| r.error_for_status())
            .map_err(|e| format!("asking GitHub for the newest installer: {e}"))?
            .json()
            .map_err(|e| format!("reading the list of releases: {e}"))
    })?;
    pick_version(&all, OWN_VERSION).ok_or_else(|| "no published installer release was found".to_string())
}

/// Every release: page after page until one is not full. (GitHub lists the first 10000 and no more.)
fn all_pages(mut get: impl FnMut(usize) -> Result<Vec<serde_json::Value>, String>) -> Result<Vec<serde_json::Value>, String> {
    let mut all = vec![];
    for page in 1..=100 {
        let mut some = get(page)?;
        let full = some.len() >= PER_PAGE;
        all.append(&mut some);
        if !full {
            break;
        }
    }
    Ok(all)
}

/// X.Y.Z as numbers, so that 0.10.0 is newer than 0.9.0.
fn numbers(v: &str) -> Option<[u32; 3]> {
    let mut n = [0; 3];
    let mut parts = v.split('.');
    for x in &mut n {
        *x = parts.next().filter(|p| !p.is_empty() && p.bytes().all(|c| c.is_ascii_digit()))?.parse().ok()?;
    }
    parts.next().is_none().then_some(n)
}

/// The highest published version that is not a pre-release, or `own` when that is higher: a program from a pre-release
/// fetches its own installer, an old one the newest real release. When `own` is not published, the highest real one is
/// taken and `instead_of` says so.
pub fn pick_version(releases: &[serde_json::Value], own: &str) -> Option<Choice> {
    let published = || releases.iter().filter(|r| !r["draft"].as_bool().unwrap_or(false)).filter_map(|r| Some((r["tag_name"].as_str()?.strip_prefix(TAG_PREFIX)?, r["prerelease"].as_bool().unwrap_or(false))));
    let newest = published().filter(|(_, pre)| !pre).filter_map(|(v, _)| Some((numbers(v)?, v))).max();
    if numbers(own) > newest.map(|(n, _)| n) {
        if published().any(|(v, _)| v == own) {
            return Some(Choice { version: own.into(), instead_of: None });
        }
        return newest.map(|(_, v)| Choice { version: v.into(), instead_of: Some(own.into()) });
    }
    newest.map(|(_, v)| Choice { version: v.into(), instead_of: None })
}

/// What the release says about itself, beside the files it lists.
pub const MANIFEST: &str = "installer-manifest.json";

/// What an installer needs from the program that writes it. Releases up to 0.1.1 say nothing about it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Needs {
    /// the oldest version of this program that may write it
    pub min_app: Option<String>,
    /// the id of the list of the copy of macOS that it looks for: another copy would not be used
    pub macos_copy: Option<String>,
}

impl Needs {
    pub fn allows(&self, own: &str) -> bool {
        self.min_app.as_deref().is_none_or(|min| numbers(min).is_some() && numbers(own) >= numbers(min))
    }
    pub fn takes_copy(&self, id: &[u8; 32]) -> bool {
        self.macos_copy.as_deref().is_none_or(|theirs| theirs == hex(id))
    }
}

pub fn needs(src: &Source) -> Result<Needs, String> {
    needs_with(src, &sums::embedded_key())
}

pub fn needs_with(src: &Source, key: &ed25519_dalek::VerifyingKey) -> Result<Needs, String> {
    let sums = signed_sums_with(src, key)?;
    let Some(want) = sums.digest_of(MANIFEST) else { return Ok(Needs::default()) };
    let text = small_file(src, MANIFEST, 64 * 1024)?;
    if hex(&Sha256::digest(&text)) != want {
        return Err(format!("{MANIFEST} does not match the signed checksum"));
    }
    let m: serde_json::Value = serde_json::from_slice(&text).map_err(|e| format!("reading {MANIFEST}: {e}"))?;
    let field = |k: &str| m[k].as_str().map(str::to_string);
    Ok(Needs { min_app: field("min_app"), macos_copy: field("macos_copy") })
}

fn small_file(src: &Source, name: &str, max: usize) -> Result<Vec<u8>, String> {
    if !is_http(&src.base) {
        let p = local_dir(&src.base).join(name);
        let mut buf = Vec::new();
        File::open(&p).map_err(|e| format!("opening {}: {e}", p.display()))?.take(max as u64 + 1).read_to_end(&mut buf).map_err(|e| e.to_string())?;
        if buf.len() > max {
            return Err(format!("{name} is too big"));
        }
        return Ok(buf);
    }
    let url = format!("{}{}", src.base, name);
    let r = client()?.get(&url).send().and_then(|r| r.error_for_status()).map_err(|e| format!("downloading {name}: {e}"))?;
    let mut buf = Vec::new();
    r.take(max as u64 + 1).read_to_end(&mut buf).map_err(|e| format!("downloading {name}: {e}"))?;
    if buf.len() > max {
        return Err(format!("{name} is too big"));
    }
    Ok(buf)
}

/// Downloads SHA256SUMS and its signature and checks the signature with the project key.
pub fn signed_sums(src: &Source) -> Result<Sums, String> {
    signed_sums_with(src, &sums::embedded_key())
}

/// The same with another key: only for tests, which cannot sign with the project's.
pub fn signed_sums_with(src: &Source, key: &ed25519_dalek::VerifyingKey) -> Result<Sums, String> {
    let text = small_file(src, "SHA256SUMS", sums::MAX_SUMS_BYTES)?;
    let sig = small_file(src, "SHA256SUMS.sig", 4096)?;
    sums::verify_signature(&text, &sig, key)?;
    let s = sums::parse(&text)?;
    if let Some(v) = &s.version {
        if *v != src.version {
            return Err(format!("the release says it is version {v}, not {}", src.version));
        }
    }
    Ok(s)
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

pub fn sha256_file(p: &Path, mut on_bytes: impl FnMut(u64)) -> Result<String, String> {
    let mut f = File::open(p).map_err(|e| format!("opening {}: {e}", p.display()))?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 4 << 20];
    loop {
        let n = f.read(&mut buf).map_err(|e| format!("reading {}: {e}", p.display()))?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
        on_bytes(n as u64);
    }
    Ok(hex(&h.finalize()))
}

pub struct Fetched {
    pub path: PathBuf,
    pub sha256: String,
    pub version: String,
    pub needs: Needs,
}

/// Signed sums, then the image into `cache` (reused when its hash already matches), then the check against the sums.
pub fn fetch(src: &Source, cache: &Path, out: &mut dyn Sink) -> Result<Fetched, String> {
    fetch_with_key(src, cache, out, &sums::embedded_key())
}

pub fn fetch_with_key(src: &Source, cache: &Path, out: &mut dyn Sink, key: &ed25519_dalek::VerifyingKey) -> Result<Fetched, String> {
    fs::create_dir_all(cache).map_err(|e| format!("creating {}: {e}", cache.display()))?;
    out.emit(Event::Step { id: "sums", title: "Checking the release signature".into() });
    let sums = signed_sums_with(src, key)?;
    let want = sums.digest_of(&src.image).ok_or_else(|| format!("the signed release does not list {}", src.image))?.to_string();
    out.emit(Event::Log(format!("release {} is signed by the Anathema key", src.version)));

    let target = cache.join(&src.image);
    if target.is_file() {
        out.emit(Event::Step { id: "verify-image", title: "Checking the image you already have".into() });
        let total = target.metadata().map(|m| m.len()).unwrap_or(0);
        let mut done = 0;
        let have = sha256_file(&target, |n| {
            done += n;
            out.emit(Event::Progress { done, total, unit: "bytes" });
        })?;
        if have == want {
            return Ok(Fetched { path: target, sha256: want, version: src.version.clone(), needs: Needs::default() });
        }
        out.emit(Event::Warn("the image on disk is not the signed one, downloading it again".into()));
        let _ = fs::remove_file(&target);
    }

    out.emit(Event::Step { id: "download", title: format!("Downloading {}", src.image) });
    let part = cache.join(format!("{}.part", src.image));
    download_part(src, &part, out)?;

    out.emit(Event::Step { id: "verify-image", title: "Checking the download".into() });
    let total = part.metadata().map(|m| m.len()).unwrap_or(0);
    let mut done = 0;
    let have = sha256_file(&part, |n| {
        done += n;
        out.emit(Event::Progress { done, total, unit: "bytes" });
    })?;
    if have != want {
        let _ = fs::remove_file(&part);
        return Err("the download does not match the signed checksum, so it was thrown away. Try again".into());
    }
    fs::rename(&part, &target).map_err(|e| format!("saving the image: {e}"))?;
    Ok(Fetched { path: target, sha256: want, version: src.version.clone(), needs: Needs::default() })
}

fn download_part(src: &Source, part: &Path, out: &mut dyn Sink) -> Result<(), String> {
    let have = part.metadata().map(|m| m.len()).unwrap_or(0);
    if !is_http(&src.base) {
        let from = local_dir(&src.base).join(&src.image);
        let mut f = File::open(&from).map_err(|e| format!("opening {}: {e}", from.display()))?;
        let total = f.metadata().map_err(|e| e.to_string())?.len();
        let start = if have <= total { have } else { 0 };
        f.seek(SeekFrom::Start(start)).map_err(|e| e.to_string())?;
        let w = open_part(part, start)?;
        return copy_with_progress(&mut f, w, start, total, out).map_err(Cut::text);
    }
    let url = format!("{}{}", src.base, src.image);
    let c = client()?;
    let (mut have, mut failed) = (have, 0);
    loop {
        let e = match attempt(&c, &url, have, part, out) {
            Ok(()) => return Ok(()),
            Err(Cut::Final(e)) => return Err(e),
            Err(Cut::Network(e)) => e,
        };
        let now = part.metadata().map(|m| m.len()).unwrap_or(0);
        failed = if now > have { 1 } else { failed + 1 };
        have = now;
        if failed >= ATTEMPTS {
            return Err(e);
        }
        out.emit(Event::Log(format!("{e}. Going on from byte {have}")));
        std::thread::sleep(if cfg!(test) { Duration::from_millis(1) } else { Duration::from_secs(1 << failed) });
    }
}

/// Why an attempt ended early.
enum Cut {
    /// asked again, the same may work
    Network(String),
    Final(String),
}

impl Cut {
    fn text(self) -> String {
        match self {
            Cut::Network(e) | Cut::Final(e) => e,
        }
    }
}

/// One request for the image from byte `have` on. What arrives stays in `part`, whatever happens.
fn attempt(c: &reqwest::blocking::Client, url: &str, have: u64, part: &Path, out: &mut dyn Sink) -> Result<(), Cut> {
    let mut req = c.get(url);
    if have > 0 {
        req = req.header("Range", format!("bytes={have}-"));
    }
    let mut r = req.send().map_err(|e| Cut::Network(format!("downloading the image: {e}")))?;
    let (start, total) = match r.status().as_u16() {
        206 => {
            let range = r.headers().get("content-range").and_then(|v| v.to_str().ok()).unwrap_or_default().to_string();
            if !range.starts_with(&format!("bytes {have}-")) {
                // another part than the one asked for: put behind what is there it would spoil both
                let _ = fs::remove_file(part);
                return Err(Cut::Network(format!("downloading the image: the server sent {range:?} instead of the part from byte {have}")));
            }
            let total = range.rsplit('/').next().and_then(|t| t.parse::<u64>().ok()).unwrap_or(have + r.content_length().unwrap_or(0));
            (have, total)
        }
        200 => (0, r.content_length().unwrap_or(0)),
        // everything already there: ask nothing more and let the checksum decide
        416 => return Ok(()),
        s @ (408 | 429 | 500..=599) => return Err(Cut::Network(format!("downloading the image: the server answered {s}"))),
        s => return Err(Cut::Final(format!("downloading the image: the server answered {s}"))),
    };
    let w = open_part(part, start).map_err(Cut::Final)?;
    copy_with_progress(&mut r, w, start, total, out)
}

fn open_part(part: &Path, start: u64) -> Result<File, String> {
    let mut f = OpenOptions::new().create(true).write(true).truncate(false).open(part).map_err(|e| format!("creating {}: {e}", part.display()))?;
    f.set_len(start).map_err(|e| e.to_string())?;
    f.seek(SeekFrom::Start(start)).map_err(|e| e.to_string())?;
    Ok(f)
}

fn copy_with_progress(from: &mut dyn Read, mut to: File, start: u64, total: u64, out: &mut dyn Sink) -> Result<(), Cut> {
    let mut buf = vec![0u8; 1 << 20];
    let mut done = start;
    let mut last = std::time::Instant::now();
    out.emit(Event::Progress { done, total, unit: "bytes" });
    loop {
        let n = from.read(&mut buf).map_err(|e| Cut::Network(format!("downloading the image: {e}")))?;
        if n == 0 {
            break;
        }
        to.write_all(&buf[..n]).map_err(|e| Cut::Final(format!("saving the image: {e}")))?;
        done += n as u64;
        if last.elapsed() >= Duration::from_millis(200) {
            out.emit(Event::Progress { done, total, unit: "bytes" });
            last = std::time::Instant::now();
        }
    }
    to.sync_all().map_err(|e| Cut::Final(format!("saving the image: {e}")))?;
    out.emit(Event::Progress { done, total: total.max(done), unit: "bytes" });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::event::Collect;

    fn release(tag: &str, draft: bool, prerelease: bool) -> serde_json::Value {
        serde_json::json!({"tag_name": tag, "draft": draft, "prerelease": prerelease})
    }
    fn picked(list: &[serde_json::Value], own: &str) -> Option<(String, Option<String>)> {
        pick_version(list, own).map(|c| (c.version, c.instead_of))
    }

    /// The list as GitHub gave it on 2026-12-22: 0.1.0 first, and 0.1.1 a pre-release.
    #[test]
    fn a_program_from_a_prerelease_fetches_its_own_installer() {
        let list = [release("installer-v0.1.0", false, false), release("installer-v0.1.1", false, true)];
        assert_eq!(picked(&list, "0.1.0"), Some(("0.1.0".into(), None)));
        assert_eq!(picked(&list, "0.1.1"), Some(("0.1.1".into(), None)));
        // not published (yet): the newest real one, and it is said
        assert_eq!(picked(&list, "0.1.2"), Some(("0.1.0".into(), Some("0.1.2".into()))));
        // a draft does not count as published
        let list = [release("installer-v0.1.2", true, false), release("installer-v0.1.0", false, false)];
        assert_eq!(picked(&list, "0.1.2"), Some(("0.1.0".into(), Some("0.1.2".into()))));
    }

    #[test]
    fn the_highest_real_release_wins_in_any_order() {
        let list = [
            release("core-beta1", false, false),
            release("installer-v0.9.0", false, false),
            release("installer-v0.12.0", true, false),
            release("installer-v0.10.0", false, false),
            release("installer-v0.11.0", false, true),
            release("installer-v0.13.0-test", false, false),
            release("system-v9.0.0", false, false),
        ];
        assert_eq!(picked(&list, "0.1.0"), Some(("0.10.0".into(), None)));
        assert_eq!(picked(&list, "0.10.0"), Some(("0.10.0".into(), None)));
        assert_eq!(picked(&[release("installer-vx.y", false, false)], "0.1.0"), None);
        assert_eq!(picked(&[release("installer-v0.1.1", false, true)], "0.1.0"), None);
        assert_eq!(picked(&[], "0.1.0"), None);
    }

    #[test]
    fn an_installer_far_down_the_list_is_found() {
        // 40 releases of other things come first: the old request for 30 did not reach the installer
        let mut list: Vec<_> = (0..39).map(|i| release(&format!("system-v0.1.{i}"), false, false)).collect();
        list.push(release("installer-v0.2.0", false, false));
        let mut asked = vec![];
        let got = all_pages(|p| {
            asked.push(p);
            Ok(list.clone())
        })
        .unwrap();
        assert_eq!((got.len(), asked), (40, vec![1]));
        assert_eq!(picked(&got, "0.1.0"), Some(("0.2.0".into(), None)));
        // and on the third page
        let full: Vec<_> = (0..PER_PAGE).map(|i| release(&format!("system-v0.1.{i}"), false, false)).collect();
        let got = all_pages(|p| Ok(if p < 3 { full.clone() } else { list.clone() })).unwrap();
        assert_eq!(got.len(), 2 * PER_PAGE + 40);
        assert_eq!(picked(&got, "0.1.0"), Some(("0.2.0".into(), None)));
        assert!(all_pages(|_| Err("no answer".into())).is_err());
    }

    /// SYSTEM_VERSION or FIRST_WITH_LIST as anathema-rootapply has it (this program does not link that crate).
    fn anathema_rootapply_version(name: &str) -> &'static str {
        include_str!("../../anathema-rootapply/src/lib.rs").split(&format!("pub const {name}: &str = \"")).nth(1).unwrap().split('"').next().unwrap()
    }

    /// The release of an installer carries one version everywhere. The system it installs has its own, which is never
    /// older, or a fresh install would be offered an older update.
    #[test]
    fn every_part_of_the_installer_has_this_version() {
        let v = OWN_VERSION;
        let (system, listed) = (anathema_rootapply_version("SYSTEM_VERSION"), anathema_rootapply_version("FIRST_WITH_LIST"));
        let number = |v: &str| v.split('.').map(|n| n.parse::<u32>().unwrap()).collect::<Vec<_>>();
        assert!(number(system) >= number(v), "the installed system ({system}) is older than the installer ({v})");
        // while a release is being made the installer's number follows last; more than one step apart, and a fresh install
        // would miss the updates in between (it was 0.2.0 beside 0.1.2)
        assert!(system == v || number(system) == [&number(v)[..2], &[number(v)[2] + 1][..]].concat(), "the installed system ({system}) is not the installer's ({v}) nor the next one");
        assert!(number(listed) <= number(system), "{listed}, {system}");
        for (file, text, line) in [
            ("linux", include_str!("../../../installers/linux/Cargo.toml"), format!("version = \"{v}\"")),
            ("macos", include_str!("../../../installers/macos/make-app.sh"), format!("VERSION=\"${{VERSION:-{v}}}\"")),
            ("windows", include_str!("../../../installers/windows/App/Anathema.App.csproj"), format!("<Version>{v}</Version>")),
            ("windows build", include_str!("../../../installers/windows/build.ps1"), format!("[string]$Version = \"{v}\"")),
            // these read the number where it is, and have none of their own
            ("the installed system (pipeline)", include_str!("../../../tools/m27/r273/pipeline/45-companion.sh"), "\nSYSTEM_VERSION=$(sed -n 's/^pub const SYSTEM_VERSION: &str = ".into()),
            ("the floor of system updates", include_str!("../../../tools/release/system-update.sh"), "\nBOOT_FROM=$(sed -n 's/^pub const FIRST_WITH_LIST: &str = ".into()),
            ("the image from a bundle", include_str!("../../../tools/m27/gui/image/pack-from-bundle.sh"), "[ \"${release%%-*}\" = \"$want\" ] || ".into()),
            ("the release workflow", include_str!("../../../.github/workflows/installer-release.yml"), "== \"$system\" || -n ${BASH_REMATCH[2]} ]] || ".into()),
            // the Xcode project has the number written in: change it together with SYSTEM_VERSION
            ("the companion app", include_str!("../../../apps/companion/Anathema.xcodeproj/project.pbxproj"), format!("MARKETING_VERSION = {system};")),
            ("image", include_str!("../../../tools/m27/gui/installer/Cargo.toml"), format!("version = \"{v}\"")),
            ("image loader", include_str!("../../../tools/m27/gui/stub/Cargo.toml"), format!("version = \"{v}\"")),
        ] {
            assert!(text.contains(&line), "{file} is not {v}");
        }
    }

    #[test]
    fn asset_names() {
        assert_eq!(image_name("0.1.0"), "anathema-online-installer-0.1.0-x86_64.img.zst");
        assert!(release_base("0.1.0").ends_with("/installer-v0.1.0/"));
    }

    #[test]
    fn resume_continues_a_part_file() {
        let dir = tempfile::tempdir().unwrap();
        let src_dir = dir.path().join("src");
        fs::create_dir(&src_dir).unwrap();
        let data: Vec<u8> = (0..3_000_000u32).map(|i| (i % 251) as u8).collect();
        fs::write(src_dir.join("a.img"), &data).unwrap();
        let part = dir.path().join("a.img.part");
        fs::write(&part, &data[..1_234_567]).unwrap();
        let src = Source { base: src_dir.display().to_string(), version: "0.1.0".into(), image: "a.img".into() };
        let mut sink = Collect::default();
        download_part(&src, &part, &mut sink).unwrap();
        assert_eq!(fs::read(&part).unwrap(), data);
    }

    /// A server that gives each connection the next of these answers: the head without its first line's version, the bytes
    /// it sends, and whether it then says nothing more without closing. Gives the Range of every request.
    fn server(answers: Vec<(String, Vec<u8>, bool)>) -> (String, std::sync::mpsc::Receiver<String>) {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}/", l.local_addr().unwrap());
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut open = vec![];
            for (head, body, silent) in answers {
                let (mut s, _) = l.accept().unwrap();
                let (mut req, mut b) = (vec![], [0u8; 1]);
                while !req.ends_with(b"\r\n\r\n") && s.read(&mut b).unwrap_or(0) == 1 {
                    req.push(b[0]);
                }
                let req = String::from_utf8_lossy(&req).to_lowercase();
                let _ = tx.send(req.lines().find_map(|l| l.strip_prefix("range: ")).unwrap_or("").to_string());
                let _ = s.write_all(format!("HTTP/1.1 {head}\r\nconnection: close\r\n\r\n").as_bytes()).and_then(|_| s.write_all(&body));
                if silent {
                    open.push(s);
                }
            }
            std::thread::sleep(SILENCE * 10);
        });
        (base, rx)
    }

    fn get(base: String, start: &[u8]) -> (Result<(), String>, Vec<u8>) {
        let dir = tempfile::tempdir().unwrap();
        let part = dir.path().join("a.img.part");
        if !start.is_empty() {
            fs::write(&part, start).unwrap();
        }
        let src = Source { base, version: "0.1.0".into(), image: "a.img".into() };
        let r = download_part(&src, &part, &mut Collect::default());
        (r, fs::read(&part).unwrap_or_default())
    }

    /// The network goes away without a word: it was waited for without an end.
    #[test]
    fn a_silent_or_broken_connection_goes_on_where_it_stopped() {
        let (base, asked) = server(vec![
            ("200 OK\r\ncontent-length: 10".into(), b"abcd".to_vec(), true),
            ("503 Busy\r\ncontent-length: 0".into(), vec![], false),
            ("206 Partial Content\r\ncontent-range: bytes 4-9/10\r\ncontent-length: 6".into(), b"ef".to_vec(), false),
            ("206 Partial Content\r\ncontent-range: bytes 6-9/10\r\ncontent-length: 4".into(), b"ghij".to_vec(), false),
        ]);
        let t = std::time::Instant::now();
        let (r, got) = get(base, b"");
        r.unwrap();
        assert_eq!(got, b"abcdefghij");
        assert_eq!(asked.try_iter().collect::<Vec<_>>(), ["", "bytes=4-", "bytes=4-", "bytes=6-"]);
        assert!(t.elapsed() < SILENCE * 5, "{:?}", t.elapsed());
    }

    #[test]
    fn it_gives_up_in_the_end_and_at_once_when_the_file_is_not_there() {
        let (base, asked) = server((0..9).map(|_| ("503 Busy\r\ncontent-length: 0".into(), vec![], false)).collect());
        let (r, got) = get(base, b"abc");
        assert!(r.unwrap_err().contains("503"));
        assert_eq!((got.as_slice(), asked.try_iter().count()), (&b"abc"[..], ATTEMPTS as usize), "what was there is kept");
        let (base, asked) = server((0..9).map(|_| ("404 Not Found\r\ncontent-length: 0".into(), vec![], false)).collect());
        assert!(get(base, b"").0.unwrap_err().contains("404"));
        assert_eq!(asked.try_iter().count(), 1);
    }

    #[test]
    fn another_part_than_the_one_asked_for_is_not_taken() {
        let (base, asked) = server(vec![
            ("206 Partial Content\r\ncontent-range: bytes 0-9/10\r\ncontent-length: 10".into(), b"abcdefghij".to_vec(), false),
            ("200 OK\r\ncontent-length: 10".into(), b"abcdefghij".to_vec(), false),
        ]);
        let (r, got) = get(base, b"abc");
        r.unwrap();
        assert_eq!(got, b"abcdefghij");
        assert_eq!(asked.try_iter().collect::<Vec<_>>(), ["bytes=3-", ""]);
    }
}
