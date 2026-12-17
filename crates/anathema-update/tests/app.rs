#![cfg(unix)]
//! Self-update of Anathema.app: the signed app release, the unpack rules, the swap and its recovery.
mod common;
use anathema_update::app::{ProcessRunner, Runner};
use anathema_update::updater::{Outcome, Updater};
use common::*;
use serde_json::{json, Value};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

const ID: &str = "net.summyt.anathema";
const ROLLED_BACK_MSG: &str = "The new version of the app did not start, so the previous one was put back.";

// ------------------------------------------------------------------ fixtures

fn info_plist(id: &str, version: &str) -> Vec<u8> {
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<plist version=\"1.0\"><dict><key>CFBundleIdentifier</key><string>{id}</string>\
         <key>CFBundleShortVersionString</key><string>{version}</string></dict></plist>\n"
    )
    .into_bytes()
}

struct Entry {
    name: String,
    kind: tar::EntryType,
    mode: u32,
    link: String,
    data: Vec<u8>,
    /// a size in the header that differs from the data
    claim: Option<u64>,
}

fn entry(name: &str, kind: tar::EntryType) -> Entry {
    Entry { name: name.into(), kind, mode: 0o644, link: String::new(), data: Vec::new(), claim: None }
}
fn dir(name: &str) -> Entry {
    Entry { mode: 0o755, ..entry(name, tar::EntryType::Directory) }
}
fn file(name: &str, mode: u32, data: &[u8]) -> Entry {
    Entry { mode, data: data.to_vec(), ..entry(name, tar::EntryType::Regular) }
}
fn symlink(name: &str, to: &str) -> Entry {
    Entry { link: to.into(), ..entry(name, tar::EntryType::Symlink) }
}

/// Header bytes are filled by hand: tar::Builder refuses the hostile names these tests need.
fn tar_of(entries: &[Entry]) -> Vec<u8> {
    let mut out = Vec::new();
    for e in entries {
        let mut h = tar::Header::new_ustar();
        h.as_old_mut().name[..e.name.len()].copy_from_slice(e.name.as_bytes());
        h.as_old_mut().linkname[..e.link.len()].copy_from_slice(e.link.as_bytes());
        h.set_entry_type(e.kind);
        h.set_mode(e.mode);
        h.set_size(e.claim.unwrap_or(e.data.len() as u64));
        h.set_uid(0);
        h.set_gid(0);
        h.set_cksum();
        out.extend_from_slice(h.as_bytes());
        out.extend_from_slice(&e.data);
        out.resize(out.len().div_ceil(512) * 512, 0);
    }
    out.resize(out.len() + 1024, 0);
    out
}

fn bundle(version: &str, id: &str) -> Vec<Entry> {
    vec![
        dir("Anathema.app/"),
        dir("Anathema.app/Contents/"),
        file("Anathema.app/Contents/Info.plist", 0o644, &info_plist(id, version)),
        dir("Anathema.app/Contents/MacOS/"),
        file("Anathema.app/Contents/MacOS/Anathema", 0o755, format!("app {version}").as_bytes()),
        file("Anathema.app/Contents/MacOS/anathema-update-helper", 0o755, format!("helper {version}").as_bytes()),
    ]
}

fn app_manifest(version: &str, min_from: Option<&str>, tar: &[u8]) -> Value {
    let mut m = json!({"format":1,"kind":"app","version":version,"released":"2026-12-16","notes":"n",
        "files":[{"name":"Anathema.app.tar","target":"app:Anathema.app","component":"app","sha256":sha_hex(tar),"size":tar.len()}]});
    if let Some(mf) = min_from {
        m["min_from"] = json!(mf);
    }
    m
}

#[derive(Default)]
struct Fake {
    calls: Mutex<Vec<PathBuf>>,
    /// the executable whose self check fails
    fail: Option<&'static str>,
    /// the rename that fails: by the source or destination file name
    fail_rename: Option<(&'static str, &'static str)>,
    /// what was in /Applications when the first self check ran
    apps_at_check: Mutex<Option<Vec<String>>>,
    /// whether the launch marker was still there each time app-pending.json was removed
    marker_at_pending_removal: Mutex<Vec<bool>>,
}

impl Runner for Fake {
    fn self_check(&self, exe: &Path, timeout: Duration) -> Result<(), String> {
        assert_eq!(timeout, Duration::from_secs(60));
        self.calls.lock().unwrap().push(exe.to_path_buf());
        let root = exe.ancestors().find(|a| a.ends_with("root")).unwrap();
        self.apps_at_check.lock().unwrap().get_or_insert_with(|| {
            fs::read_dir(root.join("Applications")).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect()
        });
        let name = exe.file_name().unwrap().to_str().unwrap();
        if self.fail == Some(name) {
            return Err(format!("{name} exited with 1"));
        }
        Ok(())
    }

    fn rename(&self, from: &Path, to: &Path) -> std::io::Result<()> {
        let name = |p: &Path| p.file_name().unwrap().to_str().unwrap().to_string();
        if self.fail_rename.is_some_and(|(f, t)| name(from) == f && name(to) == t) {
            return Err(std::io::Error::other("injected rename failure"));
        }
        fs::rename(from, to)
    }

