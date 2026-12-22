//! `drivers list` and `drivers fetch`, and what `build --drivers` takes from them (docs/anathema-drivers.md): our own
//! kexts for parts of this PC that an install does not cover by itself, from a signed `drivers-vX.Y.Z` release.
//! Nothing from the catalog is used before its signature checks out, and nothing about this PC leaves it.

use crate::{ev, fail, kc, Args};
use anathema_kc::macho::x86_64_slice;
use anathema_media::kdk::pin::KDK_27;
use anathema_update::manifest::{self, FileEntry, Manifest};
use anathema_update::revoked::{self, Channel};
use anyhow::{Context, Result};
use ed25519_dalek::VerifyingKey;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

/// The only boot arguments a driver may ask for.
pub const BOOT_ARGS_ALLOWED: [&str; 1] = ["anacpi_events=1"];
const RELEASES: &str = "https://api.github.com/repos/summythq/anathema/releases?per_page=100";
const SIGNATURE: &str = "manifest.json.sig";
const SIGNATURE_MAX: u64 = 4096;
const TAR_ENTRIES_MAX: usize = 200;
const TAR_BYTES_MAX: u64 = 64 << 20;

/// The folder under `--cache` that `fetch` fills and `build` reads.
pub fn cache_dir(cache: &Path) -> PathBuf {
    cache.join("drivers")
}

fn network<T>(what: impl std::fmt::Display) -> Result<T> {
    fail("drivers-network", format!("The list of drivers could not be downloaded: {what}"), "check the internet connection, or go on without added drivers")
}

fn untrusted<T>(what: impl std::fmt::Display) -> Result<T> {
    fail("drivers-signature", format!("The list of drivers is not trusted: {what}"), "go on without added drivers")
}

fn refuse<T>(what: impl Into<String>) -> Result<T> {
    fail("drivers", what, "go on without that driver")
}

// ---------------------------------------------------------------- the catalog

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    /// the newest `drivers-v` release of the project
    Releases,
    Url(String),
    Folder(PathBuf),
}

impl Source {
    pub fn parse(s: Option<&str>) -> Source {
        match s {
            None | Some("") => Source::Releases,
            Some(u) if u.starts_with("https://") || u.starts_with("http://") => Source::Url(u.trim_end_matches('/').to_string()),
            Some(p) => Source::Folder(PathBuf::from(p)),
        }
    }
    fn text(&self) -> String {
        match self {
            Source::Releases => String::new(),
            Source::Url(u) => u.clone(),
            Source::Folder(p) => p.display().to_string(),
        }
    }
}

/// None when there is no such file.
fn get(url: &str, max: u64) -> Result<Option<Vec<u8>>> {
    let client = anathema_media::http::client()?;
    let mut last = String::new();
    for attempt in 0..3 {
        std::thread::sleep(std::time::Duration::from_secs(attempt * 2));
        match client.get(url).send() {
            Ok(r) if r.status().as_u16() == 404 => return Ok(None),
            Ok(r) if !r.status().is_success() => last = format!("{url}: {}", r.status()),
            Ok(r) => {
                let mut out = Vec::new();
                match r.take(max + 1).read_to_end(&mut out) {
                    Ok(_) if out.len() as u64 > max => return network(format!("{url} is larger than {max} bytes")),
                    Ok(_) => return Ok(Some(out)),
                    Err(e) => last = format!("{url}: {e}"),
                }
            }
            Err(e) => last = e.to_string(),
        }
    }
    network(last)
}

fn read_capped(path: &Path, max: u64) -> Result<Option<Vec<u8>>> {
    let f = match fs::File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return network(format!("{}: {e}", path.display())),
    };
    let mut out = Vec::new();
    if f.take(max + 1).read_to_end(&mut out).is_err() || out.len() as u64 > max {
        return network(format!("{} cannot be read", path.display()));
    }
    Ok(Some(out))
}

/// name -> url, for the newest drivers release and for the list of withdrawn updates.
type Assets = BTreeMap<String, String>;

struct Releases {
    version: String,
    drivers: Assets,
    revoked: Assets,
}

fn pick_releases(json: &[u8]) -> Result<Releases> {
    let list: Vec<Value> = match serde_json::from_slice(json) {
        Ok(l) => l,
        Err(e) => return network(format!("the release list is not readable: {e}")),
    };
    let assets = |r: &Value| -> Assets {
        r["assets"].as_array().into_iter().flatten().filter_map(|a| Some((a["name"].as_str()?.to_string(), a["browser_download_url"].as_str()?.to_string()))).collect()
    };
    let published = |r: &&Value| r["draft"] != true && r["prerelease"] != true;
    let newest = list
        .iter()
        .filter(published)
        .filter_map(|r| {
            let v = r["tag_name"].as_str()?.strip_prefix("drivers-v")?;
            Some((manifest::parse_version(v)?, v.to_string(), r))
        })
        .max_by_key(|(n, _, _)| *n);
    let Some((_, version, release)) = newest else { return network("there is no drivers release yet") };
    let revoked = list.iter().filter(published).find(|r| r["tag_name"] == "revoked").map(assets).unwrap_or_default();
    Ok(Releases { version, drivers: assets(release), revoked })
}

