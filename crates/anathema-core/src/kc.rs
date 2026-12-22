//! The kernel, the kernel collection and the EFI partition for the 27.3 stick (port of pipeline/70-stick-portable.sh,
//! kpatch_csvalid.py, gen_kext_overrides.py and gen_ahci_override.py).

use crate::build::Ctx;
use crate::drivers::{self, Selected};
use crate::ev;
use anathema_kc::link::{link, Config, Output};
use anathema_kc::macho::{x86_64_slice, Macho};
use anathema_media::kdk::extract::{extract, MARKER};
use anathema_media::kdk::pin::{Kdk, KDK_27, KERNEL_PATH, KERNEL_SHA256};
use anathema_media::{download, hash};
use anathema_setup::kernel_files::apfs_no_aks_wait;
use anyhow::{anyhow, bail, ensure, Context, Result};
use plist::Value;
use std::fs;
use std::path::{Path, PathBuf};

const XCP: &[u8] = include_bytes!("../../anathema-setup/assets/xcp.bin");
const XCP2: &[u8] = include_bytes!("../../anathema-setup/assets/xcp2.bin");
const XCP3: &[u8] = include_bytes!("../../anathema-setup/assets/xcp3.bin");
const XMARK: &[u8] = include_bytes!("../../../tools/m27/debian/xmark-273.bin");
const KC_ROOTS: &str = include_str!("../../../tools/kc-roots.txt");
const EXTRA_ROOTS: [&str; 7] = [
    "com.apple.iokit.IOSurface",
    "com.apple.iokit.IOAcceleratorFamily2",
    "com.apple.AppleGPUWrangler",
    "com.apple.AppleGraphicsDeviceControl",
    "net.summyt.anathema.accel",
    // 27.3 ships no x86 platform driver; ours replaces the ACPI, APIC and RTC kexts
    "net.summyt.anathema.acpi",
    // answers dyld's launch policy question; AMFI below is codeless, and without an answer dyld denies @rpath loads
    "net.summyt.anathema.amfi",
];
const UNDEFER: [&str; 4] = [
    "com.apple.driver.usb.IOUSBHostHIDDevice",
    "com.apple.driver.usb.IOUSBHostHIDDeviceSafeBoot",
    "com.apple.iokit.IOHIDEventDriver",
    "com.apple.iokit.IOHIDEventDriverSafeBoot",
];
/// Overrides whose entitlement check import is renamed; all from the 27.3 KDK. IOHIDFamily is not one of them: with
/// its check renamed every program could read the keyboard. Apple's driver asks the loader's AMFI stand-in, which
/// answers from the caller's own entitlements (main #173)
const OVERRIDES: [&str; 5] = [
    "com.apple.iokit.CoreAnalyticsFamily",
    "com.apple.iokit.IOGraphicsFamily",
    "com.apple.AppleGPUWrangler",
    "com.apple.AppleGraphicsDeviceControl",
    "com.apple.iokit.IOAcceleratorFamily2",
];
/// Prebuilt kexts the assets may carry. Each one found is linked into the collection with its bundle id as a root; a stick
/// for hardware that needs none of them just leaves them out. (asset folder, bundle id)
pub const OPTIONAL_KEXTS: [(&str, &str); 7] = [
    ("AnathemaUSBMap.kext", "net.summyt.anathema.usbmap"),
    ("AnathemaGbE.kext", "net.summyt.anathema.gbe"),
    ("AnathemaEM.kext", "net.summyt.anathema.em"),
    ("AnathemaIGC.kext", "net.summyt.anathema.igc"),
    ("AnathemaRE.kext", "net.summyt.anathema.re"),
    ("AnathemaHDA.kext", "net.summyt.anathema.hda"),
    ("AnathemaFB.kext", "net.summyt.anathema.fb"),
];
/// Our Ethernet drivers: any one of them in the assets adds Apple's networking stack. GbE and EM match the same Intel
/// cards, so a bundle carries one of the two.
const NET_DRIVERS: [&str; 4] = ["net.summyt.anathema.gbe", "net.summyt.anathema.em", "net.summyt.anathema.igc", "net.summyt.anathema.re"];
/// The networking stack (with the entitlement shim below) and Apple's own drivers: RTL8125, USB adapters, VirtIO.
const NET_ROOTS: [&str; 5] = [
    "com.apple.iokit.IONetworkingFamily",
    "com.apple.driver.AppleEthernetRL",
    "com.apple.driver.usb.cdc.ecm",
    "com.apple.driver.usb.ethernet.asix",
    "com.apple.driver.AppleVirtIO",
];
const NET_UNDEFER: [&str; 2] = ["com.apple.driver.usb.cdc", "com.apple.driver.usb.cdc.ecm"];
const AUDIO_ROOT: &str = "com.apple.iokit.IOAudioFamily";
const AHCI: &str = "com.apple.driver.AppleAHCIPort";

