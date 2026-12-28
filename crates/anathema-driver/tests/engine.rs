//! The driver manager against a small system: its parts, a real FAT boot partition, the loader's own choice at each start,
//! and a power cut after every write.
#[path = "../../anathema-kc/tests/support/mod.rs"]
mod support;

use anathema_driver::engine::{line, Device, Engine, Peer, Proof, World};
use anathema_driver::files::{from_folder, Files, No};
use anathema_driver::{boot::Boot, unpack};
use anathema_kc::{parts, Config};
use anathema_media::trustcache as tc;
use anathema_update::blockdev::{Aligned, Dev};
use anathema_update::esp::EspOpener;
use anathema_xboot::added;
use serde_json::{json, Value};
use std::fs;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU32, Ordering::SeqCst};
use std::sync::{Arc, Mutex};
use support::*;

const KPI: &str = "com.apple.kpi.iokit";
const USUAL: &str = "anathema/xkc.bin";

/// A disk whose power goes after so many writes: what comes later is not on it.
struct Disk(fs::File, Arc<AtomicI64>);
impl Read for Disk {
    fn read(&mut self, b: &mut [u8]) -> std::io::Result<usize> {
        self.0.read(b)
    }
}
impl Seek for Disk {
    fn seek(&mut self, p: SeekFrom) -> std::io::Result<u64> {
        self.0.seek(p)
    }
}
impl Write for Disk {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        if self.1.fetch_sub(1, SeqCst) <= 0 {
            return Err(std::io::Error::other("no power"));
        }
        self.0.write_all(b)?;
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

struct Image(PathBuf, Arc<AtomicI64>);
impl EspOpener for Image {
    fn open(&self) -> Result<Box<dyn Dev>, String> {
        let f = fs::OpenOptions::new().read(true).write(true).open(&self.0).map_err(|e| e.to_string())?;
        Ok(Box::new(Aligned::new(Disk(f, self.1.clone()), None).map_err(|e| e.to_string())?))
    }
}

struct Fake {
    esp: Image,
    session: AtomicU32,
    args: Mutex<String>,
    accepts: AtomicBool,
    asked: AtomicU32,
    window: AtomicBool,
    /// drivers of ours for the same device, and who runs devices
    shared: Mutex<Vec<String>>,
    used: Mutex<Vec<String>>,
}

impl World for Fake {
    fn esp(&self) -> &dyn EspOpener {
        &self.esp
    }
    fn hold_boot(&self) -> Option<Box<dyn std::any::Any>> {
        Some(Box::new(()))
    }
    fn session(&self) -> String {
        format!("S{}", self.session.load(SeqCst))
    }
    fn boot_args(&self) -> String {
        self.args.lock().unwrap().clone()
    }
    fn unpack(&self, _: u32, name: &str, sent: Files) -> Result<(String, Files), No> {
        unpack::find(name, sent)
    }
    fn password(&self, _: &Peer, proof: &Proof, _: &str) -> Result<(), &'static str> {
        self.asked.fetch_add(1, SeqCst);
        if self.accepts.load(SeqCst) && matches!(proof, Proof::Password { .. }) { Ok(()) } else { Err("password") }
    }
    fn device(&self, _: &Path, ours: &[(String, PathBuf)]) -> Device {
        let shared: Vec<String> = self.shared.lock().unwrap().clone();
        assert!(shared.iter().all(|s| ours.iter().any(|(id, p)| id == s && p.is_dir())));
        Device { fits: "unknown", name: None, shared }
    }
    fn in_use(&self) -> Option<Vec<String>> {
        Some(self.used.lock().unwrap().clone())
    }
    fn login_window(&self, on: bool) {
        self.window.store(on, SeqCst);
    }
}

fn kext(root: &Path, name: &str, id: &str, version: &str, class: &'static str, data: Vec<u8>, import: &'static str) -> PathBuf {
    let dir = root.join(format!("{name}.kext"));
    fs::create_dir_all(dir.join("Contents/MacOS")).unwrap();
    let libs = if id == KPI { String::new() } else { format!("<key>{KPI}</key><string>9.0</string>") };
    let extra = if id == KPI { "<key>OSBundleCompatibleVersion</key><string>8.0</string><key>OSKernelResource</key><true/>" } else { "" };
    fs::write(dir.join("Contents/Info.plist"), format!("<plist version=\"1.0\"><dict><key>CFBundleIdentifier</key><string>{id}</string><key>CFBundleExecutable</key><string>{name}</string><key>CFBundleVersion</key><string>{version}</string><key>OSBundleLibraries</key><dict>{libs}</dict>{extra}</dict></plist>\n")).unwrap();
    let mut spec = KextSpec { data, kmod_info_at: Some(0x4000), ..Default::default() };
    if !class.is_empty() {
        spec.exports = vec![(class, 0x4100)];
    }
    if !import.is_empty() {
        spec.imports = vec![import];
        spec.ext_relocs = vec![(0x4140, spec.exports.len() as u32 + 1, 0, 3, false)];
    }
    fs::write(dir.join("Contents/MacOS").join(name), build_kext(&spec)).unwrap();
    dir
}