/// A verified catalog.
pub struct Catalog {
    pub manifest: Manifest,
    signed: (Vec<u8>, Vec<u8>),
    revoked: Option<(Vec<u8>, Vec<u8>)>,
    source: Source,
    urls: Assets,
}

/// Signature first; then the manifest's own rules and the list of withdrawn updates.
fn verify(mbytes: &[u8], sig: &[u8], revoked_list: Option<&(Vec<u8>, Vec<u8>)>, seen_serial: u64, key: &VerifyingKey) -> Result<(Manifest, u64)> {
    if let Err(e) = manifest::verify_signature(mbytes, sig, key) {
        return untrusted(e);
    }
    let m = match manifest::parse(mbytes) {
        Ok(m) => m,
        Err(e) => return refuse(format!("The list of drivers is not valid: {e}")),
    };
    if m.kind.as_deref() != Some("drivers") {
        return refuse("That is not a list of drivers.");
    }
    let mut serial = seen_serial;
    if let Some((list, sig)) = revoked_list {
        if let Err(e) = manifest::verify_signature(list, sig, key) {
            return untrusted(format!("the list of withdrawn updates: {e}"));
        }
        let list = match revoked::parse(list) {
            Ok(l) => l,
            Err(e) => return untrusted(format!("the list of withdrawn updates: {e}")),
        };
        if list.serial < seen_serial {
            return untrusted("the list of withdrawn updates is older than one seen before");
        }
        serial = list.serial;
        if list.withdraws(Channel::Drivers, &m.version) {
            return refuse(format!("Drivers {} were withdrawn.", m.version));
        }
    }
    Ok((m, serial))
}

fn seen_serial(cache: Option<&Path>) -> u64 {
    cache.and_then(|c| fs::read_to_string(cache_dir(c).join("revoked-serial")).ok()).and_then(|s| s.trim().parse().ok()).unwrap_or(0)
}

pub fn load(source: &Source, cache: Option<&Path>, key: &VerifyingKey) -> Result<Catalog> {
    let mut urls = Assets::new();
    let mut release_version = None;
    let max = |name: &str| if name.ends_with(".sig") { SIGNATURE_MAX } else { manifest::MANIFEST_MAX };
    let names = ["manifest.json", SIGNATURE, revoked::LIST, revoked::SIGNATURE];
    let mut files: Vec<Option<Vec<u8>>> = Vec::new();
    match source {
        Source::Folder(dir) => {
            for n in names {
                files.push(read_capped(&dir.join(n), max(n))?);
            }
        }
        Source::Url(base) => {
            for n in names {
                files.push(get(&format!("{base}/{n}"), max(n))?);
            }
        }
        Source::Releases => {
            let json = get(RELEASES, 8 << 20)?.context("no release list")?;
            let r = pick_releases(&json)?;
            for (i, n) in names.iter().enumerate() {
                let url = if i < 2 { r.drivers.get(*n) } else { r.revoked.get(*n) };
                let data = match url {
                    Some(u) => get(u, max(n))?,
                    None => None,
                };
                files.push(data);
            }
            if files[2].is_none() || files[3].is_none() {
                return network("the list of withdrawn updates is missing, so drivers cannot be checked against it");
            }
            release_version = Some(r.version);
            urls = r.drivers;
        }
    }
    let mut files = files.into_iter();
    let (m, sig, list, list_sig) = (files.next().flatten(), files.next().flatten(), files.next().flatten(), files.next().flatten());
    let (Some(mbytes), Some(sig)) = (m, sig) else { return network(format!("no manifest.json and signature in {}", source.text())) };
    let revoked = match (list, list_sig) {
        (Some(a), Some(b)) => Some((a, b)),
        (None, None) => None,
        _ => return untrusted("the list of withdrawn updates and its signature do not come together"),
    };
    let (manifest, serial) = verify(&mbytes, &sig, revoked.as_ref(), seen_serial(cache), key)?;
    if release_version.is_some_and(|v| v != manifest.version) {
        return untrusted("the release holds the manifest of another version");
    }
    if let Some(c) = cache.filter(|_| serial > 0) {
        fs::create_dir_all(cache_dir(c))?;
        fs::write(cache_dir(c).join("revoked-serial"), serial.to_string())?;
    }
    Ok(Catalog { manifest, signed: (mbytes, sig), revoked, source: source.clone(), urls })
}