/// What decides the kernel step's output, for its stamp.
const LINK_REV: u32 = 6;

pub fn stamp() -> String {
    // bump LINK_REV whenever the link options in `build` change
    format!("{} {} r{}", KDK_27.sha256, env!("CARGO_PKG_VERSION"), LINK_REV)
}

/// Downloads and unpacks one pinned Kernel Debug Kit, reusing an earlier one.
fn kdk(cache: &Path, k: &Kdk) -> Result<PathBuf> {
    let tree = cache.join("kdk").join(k.build);
    let pin = tree.join(".anathema-pin");
    if tree.join(MARKER).exists() && fs::read_to_string(&pin).is_ok_and(|s| s.trim() == k.sha256) {
        return Ok(tree);
    }
    // with a pinned chunk index only the kernel's and the kexts' chunks are downloaded (0.24 of 1.26 GB for 26C60);
    // if that fails in any way, the whole dmg as before
    let name = k.url.rsplit('/').next().unwrap_or("");
    if let Some(ix) = anathema_media::chunkindex::find("kdk", name, k.size) {
        let _ = fs::remove_dir_all(&tree);
        match kdk_ranged(cache, k, ix, &tree) {
            Ok(()) => {
                fs::write(&pin, k.sha256)?;
                return Ok(tree);
            }
            Err(e) => {
                ev::warn(format!("downloading only the needed parts of the Kernel Debug Kit failed ({e:#}); downloading all of it"));
                let _ = fs::remove_dir_all(&tree);
            }
        }
    }
    let dmg = cache.join("kdk").join(format!("{}.dmg", k.build));
    ev::log(format!("downloading Kernel Debug Kit {} from {}", k.build, k.url));
    let mut prog = ev::Progress::new("bytes");
    download::download_verified(k.url, &dmg, k.size, k.sha256, &mut |a, b| prog.at(a, b))?;
    let _ = fs::remove_dir_all(&tree);
    ev::log(format!("unpacking Kernel Debug Kit {}", k.build));
    extract(&dmg, &tree, &mut |a, b| prog.at(a, b))?;
    fs::write(pin, k.sha256)?;
    let _ = fs::remove_file(dmg);
    Ok(tree)
}

/// The kernel and the kexts out of the KDK's needed chunks only (a resumable block store; each chunk checked
/// against the pinned index's SHA-256). The store goes once the tree is there, like the dmg does.
fn kdk_ranged(cache: &Path, k: &Kdk, ix: &anathema_media::chunkindex::Index, tree: &Path) -> Result<()> {
    use anathema_media::kdk::extract;
    let dir = cache.join("kdk").join(format!("{}.store", k.build));
    let plan = extract::index_plan(ix);
    let store = std::sync::Arc::new(kdk_store(&dir, k.url, k.size, &plan)?);
    ev::log(format!("downloading the kernel and kexts of Kernel Debug Kit {} ({:.2} of {:.2} GB)", k.build, plan.iter().map(|(a, b)| b - a).sum::<u64>() as f64 / 1e9, k.size as f64 / 1e9));
    let mut prog = ev::Progress::new("bytes");
    store.ensure(&plan, crate::fetch::FETCH_CONNECTIONS, &mut |a, b| prog.at(a, b))?;
    ev::log(format!("unpacking Kernel Debug Kit {}", k.build));
    let r = extract::extract_indexed(store.clone(), ix, tree, &mut |_, _| {})?;
    let st = store.stats();
    ev::log(format!("{} files from the KDK; downloaded {:.2} GB in {} requests", r.files, st.bytes as f64 / 1e9, st.requests));
    drop(store);
    let _ = fs::remove_dir_all(&dir);
    Ok(())
}