struct Sys {
    d: PathBuf,
    e: Engine<Fake>,
    power: Arc<AtomicI64>,
}

const ADMIN: Peer = Peer { uid: 501, admin: true };

fn pw() -> Proof {
    Proof::Password { user: "a".into(), password: "b".into() }
}

/// The parts of a system whose own driver has this version, and its installed collection.
fn make_parts(d: &Path, version: &str) -> Vec<u8> {
    let s = d.join(format!("in-{version}"));
    fs::create_dir_all(&s).unwrap();
    let kernel = s.join("kernel");
    fs::write(&kernel, build_kext(&KextSpec { exports: vec![("_kernel_fn", 0xffff_ff80_0010_0000)], ..Default::default() })).unwrap();
    kext(&s, "Kpi", KPI, "27.3.0", "", vec![0; 0x200], "");
    let mut slot = vec![0u8; 0x400];
    slot[0x200..0x210].copy_from_slice(b"AnathemaTCSlot1\0");
    slot[0x210..0x214].copy_from_slice(&256u32.to_le_bytes());
    kext(&s, "AnathemaAMFI", "net.summyt.anathema.amfi", "1.0", "", slot, "_kernel_fn");
    kext(&s, "AnathemaRE", "net.summyt.anathema.re", version, "__ZN4Ours10gMetaClassE", vec![0; 0x200], "_kernel_fn");
    let cfg = Config { kernel, ext: vec![s], base: 0xffff_ff80_0200_0000, roots: vec!["net.summyt.anathema.re".into(), "net.summyt.anathema.amfi".into()], ..Default::default() };
    let to = d.join("Drivers/parts");
    let (_, linked) = parts::pack(&cfg, &to).unwrap();
    let list = tc::encode(&[7; 16], &[tc::Entry { cdhash: [9; 20], hash_type: tc::HASH_SHA256, flags: tc::FLAG_M27AOT }]).unwrap();
    parts::complete(linked, &list).unwrap()
}

fn put_file(img: &Path, path: &str, data: &[u8]) {
    let f = fs::OpenOptions::new().read(true).write(true).open(img).unwrap();
    let fs = fatfs::FileSystem::new(f, fatfs::FsOptions::new()).unwrap();
    let _ = fs.root_dir().remove(path);
    fs.root_dir().create_file(path).unwrap().write_all(data).unwrap();
    fs.unmount().unwrap();
}

fn system(tag: &str) -> Sys {
    let d = temp_dir(tag);
    let xkc = make_parts(&d, "1.2");
    let img = d.join("esp.img");
    let mut f = fs::OpenOptions::new().read(true).write(true).create(true).truncate(true).open(&img).unwrap();
    f.set_len(34 << 20).unwrap();
    fatfs::format_volume(&mut f, fatfs::FormatVolumeOptions::new().fat_type(fatfs::FatType::Fat32).bytes_per_cluster(512)).unwrap();
    fatfs::FileSystem::new(f, fatfs::FsOptions::new()).unwrap().root_dir().create_dir("anathema").unwrap();
    put_file(&img, USUAL, &xkc);
    let power = Arc::new(AtomicI64::new(i64::MAX));
    let world = Fake { esp: Image(img, power.clone()), session: AtomicU32::new(1), args: Mutex::new(String::new()), accepts: AtomicBool::new(true), asked: AtomicU32::new(0), window: AtomicBool::new(false), shared: Mutex::default(), used: Mutex::new(vec!["net.summyt.anathema.re".into()]) };
    let e = Engine { dir: d.join("Drivers"), update_pending: d.join("none"), world, work: Mutex::new(()) };
    e.new_start().unwrap();
    Sys { d, e, power }
}