    fn remove_pending(&self, pending: &Path) -> std::io::Result<()> {
        let marker = pending.with_file_name("requests").join(".launched");
        self.marker_at_pending_removal.lock().unwrap().push(marker.exists());
        fs::remove_file(pending)
    }
}

struct Rig {
    env: Env,
    esp: Opener,
    runner: Fake,
}

impl Rig {
    fn new() -> Rig {
        let r = Rig { env: Env::new(), esp: Opener::new(standard_image()), runner: Fake::default() };
        r.install_app("0.1.0");
        fs::create_dir_all(r.helper().parent().unwrap()).unwrap();
        fs::write(r.helper(), "helper 0.1.0").unwrap();
        fs::create_dir_all(r.requests()).unwrap();
        r
    }
    fn apps(&self) -> PathBuf {
        self.env.root().join("Applications")
    }
    fn app(&self) -> PathBuf {
        self.apps().join("Anathema.app")
    }
    fn requests(&self) -> PathBuf {
        self.env.root().join("Library/Anathema/Updates/requests")
    }
    fn marker(&self) -> PathBuf {
        self.requests().join(".launched")
    }
    /// where the helper that launchd runs is installed
    fn helper(&self) -> PathBuf {
        self.env.root().join("Library/Anathema/anathema-update-helper")
    }
    fn work(&self) -> PathBuf {
        self.env.root().join("Library/Anathema/Updates/work")
    }
    fn helper_text(&self) -> String {
        fs::read_to_string(self.helper()).unwrap()
    }
    fn pending(&self) -> PathBuf {
        self.env.root().join("Library/Anathema/Updates/app-pending.json")
    }
    /// where the previous app waits until the new one has started
    fn previous(&self) -> PathBuf {
        self.work().join("app-previous")
    }
    fn app_version(&self) -> PathBuf {
        self.env.root().join("Library/Anathema/app-version")
    }
    fn app_version_text(&self) -> String {
        fs::read_to_string(self.app_version()).unwrap().trim().to_string()
    }
    fn install_app(&self, version: &str) {
        fs::create_dir_all(self.app().join("Contents/MacOS")).unwrap();
        fs::write(self.app().join("Contents/Info.plist"), info_plist(ID, version)).unwrap();
        fs::write(self.app().join("Contents/MacOS/Anathema"), format!("app {version}")).unwrap();
    }
    fn running(&self, dir: &Path) -> String {
        fs::read_to_string(dir.join("Contents/MacOS/Anathema")).unwrap()
    }
    fn stage_manifest(&self, m: &Value, tar: &[u8]) -> PathBuf {
        let d = self.env.staged("app");
        let _ = fs::remove_dir_all(&d);
        write_update(&d, &serde_json::to_vec(m).unwrap(), &[]);
        fs::write(d.join("Anathema.app.tar"), tar).unwrap();
        d
    }
    fn stage(&self, version: &str, entries: &[Entry]) -> PathBuf {
        let t = tar_of(entries);
        self.stage_manifest(&app_manifest(version, None, &t), &t)
    }
    fn updater(&self) -> Updater<'_> {
        let mut u = Updater::new(self.env.root(), key().verifying_key(), &self.esp);
        u.runner = &self.runner;
        u.launch_wait = Duration::from_millis(300);
        u
    }
    fn apply(&self, staged: &Path) -> Outcome {
        self.updater().apply_app(staged.to_str().unwrap())
    }
    /// Applies while "the new app" writes the marker once the status asks for the relaunch.
    fn apply_and_launch(&self, staged: &Path, content: &str) -> (Outcome, Option<Value>) {
        let status = self.env.root().join("Library/Anathema/Updates/status.json");
        let (marker, pending, content) = (self.marker(), self.pending(), content.to_string());
        let seen = std::thread::spawn(move || {
            let start = Instant::now();
            while start.elapsed() < Duration::from_secs(20) {
                let s: Option<Value> = fs::read(&status).ok().and_then(|b| serde_json::from_slice(&b).ok());
                if s.as_ref().is_some_and(|s| s["state"] == "relaunch") {
                    let p: Value = serde_json::from_slice(&fs::read(&pending).unwrap()).unwrap();
                    assert_eq!(s.unwrap()["action"], "apply-app");
                    fs::write(&marker, content).unwrap();
                    return Some(p);
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            None
        });
        let mut u = self.updater();
        u.launch_wait = Duration::from_secs(if self.runner.fail.is_some() { 1 } else { 5 });
        let o = u.apply_app(staged.to_str().unwrap());
        (o, seen.join().unwrap())
    }
    fn message(&self) -> String {
        self.env.status()["message"].as_str().unwrap().to_string()
    }
    /// Failed, the old app still in place, nothing left over.
    fn assert_untouched(&self, why: &str) {
        assert_eq!(self.env.status()["state"], "failed", "{why}");
        assert_eq!(self.env.status()["action"], "apply-app", "{why}");
        assert_eq!(self.running(&self.app()), "app 0.1.0", "{why}");
        assert_eq!(fs::read_dir(self.apps()).unwrap().count(), 1, "{why}: only the app in /Applications");
        assert!(!self.previous().exists(), "{why}");
        assert!(!self.pending().exists(), "{why}");
        assert_eq!(self.helper_text(), "helper 0.1.0", "{why}: the old helper stays");
        assert!(!self.work().join("app").exists(), "{why}: no staging left");
    }
}

// ------------------------------------------------------------------- success

#[test]
fn a_good_update_swaps_waits_for_the_new_app_and_finishes() {
    let r = Rig::new();
    let mut b = bundle("0.2.0", ID);
    b.push(file("Anathema.app/Contents/MacOS/loose", 0o6777, b"x"));
    b.push(dir("Anathema.app/Contents/Frameworks/"));
    b.push(symlink("Anathema.app/Contents/Frameworks/link", "../MacOS/Anathema"));
    // whatever else is in /Applications is not ours to delete, but an older previous app is
    fs::create_dir_all(r.apps().join(".Anathema.app.new/junk")).unwrap();
    fs::create_dir_all(r.apps().join(".Anathema.app.prev/older")).unwrap();
    fs::create_dir_all(r.previous().join("older")).unwrap();
    fs::set_permissions(r.work(), fs::Permissions::from_mode(0o700)).unwrap();
    let staged = r.stage("0.2.0", &b);
    let (o, pending) = r.apply_and_launch(&staged, "0.2.0\n");
    assert_eq!(o, Outcome::Done, "{}", r.message());
    let pending = pending.unwrap();
    assert_eq!((&pending["version"], &pending["previous"]), (&json!("0.2.0"), &json!("0.1.0")));
    assert_eq!(pending["session"], json!(r.updater().session));
    assert_eq!(r.app_version_text(), "0.2.0");
    assert_eq!(r.env.status()["state"], "done");
    assert_eq!(r.env.status()["version"], "0.2.0");
    assert_eq!(r.running(&r.app()), "app 0.2.0");
    assert_eq!(r.running(&r.previous()), "app 0.1.0");
    assert!(!r.previous().join("older").exists());
    assert!(r.apps().join(".Anathema.app.new/junk").exists() && r.apps().join(".Anathema.app.prev/older").exists());
    assert!(!r.app().join("junk").exists());
    assert!(!r.marker().exists() && !r.pending().exists());
    let mode = |p: &str| fs::metadata(r.app().join(p)).unwrap().permissions().mode() & 0o7777;
    assert_eq!(mode("Contents/MacOS/Anathema"), 0o755);
    assert_eq!(mode("Contents/Info.plist"), 0o644);
    assert_eq!(mode("Contents/MacOS/loose"), 0o755, "setuid, setgid, sticky and group or other write are stripped");
    assert_eq!(fs::read_link(r.app().join("Contents/Frameworks/link")).unwrap(), Path::new("../MacOS/Anathema"));
    // both self checks ran in the root only work folder, before anything was put in /Applications
    let calls = r.runner.calls.lock().unwrap().clone();
    let new = r.work().join("app/Anathema.app/Contents/MacOS");
    assert_eq!(calls, vec![new.join("Anathema"), new.join("anathema-update-helper")]);
    let mut seen = r.runner.apps_at_check.lock().unwrap().clone().unwrap();
    seen.sort();
    assert_eq!(seen, vec![".Anathema.app.new", ".Anathema.app.prev", "Anathema.app"], "only what was there before");
    assert_eq!(fs::metadata(r.work()).unwrap().permissions().mode() & 0o777, 0o700);
    assert!(!r.work().join("app").exists());
    // the new helper is installed where launchd runs it from
    assert_eq!(r.helper_text(), "helper 0.2.0");
    assert_eq!(fs::metadata(r.helper()).unwrap().permissions().mode() & 0o7777, 0o755);
    // the boot partition was never opened for writing
    assert_eq!(r.esp.writes.load(std::sync::atomic::Ordering::SeqCst), 0);
}

#[test]
fn a_binary_info_plist_is_read_too() {
    let r = Rig::new();
    let mut d = plist::Dictionary::new();
    d.insert("CFBundleShortVersionString".into(), "0.3.0".into());
    plist::Value::Dictionary(d).to_file_binary(r.app().join("Contents/Info.plist")).unwrap();
    assert_eq!(r.apply(&r.stage("0.2.0", &bundle("0.2.0", ID))), Outcome::Failed);
    assert!(r.message().contains("not newer than the installed 0.3.0"), "{}", r.message());
}

#[test]
fn a_request_in_the_queue_runs_it() {
    let r = Rig::new();
    let staged = r.stage("0.2.0", &bundle("0.2.0", ID));
    fs::write(r.requests().join("1.json"), json!({"action":"apply-app","staged":staged}).to_string()).unwrap();
    // nobody starts the new app here
    assert_eq!(r.updater().process_queue(), vec![Outcome::Failed]);
    assert_eq!(r.message(), ROLLED_BACK_MSG);
    fs::write(r.requests().join("2.json"), r#"{"action":"apply-app"}"#).unwrap();
    assert_eq!(r.updater().process_queue(), vec![Outcome::Failed]);
    assert_eq!(r.message(), "That request was not understood.");
}

// ------------------------------------------------------- the new app is silent

#[test]
fn an_app_that_never_starts_is_swapped_back() {
    let r = Rig::new();
    let staged = r.stage("0.2.0", &bundle("0.2.0", ID));
    assert_eq!(r.apply(&staged), Outcome::Failed);
    assert_eq!(r.message(), ROLLED_BACK_MSG);
    r.assert_untouched("timeout");
}

#[test]
fn a_marker_for_another_version_or_from_before_does_not_count() {
    let r = Rig::new();
    let staged = r.stage("0.2.0", &bundle("0.2.0", ID));
    fs::write(r.marker(), "0.2.0").unwrap(); // left over from before the swap
    assert_eq!(r.apply(&staged), Outcome::Failed);
    assert!(!r.marker().exists(), "a marker is always removed");
    let (o, _) = r.apply_and_launch_wrong(&staged);
    assert_eq!(o, Outcome::Failed);
    assert!(!r.marker().exists());
    r.assert_untouched("wrong version");
}

impl Rig {
    fn apply_and_launch_wrong(&self, staged: &Path) -> (Outcome, ()) {
        let marker = self.marker();
        let t = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(150));
            fs::write(marker, "0.1.0").unwrap();
        });
        let o = self.apply(staged);
        t.join().unwrap();
        (o, ())
    }
}