/// The KDK's block store. One that already holds the whole plan (the installer's USB drive filled it, or an earlier
/// run) is used as it is, with no network; otherwise the server is asked for the file first.
fn kdk_store(dir: &Path, url: &str, size: u64, plan: &[(u64, u64)]) -> Result<anathema_media::blockstore::Store> {
    use anathema_media::{blockstore::Store, readat::ReadAt};
    if Store::is_store(dir) {
        match Store::open_existing(dir) {
            Ok(s) if s.len() == size && s.has(plan) => return Ok(s),
            _ => {}
        }
    }
    let store = Store::open(dir, url, None)?;
    ensure!(store.len() == size, "the KDK on the server is not the pinned one");
    Ok(store)
}

fn va_to_off(m: &Macho, va: u64) -> Result<usize> {
    let s = m.segs.iter().find(|s| s.vm <= va && va < s.vm + s.fs).ok_or_else(|| anyhow!("{va:#x} is not in the file"))?;
    Ok((s.fo + va - s.vm) as usize)
}

/// kpatch_csvalid.py: hand out the signing identity of processes that are not CS_SIGNED. The sites are offsets into
/// `_csops`, looked up in the kernel's symbol table; the bytes at every site are still checked.
fn patch_kernel(thin: &[u8]) -> Result<Vec<u8>> {
    const SITES: [u64; 4] = [0x456, 0x8d2, 0xa34, 0xd07];
    let status: [(u64, &[u8], &[u8]); 2] = [
        (0x7b3, &[0x75, 0x0f], &[0xeb, 0x0f]),
        (0x7c4, &[0x41, 0x81, 0xce, 0x00, 0x10, 0x00, 0x00], &[0x41, 0x81, 0xce, 0x00, 0x00, 0x00, 0x20]),
    ];
    let m = Macho::parse(thin.to_vec())?;
    let csops = m.find_sym("_csops")?.context("the kernel has no _csops symbol")?;
    let mut d = thin.to_vec();
    for va in SITES.map(|at| csops + at) {
        let o = va_to_off(&m, va)?;
        ensure!(d[o - 6..o] == [0x81, 0xe2, 0x00, 0x00, 0x00, 0x20], "{va:#x}: not the expected kernel");
        let new: &[u8] = if d[o..o + 2] == [0x0f, 0x84] {
            &[0x66, 0x0f, 0x1f, 0x44, 0x00, 0x00]
        } else if d[o] == 0x74 {
            &[0x66, 0x90]
        } else {
            bail!("{va:#x}: not a je");
        };
        d[o..o + new.len()].copy_from_slice(new);
    }
    for (at, old, new) in status {
        let va = csops + at;
        let o = va_to_off(&m, va)?;
        ensure!(&d[o..o + old.len()] == old, "{va:#x}: not the expected kernel");
        d[o..o + new.len()].copy_from_slice(new);
    }
    Ok(d)
}

fn copy_dir(from: &Path, to: &Path) -> Result<()> {
    fs::create_dir_all(to)?;
    for e in fs::read_dir(from).with_context(|| format!("reading {}", from.display()))? {
        let e = e?;
        let (a, b) = (e.path(), to.join(e.file_name()));
        if e.file_type()?.is_dir() {
            copy_dir(&a, &b)?;
        } else if e.file_type()?.is_file() {
            fs::copy(&a, &b)?;
        }
    }
    Ok(())
}

/// The info dictionary of a kext folder, flat or bundled.
fn info(kext: &Path) -> Option<(PathBuf, Value)> {
    ["Contents/Info.plist", "Info.plist"].iter().map(|r| kext.join(r)).find_map(|p| Value::from_file(&p).ok().map(|v| (p, v)))
}