struct LoaderEsp<'a>(&'a Path);
impl anathema_xboot::update::Esp for LoaderEsp<'_> {
    fn read(&mut self, path: &str) -> Option<Vec<u8>> {
        let fs = boxed(self.0);
        let r = anathema_update::updater::whole(&fs.root_dir(), path);
        r
    }
    fn exists(&mut self, path: &str) -> Option<bool> {
        Some(self.read(path).is_some())
    }
    fn write(&mut self, path: &str, data: &[u8]) -> bool {
        put_file(self.0, path, data);
        true
    }
    fn remove(&mut self, _: &str) -> bool {
        false
    }
    fn rename(&mut self, _: &str, _: &str) -> bool {
        false
    }
}

fn boxed(img: &Path) -> anathema_update::updater::Fs {
    anathema_update::updater::open_fs(&Image(img.into(), Arc::new(AtomicI64::new(i64::MAX)))).unwrap()
}

impl Sys {
    fn img(&self) -> &Path {
        &self.e.world.esp.0
    }
    /// A restart: the real loader's choice, then the service, unless the start `dies` before it.
    fn restart(&self, dies: bool) -> Option<added::Kind> {
        self.power.store(i64::MAX, SeqCst);
        self.e.end(true);
        self.fall(dies)
    }
    /// The same after the PC went down by itself.
    fn fall(&self, dies: bool) -> Option<added::Kind> {
        self.power.store(i64::MAX, SeqCst);
        let mut log = String::new();
        let a = added::choose(&mut LoaderEsp(self.img()), |x| matches!(tc::embedded(x), Ok(Some(_))), &mut log);
        // whatever happened before: the usual collection is whole, or there is one with added drivers that is
        assert!(matches!(tc::embedded(&Boot(&self.e.world.esp).read(USUAL).unwrap().unwrap()), Ok(Some(_))));
        self.e.world.session.fetch_add(1, SeqCst);
        *self.e.world.args.lock().unwrap() = added::with_arg("-v", a.as_ref());
        if !dies {
            self.e.new_start().unwrap();
            self.e.end(false);
        }
        a.map(|a| a.kind)
    }
    fn mine(&self, version: &str) -> PathBuf {
        kext(&self.d.join(format!("mine {version}")), "My Driver", "org.example.mine", version, "__ZN4Mine10gMetaClassE", vec![0; 0x200], "_kernel_fn")
    }
    fn check(&self, k: &Path) -> Value {
        line(self.e.check(&ADMIN, k.file_name().unwrap().to_str().unwrap(), from_folder(k).unwrap()))
    }
    fn try_it(&self, k: &Path) -> Value {
        let c = self.check(k);
        line(self.e.try_it(&ADMIN, c["sha256"].as_str().unwrap(), &pw(), &mut |_| {}))
    }
    fn state(&self) -> Value {
        line(self.e.state())["state"].clone()
    }
    fn states(&self) -> Vec<String> {
        self.state()["drivers"].as_array().unwrap().iter().map(|d| format!("{} {} {}", d["version"].as_str().unwrap(), d["state"].as_str().unwrap(), d["running"])).collect()
    }
}

#[test]
fn try_keep_remove() {
    let s = system("tkr");
    let k = s.mine("1.0");
    let c = s.check(&k);
    assert!(c["ok"] == true && c["refused"].is_null() && c["drivers"][0]["name"] == "My Driver", "{c}");
    let t = s.try_it(&k);
    assert!(t["ok"] == true && t["state"]["restart_needed"] == true, "{t}");
    assert!(s.e.world.window.load(SeqCst));
    assert_eq!(line(s.e.keep(&ADMIN, "org.example.mine", &pw(), &mut |_| {}))["code"], "not-in-trial");
    assert_eq!(s.restart(false), Some(added::Kind::Trial));
    assert_eq!((s.states(), s.state()["this_start"].clone()), (vec!["1.0 on-trial true".to_string()], json!("trial")));
    assert_eq!(s.try_it(&s.mine("2.0"))["code"], "trial-running");
    let r = line(s.e.keep(&ADMIN, "my driver", &pw(), &mut |_| {}));
    assert!(r["ok"] == true && r["state"]["restart_needed"] == false, "{r}");
    for _ in 0..3 {
        assert_eq!(s.restart(false), Some(added::Kind::Kept));
        s.e.good_start().unwrap();
        assert_eq!(s.states(), ["1.0 kept true"]);
    }
    let r = line(s.e.remove(&ADMIN, "My Driver.kext", &pw(), &mut |_| {}));
    assert!(r["ok"] == true && r["state"]["restart_needed"] == true, "{r}");
    assert_eq!(s.states(), ["1.0 removing true"]);
    assert_eq!(s.restart(false), None);
    assert!(s.states().is_empty() && !s.e.world.window.load(SeqCst));
    assert!(fs::read_dir(s.d.join("Drivers/added")).unwrap().next().is_none());
}