// ------------------------------------------------------------ refused releases

#[test]
fn refuses_what_does_not_verify() {
    let r = Rig::new();
    let t = tar_of(&bundle("0.2.0", ID));
    let good = app_manifest("0.2.0", None, &t);

    let staged = r.stage_manifest(&good, &t);
    fs::write(staged.join("manifest.json.sig"), sign_b64(b"other")).unwrap();
    assert_eq!(r.apply(&staged), Outcome::Failed);
    assert!(r.message().contains("not trusted"), "{}", r.message());
    r.assert_untouched("signature");

    let mut flipped = t.clone();
    flipped[600] ^= 1;
    assert_eq!(r.apply(&r.stage_manifest(&good, &flipped)), Outcome::Failed);
    assert!(r.message().contains("does not match the signed manifest"), "{}", r.message());
    r.assert_untouched("sha256");

    assert_eq!(r.apply(&r.stage_manifest(&good, &t[..t.len() - 512])), Outcome::Failed);
    r.assert_untouched("size");

    assert_eq!(r.apply(Path::new("relative/dir")), Outcome::Failed);
    r.assert_untouched("relative");
    assert!(r.runner.calls.lock().unwrap().is_empty());
}

#[test]
fn refuses_old_versions_and_honours_min_from() {
    let r = Rig::new();
    for v in ["0.1.0", "0.0.9"] {
        assert_eq!(r.apply(&r.stage(v, &bundle(v, ID))), Outcome::Failed);
        assert!(r.message().contains("not newer"), "{}", r.message());
        r.assert_untouched(v);
    }
    let t = tar_of(&bundle("0.3.0", ID));
    assert_eq!(r.apply(&r.stage_manifest(&app_manifest("0.3.0", Some("0.2.0"), &t), &t)), Outcome::Failed);
    assert!(r.message().contains("needs 0.2.0 or newer"), "{}", r.message());
    r.assert_untouched("min_from");
}