fn key<'a>(v: &'a Value, k: &str) -> Option<&'a str> {
    v.as_dictionary()?.get(k)?.as_string()
}

fn find_kext(dir: &Path, id: &str) -> Option<PathBuf> {
    let mut entries: Vec<PathBuf> = fs::read_dir(dir).ok()?.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
    entries.sort();
    for p in entries {
        if p.extension().is_some_and(|e| e == "kext") && info(&p).is_some_and(|(_, v)| key(&v, "CFBundleIdentifier") == Some(id)) {
            return Some(p);
        }
        if let Some(found) = find_kext(&p, id) {
            return Some(found);
        }
    }
    None
}

/// A copy of the kext as a Contents/ bundle.
fn bundle_copy(src: &Path, dst: &Path) -> Result<(PathBuf, PathBuf)> {
    let _ = fs::remove_dir_all(dst);
    copy_dir(src, dst)?;
    if !dst.join("Contents").is_dir() {
        let (_, v) = info(dst).context("no Info.plist")?;
        let exe = key(&v, "CFBundleExecutable").context("no executable")?.to_string();
        fs::create_dir_all(dst.join("Contents/MacOS"))?;
        fs::rename(dst.join("Info.plist"), dst.join("Contents/Info.plist"))?;
        if dst.join("version.plist").exists() {
            fs::rename(dst.join("version.plist"), dst.join("Contents/version.plist"))?;
        }
        fs::rename(dst.join(&exe), dst.join("Contents/MacOS").join(&exe))?;
    }
    let ip = dst.join("Contents/Info.plist");
    let v = Value::from_file(&ip)?;
    let exe = key(&v, "CFBundleExecutable").context("no executable")?;
    Ok((ip.clone(), dst.join("Contents/MacOS").join(exe)))
}

fn replace_all(data: &mut [u8], old: &[u8], new: &[u8]) -> usize {
    let (mut n, mut i) = (0, 0);
    while i + old.len() <= data.len() {
        if &data[i..i + old.len()] == old {
            data[i..i + new.len()].copy_from_slice(new);
            i += old.len();
            n += 1;
        } else {
            i += 1;
        }
    }
    n
}

fn overrides(k27: &Path, out: &Path, extra: &[&str]) -> Result<Vec<(String, PathBuf)>> {
    let _ = fs::remove_dir_all(out);
    fs::create_dir_all(out)?;
    // IOUserClient::copyClientEntitlement -> OSBoolean::withBoolean, zero padded to the same length
    let old: &[u8] = b"__ZN12IOUserClient21copyClientEntitlementEP4taskPKc\0";
    let mut new = b"__ZN9OSBoolean11withBooleanEb\0".to_vec();
    new.resize(old.len(), 0);
    let mut list = Vec::new();
    for id in OVERRIDES.iter().chain(extra.iter()).copied() {
        let src = find_kext(k27, id).with_context(|| format!("{id} is not in the 27.3 KDK"))?;
        let dst = out.join(src.file_name().context("kext name")?);
        let (_, exe) = bundle_copy(&src, &dst)?;
        let mut data = fs::read(&exe)?;
        replace_all(&mut data, old, &new);
        fs::write(&exe, data)?;
        list.push((id.to_string(), dst));
    }
    // Intel SATA controllers left in RAID mode are plain AHCI, but only the class 0x0106 matches
    let src = find_kext(k27, AHCI).context("AppleAHCIPort is not in the 27.3 KDK")?;
    let dst = out.join("AppleAHCIPort.kext");
    let (ip, _) = bundle_copy(&src, &dst)?;
    let mut v = Value::from_file(&ip)?;
    let pers = v
        .as_dictionary_mut()
        .and_then(|d| d.get_mut("IOKitPersonalities"))
        .and_then(Value::as_dictionary_mut)
        .context("AppleAHCIPort has no personalities")?;
    let mut raid = pers.get("GenericAHCI").and_then(Value::as_dictionary).context("no GenericAHCI personality")?.clone();
    raid.remove("IOPCIClassMatch");
    raid.insert("IOPCIPrimaryMatch".into(), Value::String("0x28228086 0x28268086 0x282a8086".into()));
    pers.insert("IntelRAIDModeAHCI".into(), Value::Dictionary(raid));
    v.to_file_xml(&ip)?;
    list.push((AHCI.to_string(), dst));
    Ok(list)
}