#[test]
fn a_trial_that_is_not_kept_or_dies_is_gone() {
    let s = system("gone");
    s.try_it(&s.mine("1.0"));
    s.restart(false);
    s.e.good_start().unwrap();
    assert_eq!(s.restart(false), None);
    assert_eq!((s.states(), s.state()["notice"]["code"].clone()), (vec!["1.0 trial-over false".to_string()], json!("trial-over")));
    // the start with it never got as far as this service
    s.try_it(&s.mine("1.0"));
    assert_eq!(s.restart(true), Some(added::Kind::Trial));
    assert_eq!(s.restart(false), None);
    let st = s.state();
    assert_eq!((s.states(), st["notice"]["code"].clone(), st["notice"]["n"].clone(), st["notice_new"].clone()), (vec!["1.0 trial-failed false".to_string()], json!("trial-failed"), json!(2), json!(true)));
    // said in one start only
    assert_eq!(s.restart(false), None);
    assert!(s.state()["notice_new"] == false && !s.e.world.window.load(SeqCst));
    // clears the list without a password
    let n = s.e.world.asked.load(SeqCst);
    assert_eq!(line(s.e.remove(&ADMIN, "org.example.mine", &Proof::None, &mut |_| {}))["ok"], true);
    assert!(s.states().is_empty() && s.e.world.asked.load(SeqCst) == n);
}

#[test]
fn kept_drivers_that_break_the_start_are_left_out() {
    let s = system("bad");
    s.try_it(&s.mine("1.0"));
    s.restart(false);
    s.e.keep(&ADMIN, "org.example.mine", &pw(), &mut |_| {}).unwrap();
    assert_eq!(s.restart(true), Some(added::Kind::Kept));
    assert_eq!(s.restart(true), Some(added::Kind::Kept));
    assert_eq!(s.restart(false), None);
    assert_eq!((s.states(), s.state()["notice"]["code"].clone()), (vec!["1.0 off-bad-starts false".to_string()], json!("off-bad-starts")));
}

/// The start is a good one, and minutes later the PC goes down.
#[test]
fn drivers_that_bring_the_pc_down_later() {
    let s = system("late");
    s.try_it(&s.mine("1.0"));
    s.restart(false);
    s.e.good_start().unwrap();
    assert_eq!(s.fall(false), None);
    assert_eq!((s.states(), s.state()["notice"]["code"].clone()), (vec!["1.0 trial-failed false".to_string()], json!("trial-failed")));
    // kept: twice suddenly, once in order, then three times in a row
    s.try_it(&s.mine("1.0"));
    s.restart(false);
    s.e.keep(&ADMIN, "org.example.mine", &pw(), &mut |_| {}).unwrap();
    s.restart(false);
    for end in [false, false, true, false, false] {
        s.e.good_start().unwrap();
        assert_eq!(if end { s.restart(false) } else { s.fall(false) }, Some(added::Kind::Kept));
        assert_eq!(s.states(), ["1.0 kept true"]);
    }
    s.e.good_start().unwrap();
    s.fall(false);
    let st = s.state();
    assert_eq!((s.states(), st["drivers"][0]["reason"].clone(), st["notice"]["code"].clone(), st["restart_needed"].clone()), (vec!["1.0 off-bad-starts true".to_string()], json!("ended-suddenly"), json!("off-bad-starts"), json!(true)));
    assert_eq!(s.fall(false), None);
    assert_eq!(s.states(), ["1.0 off-bad-starts false"]);
}