#[test]
fn system_and_app_updates_cannot_be_swapped_for_each_other() {
    let r = Rig::new();
    let sys = r.env.staged("sys");
    write_update(&sys, &manifest_json("0.2.0", None, &standard_update()), &standard_update());
    assert_eq!(r.apply(&sys), Outcome::Failed);
    assert!(r.message().contains("not an app update"), "{}", r.message());
    r.assert_untouched("system manifest");

    let before = snapshot(&r.esp.mem);
    let staged = r.stage("0.2.0", &bundle("0.2.0", ID));
    assert_eq!(r.updater().apply(staged.to_str().unwrap()), Outcome::Failed);
    assert!(r.message().contains("not a system update"), "{}", r.message());
    assert_eq!(snapshot(&r.esp.mem), before);
    assert_eq!(r.running(&r.app()), "app 0.1.0");
}

// ----------------------------------------------------------------- the unpack

fn bad_unpack(extra: Vec<Entry>, why: &str) {
    let r = Rig::new();
    let mut b = bundle("0.2.0", ID);
    b.extend(extra);
    assert_eq!(r.apply(&r.stage("0.2.0", &b)), Outcome::Failed, "{why}");
    assert!(r.message().contains("unpacked"), "{why}: {}", r.message());
    r.assert_untouched(why);
    assert!(r.runner.calls.lock().unwrap().is_empty(), "{why}: nothing from it is run");
    for p in ["evil", "Applications/evil", "Library/Anathema/Updates/work/evil"] {
        assert!(fs::symlink_metadata(r.env.root().join(p)).is_err(), "{why}: {p}");
    }
}

