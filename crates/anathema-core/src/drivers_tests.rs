//! Tests of crate::drivers, and of what `build` does with them.

use super::*;
use crate::testmacho::{build_kext, KextSpec};
use anathema_kc::link::{link, Config};
use ed25519_dalek::{Signer, SigningKey};

fn key() -> SigningKey {
    SigningKey::from_bytes(&[5u8; 32])
}

struct Tmp(PathBuf);

impl Tmp {
    fn new(name: &str) -> Tmp {
        let p = std::env::temp_dir().join(format!("anathema-drivers-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(&p).unwrap();
        Tmp(p)
    }
    fn p(&self, n: &str) -> PathBuf {
        self.0.join(n)
    }
    fn put(&self, n: &str, data: impl AsRef<[u8]>) -> PathBuf {
        let p = self.p(n);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(&p, data).unwrap();
        p
    }
}

impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn code<T: std::fmt::Debug>(r: Result<T>) -> (&'static str, String) {
    let e = r.unwrap_err();
    let f = e.downcast_ref::<crate::Fail>().unwrap_or_else(|| panic!("no code: {e:#}"));
    (f.code, f.text.clone())
}

/// A tar with the given entries; names are written raw, so they can be ones the tar crate would refuse to make.
fn tar_of(entries: &[(&str, tar::EntryType, &[u8])]) -> Vec<u8> {
    let mut b = tar::Builder::new(Vec::new());
    for (name, kind, data) in entries {
        let mut h = tar::Header::new_ustar();
        h.as_old_mut().name[..name.len()].copy_from_slice(name.as_bytes());
        h.set_entry_type(*kind);
        h.set_size(data.len() as u64);
        h.set_mode(0o755);
        if matches!(kind, tar::EntryType::Symlink | tar::EntryType::Link) {
            h.set_link_name("/etc/passwd").unwrap();
        }
        h.set_cksum();
        b.append(&h, *data).unwrap();
    }
    b.into_inner().unwrap()
}

fn exe_of(id: &str) -> String {
    let last = id.rsplit('.').next().unwrap();
    last[..1].to_ascii_uppercase() + &last[1..]
}

fn plist_of(id: &str) -> String {
    let exe = exe_of(id);
    format!("<?xml version=\"1.0\"?><plist version=\"1.0\"><dict><key>CFBundleIdentifier</key><string>{id}</string><key>CFBundleExecutable</key><string>{exe}</string></dict></plist>")
}

fn kext_tar(name: &str, id: &str) -> Vec<u8> {
    use tar::EntryType::{Directory, Regular};
    let info = plist_of(id);
    let exe = exe_of(id);
    tar_of(&[
        (&format!("{name}.kext/"), Directory, b""),
        (&format!("{name}.kext/Contents/Info.plist"), Regular, info.as_bytes()),
        (&format!("{name}.kext/Contents/MacOS/{exe}"), Regular, &build_kext(&KextSpec::default())),
    ])
}

fn entry(name: &str, data: &[u8], more: Value) -> Value {
    let mut e = json!({"name": format!("{name}.kext.tar"), "target": format!("esp:anathema/drivers/{name}.kext.tar"),
        "component": "kexts", "sha256": sha(data), "size": data.len(), "match": {"pci": [{"vendor": "10ec", "device": "8125"}]}});
    e.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
    e
}

/// Writes a signed release folder: (name, extra manifest keys) per driver.
fn release(t: &Tmp, version: &str, drivers: &[(&str, Value)]) -> PathBuf {
    let dir = t.p("release");
    let files: Vec<Value> = drivers
        .iter()
        .map(|(name, more)| {
            let stem = name.strip_prefix("Anathema").unwrap_or(name);
            let data = kext_tar(name, &format!("net.summyt.anathema.{}", stem.to_ascii_lowercase()));
            t.put(&format!("release/{name}.kext.tar"), &data);
            entry(name, &data, more.clone())
        })
        .collect();
    sign(t, "release/manifest.json", &json!({"format":1,"kind":"drivers","version":version,"files":files}));
    dir
}

fn sign(t: &Tmp, name: &str, v: &Value) {
    let bytes = serde_json::to_vec(v).unwrap();
    use base64::Engine;
    let sig = base64::engine::general_purpose::STANDARD.encode(key().sign(&bytes).to_bytes());
    t.put(name, &bytes);
    t.put(&format!("{name}.sig"), sig);
}

fn two() -> [(&'static str, Value); 2] {
    [("Net", json!({})), ("Pad", json!({"needs": ["net.summyt.anathema.gpio"]}))]
}

fn fetched(t: &Tmp, drivers: &[(&str, Value)], ids: &[&str]) -> PathBuf {
    let from = release(t, "1.0.0", drivers);
    let cache = t.p("cache");
    let ids: Vec<String> = ids.iter().map(|i| format!("net.summyt.anathema.{i}")).collect();
    fetch(&Source::Folder(from), &cache, &ids, &key().verifying_key()).unwrap();
    cache
}

/// A cache with every tar in it, whether or not `fetch` would take them together.
fn fill(t: &Tmp, drivers: &[(&str, Value)]) -> PathBuf {
    let from = release(t, "1.0.0", drivers);
    let cache = t.p("cache");
    fs::create_dir_all(cache_dir(&cache)).unwrap();
    for e in fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        fs::copy(e.path(), cache_dir(&cache).join(e.file_name())).unwrap();
    }
    cache
}

fn choose_in(cache: &Path, ids: &[&str], built_in: &[&str]) -> Result<Vec<Selected>> {
    let ids: Vec<String> = ids.iter().map(|i| format!("net.summyt.anathema.{i}")).collect();
    select(cache, &ids, built_in, &key().verifying_key())
}

#[test]
fn a_catalog_is_used_only_with_its_signature() {
    let t = Tmp::new("sig");
    let dir = release(&t, "1.0.0", &[("Net", json!({}))]);
    let source = Source::Folder(dir.clone());
    let k = key().verifying_key();
    assert_eq!(load(&source, None, &k).unwrap().manifest.version, "1.0.0");
    let other = SigningKey::from_bytes(&[6u8; 32]).verifying_key();
    assert_eq!(code(load(&source, None, &other).map(|_| ())).0, "drivers-signature");
    let good = fs::read(dir.join("manifest.json")).unwrap();
    let mut bad = good.clone();
    let at = bad.windows(5).position(|w| w == b"1.0.0").unwrap();
    bad[at] = b'2';
    fs::write(dir.join("manifest.json"), &bad).unwrap();
    assert_eq!(code(load(&source, None, &k).map(|_| ())).0, "drivers-signature");
    fs::write(dir.join("manifest.json"), &good).unwrap();
    fs::write(dir.join(SIGNATURE), "AAAA").unwrap();
    assert_eq!(code(load(&source, None, &k).map(|_| ())).0, "drivers-signature");
    fs::remove_file(dir.join(SIGNATURE)).unwrap();
    assert_eq!(code(load(&source, None, &k).map(|_| ())).0, "drivers-network");
    // signed, but a system update
    sign(&t, "release/manifest.json", &json!({"format":1,"version":"1.0.0","files":[
        {"name":"x","target":"esp:anathema/x","component":"other","sha256":"0".repeat(64),"size":1}]}));
    assert_eq!(code(load(&source, None, &k).map(|_| ())).0, "drivers");
}

#[test]
fn the_cache_is_verified_again_at_build() {
    let t = Tmp::new("recheck");
    let cache = fetched(&t, &[("Net", json!({}))], &["net"]);
    assert_eq!(choose_in(&cache, &["net"], &[]).unwrap()[0].kext, "Net.kext");
    let tar = cache_dir(&cache).join("Net.kext.tar");
    let good = fs::read(&tar).unwrap();
    let mut changed = good.clone();
    *changed.last_mut().unwrap() ^= 1;
    fs::write(&tar, &changed).unwrap();
    assert!(code(choose_in(&cache, &["net"], &[])).1.contains("changed"));
    fs::remove_file(&tar).unwrap();
    assert_eq!(code(choose_in(&cache, &["net"], &[])).0, "drivers");
    fs::write(&tar, &good).unwrap();
    // a manifest rewritten in the cache, to vouch for a changed tar
    let m = cache_dir(&cache).join("manifest.json");
    let mut v: Value = serde_json::from_slice(&fs::read(&m).unwrap()).unwrap();
    v["files"][0]["sha256"] = json!(sha(&changed));
    fs::write(&m, serde_json::to_vec(&v).unwrap()).unwrap();
    fs::write(&tar, &changed).unwrap();
    assert_eq!(code(choose_in(&cache, &["net"], &[])).0, "drivers-signature");
    assert_eq!(code(choose_in(&t.p("empty"), &["net"], &[])).0, "drivers");
}

#[test]
fn a_tar_that_does_not_match_the_list_is_not_fetched() {
    let t = Tmp::new("fetch-changed");
    let from = release(&t, "1.0.0", &[("Net", json!({}))]);
    t.put("release/Net.kext.tar", kext_tar("Net", "net.summyt.anathema.evil"));
    let ids = vec!["net.summyt.anathema.net".to_string()];
    let r = fetch(&Source::Folder(from), &t.p("cache"), &ids, &key().verifying_key());
    assert!(code(r).1.contains("does not match"));
    assert!(!cache_dir(&t.p("cache")).join("Net.kext.tar").exists());
}

#[test]
fn the_fetched_event_names_what_came_along() {
    let t = Tmp::new("fetched-event");
    let from = release(&t, "1.0.0", &[("Pad", json!({"needs": ["net.summyt.anathema.gpio"], "title": "Touchpad", "tested": "pc"})), ("Gpio", json!({}))]);
    let c = load(&Source::Folder(from), None, &key().verifying_key()).unwrap();
    let wanted = closure(&drivers_of(&c.manifest), &["net.summyt.anathema.pad".into()]).unwrap();
    let e = fetched_event(&wanted);
    assert_eq!(e["ids"], json!(["net.summyt.anathema.pad", "net.summyt.anathema.gpio"]));
    assert_eq!(e["drivers"], json!([{"id": "net.summyt.anathema.pad", "name": "Touchpad", "tested": "pc"},
        {"id": "net.summyt.anathema.gpio", "name": "Gpio", "tested": "vm"}]));
}

#[test]
fn needs_come_along_and_unknown_ids_are_refused() {
    let t = Tmp::new("needs");
    let drivers = [("Net", json!({})), ("Pad", json!({"needs": ["net.summyt.anathema.gpio"]})), ("Gpio", json!({}))];
    let cache = fetched(&t, &drivers, &["pad"]);
    assert!(!cache_dir(&cache).join("Net.kext.tar").exists(), "only what was chosen");
    let ids: Vec<String> = choose_in(&cache, &["pad"], &[]).unwrap().into_iter().map(|d| d.id).collect();
    assert_eq!(ids, ["net.summyt.anathema.pad", "net.summyt.anathema.gpio"]);
    assert_eq!(code(choose_in(&cache, &["nope"], &[])).0, "drivers");
    assert_eq!(code(choose_in(&cache, &[], &[])).0, "drivers");
    // a need the list cannot meet
    let t = Tmp::new("needs-missing");
    let from = release(&t, "1.0.0", &two());
    let ids = vec!["net.summyt.anathema.pad".to_string()];
    assert_eq!(code(fetch(&Source::Folder(from), &t.p("cache"), &ids, &key().verifying_key())).0, "drivers");
}

#[test]
fn conflicts_and_boot_arguments() {
    let t = Tmp::new("conflicts");
    let drivers = [
        ("Em", json!({"conflicts": ["net.summyt.anathema.gbe"]})),
        ("Gbe", json!({})),
        ("Rge", json!({"conflicts": ["com.apple.driver.AppleEthernetRL"], "boot_args": ["anacpi_events=1"]})),
        ("Loud", json!({"boot_args": ["amfi_get_out_of_my_way=1"]})),
    ];
    let cache = fill(&t, &drivers);
    // either way round, and with one that every install has
    for ids in [["em", "gbe"], ["gbe", "em"]] {
        assert!(code(choose_in(&cache, &ids, &[])).1.contains("cannot both be added"));
    }
    assert!(code(choose_in(&cache, &["em"], &["net.summyt.anathema.gbe"])).1.contains("cannot both be added"));
    assert!(code(choose_in(&cache, &["gbe"], &["net.summyt.anathema.gbe"])).1.contains("already part"));
    let rge = &choose_in(&cache, &["rge"], &[]).unwrap()[0];
    assert_eq!(rge.without, ["com.apple.driver.AppleEthernetRL"]);
    assert_eq!(rge.boot_args, ["anacpi_events=1"]);
    assert!(code(choose_in(&cache, &["loud"], &[])).1.contains("does not allow"));
}

#[test]
fn a_withdrawn_release_and_an_old_list_of_withdrawals_are_refused() {
    let t = Tmp::new("revoked");
    let dir = release(&t, "1.0.0", &[("Net", json!({}))]);
    let list = |serial: u64, drivers: &[&str]| json!({"format":1,"kind":"revoked","serial":serial,"revoked":{"system":[],"app":[],"drivers":drivers}});
    let k = key().verifying_key();
    let source = Source::Folder(dir.clone());
    let cache = t.p("cache");
    sign(&t, "release/revoked.json", &list(5, &[]));
    assert!(load(&source, Some(&cache), &k).is_ok());
    sign(&t, "release/revoked.json", &list(4, &[]));
    assert_eq!(code(load(&source, Some(&cache), &k).map(|_| ())).0, "drivers-signature");
    sign(&t, "release/revoked.json", &list(6, &["1.0.0"]));
    assert!(code(load(&source, Some(&cache), &k).map(|_| ())).1.contains("withdrawn"));
    fs::remove_file(dir.join("revoked.json.sig")).unwrap();
    assert_eq!(code(load(&source, Some(&cache), &k).map(|_| ())).0, "drivers-signature");
}

#[test]
fn an_older_list_without_the_new_keys_still_works() {
    let t = Tmp::new("old");
    let cache = fetched(&t, &[("AnathemaNet", json!({}))], &["net"]);
    let c = load(&Source::Folder(t.p("release")), None, &key().verifying_key()).unwrap();
    let d = &drivers_of(&c.manifest)[0];
    assert_eq!((d.id.as_str(), d.title(), d.tested()), ("net.summyt.anathema.net", "AnathemaNet", "vm"));
    // its tar carries the bundle id the default names
    let data = fs::read(cache_dir(&cache).join("AnathemaNet.kext.tar")).unwrap();
    assert!(data.len() > 512);
}

#[test]
fn path_tricks_in_a_tar_are_refused() {
    use tar::EntryType::{Directory, Link, Regular, Symlink};
    let t = Tmp::new("tar");
    let into = t.p("out/a/b");
    let cases: [(&str, tar::EntryType); 11] = [
        ("../escape", Regular),
        ("Net.kext/../../escape", Regular),
        ("/tmp/anathema-escape", Regular),
        ("Other.kext/x", Regular),
        ("Net.kext", Regular),
        ("Net.kext/a//b", Regular),
        ("Net.kext/./b", Regular),
        ("Net.kext/..\\..\\escape", Regular),
        ("Net.kext/link", Symlink),
        ("Net.kext/hard", Link),
        ("Net.kext/../Net.kext/x", Directory),
    ];
    for (name, kind) in cases {
        let data = tar_of(&[(name, kind, if kind == Regular { b"x" } else { b"" })]);
        let _ = fs::remove_dir_all(t.p("out"));
        fs::create_dir_all(&into).unwrap();
        assert_eq!(code(unpack(&data, "Net.kext", &into)).0, "drivers", "{name}");
        assert!(!t.p("out/a/escape").exists() && !t.p("out/escape").exists() && !Path::new("/tmp/anathema-escape").exists(), "{name}");
    }
    // the same file twice does not overwrite
    let data = tar_of(&[("Net.kext/x", Regular, b"1"), ("Net.kext/x", Regular, b"2")]);
    assert!(unpack(&data, "Net.kext", &t.p("twice")).is_err());
    assert_eq!(fs::read(t.p("twice/Net.kext/x")).unwrap(), b"1");
}

#[test]
fn an_unpacked_kext_is_the_one_listed_and_carries_nothing_of_apples() {
    let t = Tmp::new("unpack");
    let sel = |data: Vec<u8>| Selected { id: "net.summyt.anathema.net".into(), kext: "Net.kext".into(), sha256: String::new(), data, needs: Vec::new(), without: Vec::new(), boot_args: Vec::new() };
    unpack_all(&[sel(kext_tar("Net", "net.summyt.anathema.net"))], &t.p("ok")).unwrap();
    assert!(t.p("ok/Net.kext/Contents/MacOS/Net").is_file());
    assert!(code(unpack_all(&[sel(kext_tar("Net", "net.summyt.anathema.other"))], &t.p("other"))).1.contains("is not"));
    use tar::EntryType::Regular;
    let (ours, apple) = (plist_of("net.summyt.anathema.net"), plist_of("com.apple.driver.Inside"));
    let data = tar_of(&[
        ("Net.kext/Contents/Info.plist", Regular, ours.as_bytes()),
        ("Net.kext/Contents/PlugIns/In.kext/Contents/Info.plist", Regular, apple.as_bytes()),
    ]);
    assert!(code(unpack_all(&[sel(data)], &t.p("apple"))).1.contains("com.apple.driver.Inside"));
}

// ---------------------------------------------------------------- the hardware

fn pci(t: &Tmp, n: usize, vendor: u16, device: u16, class: u32) {
    let d = format!("sys/bus/pci/devices/0000:00:{n:02x}.0");
    for (f, v) in [("vendor", vendor as u32), ("device", device as u32), ("subsystem_vendor", 0x1043), ("subsystem_device", 0x87d7)] {
        t.put(&format!("{d}/{f}"), format!("0x{v:04x}\n"));
    }
    t.put(&format!("{d}/class"), format!("0x{class:06x}\n"));
}

fn saved_tree(t: &Tmp) {
    pci(t, 1, 0x10ec, 0x8125, 0x020000);
    pci(t, 2, 0x8086, 0x15f3, 0x020000);
    pci(t, 3, 0x8086, 0x2725, 0x028000);
    pci(t, 4, 0x8086, 0x7ad0, 0x040300);
    pci(t, 5, 0x10de, 0x2882, 0x030000);
    pci(t, 6, 0x10de, 0x22bd, 0x040300);
    pci(t, 7, 0x144d, 0xa80a, 0x010802);
    pci(t, 8, 0x8086, 0x7a60, 0x0c0330); // a usb controller: nobody cares
    let usb = "sys/bus/usb/devices";
    for (dev, v, p, class, sub) in [("1-2", "046d", "c52b", "03", "01"), ("1-3", "0b95", "1790", "ff", "ff"), ("1-4", "0781", "5581", "08", "06")] {
        t.put(&format!("{usb}/{dev}/idVendor"), v);
        t.put(&format!("{usb}/{dev}/idProduct"), p);
        t.put(&format!("{usb}/{dev}/product"), "Gadget");
        t.put(&format!("{usb}/{dev}/serial"), "SECRET123");
        t.put(&format!("{usb}/{dev}:1.0/bInterfaceClass"), class);
        t.put(&format!("{usb}/{dev}:1.0/bInterfaceSubClass"), sub);
    }
    let acpi = "sys/bus/acpi/devices";
    for (dev, alias, status) in [("PNP0303:00", "acpi:PNP0303:", "15"), ("PNP0F13:00", "acpi:MSFT0001:PNP0F13:", "15"), ("PNP0C0A:00", "acpi:PNP0C0A:", "0")] {
        t.put(&format!("{acpi}/{dev}/modalias"), alias);
        t.put(&format!("{acpi}/{dev}/status"), status);
    }
    t.put("proc/cpuinfo", "processor\t: 0\nvendor_id\t: GenuineIntel\nflags\t\t: fpu avx2\n");
    t.put("usr/share/hwdata/pci.ids", "10ec  Realtek\n\t8125  RTL8125 2.5GbE\n8086  Intel\n\t15f3  I225-V\n");
}

fn listed(t: &Tmp, id: &str, more: Value) -> Value {
    let mut e = entry(id, b"12345", json!({"id": format!("net.summyt.anathema.{id}"), "title": id}));
    e.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
    let _ = t;
    e
}

#[test]
fn a_saved_tree_gives_one_event_per_part_and_no_serials() {
    let t = Tmp::new("tree");
    saved_tree(&t);
    let m: Manifest = serde_json::from_value(json!({"format":1,"kind":"drivers","version":"1.0.0","files":[
        listed(&t, "rge", json!({"tested": "vm", "description": "d"})),
        listed(&t, "usbnet", json!({"match": {"usb": [{"vendor": "0b95", "product": "1790"}]}})),
        listed(&t, "ps2", json!({"tested": "pc", "match": {"acpi": ["PNP0303", "PNP0F13"]}})),
        listed(&t, "battery", json!({"match": {"acpi": ["PNP0C0A"]}})),
        listed(&t, "wifi", json!({"match": {"pci": [{"vendor": "ffff", "device": "ffff"}]}, "pci_class": ["0280"]})),
        listed(&t, "amdonly", json!({"match": {"pci": [{"vendor": "10ec", "device": "8125"}], "cpu": {"vendor": "AuthenticAMD"}}})),
        listed(&t, "otherboard", json!({"match": {"pci": [{"vendor": "10ec", "device": "8125", "subsystem": "1043:0000"}]}})),
    ]}))
    .unwrap();
    let ev = events(&m, &read_hardware(&t.0));
    let text = serde_json::to_string(&ev).unwrap();
    assert!(!text.contains("SECRET"), "{text}");
    let rows: Vec<(String, String, String)> = ev
        .iter()
        .map(|e| (e["id"].as_str().unwrap_or("-").replace("net.summyt.anathema.", ""), e["state"].as_str().unwrap().into(), e["device"].as_str().unwrap().into()))
        .collect();
    let row = |a: &str, b: &str, c: &str| (a.to_string(), b.to_string(), c.to_string());
    assert_eq!(
        rows,
        [
            row("rge", "add", "Realtek RTL8125 2.5GbE [10ec:8125]"),
            row("usbnet", "add", "Gadget [0b95:1790]"),
            row("ps2", "add", "Built-in device [PNP0303]"),
            row("wifi", "add", "Intel Wi-Fi controller [8086:2725]"),
            row("-", "included", "Intel I225-V [8086:15f3]"),
            row("-", "included", "Intel Sound controller [8086:7ad0]"),
            row("-", "included", "Graphics controller [10de:2882]"),
            row("-", "none", "Sound controller [10de:22bd]"),
            row("-", "included", "Storage controller [144d:a80a]"),
            row("-", "included", "Gadget [046d:c52b]"),
        ]
    );
    assert_eq!(ev[0], json!({"event":"driver","id":"net.summyt.anathema.rge","name":"rge","device":"Realtek RTL8125 2.5GbE [10ec:8125]",
        "state":"add","tested":"vm","bytes":5,"description":"d"}));
    assert_eq!(ev[2]["tested"], "pc");
    assert_eq!(ev[4]["tested"], Value::Null);
    assert_eq!(ev[4]["bytes"], 0);
}

// ---------------------------------------------------------------- linking

const KERNEL_FN: u64 = 0xffff_ff80_0010_0000;

fn kext(dir: &Path, id: &str, libs: &[&str], imports: &[&'static str]) {
    let name = id.rsplit('.').next().unwrap();
    let d = dir.join(format!("{name}.kext/Contents"));
    fs::create_dir_all(d.join("MacOS")).unwrap();
    let libs: String = libs.iter().map(|l| format!("<key>{l}</key><string>1.0</string>")).collect();
    fs::write(d.join("Info.plist"), format!("<?xml version=\"1.0\"?><plist version=\"1.0\"><dict><key>CFBundleIdentifier</key><string>{id}</string><key>CFBundleExecutable</key><string>{name}</string><key>OSBundleLibraries</key><dict>{libs}</dict></dict></plist>")).unwrap();
    let mut spec = KextSpec { imports: imports.to_vec(), data: vec![0; 0x200], kmod_info_at: Some(0x4000), ..Default::default() };
    // a pointer in __DATA to each import
    spec.ext_relocs = imports.iter().enumerate().map(|(i, n)| (0x4100 + 8 * i as i32, spec.import_index(n), 0, 3, false)).collect();
    fs::write(d.join("MacOS").join(name), build_kext(&spec)).unwrap();
}

fn kext_exporting(dir: &Path, id: &str, symbol: &'static str) {
    kext(dir, id, &[], &[]);
    let name = id.rsplit('.').next().unwrap();
    let spec = KextSpec { exports: vec![(symbol, 0x1000)], data: vec![0; 0x200], kmod_info_at: Some(0x4000), ..Default::default() };
    fs::write(dir.join(format!("{name}.kext/Contents/MacOS/{name}")), build_kext(&spec)).unwrap();
}

fn plain_setup(t: &Tmp) -> (Config, anathema_kc::link::Output) {
    let kernel = t.put("kernel", build_kext(&KextSpec { exports: vec![("_kernel_fn", KERNEL_FN)], ..Default::default() }));
    let ext = t.p("ext");
    kext(&ext, "com.apple.base", &[], &["_kernel_fn"]);
    // Apple's own gap, stubbed in every build: must not count against the drivers
    kext(&ext, "com.apple.rl", &["com.apple.base", "com.apple.family"], &["_apple_gap"]);
    // only the conflicting driver pulls this one in
    kext(&ext, "com.apple.family", &[], &[]);
    let cfg = Config { kernel, ext: vec![ext], base: 0xffff_ff80_0200_0000, roots: vec!["com.apple.base".into(), "com.apple.rl".into()], ..Default::default() };
    let plain = link(&cfg).unwrap();
    (cfg, plain)
}

fn selected(id: &str, without: &[&str]) -> Selected {
    Selected { id: id.into(), kext: String::new(), sha256: String::new(), data: Vec::new(), needs: Vec::new(), without: without.iter().map(|s| s.to_string()).collect(), boot_args: Vec::new() }
}

#[test]
fn a_chosen_driver_links_on_top_and_the_plain_collection_is_the_same() {
    let t = Tmp::new("link");
    let (cfg, plain) = plain_setup(&t);
    let added = t.p("added");
    kext(&added, "net.summyt.anathema.net", &["com.apple.base"], &["_kernel_fn"]);
    let out = kc::link_added(cfg.clone(), &plain, &[selected("net.summyt.anathema.net", &[])], added.clone(), &[]).unwrap();
    assert!(out.map.contains("net.summyt.anathema.net "));
    assert!(out.map.contains("com.apple.rl "));
    assert_eq!(link(&cfg).unwrap().xkc, plain.xkc);
    // with a conflict, Apple's driver is left out of this collection only
    let out = kc::link_added(cfg.clone(), &plain, &[selected("net.summyt.anathema.net", &["com.apple.rl"])], added, &[]).unwrap();
    assert!(!out.map.contains("com.apple.rl "), "{}", out.map);
    assert!(out.map.contains("com.apple.family "), "what it pulled in stays: {}", out.map);
    assert!(plain.map.contains("com.apple.rl "));
}

#[test]
fn anything_unclean_in_an_added_driver_is_an_error() {
    let t = Tmp::new("unclean");
    let (cfg, plain) = plain_setup(&t);
    let try_one = |name: &str, libs: &[&str], imports: &[&'static str], without: &[&str]| {
        let added = t.p(name);
        kext(&added, "net.summyt.anathema.bad", libs, imports);
        refusal(kc::link_added(cfg.clone(), &plain, &[selected("net.summyt.anathema.bad", without)], added, &[]))
    };
    let (culprits, text) = try_one("symbol", &["com.apple.base"], &["_nowhere"], &[]);
    assert_eq!(culprits, ["net.summyt.anathema.bad"]);
    assert!(text.contains("_nowhere (net.summyt.anathema.bad)"), "{text}");
    assert!(!text.contains("_apple_gap"), "{text}");
    assert!(try_one("library", &["com.apple.gone"], &[], &[]).1.contains("com.apple.gone"));
    // a driver that is not there at all
    let r = kc::link_added(cfg.clone(), &plain, &[selected("net.summyt.anathema.absent", &[])], t.p("none"), &[]);
    assert!(refusal(r).1.contains("did not go into"));
    // a library that only comes in because of the driver is held to the same standard
    kext(&t.p("dep"), "com.apple.dep", &[], &["_dep_gap"]);
    let (culprits, text) = try_one("dep", &["com.apple.dep"], &[], &[]);
    assert_eq!(culprits, ["com.apple.dep"], "not one of the drivers, so it cannot be told which");
    assert!(text.contains("_dep_gap"), "{text}");

    // something of Apple's uses what the conflict takes out
    let ext = t.p("uses");
    kext_exporting(&ext, "com.apple.lib", "_lib_fn");
    kext(&ext, "com.apple.user", &["com.apple.lib"], &["_lib_fn"]);
    let mut cfg = cfg.clone();
    cfg.ext.push(ext);
    cfg.roots.push("com.apple.user".into());
    let plain = link(&cfg).unwrap();
    let added = t.p("conflicting");
    kext(&added, "net.summyt.anathema.net", &["com.apple.base"], &[]);
    let r = kc::link_added(cfg.clone(), &plain, &[selected("net.summyt.anathema.net", &["com.apple.lib"])], added, &[]);
    let text = refusal(r).1;
    assert!(text.contains("_lib_fn (com.apple.user)"), "{text}");
}

fn refusal(r: Result<anathema_kc::link::Output, kc::Refused>) -> (Vec<String>, String) {
    let e = r.map(|o| o.map).unwrap_err();
    (e.culprits, e.reason)
}

#[test]
fn a_driver_that_does_not_link_is_left_out_with_what_needs_it() {
    let t = Tmp::new("skip");
    let (cfg, plain) = plain_setup(&t);
    let added = t.p("added");
    kext(&added, "net.summyt.anathema.good", &["com.apple.base"], &["_kernel_fn"]);
    kext(&added, "net.summyt.anathema.bad", &["com.apple.base"], &["_nowhere"]);
    kext(&added, "net.summyt.anathema.user", &["com.apple.base"], &[]);
    let pick = |name: &str, needs: &[&str]| {
        let mut s = selected(&format!("net.summyt.anathema.{name}"), &[]);
        s.needs = needs.iter().map(|n| format!("net.summyt.anathema.{n}")).collect();
        s
    };
    let link_set = |set: &[Selected]| kc::link_added(cfg.clone(), &plain, set, added.clone(), &[]);
    let all = [pick("good", &[]), pick("user", &["bad"]), pick("bad", &[])];
    let (out, left_out, why) = kc::link_what_works(&all, link_set);
    let (out, set) = out.unwrap();
    assert_eq!(left_out, ["net.summyt.anathema.bad", "net.summyt.anathema.user"]);
    assert_eq!(set.iter().map(|d| d.id.as_str()).collect::<Vec<_>>(), ["net.summyt.anathema.good"]);
    assert!(out.map.contains(".good ") && !out.map.contains(".bad ") && !out.map.contains(".user "), "{}", out.map);
    assert!(why.contains("_nowhere"), "{why}");
    // the only one: nothing to add, the plain collection stands
    let (out, left_out, _) = kc::link_what_works(&[pick("bad", &[])], link_set);
    assert!(out.is_none());
    assert_eq!(left_out, ["net.summyt.anathema.bad"]);
    // nobody in particular at fault: all of them
    for culprits in [vec![], vec!["com.apple.dep".to_string()]] {
        let (out, left_out, _) = kc::link_what_works(&all, |_| Err(kc::Refused { culprits: culprits.clone(), reason: "no".into() }));
        assert!(out.is_none());
        assert_eq!(left_out.len(), 3);
    }
}

#[test]
fn fetch_refuses_what_a_build_could_not_add() {
    let cases: [(&str, Value, &str); 4] = [
        ("conflict", json!({"conflicts": ["net.summyt.anathema.em"]}), "cannot both"),
        ("args", json!({"boot_args": ["amfi_get_out_of_my_way=1"]}), "does not allow"),
        ("build", json!({"kdk": "25A1"}), "another macOS build"),
        ("contents", json!({"id": "net.summyt.anathema.other"}), "is not"),
    ];
    for (name, more, says) in cases {
        let t = Tmp::new(&format!("fetch-{name}"));
        let id = more["id"].as_str().unwrap_or("net.summyt.anathema.net").to_string();
        let from = release(&t, "1.0.0", &[("Net", more)]);
        let r = fetch(&Source::Folder(from), &t.p("cache"), &[id], &key().verifying_key());
        assert!(code(r).1.contains(says), "{name}");
        assert!(!cache_dir(&t.p("cache")).join("check").exists());
    }
    // the right build, and code that is not a kext for this machine
    let t = Tmp::new("fetch-arch");
    fetched(&t, &[("Net", json!({"kdk": "26C60"}))], &["net"]);
    use tar::EntryType::Regular;
    let info = plist_of("net.summyt.anathema.net");
    let data = tar_of(&[("Net.kext/Contents/Info.plist", Regular, info.as_bytes()), ("Net.kext/Contents/MacOS/Net", Regular, b"code")]);
    let sel = Selected { data, ..selected("net.summyt.anathema.net", &[]) };
    let sel = Selected { kext: "Net.kext".into(), ..sel };
    assert!(code(unpack_all(&[sel], &t.p("arch"))).1.contains("no x86_64"));
}

// ---------------------------------------------------------------- build

fn ctx(t: &Tmp, drivers: Vec<Selected>) -> crate::build::Ctx {
    crate::build::Ctx {
        cache: t.p("cache"),
        out: t.p("out"),
        assets: t.p("assets"),
        jobs: 1,
        store: anathema_media::m27::Store::Tree,
        image_from_entries: false,
        clang: None,
        aot_backend: String::new(),
        aot_glue: String::new(),
        test_vm: false,
        drivers,
    }
}

fn files_under(dir: &Path) -> Vec<String> {
    let mut out = Vec::new();
    for p in entries(dir) {
        if p.is_dir() {
            out.extend(files_under(&p).into_iter().map(|f| format!("{}/{f}", p.file_name().unwrap().to_string_lossy())));
        } else {
            out.push(p.file_name().unwrap().to_string_lossy().into_owned());
        }
    }
    out
}

#[test]
fn the_boot_partition_is_as_before_without_drivers() {
    let t = Tmp::new("esp");
    for f in ["assets/BOOTX64.EFI", "kernel/xkernel", "kernel/xkc.bin", "kernel/xkc-plain.bin"] {
        t.put(f, f);
    }
    // a kernel folder left from a build with drivers
    kc::esp(&ctx(&t, Vec::new()), &t.p("kernel"), &t.p("esp0"), "UUID").unwrap();
    let plain = files_under(&t.p("esp0"));
    for f in ["anathema/xkc-plain.bin", "anathema/drivers-state"] {
        assert!(!plain.contains(&f.to_string()), "{plain:?}");
    }
    // chosen but none linked: the same as without
    let chose = ctx(&t, vec![selected("net.summyt.anathema.net", &[])]);
    kc::esp(&chose, &t.p("kernel"), &t.p("esp2"), "UUID").unwrap();
    assert_eq!(files_under(&t.p("esp2")), plain);
    let trailer = anathema_xboot::drivers::Trailer { ids: vec!["net.summyt.anathema.net".into()], args: Vec::new() };
    t.put("kernel/xkc.bin", [b"kernel/xkc.bin".to_vec(), trailer.bytes()].concat());
    kc::esp(&chose, &t.p("kernel"), &t.p("esp1"), "UUID").unwrap();
    let with = files_under(&t.p("esp1"));
    let extra: Vec<&String> = with.iter().filter(|f| !plain.contains(f)).collect();
    assert_eq!(extra, ["anathema/drivers-state", "anathema/xkc-plain.bin"]);
    for f in &plain {
        assert_eq!(f == "anathema/xkc.bin", fs::read(t.p("esp0").join(f)).unwrap() != fs::read(t.p("esp1").join(f)).unwrap(), "{f}");
    }
    let state = anathema_xboot::drivers::State::parse(&fs::read(t.p("esp1/anathema/drivers-state")).unwrap()).unwrap();
    assert_eq!(state, anathema_xboot::drivers::State::new(&["net.summyt.anathema.net".to_string()]));
    assert_eq!(stamp(&[]), "");
}

#[test]
fn drivers_that_cannot_be_added_do_not_stop_the_build() {
    let t = Tmp::new("build");
    let marker = anathema_xboot::drivers::STATE;
    let helper = "assets/Anathema.app/Contents/MacOS/anathema-update-helper";
    t.put("assets/BOOTX64.EFI", marker);
    t.put(helper, marker);
    let cache = fetched(&t, &[("Net", json!({}))], &["net"]);
    let ids = vec!["net.summyt.anathema.net".to_string()];
    let k = key().verifying_key();
    let take = || chosen(&t.p("assets"), &cache, &ids, &k).len();
    assert_eq!(take(), 1);
    // a helper, then a loader, from before the record existed
    t.put(helper, "old");
    assert_eq!(take(), 0);
    t.put(helper, marker);
    t.put("assets/BOOTX64.EFI", "old");
    assert_eq!(take(), 0);
    t.put("assets/BOOTX64.EFI", marker);
    // a tar that changed since the fetch
    t.put("cache/drivers/Net.kext.tar", "changed");
    assert_eq!(take(), 0);

    // and `build` itself goes past them: it fails on the pretend installer, not on the drivers
    for f in ["AnathemaAccel.kext/Contents/Info.plist", "AnathemaACPIPlatform.kext/Contents/Info.plist",
        "AnathemaAMFI.kext/Contents/Info.plist", "M27Installer.app/Contents/MacOS/M27Installer",
        "Anathema.app/Contents/Info.plist", "Anathema.app/Contents/MacOS/Anathema"] {
        t.put(&format!("assets/{f}"), "old");
    }
    t.put("source.pkg", "pkg");
    let run = |installed: bool| {
        let mut argv: Vec<String> = ["--cache", "cache", "--out", "out", "--assets", "assets", "--source", "source.pkg"]
            .chunks(2)
            .flat_map(|c| [c[0].to_string(), t.p(c[1]).display().to_string()])
            .collect();
        argv.extend(["--drivers", "net.summyt.anathema.net", "--password-stdin"].map(String::from));
        if installed {
            argv.push("--installed".into());
        }
        let mut a = crate::Args::parse(&argv, &["password-stdin", "installed"]).unwrap();
        a.secret = Some("password123".into());
        let e = crate::build::run(&a).unwrap_err();
        (format!("{e:#}"), e.downcast_ref::<crate::Fail>().map_or("", |f| f.code))
    };
    assert!(run(false).0.contains("--installed"));
    let (text, code) = run(true);
    assert_ne!(code, "drivers", "{text}");
}

/// With Apple's KDK and the real kexts (not on CI). ANATHEMA_KC_CACHE: a `--cache` holding the unpacked KDK;
/// ANATHEMA_KC_ASSETS: an assets folder with the built kexts; ANATHEMA_KC_DRIVERS: a release folder signed with the
/// throwaway key whose raw public half, base64, is ANATHEMA_KC_KEY. ANATHEMA_KC_OUT keeps the output.
#[test]
#[ignore]
fn the_real_collections() {
    let env = |n: &str| std::env::var(n).unwrap_or_else(|_| panic!("{n} is not set"));
    let out = PathBuf::from(env("ANATHEMA_KC_OUT"));
    let assets = PathBuf::from(env("ANATHEMA_KC_ASSETS"));
    let cache = PathBuf::from(env("ANATHEMA_KC_CACHE"));
    let key = anathema_update::manifest::parse_key(&env("ANATHEMA_KC_KEY")).unwrap();
    let source = Source::Folder(PathBuf::from(env("ANATHEMA_KC_DRIVERS")));
    let catalog = load(&source, None, &key).unwrap();
    let all: Vec<String> = drivers_of(&catalog.manifest).into_iter().map(|d| d.id).collect();
    fetch(&source, &cache, &all, &key).unwrap();

    let mut c = ctx(&Tmp::new("real"), Vec::new());
    c.cache = cache.clone();
    c.assets = assets.clone();
    kc::build(&c, &out.join("plain")).unwrap();
    let plain = fs::read(out.join("plain/xkc.bin")).unwrap();

    // one at a time, then all of them
    let mut sets: Vec<Vec<String>> = all.iter().map(|id| vec![id.clone()]).collect();
    sets.push(all.clone());
    let mut failed = Vec::new();
    for ids in sets {
        c.drivers = select(&cache, &ids, &built_in(&assets), &key).unwrap();
        let name = if ids.len() == 1 { ids[0].rsplit('.').next().unwrap().to_string() } else { "all".to_string() };
        match kc::build(&c, &out.join(&name)) {
            Ok(()) => {
                let with = fs::read(out.join(&name).join("xkc.bin")).unwrap();
                let split = anathema_xboot::drivers::split(&with);
                let went_in = split.as_ref().map_or(0, |s| s.1.ids.len());
                if went_in != c.drivers.len() {
                    failed.push(format!("{name}: {went_in} of {} drivers linked", c.drivers.len()));
                    continue;
                }
                assert_eq!(fs::read(out.join(&name).join("xkc-plain.bin")).unwrap(), plain, "{name}");
                let (len, trailer) = split.unwrap();
                println!("LINKED {name}: {} bytes (plain {}), {:?}", len, plain.len(), trailer);
            }
            Err(e) => failed.push(format!("{name}: {e:#}")),
        }
    }
    assert!(failed.is_empty(), "{failed:#?}");
}