#[test]
fn nobody_gets_past_the_password() {
    let s = system("pw");
    let c = s.check(&s.mine("1.0"));
    let sha = c["sha256"].as_str().unwrap();
    let before = fs::read(s.img()).unwrap();
    let code = |a| line(a)["code"].clone();
    // a program that asks without one, a wrong one, somebody who is no administrator, another account's check
    assert_eq!(code(s.e.try_it(&ADMIN, sha, &Proof::None, &mut |_| {})), "password");
    s.e.world.accepts.store(false, SeqCst);
    assert_eq!(code(s.e.try_it(&ADMIN, sha, &pw(), &mut |_| {})), "password");
    s.e.world.accepts.store(true, SeqCst);
    assert_eq!(code(s.e.try_it(&Peer { uid: 502, admin: false }, sha, &pw(), &mut |_| {})), "not-admin");
    assert_eq!(code(s.e.try_it(&Peer { uid: 503, admin: true }, sha, &pw(), &mut |_| {})), "check-first");
    assert_eq!(code(s.e.try_it(&ADMIN, &"../".repeat(22)[..64], &pw(), &mut |_| {})), "check-first");
    // the checked files were changed afterwards
    fs::write(s.d.join(format!("Drivers/work/staged/501-{sha}/My Driver.kext/Contents/x")), "x").unwrap();
    assert_eq!(code(s.e.try_it(&ADMIN, sha, &pw(), &mut |_| {})), "check-first");
    assert!(fs::read(s.img()).unwrap() == before && s.states().is_empty());
    // removing a kept one asks too
    s.try_it(&s.mine("1.0"));
    s.restart(false);
    assert_eq!(code(s.e.keep(&ADMIN, "org.example.mine", &Proof::None, &mut |_| {})), "password");
    s.e.keep(&ADMIN, "org.example.mine", &pw(), &mut |_| {}).unwrap();
    assert_eq!(code(s.e.remove(&ADMIN, "org.example.mine", &Proof::None, &mut |_| {})), "password");
    assert_eq!(s.states(), ["1.0 kept true"]);
}

/// Something comes between the password and the write: the driver is still kept, and can be removed later.
#[test]
fn a_removal_that_fails_can_be_asked_for_again() {
    let s = system("again");
    let second = kext(&s.d.join("t2"), "Second", "org.example.second", "1.0", "", vec![2; 0x200], "_kernel_fn");
    for (k, id) in [(s.mine("1.0"), "org.example.mine"), (second, "org.example.second")] {
        assert_eq!(s.try_it(&k)["ok"], true);
        s.restart(false);
        s.e.keep(&ADMIN, id, &pw(), &mut |_| {}).unwrap();
    }
    s.restart(false);
    let kept = ["1.0 kept true", "1.0 kept true"];
    assert_eq!(s.states(), kept);
    let usual = Boot(&s.e.world.esp).read(USUAL).unwrap().unwrap();
    // an update brings another collection while the password is typed
    let mut other = usual.clone();
    *other.last_mut().unwrap() ^= 1;
    let r = line(s.e.remove(&ADMIN, "Second", &pw(), &mut |p| if p == "password" { put_file(s.img(), USUAL, &other) }));
    assert_eq!((r["code"].clone(), s.states()), (json!("update-waiting"), kept.map(String::from).to_vec()));
    put_file(s.img(), USUAL, &usual);
    // the boot partition takes no writes
    let r = line(s.e.remove(&ADMIN, "Second", &pw(), &mut |p| if p == "writing" { s.power.store(0, SeqCst) }));
    s.power.store(i64::MAX, SeqCst);
    assert_eq!((r["ok"].clone(), s.states()), (json!(false), kept.map(String::from).to_vec()), "{r}");
    let r = line(s.e.remove(&ADMIN, "Second", &pw(), &mut |_| {}));
    assert_eq!((r["ok"].clone(), s.states()), (json!(true), vec!["1.0 kept true".to_string(), "1.0 removing true".to_string()]), "{r}");
}

/// The boot partition can't be opened for a moment: that is no reason to take a collection for one nobody needs.
#[test]
fn tidying_up_needs_to_read_the_records() {
    struct Shy<'a>(&'a Image, AtomicU32);
    impl EspOpener for Shy<'_> {
        fn open(&self) -> Result<Box<dyn Dev>, String> {
            if self.1.fetch_add(1, SeqCst) < 2 { Err("busy".into()) } else { self.0.open() }
        }
    }
    let s = system("shy");
    s.try_it(&s.mine("1.0"));
    let file = Boot(&s.e.world.esp).record(added::TRIAL).unwrap().unwrap().file;
    assert_eq!(Boot(&Shy(&s.e.world.esp, AtomicU32::new(0))).tidy(), Err("busy".into()));
    assert!(Boot(&s.e.world.esp).read(&file).unwrap().is_some());
    assert_eq!(s.restart(false), Some(added::Kind::Trial));
}