/// Keeps the verified catalog where `fetch` and `build` look for it.
fn keep(c: &Catalog, cache: &Path) -> Result<()> {
    let dir = cache_dir(cache);
    fs::create_dir_all(&dir)?;
    let put = |n: &str, data: &[u8]| fs::write(dir.join(n), data).with_context(|| format!("writing {n}"));
    put("manifest.json", &c.signed.0)?;
    put(SIGNATURE, &c.signed.1)?;
    match &c.revoked {
        Some((list, sig)) => {
            put(revoked::LIST, list)?;
            put(revoked::SIGNATURE, sig)?;
        }
        None => {
            let _ = fs::remove_file(dir.join(revoked::LIST));
            let _ = fs::remove_file(dir.join(revoked::SIGNATURE));
        }
    }
    put("source.txt", c.source.text().as_bytes())
}

// ---------------------------------------------------------------- the drivers

/// A catalog entry with its defaults filled in.
#[derive(Debug, Clone)]
pub struct Driver {
    pub id: String,
    pub file: FileEntry,
}

impl Driver {
    fn new(f: &FileEntry) -> Driver {
        let stem = f.name.strip_suffix(".kext.tar").unwrap_or(&f.name);
        let id = f.driver.id.clone().unwrap_or_else(|| format!("net.summyt.anathema.{}", stem.strip_prefix("Anathema").unwrap_or(stem).to_ascii_lowercase()));
        Driver { id, file: f.clone() }
    }
    pub fn title(&self) -> &str {
        self.file.driver.title.as_deref().unwrap_or_else(|| self.file.name.strip_suffix(".kext.tar").unwrap_or(&self.file.name))
    }
    /// "pc" only when the catalog says exactly that
    pub fn tested(&self) -> &'static str {
        if self.file.driver.tested.as_deref() == Some("pc") {
            "pc"
        } else {
            "vm"
        }
    }
}

fn drivers_of(m: &Manifest) -> Vec<Driver> {
    m.files.iter().map(Driver::new).collect()
}

/// `ids` and everything they need, in the catalog's order.
fn closure(all: &[Driver], ids: &[String]) -> Result<Vec<Driver>> {
    let mut wanted: BTreeSet<&str> = BTreeSet::new();
    let mut queue: Vec<&str> = ids.iter().map(String::as_str).collect();
    while let Some(id) = queue.pop() {
        let mut found = all.iter().filter(|d| d.id == id);
        let (Some(d), None) = (found.next(), found.next()) else { return refuse(format!("The list of drivers has no one driver {id}.")) };
        if wanted.insert(id) {
            queue.extend(d.file.driver.needs.iter().map(String::as_str));
        }
    }
    if wanted.is_empty() {
        return refuse("No driver was chosen.");
    }
    Ok(all.iter().filter(|d| wanted.contains(d.id.as_str())).cloned().collect())
}

pub fn split_ids(s: &str) -> Vec<String> {
    s.split(',').map(str::trim).filter(|i| !i.is_empty()).map(str::to_string).collect()
}

// ---------------------------------------------------------------- the hardware

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Bus {
    Pci,
    Usb,
    Acpi,
}

/// One part, by the ids drivers match on. No serial numbers are read.
#[derive(Debug, Clone)]
pub struct Part {
    pub bus: Bus,
    pub vendor: u16,
    pub device: u16,
    pub subsystem: Option<(u16, u16)>,
    /// PCI class with programming interface; for USB class << 16 | subclass << 8 of one interface or the device
    pub classes: Vec<u32>,
    /// ACPI ids
    pub ids: Vec<String>,
    /// the USB product string
    pub product: String,
}

#[derive(Debug, Default)]
pub struct Hardware {
    pub parts: Vec<Part>,
    pub cpu_vendor: String,
    pub cpu_features: BTreeSet<String>,
    /// the pci.ids file, when the system has one
    names: String,
}

fn text(p: &Path) -> Option<String> {
    Some(fs::read_to_string(p).ok()?.trim().to_string())
}

fn hex(p: &Path) -> Option<u32> {
    u32::from_str_radix(text(p)?.trim_start_matches("0x"), 16).ok()
}

fn entries(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).collect();
    v.sort();
    v
}