/// OUT gets xkernel and xkc.bin.
/// `--test-vm`: what the engine's headless sticks add for a shell over the VirtIO console (M27_HEADLESS).
pub const TEST_VM_ROOTS: [&str; 3] = ["com.apple.iokit.IOSerialFamily", "com.apple.driver.AppleVirtIO", "com.apple.driver.ApplePVPanic"];

pub fn build(ctx: &Ctx, out: &Path) -> Result<()> {
    fs::create_dir_all(out)?;
    let k27 = kdk(&ctx.cache, &KDK_27)?;
    let kernel = fs::read(k27.join(KERNEL_PATH)).context("reading the kernel")?;
    ensure!(hash::sha256(&kernel) == KERNEL_SHA256, "the kernel in the KDK is not the one anathema-xboot is made for");
    let thin = x86_64_slice(&kernel).context("the kernel has no x86_64 slice")?;
    fs::write(out.join("xkernel"), patch_kernel(&thin)?)?;

    // work on copies: the patches below must not change the cached KDK
    let work = out.join("work");
    let _ = fs::remove_dir_all(&work);
    let ext = |t: &Path| t.join("System/Library/Extensions");
    let ext27 = work.join("ext27");
    copy_dir(&ext(&k27), &ext27)?;
    ev::log(apfs_no_aks_wait(&ext27).map_err(|e| anyhow!(e))?);
    let accel = work.join("accel");
    for k in ["AnathemaAccel.kext", "AnathemaACPIPlatform.kext", "AnathemaAMFI.kext"] {
        ensure!(ctx.assets.join(k).join("Contents/Info.plist").is_file(), "the assets lack the prebuilt {k} (build it with tools/m27/kext/*/build.sh on macOS)");
        copy_dir(&ctx.assets.join(k), &accel.join(k))?;
    }
    let have: Vec<(&str, &str)> = OPTIONAL_KEXTS.iter().copied().filter(|(k, _)| ctx.assets.join(k).join("Contents/Info.plist").is_file()).collect();
    for (k, _) in &have {
        copy_dir(&ctx.assets.join(k), &accel.join(k))?;
    }
    let net = have.iter().any(|(_, id)| NET_DRIVERS.contains(id));
    let mut shim: Vec<&str> = Vec::new();
    if net {
        shim.push("com.apple.iokit.IONetworkingFamily");
    }
    if have.iter().any(|(_, id)| id.ends_with(".hda")) {
        shim.push(AUDIO_ROOT);
    }
    let ov = overrides(&ext27, &work.join("overrides"), &shim)?;

    let mut roots: Vec<String> = KC_ROOTS.split_whitespace().filter(|l| !l.starts_with('#')).map(str::to_string).collect();
    roots.extend(EXTRA_ROOTS.map(str::to_string));
    if ctx.test_vm {
        roots.extend(TEST_VM_ROOTS.map(str::to_string));
        ev::log("test machine: IOSerialFamily, AppleVirtIO, ApplePVPanic in the collection");
    }
    for (_, id) in &have {
        roots.push(id.to_string());
        ev::log(format!("optional driver in the collection: {id}"));
    }
    if net {
        roots.extend(NET_ROOTS.map(str::to_string));
    }
    if have.iter().any(|(_, id)| id.ends_with(".hda")) {
        roots.push(AUDIO_ROOT.to_string());
    }
    let mut undefer: Vec<String> = UNDEFER.map(str::to_string).to_vec();
    if net {
        undefer.extend(NET_UNDEFER.map(str::to_string));
    }
    let kernel_path = out.join("xkernel");
    let cfg = Config {
        kernel: kernel_path,
        ext: vec![accel, ext27.clone()],
        overrides: ov,
        base: 0xffff_ff80_0200_0000,
        roots,
        strip: ["com.apple.security.AppleImage4", "com.apple.kext.CoreTrust"].map(|b| (b.to_string(), "AppleSecurityExtension".to_string())).to_vec(),
        // these wait for an Apple SMC whenever ACPI has an embedded controller, so USB never starts on laptops
        // declared by apfs and IOUSBHostFamily, kexts 27.3 does not ship for x86 (and no Tahoe ones are linked)
        drop_lib: ["com.apple.driver.AppleEFINVRAM", "com.apple.driver.AppleBusPowerController"].map(str::to_string).to_vec(),
        drop_personality: [
            ("com.apple.iokit.IOUSBHostFamily", "AppleUSBHostResourcesTypeC"),
            ("com.apple.iokit.IOUSBHostFamily", "AppleUSBHostResourcesTypeCBPC"),
            ("com.apple.driver.AppleBusPowerController", "AppleBusPowerController"),
        ]
        .map(|(b, p)| (b.to_string(), p.to_string()))
        .to_vec(),
        codeless: vec!["com.apple.driver.AppleMobileFileIntegrity".into()],
        undefer,
        ..Default::default()
    };
    ev::log("linking the kernel collection");
    let mut linked = link(&cfg).context("linking the kexts")?;
    for l in &linked.report.lines {
        eprintln!("{l}");
    }
    patch_iondrv(&mut linked.xkc)?;
    // what a driver's link adds to the plain configuration
    let attempt = |set: &[Selected]| -> Result<Output, Refused> {
        let ext = work.join("drivers");
        let _ = fs::remove_dir_all(&ext);
        for d in set {
            drivers::unpack_one(d, &ext).map_err(|e| Refused { culprits: vec![d.id.clone()], reason: format!("{e:#}") })?;
        }
        let mut with = cfg.clone();
        let mut roots = Vec::new();
        // a networking driver into a collection that has none of ours: the same Apple stack a build with ours takes
        if !net && set.iter().any(|d| needs_library(&ext.join(&d.kext), "com.apple.iokit.IONetworkingFamily")) {
            let shim: Vec<&str> = shim.iter().copied().chain(["com.apple.iokit.IONetworkingFamily"]).collect();
            with.overrides = overrides(&ext27, &work.join("overrides-added"), &shim)?;
            roots.extend(NET_ROOTS);
            with.undefer.extend(NET_UNDEFER.map(str::to_string));
        }
        let mut added = link_added(with, &linked, set, ext, &roots)?;
        patch_iondrv(&mut added.xkc)?;
        Ok(added)
    };
    let (added, left_out, why) = link_what_works(&ctx.drivers, attempt);
    if !left_out.is_empty() {
        drivers::skipped(&left_out, &why);
    }
    // from an earlier build of this folder
    let _ = fs::remove_file(out.join("xkc-plain.bin"));
    match added {
        None => fs::write(out.join("xkc.bin"), linked.xkc)?,
        Some((mut added, set)) => {
            let mut args: Vec<String> = set.iter().flat_map(|d| d.boot_args.clone()).collect();
            args.sort();
            args.dedup();
            let trailer = anathema_xboot::drivers::Trailer { ids: set.iter().map(|d| d.id.clone()).collect(), args };
            added.xkc.extend(trailer.bytes());
            fs::write(out.join("xkc-plain.bin"), linked.xkc)?;
            fs::write(out.join("xkc.bin"), added.xkc)?;
        }
    }

    Ok(())
}