#[test]
fn in_place_of_the_built_in_one() {
    let s = system("builtin");
    let k = kext(&s.d.join("t"), "AnathemaRE", "net.summyt.anathema.re", "1.1", "__ZN4Ours10gMetaClassE", vec![1; 0x200], "_kernel_fn");
    let c = s.check(&k);
    assert_eq!((c["replaces"][0]["version"].clone(), c["warnings"].clone()), (json!("1.2"), json!(["not-from-anathema", "older-than-builtin", "replaces-builtin", "private-functions"])));
    s.try_it(&k);
    s.restart(false);
    let st = s.state();
    let b = st["builtin"].as_array().unwrap().iter().find(|b| b["name"] == "AnathemaRE").unwrap();
    assert_eq!((b["replaced_by"].clone(), b["in_use"].clone(), st["drivers"][0]["replaces_builtin"].clone()), (json!("net.summyt.anathema.re"), json!(false), json!(true)));
}

#[test]
fn who_has_the_device() {
    let s = system("device");
    *s.e.world.shared.lock().unwrap() = vec!["net.summyt.anathema.re".into()];
    let k = s.mine("1.0");
    assert_eq!(s.check(&k)["instead_of"], json!([{"id": "net.summyt.anathema.re", "name": "AnathemaRE", "version": "1.2"}]));
    let t = s.try_it(&k);
    // before the restart ours has it, but that says nothing about the new one
    assert_eq!((t["state"]["drivers"][0]["instead_of"].clone(), t["state"]["drivers"][0]["device_has"].clone()), (json!(["net.summyt.anathema.re"]), json!(null)));
    s.restart(false);
    let d = || s.state()["drivers"][0].clone();
    assert_eq!((d()["in_use"].clone(), d()["device_has"].clone()), (json!(false), json!({"id": "net.summyt.anathema.re", "name": "AnathemaRE"})));
    assert!(anathema_driver::words::unused(&d()).contains("AnathemaRE runs it"));
    *s.e.world.used.lock().unwrap() = vec!["org.example.mine".into()];
    assert_eq!((d()["in_use"].clone(), d()["device_has"]["name"].clone()), (json!(true), json!("My Driver")));
    assert_eq!(anathema_driver::words::unused(&d()), "");
    // a kept one comes second like ours
    assert!(s.e.keep(&ADMIN, "My Driver", &pw(), &mut |_| {}).is_ok());
    s.restart(false);
    s.e.world.shared.lock().unwrap().push("org.example.mine".into());
    let two = kext(&s.d.join("t2"), "Second", "org.example.second", "1.0", "", vec![2; 0x200], "_kernel_fn");
    let c = s.check(&two);
    assert_eq!(c["instead_of"].as_array().unwrap().iter().map(|k| k["name"].as_str().unwrap()).collect::<Vec<_>>(), ["AnathemaRE", "My Driver"]);
    s.try_it(&two);
    s.restart(false);
    let st = s.state();
    let d = st["drivers"].as_array().unwrap().iter().find(|d| d["name"] == "Second").unwrap();
    assert_eq!((d["in_use"].clone(), d["device_has"]["name"].clone()), (json!(false), json!("My Driver")));
}

#[test]
fn an_update_joins_them_again_or_says_so() {
    let s = system("update");
    s.try_it(&s.mine("1.0"));
    s.restart(false);
    s.e.keep(&ADMIN, "org.example.mine", &pw(), &mut |_| {}).unwrap();
    let new = make_parts(&s.d, "1.3");
    put_file(s.img(), USUAL, &new);
    assert_eq!(s.restart(false), None);
    let st = s.state();
    assert_eq!((s.states(), st["notice"]["code"].clone(), st["restart_needed"].clone()), (vec!["1.0 kept false".to_string()], json!("rejoined"), json!(true)));
    assert_eq!(s.restart(false), Some(added::Kind::Kept));
    assert_eq!(s.states(), ["1.0 kept true"]);
    // an update that brings no parts
    let mut other = new.clone();
    *other.last_mut().unwrap() ^= 1;
    put_file(s.img(), USUAL, &other);
    assert_eq!(s.restart(false), None);
    let st = s.state();
    assert_eq!((s.states(), st["drivers"][0]["reason"].clone(), st["why_not"].clone()), (vec!["1.0 off-after-update false".to_string()], json!("parts-other"), json!("parts-other")));
    assert_eq!(s.check(&s.mine("2.0"))["code"], "parts-other");
    fs::remove_file(s.d.join("Drivers/parts/parts.json")).unwrap();
    assert_eq!((s.check(&s.mine("2.0"))["code"].clone(), s.state()["why_not"].clone()), (json!("no-parts"), json!("no-parts")));
}