/// `root` is "/", or a saved tree with sys/ (and proc/cpuinfo, usr/share/hwdata/pci.ids).
pub fn read_hardware(root: &Path) -> Hardware {
    let mut hw = Hardware::default();
    let cpuinfo = fs::read_to_string(root.join("proc/cpuinfo")).unwrap_or_default();
    for line in cpuinfo.lines() {
        match line.split_once(':').map(|(k, v)| (k.trim(), v.trim())) {
            Some(("vendor_id", v)) => hw.cpu_vendor = v.to_string(),
            Some(("flags", v)) => hw.cpu_features = v.split_whitespace().map(str::to_string).collect(),
            _ => {}
        }
    }
    hw.names = ["usr/share/hwdata/pci.ids", "usr/share/misc/pci.ids"].iter().find_map(|p| fs::read_to_string(root.join(p)).ok()).unwrap_or_default();
    let part = |bus, vendor, device| Part { bus, vendor, device, subsystem: None, classes: Vec::new(), ids: Vec::new(), product: String::new() };
    for d in entries(&root.join("sys/bus/pci/devices")) {
        let (Some(vendor), Some(device)) = (hex(&d.join("vendor")), hex(&d.join("device"))) else { continue };
        let mut p = part(Bus::Pci, vendor as u16, device as u16);
        p.subsystem = hex(&d.join("subsystem_vendor")).zip(hex(&d.join("subsystem_device"))).map(|(a, b)| (a as u16, b as u16));
        p.classes = hex(&d.join("class")).into_iter().collect();
        hw.parts.push(p);
    }
    let usb = entries(&root.join("sys/bus/usb/devices"));
    for d in &usb {
        let (Some(vendor), Some(device)) = (hex(&d.join("idVendor")), hex(&d.join("idProduct"))) else { continue };
        let mut p = part(Bus::Usb, vendor as u16, device as u16);
        p.product = text(&d.join("product")).unwrap_or_default();
        let name = d.file_name().unwrap_or_default().to_string_lossy().into_owned();
        for i in usb.iter().filter(|i| i.file_name().is_some_and(|n| n.to_string_lossy().starts_with(&format!("{name}:")))) {
            if let Some(class) = hex(&i.join("bInterfaceClass")) {
                p.classes.push(class << 16 | hex(&i.join("bInterfaceSubClass")).unwrap_or(0) << 8);
            }
        }
        hw.parts.push(p);
    }
    for d in entries(&root.join("sys/bus/acpi/devices")) {
        // absent devices are listed too, with status 0
        if text(&d.join("status")).is_some_and(|s| s == "0") {
            continue;
        }
        let Some(alias) = text(&d.join("modalias")) else { continue };
        let Some(ids) = alias.strip_prefix("acpi:") else { continue };
        let mut p = part(Bus::Acpi, 0, 0);
        p.ids = ids.split(':').filter(|i| !i.is_empty()).map(str::to_string).collect();
        hw.parts.push(p);
    }
    hw
}

fn id4(v: &Value) -> Option<u16> {
    u16::from_str_radix(v.as_str()?, 16).ok()
}

fn rule_hits(kind: &str, rule: &Value, p: &Part) -> bool {
    match kind {
        "pci" => {
            p.bus == Bus::Pci
                && id4(&rule["vendor"]) == Some(p.vendor)
                && id4(&rule["device"]) == Some(p.device)
                && rule["subsystem"].as_str().is_none_or(|s| p.subsystem.is_some_and(|(a, b)| s == format!("{a:04x}:{b:04x}")))
        }
        "usb" => p.bus == Bus::Usb && id4(&rule["vendor"]) == Some(p.vendor) && id4(&rule["product"]) == Some(p.device),
        "acpi" => p.bus == Bus::Acpi && rule.as_str().is_some_and(|a| p.ids.iter().any(|i| i == a)),
        _ => false,
    }
}

/// The parts a driver is for, empty when it is for none. Any rule within a kind matches, every kind must match, and
/// `pci_class` is one more way to match PCI.
fn matching<'a>(d: &Driver, hw: &'a Hardware) -> Vec<&'a Part> {
    let m = d.file.matching.clone().unwrap_or(Value::Null);
    if let Some(cpu) = m.get("cpu").filter(|c| !c.is_null()) {
        if cpu["vendor"].as_str().is_some_and(|v| v != hw.cpu_vendor) || cpu["features"].as_array().into_iter().flatten().any(|f| !f.as_str().is_some_and(|f| hw.cpu_features.contains(f))) {
            return Vec::new();
        }
    }
    let class_hits = |p: &Part| p.bus == Bus::Pci && p.classes.iter().any(|c| d.file.driver.pci_class.iter().any(|w| format!("{c:06x}").starts_with(w.as_str())));
    let mut hits: Vec<&Part> = Vec::new();
    for kind in ["pci", "usb", "acpi"] {
        let rules = m.get(kind).and_then(Value::as_array);
        let classes = kind == "pci" && !d.file.driver.pci_class.is_empty();
        if rules.is_none() && !classes {
            continue;
        }
        let found: Vec<&Part> = hw.parts.iter().filter(|p| rules.into_iter().flatten().any(|r| rule_hits(kind, r, p)) || (classes && class_hits(p))).collect();
        if found.is_empty() {
            return Vec::new();
        }
        hits.extend(found);
    }
    hits
}