#[test]
fn rejects_entries_outside_the_bundle() {
    for name in [
        "evil",
        "Other.app/x",
        "Anathema.apps/x",
        "/tmp/evil",
        "Anathema.app/../evil",
        "Anathema.app/Contents/../../evil",
        "../evil",
        "./Anathema.app/x",
        "Anathema.app/./x",
        "Anathema.app//x",
    ] {
        bad_unpack(vec![file(name, 0o644, b"x")], name);
    }
    bad_unpack(vec![dir("evil/")], "a directory outside");
    bad_unpack(vec![symlink("Anathema.app", "/")], "the bundle itself as a symlink");
}

#[test]
fn rejects_links_and_devices() {
    let hard = Entry { link: "Anathema.app/Contents/Info.plist".into(), ..entry("Anathema.app/hard", tar::EntryType::Link) };
    bad_unpack(vec![hard], "hard link");
    for (k, why) in [(tar::EntryType::Char, "char"), (tar::EntryType::Block, "block"), (tar::EntryType::Fifo, "fifo"), (tar::EntryType::GNUSparse, "sparse")] {
        bad_unpack(vec![entry("Anathema.app/dev", k)], why);
    }
}

#[test]
fn rejects_symlinks_that_leave_the_bundle() {
    for to in ["/etc/passwd", "../..", "../../.Anathema.app.new/Contents", "Contents/../..", ""] {
        bad_unpack(vec![symlink("Anathema.app/l", to)], to);
    }
    // lexically fine, but it leaves through another link
    bad_unpack(vec![symlink("Anathema.app/here", "."), symlink("Anathema.app/out", "here/..")], "through a chain");
    bad_unpack(vec![symlink("Anathema.app/a", "b"), symlink("Anathema.app/b", "a")], "a loop");
}

#[test]
fn rejects_writing_through_a_symlink() {
    bad_unpack(vec![symlink("Anathema.app/m", "Contents/MacOS"), file("Anathema.app/m/x", 0o755, b"x")], "file below a link");
    bad_unpack(vec![symlink("Anathema.app/m", "Contents/MacOS"), dir("Anathema.app/m/d/")], "directory below a link");
    bad_unpack(vec![symlink("Anathema.app/m", "Contents/MacOS"), dir("Anathema.app/m/")], "directory over a link");
    bad_unpack(vec![symlink("Anathema.app/f", "Contents/Info.plist"), file("Anathema.app/f", 0o644, b"x")], "file over a link");
    bad_unpack(vec![file("Anathema.app/Contents/Info.plist", 0o644, b"x")], "the same file twice");
}

#[test]
fn rejects_oversize_and_too_many_entries() {
    let huge = Entry { claim: Some(512 * 1024 * 1024), ..entry("Anathema.app/huge", tar::EntryType::Regular) };
    bad_unpack(vec![huge], "over 512 MiB in total");
    bad_unpack((0..3995).map(|i| file(&format!("Anathema.app/f{i}"), 0o644, b"")).collect(), "4001 entries");
    let r = Rig::new();
    let mut b = bundle("0.2.0", ID);
    b.extend((0..3994).map(|i| file(&format!("Anathema.app/f{i}"), 0o644, b"")));
    assert_eq!(r.apply(&r.stage("0.2.0", &b)), Outcome::Failed);
    assert_eq!(r.message(), ROLLED_BACK_MSG, "4000 entries are fine");
}

// --------------------------------------------------- the checks before the swap

#[test]
fn the_new_info_plist_must_be_ours_and_the_announced_version() {
    for (id, v, why) in [("net.example.other", "0.2.0", "identifier"), (ID, "0.2.1", "version")] {
        let r = Rig::new();
        assert_eq!(r.apply(&r.stage("0.2.0", &bundle(v, id))), Outcome::Failed, "{why}");
        r.assert_untouched(why);
        assert!(r.runner.calls.lock().unwrap().is_empty());
    }
}

#[test]
fn a_failing_self_check_stops_before_the_swap() {
    for exe in ["Anathema", "anathema-update-helper"] {
        let mut r = Rig::new();
        r.runner.fail = Some(exe);
        assert_eq!(r.apply(&r.stage("0.2.0", &bundle("0.2.0", ID))), Outcome::Failed);
        assert!(r.message().contains("self check"), "{}", r.message());
        r.assert_untouched(exe);
    }
}

#[test]
fn a_failed_rename_leaves_the_old_app() {
    for (from, to) in [
        ("Anathema.app", "app-previous"), // the old app out of /Applications
        ("Anathema.app", "Anathema.app"),  // the new app out of the work folder, e.g. another volume
    ] {
        let mut r = Rig::new();
        r.runner.fail_rename = Some((from, to));
        assert_eq!(r.apply(&r.stage("0.2.0", &bundle("0.2.0", ID))), Outcome::Failed, "{from} {to}");
        assert!(r.message().contains("could not be put in place"), "{}", r.message());
        r.assert_untouched(&format!("{from} {to}"));
    }
}

// ------------------------------------------------------------- request owners