#[test]
fn a_full_boot_partition() {
    let s = system("full");
    let k = s.mine("1.0");
    let f = fs::OpenOptions::new().read(true).write(true).open(s.img()).unwrap();
    let fsys = fatfs::FileSystem::new(f, fatfs::FsOptions::new()).unwrap();
    let st = fsys.stats().unwrap();
    let free = st.free_clusters() as usize * st.cluster_size() as usize;
    fsys.root_dir().create_file("big").unwrap().write_all(&vec![1; free - (1 << 20)]).unwrap();
    fsys.unmount().unwrap();
    let r = s.try_it(&k);
    assert!(r["code"] == "no-room" && r["needed_mb"].as_u64().unwrap() > r["free_mb"].as_u64().unwrap(), "{r}");
    assert!(s.states().is_empty());
    assert_eq!(s.e.world.asked.load(SeqCst), 0, "somebody typed the password for nothing");
    assert_eq!(s.restart(false), None);
}

/// After every write of the first and the last ones, and some between, of try, keep, remove and cancel the power goes: the next start works, the list says what
/// really runs, and the same thing can be done again.
#[test]
fn a_power_cut_at_every_write() {
    let s = system("cut");
    let (k1, k2) = (s.mine("1.0"), s.mine("2.0"));
    let saved = s.d.join("saved");
    let copy = |a: &Path, b: &Path| {
        let _ = fs::remove_dir_all(b);
        assert!(std::process::Command::new("cp").arg("-R").arg(a).arg(b).status().unwrap().success());
    };
    let mut cuts = 0;
    let steps: [(&str, &dyn Fn(&Sys) -> bool); 5] = [
        ("try", &|s| s.try_it(&k1)["ok"] == true),
        ("keep", &|s| s.e.keep(&ADMIN, "org.example.mine", &pw(), &mut |_| {}).is_ok()),
        ("try over a kept one", &|s| s.try_it(&k2)["ok"] == true),
        ("cancel", &|s| s.e.cancel(&ADMIN).is_ok()),
        ("remove", &|s| s.e.remove(&ADMIN, "org.example.mine", &pw(), &mut |_| {}).is_ok()),
    ];
    for (what, step) in steps {
        let (img, dir) = (s.img().to_path_buf(), s.d.join("Drivers"));
        copy(&dir, &saved);
        fs::copy(&img, s.d.join("esp.saved")).unwrap();
        let (session, before) = (s.e.world.session.load(SeqCst), s.e.world.args.lock().unwrap().clone());
        // once whole, to know how many writes there are. Most of them are the collection's own sectors, all alike.
        assert!(step(&s), "{what}");
        let all = i64::MAX - s.power.load(SeqCst);
        let back = || {
            copy(&saved, &dir);
            fs::copy(s.d.join("esp.saved"), &img).unwrap();
            s.e.world.session.store(session, SeqCst);
            *s.e.world.args.lock().unwrap() = before.clone();
        };
        back();
        for n in (0..all).filter(|n| *n < 45 || *n >= all - 45 || n % (all / 25 + 1) == 0) {
            s.power.store(n, SeqCst);
            let _ = step(&s);
            cuts += 1;
            eprintln!("{what}: cut after {n} of {all} writes");
            s.fall(false);
            let args = s.e.world.args.lock().unwrap().clone();
            let st = s.state();
            let runs: Vec<&Value> = st["drivers"].as_array().unwrap().iter().filter(|d| d["running"] == true).collect();
            assert_eq!(!runs.is_empty(), args.contains("anxadded="), "{what}, cut after {n} writes: {st} but {args}");
            for d in st["drivers"].as_array().unwrap() {
                assert!(["on-trial", "kept", "trial-over", "trial-failed"].contains(&d["state"].as_str().unwrap()), "{what}, cut after {n}: {d}");
            }
            // nothing stands in the way of doing it again, from here
            if let Some(d) = st["drivers"].as_array().unwrap().iter().find(|d| d["state"] == "on-trial" || d["state"] == "kept") {
                let id = d["id"].as_str().unwrap().to_string();
                let r = line(s.e.remove(&ADMIN, &id, &pw(), &mut |_| {}));
                assert_eq!(r["ok"], true, "{what}, cut after {n}: {r}");
            }
            let r = s.try_it(&k1);
            assert!(r["ok"] == true || r["code"] == "refused" || r["code"] == "trial-running", "{what}, cut after {n}: {r}");
            back();
        }
        s.power.store(i64::MAX, SeqCst);
        assert!(step(&s), "{what}");
        if what == "try" {
            s.restart(false);
        }
    }
    assert!(cuts > 200, "{cuts}");
}
#[test]
fn archives() {
    let one = |p: &str, d: Vec<u8>| { let mut f = Files::default(); f.add(p, d).unwrap(); f };
    let zip = |all: &[(&str, &[u8])]| {
        let (mut out, mut dir) = (Vec::new(), Vec::new());
        for (n, d) in all {
            let at = out.len() as u32;
            let mut h = Vec::new();
            for v in [0u16, 0, 0, 0] { h.extend(v.to_le_bytes()); }
            for v in [0u32, d.len() as u32, d.len() as u32] { h.extend(v.to_le_bytes()); }
            h.extend((n.len() as u16).to_le_bytes());
            h.extend(0u16.to_le_bytes());
            out.extend(0x0403_4b50u32.to_le_bytes()); out.extend(20u16.to_le_bytes()); out.extend(&h); out.extend(n.as_bytes()); out.extend(*d);
            dir.extend(0x0201_4b50u32.to_le_bytes()); dir.extend([20, 0, 20, 0]); dir.extend(&h); dir.extend([0; 10]); dir.extend(at.to_le_bytes()); dir.extend(n.as_bytes());
        }
        let (at, len, n) = (out.len() as u32, dir.len() as u32, all.len() as u16);
        out.extend(dir); out.extend(0x0605_4b50u32.to_le_bytes()); out.extend([0; 4]); out.extend(n.to_le_bytes()); out.extend(n.to_le_bytes()); out.extend(len.to_le_bytes()); out.extend(at.to_le_bytes()); out.extend([0; 2]);
        out
    };
    let info: &[u8] = b"<plist version=\"1.0\"><dict><key>CFBundleIdentifier</key><string>a</string></dict></plist>";
    let find = |z: Vec<u8>| unpack::find("a.zip", one("a.zip", z));
    let (n, f) = find(zip(&[("d/A B.kext/Contents/Info.plist", info), ("d/A B.kext/Contents/PlugIns/C.kext/Contents/Info.plist", info), ("__MACOSX/d/A B.kext/x", b"x"), ("A.kext.dSYM/Contents/Info.plist", info), ("README", b"r")])).unwrap();
    assert_eq!((n.as_str(), f.len()), ("A B.kext", 2));
    let code = |z| find(z).unwrap_err().code;
    assert_eq!(code(zip(&[("A.kext/Contents/Info.plist", info), ("B.kext/Contents/Info.plist", info)])), "several");
    assert_eq!(code(zip(&[("README", b"r")])), "none");
    for bad in ["A.kext/../../../etc/x", "/A.kext/x", "A.kext//x", "A.kext/./x", "A.kext/a\nb"] {
        assert_eq!(code(zip(&[("A.kext/Contents/Info.plist", info), (bad, b"x")])), "damaged", "{bad}");
    }
    assert_eq!(code(zip(&[("A.kext/Contents/Info.plist", info), ("A.kext/Contents/Info.plist", info)])), "damaged");
    // says it holds 4 GB; says less than it has; is cut anywhere
    let good = zip(&[("A.kext/Contents/Info.plist", info)]);
    let size = good.windows(4).rposition(|w| w == (info.len() as u32).to_le_bytes()).unwrap();
    let mut z = good.clone();
    z[size..size + 4].copy_from_slice(&0xf000_0000u32.to_le_bytes());
    assert_eq!(code(z), "too-big");
    for i in 0..good.len() {
        assert!(find(good[..i].to_vec()).is_err());
        let mut z = good.clone();
        z[i] ^= 0x55;
        let _ = find(z);
    }
    assert_eq!(unpack::find("a.dmg", one("a.dmg", vec![0; 5000])).unwrap_err().code, "damaged");
    // two names the volume takes for one
    let mut f = Files::default();
    f.add("Contents/Info.plist", info.to_vec()).unwrap();
    f.add("contents/info.plist", info.to_vec()).unwrap();
    assert!(f.write(&temp_dir("twice").join("x")).is_err());
}