/// What every install drives by itself, for the parts people care about. The Ethernet ids are our own kexts'.
fn built_in_network(vendor: u16, device: u16) -> bool {
    const PLISTS: [&str; 3] = [
        include_str!("../../../tools/m27/kext/AnathemaEM/Info.plist"),
        include_str!("../../../tools/m27/kext/AnathemaIGC/Info.plist"),
        include_str!("../../../tools/m27/kext/AnathemaRE/Info.plist"),
    ];
    let word = format!("0x{device:04x}{vendor:04x}");
    // virtio-net, and Apple's driver for the RTL8125
    (vendor == 0x1af4 && matches!(device, 0x1000 | 0x1041))
        || (vendor == 0x10ec && device == 0x8125)
        || PLISTS.iter().any(|p| p.split(|c: char| c.is_whitespace() || c == '<' || c == '>').any(|w| w.eq_ignore_ascii_case(&word)))
}

/// (category, included in every install) for a part people care about, None for the rest.
fn category(p: &Part) -> Option<(&'static str, bool)> {
    let class = *p.classes.first().unwrap_or(&0);
    match p.bus {
        Bus::Pci => match class >> 8 {
            0x0280 => Some(("Wi-Fi", false)),
            0x0200..=0x02ff => Some(("Ethernet", built_in_network(p.vendor, p.device))),
            // AnathemaHDA skips the sound function of NVIDIA and AMD graphics cards
            0x0403 => Some(("Sound", !matches!(p.vendor, 0x10de | 0x1002))),
            0x0400..=0x04ff => Some(("Sound", false)),
            0x0300..=0x03ff => Some(("Graphics", true)),
            0x0104 => Some(("Storage", p.vendor == 0x8086 && matches!(p.device, 0x2822 | 0x2826 | 0x282a))),
            0x0100..=0x01ff => Some(("Storage", matches!(class, 0x010601 | 0x010802) || p.vendor == 0x1af4)),
            _ => None,
        },
        Bus::Usb => p.classes.iter().find_map(|c| match (c >> 16, c >> 8 & 0xff) {
            (3, _) => Some(("Input", true)),
            (1, _) => Some(("Sound", false)),
            (2, 6) => Some(("Ethernet", true)),
            _ => None,
        }),
        Bus::Acpi => None,
    }
}

fn pci_name(names: &str, category: &str, vendor: u16, device: u16) -> Option<String> {
    let (v, d) = (format!("{vendor:04x}  "), format!("\t{device:04x}  "));
    let mut lines = names.lines().skip_while(|l| !l.starts_with(&v));
    let maker = lines.next()?.get(v.len()..)?;
    let model = lines.take_while(|l| l.starts_with('\t') || l.starts_with('#') || l.is_empty()).find_map(|l| l.strip_prefix(d.as_str()));
    Some(match model {
        Some(m) => format!("{maker} {m}"),
        None => format!("{maker} {category} controller"),
    })
}

fn device_text(p: &Part, category: &str, names: &str) -> String {
    match p.bus {
        Bus::Pci => format!("{} [{:04x}:{:04x}]", pci_name(names, category, p.vendor, p.device).unwrap_or_else(|| format!("{category} controller")), p.vendor, p.device),
        Bus::Usb => {
            let name = if p.product.is_empty() { format!("USB {} device", category.to_ascii_lowercase()) } else { p.product.clone() };
            format!("{name} [{:04x}:{:04x}]", p.vendor, p.device)
        }
        Bus::Acpi => format!("Built-in device [{}]", p.ids.first().map(String::as_str).unwrap_or("")),
    }
}

/// The `driver` events: one per part we have a driver for, or that people care about.
pub fn events(m: &Manifest, hw: &Hardware) -> Vec<Value> {
    let all = drivers_of(m);
    let mut out: Vec<Value> = Vec::new();
    let mut covered: Vec<*const Part> = Vec::new();
    let mut seen = BTreeSet::new();
    for d in &all {
        for p in matching(d, hw) {
            covered.push(p);
            let cat = category(p).map_or("Input", |c| c.0);
            // a laptop's keyboard and touchpad are several ACPI devices and one thing to tick
            let device = device_text(p, cat, &hw.names);
            if !seen.insert((d.id.clone(), if p.bus == Bus::Acpi { String::new() } else { device.clone() })) {
                continue;
            }
            out.push(json!({"event": "driver", "id": d.id, "name": d.title(), "device": device, "state": "add", "tested": d.tested(),
                "bytes": d.file.size, "description": d.file.driver.description.as_deref().unwrap_or("")}));
        }
    }
    for p in &hw.parts {
        if covered.iter().any(|&c| std::ptr::eq(c, p)) {
            continue;
        }
        let Some((cat, included)) = category(p) else { continue };
        let description = match (included, cat) {
            (true, "Graphics") => "Basic display only, without graphics acceleration.",
            (true, _) => "Part of every install.",
            (false, _) => "Anathema has no driver for this part.",
        };
        out.push(json!({"event": "driver", "id": null, "name": cat, "device": device_text(p, cat, &hw.names),
            "state": if included { "included" } else { "none" }, "tested": null, "bytes": 0, "description": description}));
    }
    out
}