/// IONDRV waits on a timestamp that never comes
fn patch_iondrv(xkc: &mut [u8]) -> Result<()> {
    let n = replace_all(xkc, &[0x48, 0xb8, 0x6c, 0x63, 0x65, 0x64, 0xaa, 0xaa, 0xaa, 0xaa], &[0x48, 0xb8, 0x6c, 0x63, 0x65, 0x64, 0, 0, 0, 0]);
    ensure!(n == 2, "expected 2 IONDRV timing sites, found {n}");
    Ok(())
}

fn needs_library(kext: &Path, lib: &str) -> bool {
    info(kext).is_some_and(|(_, v)| v.as_dictionary().and_then(|d| d.get("OSBundleLibraries")).and_then(Value::as_dictionary).is_some_and(|l| l.contains_key(lib)))
}

/// Why added drivers did not link, and which of them are at fault (empty when that cannot be told).
#[derive(Debug)]
pub(crate) struct Refused {
    pub culprits: Vec<String>,
    pub reason: String,
}

impl From<anyhow::Error> for Refused {
    fn from(e: anyhow::Error) -> Refused {
        Refused { culprits: Vec::new(), reason: format!("{e:#}") }
    }
}

/// Links as many of `drivers` as link cleanly: a driver at fault is left out with whatever needs it, and all of them
/// when the fault is nobody's in particular. Returns the collection with its drivers, the ids left out and why.
pub(crate) fn link_what_works(drivers: &[Selected], mut attempt: impl FnMut(&[Selected]) -> Result<Output, Refused>) -> (Option<(Output, Vec<Selected>)>, Vec<String>, String) {
    let mut set = drivers.to_vec();
    let (mut left_out, mut why) = (Vec::new(), Vec::new());
    while !set.is_empty() {
        let r = match attempt(&set) {
            Ok(out) => return (Some((out, set)), left_out, why.join(" ")),
            Err(r) => r,
        };
        why.push(r.reason);
        let known = !r.culprits.is_empty() && r.culprits.iter().all(|c| set.iter().any(|d| &d.id == c));
        let mut out: Vec<String> = if known { r.culprits } else { set.iter().map(|d| d.id.clone()).collect() };
        while let Some(d) = set.iter().find(|d| !out.contains(&d.id) && d.needs.iter().any(|n| out.contains(n))) {
            out.push(d.id.clone());
        }
        set.retain(|d| !out.contains(&d.id));
        left_out.extend(out);
    }
    (None, left_out, why.join(" "))
}