fn mkfifo(p: &Path) {
    let c = std::ffi::CString::new(p.to_str().unwrap()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
}

#[test]
fn requests_from_other_users_are_thrown_away() {
    use std::os::unix::fs::MetadataExt;
    let r = Rig::new();
    let staged = r.stage("0.2.0", &bundle("0.2.0", ID));
    let req = r.requests().join("1.json");
    fs::write(&req, json!({"action":"apply-app","staged":staged}).to_string()).unwrap();
    let uid = fs::metadata(&req).unwrap().uid();
    let asked = Mutex::new(Vec::new());
    let nobody = |u: u32| {
        asked.lock().unwrap().push(u);
        false
    };
    let mut u = r.updater();
    u.owner_ok = &nobody;
    assert_eq!(u.process_queue(), vec![Outcome::Nothing]);
    assert_eq!(*asked.lock().unwrap(), vec![uid]);
    assert!(!req.exists() && r.runner.calls.lock().unwrap().is_empty());

    // nor does their marker count, though it goes away like any other
    crash_state(&r, true);
    fs::write(r.marker(), "0.2.0").unwrap();
    u.process_queue();
    assert!(r.pending().exists() && !r.marker().exists());
}

#[test]
fn a_fifo_never_blocks_the_helper() {
    let r = Rig::new();
    mkfifo(&r.requests().join("1.json"));
    mkfifo(&r.marker());
    crash_state(&r, true);
    assert_eq!(r.updater().process_queue(), vec![Outcome::Nothing]);
    assert_eq!(fs::read_dir(r.requests()).unwrap().count(), 0);
    assert!(r.pending().exists());
}

#[test]
fn only_root_and_admins_may_ask() {
    use anathema_update::app::admin_or_root;
    assert!(admin_or_root(0));
    assert!(!admin_or_root(3_999_999_999));
    if cfg!(target_os = "macos") {
        let out = |a: &str| String::from_utf8(std::process::Command::new("id").arg(a).output().unwrap().stdout).unwrap();
        let uid: u32 = out("-u").trim().parse().unwrap();
        assert_eq!(admin_or_root(uid), out("-Gn").split_whitespace().any(|g| g == "admin"));
    }
}

#[test]
fn process_runner_wants_exit_zero_in_time() {
    let t = tempfile::tempdir().unwrap();
    let script = |name: &str, body: &str| {
        let p = t.path().join(name);
        fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
        fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
        p
    };
    let run = |p: &Path, s: u64| ProcessRunner.self_check(p, Duration::from_secs(s));
    run(&script("ok", "test \"$1\" = --self-check"), 20).unwrap();
    assert!(run(&script("bad", "exit 3"), 20).is_err());
    let start = Instant::now();
    assert!(run(&script("hang", "exec sleep 30"), 1).is_err());
    assert!(start.elapsed() < Duration::from_secs(15));
    assert!(run(&t.path().join("missing"), 1).is_err());
}

// ------------------------------------------------------------- crash recovery

fn crash_state(r: &Rig, app_there: bool) {
    fs::create_dir_all(r.pending().parent().unwrap()).unwrap();
    fs::write(r.pending(), r#"{"version":"0.2.0","previous":"0.1.0"}"#).unwrap();
    if !app_there {
        fs::create_dir_all(r.work()).unwrap();
        fs::rename(r.app(), r.previous()).unwrap();
    }
}

/// The swap happened in the boot "one", and nobody has heard from the new app.
fn swapped_state(r: &Rig) {
    fs::create_dir_all(r.work()).unwrap();
    fs::rename(r.app(), r.previous()).unwrap();
    r.install_app("0.2.0");
    fs::write(r.work().join("helper-0.2.0"), "helper 0.2.0").unwrap();
    fs::write(r.pending(), r#"{"version":"0.2.0","previous":"0.1.0","session":"one"}"#).unwrap();
}

fn booted<'a>(r: &'a Rig, session: &str) -> Updater<'a> {
    let mut u = r.updater();
    u.session = session.into();
    u
}

#[test]
fn a_new_app_still_silent_after_a_restart_is_swapped_back() {
    let r = Rig::new();
    swapped_state(&r);
    booted(&r, "one").process_queue();
    assert_eq!(r.running(&r.app()), "app 0.2.0", "same boot: it may still start");
    assert!(r.pending().exists());
    booted(&r, "two").process_queue();
    assert_eq!(r.running(&r.app()), "app 0.1.0");
    assert_eq!(r.env.status()["state"], "failed");
    assert_eq!(r.env.status()["action"], "apply-app");
    assert_eq!(r.env.status()["version"], "0.2.0");
    assert_eq!(r.message(), ROLLED_BACK_MSG);
    assert!(!r.pending().exists() && !r.previous().exists() && !r.work().join("helper-0.2.0").exists());
    assert_eq!(r.helper_text(), "helper 0.1.0");
    assert_eq!(fs::read_dir(r.apps()).unwrap().count(), 1);
}

#[test]
fn a_marker_still_counts_after_a_restart() {
    let r = Rig::new();
    swapped_state(&r);
    fs::write(r.marker(), "0.2.0").unwrap();
    booted(&r, "two").process_queue();
    assert_eq!(r.running(&r.app()), "app 0.2.0");
    assert_eq!(r.helper_text(), "helper 0.2.0");
    assert_eq!(r.app_version_text(), "0.2.0");
    assert!(!r.pending().exists());
}

#[test]
fn a_restart_before_the_swap_changes_nothing() {
    let r = Rig::new();
    fs::create_dir_all(r.pending().parent().unwrap()).unwrap();
    fs::write(r.pending(), r#"{"version":"0.2.0","previous":"0.1.0","session":"one"}"#).unwrap();
    booted(&r, "two").process_queue();
    assert_eq!(r.running(&r.app()), "app 0.1.0");
    assert!(!r.pending().exists());
    assert_eq!(r.env.status()["state"], "failed");
    assert_eq!(r.message(), "The app update was interrupted, so nothing was changed.");
}

#[test]
fn an_unconfirmed_previous_app_is_not_thrown_away_by_another_update() {
    let r = Rig::new();
    swapped_state(&r);
    assert_eq!(r.apply(&r.stage("0.3.0", &bundle("0.3.0", ID))), Outcome::Failed);
    assert_eq!(r.message(), "Restart your Mac before installing another update.");
    assert_eq!(r.running(&r.previous()), "app 0.1.0");
    assert!(r.pending().exists());
}

// ------------------------------------------------- the recorded app version

#[test]
fn the_recorded_version_wins_over_an_edited_info_plist() {
    let r = Rig::new();
    fs::write(r.app_version(), "0.3.0\n").unwrap();
    assert_eq!(r.apply(&r.stage("0.2.0", &bundle("0.2.0", ID))), Outcome::Failed);
    assert!(r.message().contains("not newer than the installed 0.3.0"), "{}", r.message());
    r.install_app("9.0.0");
    fs::write(r.app_version(), "0.1.0").unwrap();
    let t = tar_of(&bundle("0.4.0", ID));
    assert_eq!(r.apply(&r.stage_manifest(&app_manifest("0.4.0", Some("0.2.0"), &t), &t)), Outcome::Failed);
    assert!(r.message().contains("needs 0.2.0 or newer"), "{}", r.message());
}

#[test]
fn an_idle_run_records_a_missing_app_version() {
    let r = Rig::new();
    swapped_state(&r);
    booted(&r, "one").process_queue();
    assert!(!r.app_version().exists(), "not from an app that has not started yet");
    let r = Rig::new();
    r.updater().process_queue();
    assert_eq!(r.app_version_text(), "0.1.0");
    r.install_app("0.0.1");
    r.updater().process_queue();
    assert_eq!(r.app_version_text(), "0.1.0", "what is recorded stays");
}

/// Runs `f`, and if it is still reading `fifo` after a while, lets it go and fails.
fn must_not_block(fifo: &Path, f: impl FnOnce()) {
    let (done, wait) = std::sync::mpsc::channel::<()>();
    let fifo = fifo.to_path_buf();
    let dog = std::thread::spawn(move || {
        if wait.recv_timeout(Duration::from_secs(10)).is_err() {
            drop(fs::OpenOptions::new().write(true).open(&fifo));
            return true;
        }
        false
    });
    f();
    let _ = done.send(());
    assert!(!dog.join().unwrap(), "blocked on a FIFO");
}

#[test]
fn a_fifo_for_the_manifest_or_info_plist_never_blocks() {
    for name in ["manifest.json", "manifest.json.sig"] {
        let r = Rig::new();
        let staged = r.stage("0.2.0", &bundle("0.2.0", ID));
        fs::remove_file(staged.join(name)).unwrap();
        mkfifo(&staged.join(name));
        must_not_block(&staged.join(name), || assert_eq!(r.apply(&staged), Outcome::Failed));
    }
    let r = Rig::new();
    let plist = r.app().join("Contents/Info.plist");
    fs::remove_file(&plist).unwrap();
    mkfifo(&plist);
    let staged = r.stage("0.2.0", &bundle("0.2.0", ID));
    must_not_block(&plist, || assert_eq!(r.apply(&staged), Outcome::Failed));
    assert_eq!(r.message(), "The installed app could not be read.");
    must_not_block(&plist, || drop(r.updater().process_queue()));
}

#[test]
fn an_abandoned_half_written_request_is_deleted() {
    let r = Rig::new();
    let age = |name: &str, secs: u64| {
        let p = r.requests().join(name);
        fs::write(&p, "{").unwrap();
        let f = fs::OpenOptions::new().write(true).open(&p).unwrap();
        f.set_modified(std::time::SystemTime::now() - Duration::from_secs(secs)).unwrap();
        p
    };
    let (old, fresh) = (age(".old.tmp", 40), age(".fresh.tmp", 5));
    r.updater().process_queue();
    assert!(!old.exists() && fresh.exists());
}

#[test]
fn a_missing_app_is_restored_from_prev() {
    let r = Rig::new();
    crash_state(&r, false);
    r.updater().process_queue();
    assert_eq!(r.running(&r.app()), "app 0.1.0");
    assert!(!r.pending().exists());
}

#[test]
fn a_helper_that_died_waiting_is_replaced_once_the_new_app_reports() {
    let r = Rig::new();
    crash_state(&r, true);
    fs::create_dir_all(r.work()).unwrap();
    fs::write(r.work().join("helper-0.2.0"), "helper 0.2.0").unwrap();
    r.updater().process_queue();
    assert_eq!(r.helper_text(), "helper 0.1.0", "not before the new app has started");
    fs::write(r.marker(), "0.2.0").unwrap();
    r.updater().process_queue();
    assert_eq!(r.helper_text(), "helper 0.2.0");
    assert!(!r.pending().exists() && !r.work().join("helper-0.2.0").exists());
}

#[test]
fn a_matching_marker_clears_the_pending_update() {
    let r = Rig::new();
    crash_state(&r, true);
    fs::write(r.marker(), "0.2.0").unwrap();
    r.updater().process_queue();
    assert!(!r.pending().exists() && !r.marker().exists());
    assert_eq!(r.running(&r.app()), "app 0.1.0", "the app is left alone");
}

/// Power loss between the two must leave the marker, or the next boot rolls back a good app and then refuses it.
#[test]
fn the_marker_outlives_the_pending_file() {
    let r = Rig::new();
    let (o, _) = r.apply_and_launch(&r.stage("0.2.0", &bundle("0.2.0", ID)), "0.2.0\n");
    assert_eq!(o, Outcome::Done, "{}", r.message());
    assert_eq!(*r.runner.marker_at_pending_removal.lock().unwrap(), [true]);
    assert!(!r.marker().exists());

    // the same when a later run finishes it
    let r = Rig::new();
    swapped_state(&r);
    fs::write(r.marker(), "0.2.0\n").unwrap();
    booted(&r, "boot-2").recover_app();
    assert_eq!(*r.runner.marker_at_pending_removal.lock().unwrap(), [true]);
    assert!(!r.marker().exists() && !r.pending().exists());
}

#[test]
fn a_marker_is_always_removed() {
    let r = Rig::new();
    fs::write(r.marker(), "0.2.0").unwrap(); // nothing pending
    r.updater().process_queue();
    assert!(!r.marker().exists());
    crash_state(&r, true);
    fs::write(r.marker(), "9.9.9").unwrap();
    r.updater().process_queue();
    assert!(!r.marker().exists());
    assert!(r.pending().exists(), "still waiting for the right version");
    fs::create_dir(r.marker()).unwrap();
    r.updater().process_queue();
    assert!(!r.marker().exists(), "a directory there would respawn the helper forever too");
    std::os::unix::fs::symlink("/etc/hosts", r.marker()).unwrap();
    r.updater().process_queue();
    assert!(fs::symlink_metadata(r.marker()).is_err());
}

#[test]
fn the_helper_self_check_exits_zero_and_touches_nothing() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path().join("root");
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_anathema-update-helper"))
        .args(["--root"])
        .arg(&root)
        .arg("--self-check")
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(!root.exists());
}

// --------------------------------------------------------- withdrawn updates

const COULD_NOT_CHECK: &str = "Anathema could not check whether this update was withdrawn. Try again later.";

#[test]
fn an_app_update_needs_the_list_of_withdrawn_ones() {
    let r = Rig::new();
    let staged = r.stage("0.2.0", &bundle("0.2.0", ID));
    fs::remove_file(staged.join("revoked.json")).unwrap();
    assert_eq!(r.apply(&staged), Outcome::Failed);
    assert_eq!(r.message(), COULD_NOT_CHECK);
    r.assert_untouched("no list");

    write_revoked(&staged, &revoked_json(1, &[], &[]));
    fs::write(staged.join("revoked.json.sig"), sign_b64(b"other")).unwrap();
    assert_eq!(r.apply(&staged), Outcome::Failed);
    assert_eq!(r.message(), COULD_NOT_CHECK);
    r.assert_untouched("bad signature");
    assert!(r.runner.calls.lock().unwrap().is_empty(), "nothing from the update ran");
}

#[test]
fn a_withdrawn_or_replayed_list_stops_an_app_update() {
    let r = Rig::new();
    let staged = r.stage("0.2.0", &bundle("0.2.0", ID));
    write_revoked(&staged, &revoked_json(6, &[], &["0.2.0"]));
    assert_eq!(r.apply(&staged), Outcome::Failed);
    assert_eq!(r.message(), "This update was withdrawn.");
    r.assert_untouched("withdrawn");

    write_revoked(&staged, &revoked_json(5, &[], &[]));
    assert_eq!(r.apply(&staged), Outcome::Failed);
    assert_eq!(r.message(), COULD_NOT_CHECK);
    r.assert_untouched("replay");

    // the system channel does not count for the app
    write_revoked(&staged, &revoked_json(6, &["0.2.0"], &[]));
    let (o, _) = r.apply_and_launch(&staged, "0.2.0\n");
    assert_eq!(o, Outcome::Done, "{}", r.message());
}