// ---------------------------------------------------------------- list, fetch

pub fn run(sub: Option<&str>, a: &Args) -> Result<()> {
    let key = anathema_update::embedded_key();
    let cache = a.path("cache");
    match sub {
        Some("list") => list(&Source::parse(a.opt("catalog")), cache.as_deref(), a.path("hardware").as_deref().unwrap_or(Path::new("/")), &key),
        Some("fetch") => {
            let cache = PathBuf::from(a.need("cache")?);
            // without --catalog: where `list` last got it from
            let kept = fs::read_to_string(cache_dir(&cache).join("source.txt")).ok();
            let source = Source::parse(a.opt("catalog").or(kept.as_deref()));
            fetch(&source, &cache, &split_ids(a.need("select")?), &key)
        }
        _ => fail("args", "drivers list or drivers fetch", ""),
    }
}

fn list(source: &Source, cache: Option<&Path>, root: &Path, key: &VerifyingKey) -> Result<()> {
    let c = load(source, cache, key)?;
    if let Some(cache) = cache {
        keep(&c, cache)?;
    }
    let events = events(&c.manifest, &read_hardware(root));
    let count = events.len();
    events.into_iter().for_each(ev::emit);
    ev::emit(json!({"event": "drivers", "count": count}));
    Ok(())
}

fn sha(data: &[u8]) -> String {
    format!("{:x}", Sha256::digest(data))
}

fn is_file_of(path: &Path, f: &FileEntry) -> bool {
    matches!(read_capped(path, f.size), Ok(Some(d)) if d.len() as u64 == f.size && sha(&d) == f.sha256)
}

pub fn fetch(source: &Source, cache: &Path, ids: &[String], key: &VerifyingKey) -> Result<()> {
    let c = load(source, Some(cache), key)?;
    let wanted = closure(&drivers_of(&c.manifest), ids)?;
    let dir = cache_dir(cache);
    fs::create_dir_all(&dir)?;
    ev::step("drivers", "Downloading drivers");
    let t = std::time::Instant::now();
    let total: u64 = wanted.iter().map(|d| d.file.size).sum();
    let mut done = 0;
    let mut progress = ev::Progress::new("bytes");
    for d in &wanted {
        let (to, part) = (dir.join(&d.file.name), dir.join(format!("{}.part", d.file.name)));
        progress.at(done, total);
        if !is_file_of(&to, &d.file) {
            let data = match &c.source {
                Source::Folder(from) => read_capped(&from.join(&d.file.name), d.file.size)?,
                Source::Url(base) => get(&format!("{base}/{}", d.file.name), d.file.size)?,
                Source::Releases => match c.urls.get(&d.file.name) {
                    Some(u) => get(u, d.file.size)?,
                    None => None,
                },
            };
            let Some(data) = data else { return network(format!("{} is missing", d.file.name)) };
            if data.len() as u64 != d.file.size || sha(&data) != d.file.sha256 {
                return refuse(format!("{} does not match the signed list.", d.file.name));
            }
            fs::write(&part, &data)?;
            fs::rename(&part, &to)?;
        }
        done += d.file.size;
    }
    progress.at(done, total);
    keep(&c, cache)?;
    // everything that can be refused without the KDK is refused here, before the installer touches a drive
    let check = dir.join("check");
    let checked = select(cache, ids, &all_built_in(), key).and_then(|s| unpack_all(&s, &check));
    let _ = fs::remove_dir_all(&check);
    checked?;
    ev::step_end("drivers", t.elapsed().as_secs_f64(), false);
    ev::emit(fetched_event(&wanted));
    Ok(())
}

/// `ids` alone would leave the screens without a name for a driver that was added because another needs it: such
/// a one can match no part of this PC, so no `driver` event named it.
fn fetched_event(wanted: &[Driver]) -> Value {
    json!({"event": "drivers-fetched", "ids": wanted.iter().map(|d| &d.id).collect::<Vec<_>>(),
        "drivers": wanted.iter().map(|d| json!({"id": d.id, "name": d.title(), "tested": d.tested()})).collect::<Vec<_>>()})
}

// ---------------------------------------------------------------- build

/// A chosen driver out of the verified cache.
#[derive(Debug, Clone)]
pub struct Selected {
    pub id: String,
    /// "Name.kext"
    pub kext: String,
    pub sha256: String,
    /// the tar's bytes, checked against the signed list: what is unpacked is what was verified
    data: Vec<u8>,
    /// bundle ids of the chosen drivers this one cannot go without
    pub needs: Vec<String>,
    /// Apple's kexts that must not load with this one: their code and personalities are left out
    pub without: Vec<String>,
    pub boot_args: Vec<String>,
}

/// What the kernel step's stamp holds for `drivers`: nothing without any.
pub fn stamp(drivers: &[Selected]) -> String {
    drivers.iter().map(|d| format!(" +{}:{}", d.id, d.sha256)).collect()
}