/// The collection with the chosen drivers: the plain one's configuration and the drivers on top. Anything the linker
/// could not resolve here and could in the plain one (a driver's symbol, a missing library, Apple's kext that comes in
/// only for a driver) is a refusal: the stubs that cover Apple's known gaps would be a call into nothing.
///
/// Apple's kext a driver conflicts with stays, without its code and personalities, so it matches nothing and what it
/// pulls into the collection does not change.
pub(crate) fn link_added(mut cfg: Config, plain: &Output, drivers: &[Selected], ext: PathBuf, extra_roots: &[&str]) -> Result<Output, Refused> {
    cfg.ext.push(ext);
    cfg.codeless.extend(drivers.iter().flat_map(|d| d.without.clone()));
    cfg.roots.extend(extra_roots.iter().map(|s| s.to_string()));
    cfg.roots.extend(drivers.iter().map(|d| d.id.clone()));
    let linked = link(&cfg).map_err(|e| Refused { culprits: Vec::new(), reason: format!("The added drivers do not link: {e:#}") })?;
    for l in &linked.report.lines {
        eprintln!("{l}");
    }
    let absent: Vec<String> = drivers
        .iter()
        .filter(|d| !linked.map.lines().any(|l| l.split(' ').next() == Some(&d.id)) || linked.report.lines.iter().any(|l| l.starts_with(&format!("NO _kmod_info symbol: {} ", d.id))))
        .map(|d| d.id.clone())
        .collect();
    if !absent.is_empty() {
        return Err(Refused { reason: format!("{} did not go into the kernel collection.", absent.join(", ")), culprits: absent });
    }
    let libs: Vec<&(String, String)> = linked.missing_libs.iter().filter(|m| !plain.missing_libs.contains(m)).collect();
    // (bundle, symbol) the plain collection does not miss
    let symbols: Vec<(&String, &String)> = linked
        .unresolved
        .iter()
        .flat_map(|(name, who)| who.iter().filter(|w| !plain.unresolved.get(name).is_some_and(|p| p.contains(*w))).map(move |w| (w, name)))
        .collect();
    let culprits: std::collections::BTreeSet<&String> = libs.iter().map(|m| &m.0).chain(symbols.iter().map(|s| s.0)).collect();
    if culprits.is_empty() {
        return Ok(linked);
    }
    let mut what: Vec<String> = libs.iter().map(|(b, lib)| format!("{b} needs the library {lib}, which this macOS does not have.")).collect();
    if !symbols.is_empty() {
        let some: Vec<String> = symbols.iter().take(5).map(|(w, name)| format!("{name} ({w})")).collect();
        what.push(format!("{} symbols are missing: {}.", symbols.len(), some.join(", ")));
    }
    Err(Refused { reason: what.join(" "), culprits: culprits.into_iter().cloned().collect() })
}