/// `ids` and what they need, from the cache `fetch` filled, checked again from the signature down. `built_in` are the
/// bundle ids of our kexts that the collection has anyway.
pub fn select(cache: &Path, ids: &[String], built_in: &[&str], key: &VerifyingKey) -> Result<Vec<Selected>> {
    let dir = cache_dir(cache);
    let read = |n: &str, max: u64| read_capped(&dir.join(n), max);
    let (Some(mbytes), Some(sig)) = (read("manifest.json", manifest::MANIFEST_MAX)?, read(SIGNATURE, SIGNATURE_MAX)?) else {
        return refuse("The drivers have not been downloaded: run drivers fetch first.");
    };
    let list = read(revoked::LIST, manifest::MANIFEST_MAX)?.zip(read(revoked::SIGNATURE, SIGNATURE_MAX)?);
    let (m, _) = verify(&mbytes, &sig, list.as_ref(), seen_serial(Some(cache)), key)?;
    let wanted = closure(&drivers_of(&m), ids)?;
    let mut out = Vec::new();
    for d in &wanted {
        if built_in.contains(&d.id.as_str()) {
            return refuse(format!("{} is already part of every install.", d.title()));
        }
        if let Some(k) = d.file.driver.kdk.as_deref().filter(|k| *k != KDK_27.build) {
            return refuse(format!("{} is made for another macOS build ({k}).", d.title()));
        }
        let mut without = Vec::new();
        for c in &d.file.driver.conflicts {
            if c.starts_with("com.apple.") {
                without.push(c.clone());
            } else if built_in.contains(&c.as_str()) || wanted.iter().any(|w| &w.id == c) {
                let other = wanted.iter().find(|w| &w.id == c).map_or(c.as_str(), |w| w.title());
                return refuse(format!("{} and {other} cannot both be added.", d.title()));
            }
        }
        if let Some(a) = d.file.driver.boot_args.iter().find(|a| !BOOT_ARGS_ALLOWED.contains(&a.as_str())) {
            return refuse(format!("{} asks for a boot argument this installer does not allow: {a}", d.title()));
        }
        let data = match read_capped(&dir.join(&d.file.name), d.file.size)? {
            Some(data) if data.len() as u64 == d.file.size && sha(&data) == d.file.sha256 => data,
            _ => return refuse(format!("{} is missing or was changed: run drivers fetch again.", d.file.name)),
        };
        let kext = d.file.name.strip_suffix(".tar").unwrap_or(&d.file.name).to_string();
        out.push(Selected { id: d.id.clone(), kext, sha256: d.file.sha256.clone(), data, needs: d.file.driver.needs.clone(), without, boot_args: d.file.driver.boot_args.clone() });
    }
    Ok(out)
}

/// Unpacks a driver's tar into `into/<kext>`. Only plain files and folders under that one folder.
fn unpack(data: &[u8], kext: &str, into: &Path) -> Result<()> {
    let mut archive = tar::Archive::new(data);
    let (mut count, mut total) = (0usize, 0u64);
    for entry in archive.entries()? {
        let mut entry = entry.context("reading a driver's archive")?;
        count += 1;
        total = total.saturating_add(entry.size());
        if count > TAR_ENTRIES_MAX || total > TAR_BYTES_MAX {
            return refuse(format!("{kext} is larger than a driver can be."));
        }
        let kind = entry.header().entry_type();
        let raw = String::from_utf8_lossy(&entry.path_bytes()).into_owned();
        let name = if kind.is_dir() { raw.strip_suffix('/').unwrap_or(&raw) } else { &raw };
        let parts: Vec<&str> = name.split('/').collect();
        // a backslash or a colon would mean something else on a Windows host
        if parts[0] != kext || parts.iter().any(|p| p.is_empty() || *p == "." || *p == ".." || p.contains(['\\', ':', '\0'])) {
            return refuse(format!("{kext} holds a file name that is not allowed: {raw:?}"));
        }
        let path = parts.iter().fold(into.to_path_buf(), |p, c| p.join(c));
        match kind {
            tar::EntryType::Directory => fs::create_dir_all(&path)?,
            tar::EntryType::Regular if parts.len() > 1 => {
                fs::create_dir_all(path.parent().context("no folder")?)?;
                let size = entry.size();
                // create_new: nothing that is there is written over, also not under another spelling
                let mut out = fs::OpenOptions::new().write(true).create_new(true).open(&path).with_context(|| format!("unpacking {raw}"))?;
                if std::io::copy(&mut entry, &mut out)? != size {
                    return refuse(format!("{kext} is cut short."));
                }
            }
            _ => return refuse(format!("{kext} holds something that is not a file or folder: {raw:?}")),
        }
    }
    Ok(())
}