/// Lays out the EFI partition's files under `esp`.
pub fn esp(ctx: &Ctx, kernel: &Path, esp: &Path, volume_uuid: &str) -> Result<()> {
    let a = esp.join("anathema");
    fs::create_dir_all(&a)?;
    fs::create_dir_all(esp.join("EFI/BOOT"))?;
    fs::copy(ctx.assets.join("BOOTX64.EFI"), esp.join("EFI/BOOT/BOOTX64.EFI"))?;
    for f in ["xkernel", "xkc.bin"] {
        fs::copy(kernel.join(f), a.join(f))?;
    }
    // the collection's own trailer says which drivers made it in, if any
    if !ctx.drivers.is_empty() {
        if let Some((_, t)) = anathema_xboot::drivers::split(&fs::read(kernel.join("xkc.bin"))?) {
            fs::copy(kernel.join("xkc-plain.bin"), a.join("xkc-plain.bin"))?;
            fs::write(a.join("drivers-state"), anathema_xboot::drivers::State::new(&t.ids).text())?;
        }
    }
    for (name, data) in [("xcp.bin", XCP), ("xcp2.bin", XCP2), ("xcp3.bin", XCP3), ("xmark.bin", XMARK)] {
        fs::write(a.join(name), data)?;
    }
    let args = format!("-v keepsyms=1 debug=0x14e npci=0x3000 dart=0 kt_fixed_zones=200 kt_var_heaps=6 rd=uuid boot-uuid={volume_uuid} ipc_control_port_options=0 serial=3 anxlog=1 dk=0x8001 anxcsrint=1");
    // AnathemaFB takes over the firmware framebuffer: anfb=5 first, then 1 (cursor), then 3 (scaled modes). assets/anfb holds N
    let args = if ctx.assets.join("AnathemaFB.kext/Contents/Info.plist").is_file() {
        let n = fs::read_to_string(ctx.assets.join("anfb")).unwrap_or_default();
        let n = n.trim();
        format!("{args} anfb={}", if n.is_empty() { "5" } else { n })
    } else {
        args
    };
    fs::write(a.join("xargs.txt"), args)?;
    fs::write(a.join("xpatch-amd"), "1")?;
    // what the recompiled programs need beyond the baseline: the loader refuses a processor without it. No file when
    // there is nothing to need.
    if crate::root::x86_fma() {
        fs::write(a.join("xcpu.txt"), "fma avx\n")?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_complete_kdk_store_needs_no_server() {
        use anathema_media::blockstore::Store;
        let dir = std::env::temp_dir().join(format!("anathema-kdkstore-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        // nothing listens there: any question to the server is an error
        let url = "http://127.0.0.1:1/kdk.dmg";
        Store::open_offline(&dir, url, 100, None).unwrap().put(0, &[7; 100]).unwrap();
        let s = kdk_store(&dir, url, 100, &[(10, 90)]).unwrap();
        assert_eq!(anathema_media::readat::ReadAt::read_vec(&s, 0, 100).unwrap(), [7; 100]);
        assert!(kdk_store(&dir, url, 101, &[(10, 90)]).is_err(), "another size: the server is asked");
        let _ = fs::remove_dir_all(&dir);
    }

    /// IOHIDFamily goes in as Apple built it: a renamed entitlement check let every program read the keyboard
    #[test]
    fn iohidfamily_is_not_overridden() {
        assert!(!OVERRIDES.contains(&"com.apple.iokit.IOHIDFamily"));
        assert!(OVERRIDES.contains(&"com.apple.iokit.IOGraphicsFamily"), "the other overrides stay");
    }
}