fn bundle_ids(dir: &Path, out: &mut Vec<String>) -> Result<()> {
    for p in entries(dir) {
        if p.is_dir() {
            bundle_ids(&p, out)?;
        } else if p.file_name().is_some_and(|n| n.eq_ignore_ascii_case("Info.plist")) {
            let v = plist::Value::from_file(&p).with_context(|| format!("reading {}", p.display()))?;
            out.extend(v.as_dictionary().and_then(|d| d.get("CFBundleIdentifier")).and_then(plist::Value::as_string).map(str::to_string));
        }
    }
    Ok(())
}

/// The driver's kext as `dir/<kext>`: the bundle id the list promised, none of Apple's, and code for this machine.
pub fn unpack_one(d: &Selected, dir: &Path) -> Result<()> {
    fs::create_dir_all(dir)?;
    unpack(&d.data, &d.kext, dir)?;
    let contents = dir.join(&d.kext).join("Contents");
    let v = plist::Value::from_file(contents.join("Info.plist")).with_context(|| format!("{} has no Info.plist", d.kext))?;
    let key = |k: &str| v.as_dictionary().and_then(|v| v.get(k)).and_then(plist::Value::as_string);
    if key("CFBundleIdentifier") != Some(&d.id) {
        return refuse(format!("{} is not {}.", d.kext, d.id));
    }
    let mut ids = Vec::new();
    bundle_ids(&dir.join(&d.kext), &mut ids)?;
    if let Some(apple) = ids.iter().find(|i| i.to_ascii_lowercase().starts_with("com.apple.")) {
        return refuse(format!("{} carries {apple}: no Apple driver is added this way.", d.kext));
    }
    if let Some(exe) = key("CFBundleExecutable") {
        let plain_name = !exe.contains(['/', '\\']) && exe != "..";
        let code = plain_name.then(|| fs::read(contents.join("MacOS").join(exe)).ok()).flatten();
        // MH_KEXT_BUNDLE
        if !code.and_then(|c| x86_64_slice(&c)).is_some_and(|c| c.get(12..16) == Some(&[0xb, 0, 0, 0])) {
            return refuse(format!("{} holds no x86_64 kernel extension.", d.kext));
        }
    }
    Ok(())
}

pub fn unpack_all(drivers: &[Selected], dir: &Path) -> Result<()> {
    let _ = fs::remove_dir_all(dir);
    drivers.iter().try_for_each(|d| unpack_one(d, dir))
}

/// The install goes on with the plain collection: the drive is already the installer's by now, and an added driver is
/// no reason to leave it empty.
pub fn skipped(ids: &[String], reason: &str) {
    ev::warn(format!("Installing without the added drivers {}: {reason}", ids.join(", ")));
    ev::emit(json!({"event": "drivers-skipped", "ids": ids, "reason": reason}));
}

/// What `build` adds for `--drivers`: nothing, said aloud, when they cannot be added.
pub fn chosen(assets: &Path, cache: &Path, ids: &[String], key: &VerifyingKey) -> Vec<Selected> {
    need_support(assets).and_then(|_| select(cache, ids, &built_in(assets), key)).unwrap_or_else(|e| {
        skipped(ids, &format!("{e:#}"));
        Vec::new()
    })
}

/// The loader and the helper both have to know the record, or added drivers have no way back.
pub fn need_support(assets: &Path) -> Result<()> {
    let marker: &[u8] = anathema_xboot::drivers::STATE.as_bytes();
    for f in [assets.join("BOOTX64.EFI"), assets.join(crate::build::COMPANION_APP).join("Contents/MacOS").join(crate::build::COMPANION_PROGRAMS[1])] {
        let data = fs::read(&f).with_context(|| format!("reading {}", f.display()))?;
        if !data.windows(marker.len()).any(|w| w == marker) {
            return fail("drivers", format!("This installer's {} cannot take added drivers back out.", f.file_name().unwrap_or_default().to_string_lossy()), "go on without added drivers");
        }
    }
    Ok(())
}

/// Every kext of ours that `build` may put in the collection without being asked.
pub fn built_in(assets: &Path) -> Vec<&'static str> {
    let optional = kc::OPTIONAL_KEXTS.iter().filter(|(k, _)| assets.join(k).join("Contents/Info.plist").is_file()).map(|(_, id)| *id);
    REQUIRED.into_iter().chain(optional).collect()
}

const REQUIRED: [&str; 3] = ["net.summyt.anathema.accel", "net.summyt.anathema.acpi", "net.summyt.anathema.amfi"];

/// The same for a release installer, which has them all: `fetch` sees no assets.
fn all_built_in() -> Vec<&'static str> {
    REQUIRED.into_iter().chain(kc::OPTIONAL_KEXTS.iter().map(|(_, id)| *id)).collect()
}

#[cfg(test)]
#[path = "drivers_tests.rs"]
pub(crate) mod tests;
