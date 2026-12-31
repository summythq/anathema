//! The kernel, the kernel collection and the EFI partition for the 27.3 stick (port of pipeline/70-stick-portable.sh,
//! kpatch_csvalid.py, gen_kext_overrides.py and gen_ahci_override.py).

use crate::build::Ctx;
use crate::ev;
use anathema_kc::link::{link, Config};
use anathema_kc::macho::{x86_64_slice, Macho};
use anathema_kc::parts;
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
const EXTRA_ROOTS: [&str; 10] = [
    "com.apple.iokit.IOSurface",
    "com.apple.iokit.IOAcceleratorFamily2",
    "com.apple.AppleGPUWrangler",
    "com.apple.AppleGraphicsDeviceControl",
    "net.summyt.anathema.accel",
    // 27.3 ships no x86 platform driver; ours replaces the ACPI, APIC and RTC kexts
    "net.summyt.anathema.acpi",
    // answers dyld's launch policy question; AMFI below is codeless, and without an answer dyld denies @rpath loads
    "net.summyt.anathema.amfi",
    // ours (bundle id com.apple.security.sandbox, tools/m27/kext/AnathemaSandbox): 27.3 ships Sandbox.kext for arm64
    // only, and Apple's x86_64 Quarantine.kext links against it. Both are AppleSecurityExtension kexts the kernel
    // starts before any driver. Replaces the sandbox and quarantine stand-ins (xcp3, AnathemaAMFI)
    "com.apple.security.sandbox",
    "com.apple.security.quarantine",
    // the key bag: 27.3's x86_64 AppleKeyStore is the software keystore of a Mac without a Secure Enclave (data
    // protection classes, the keychain's class keys, unlock at login). It brings AppleCredentialManager, which
    // LocalAuthentication needs. Its entitlement question goes to AnathemaAMFI (`keystore_answered`)
    "com.apple.driver.AppleKeyStore",
];
/// AppleKeyStore's entitlement question, `AppleMobileFileIntegrity::AMFIEntitlementGetBool(ucred*, const char*, bool*)`.
/// AnathemaAMFI defines it; left unresolved, the link points it at the stand-in stub, every caller is refused
/// (0xe00002c1) and there is no keybag.
const AKS_ENTITLEMENT_QUERY: &str = "__ZN24AppleMobileFileIntegrity22AMFIEntitlementGetBoolEP5ucredPKcPb";

/// Fails when the link left AppleKeyStore's entitlement question unresolved (the report's UNRESOLVED list).
fn keystore_answered(report: &[String]) -> Result<()> {
    let unresolved = report.iter().skip_while(|l| !l.starts_with("UNRESOLVED")).skip(1);
    for l in unresolved {
        ensure!(
            !l.split_whitespace().next().is_some_and(|name| name == AKS_ENTITLEMENT_QUERY),
            "AppleKeyStore's entitlement question is unresolved (AnathemaAMFI too old?): {}",
            l.trim()
        );
    }
    Ok(())
}

/// What a collection must have, or macOS starts with something missing and nobody told: without Sandbox and Quarantine every
/// permission question is refused and downloads aren't checked (nothing stands in for them any more), without the two disk
/// image drivers no .dmg opens or can be made. (bundle id, what for)
const MUST_BE_LINKED: [(&str, &str); 6] = [
    ("net.summyt.anathema.amfi", "the rules for programs"),
    ("com.apple.security.sandbox", "AnathemaSandbox, which Quarantine stands on"),
    ("com.apple.kext.AppleMatch", "Quarantine links against it"),
    ("com.apple.security.quarantine", "permission questions and downloads"),
    ("com.apple.driver.AppleDiskImages2", "opening a .dmg"),
    ("com.apple.driver.DiskImages", "opening and making a .dmg with hdiutil"),
];

/// Fails when one of [`MUST_BE_LINKED`] is not in the linked collection (`map`: "id address size path" a line), or when the
/// sandbox in it is not ours from `ours`. For every collection: the installer's, an update's, one made again for a driver.
fn nothing_missing(map: &str, ours: &Path) -> Result<()> {
    let line = |id: &str| map.lines().map(|l| l.splitn(4, ' ').collect::<Vec<_>>()).find(|f| f.len() == 4 && f[0] == id && f[2] != "0x0");
    let missing: Vec<String> = MUST_BE_LINKED.iter().filter(|(id, _)| line(id).is_none()).map(|(id, what)| format!("{id} ({what})")).collect();
    ensure!(missing.is_empty(), "the kext collection lacks {}", missing.join(", "));
    let sandbox = line("com.apple.security.sandbox").map(|f| f[3].to_string()).unwrap_or_default();
    ensure!(Path::new(&sandbox).starts_with(ours), "the sandbox in the kext collection is not AnathemaSandbox: {sandbox}");
    Ok(())
}

/// Where AnathemaAMFI's screen.cpp puts its own function into a copy of the shared framebuffer connection's table: IOUserClient::clientMemoryForType, counted from the first function.
/// The same number as ANX_SHARED_MAP_SLOT in its screen.h.
const SHARED_MAP_SLOT: u64 = 292;
/// The words in front of the kexts in xkc.bin.
const XKC_HEADER: u64 = 64;
/// The copy's room (anx_table_copy in screen.h).
const SHARED_TABLE_ROOM: u64 = 512;

type Look<'a> = (&'a dyn Fn(&str) -> Option<u64>, &'a dyn Fn(u64) -> Option<u64>);

/// Fails unless the function AnathemaAMFI replaces in its copy of the table is the one it means; nothing else would show it. For the kernel and for IOGraphicsFamily: a symbol's address, and the eight bytes at an address.
fn screen_guard_fits(kernel: Look, graphics: Look) -> Result<()> {
    let must = |what: &str, a: Option<u64>| a.with_context(|| format!("the screen's guard can't be checked: no {what}"));
    let tables = [
        (kernel, "__ZTV12IOUserClient", "__ZN12IOUserClient19clientMemoryForTypeEjPjPP18IOMemoryDescriptor"),
        (graphics, "__ZTV29IOFramebufferSharedUserClient", "__ZN29IOFramebufferSharedUserClient19clientMemoryForTypeEjPjPP18IOMemoryDescriptor"),
    ];
    for ((syms, word), table, function) in tables {
        // two words stand before the first function
        let (first, f) = (must(table, syms(table))? + 16, must(function, syms(function))?);
        let mut n = 0;
        while n < SHARED_TABLE_ROOM && must("table entry", word(first + 8 * n))? != 0 {
            n += 1;
        }
        ensure!(n < SHARED_TABLE_ROOM, "{table} has {SHARED_TABLE_ROOM} functions or more: AnathemaAMFI has no room for its copy");
        let at: Vec<u64> = (0..n).filter(|i| word(first + 8 * i) == Some(f)).collect();
        ensure!(at == [SHARED_MAP_SLOT], "{table}: clientMemoryForType is at {at:?} of {n}, AnathemaAMFI replaces {SHARED_MAP_SLOT}");
    }
    Ok(())
}

/// [`screen_guard_fits`] on a linked collection.
fn screen_guarded(kernel: &[u8], linked: &anathema_kc::link::Output, base: u64) -> Result<()> {
    let k = Macho::parse(kernel.to_vec())?;
    let line = linked.map.lines().find(|l| l.starts_with("com.apple.iokit.IOGraphicsFamily ")).context("no IOGraphicsFamily in the collection")?;
    let f: Vec<&str> = line.splitn(4, ' ').collect();
    ensure!(f.len() == 4, "the linker's line for IOGraphicsFamily: {line}");
    let load = u64::from_str_radix(f[1].trim_start_matches("0x"), 16)?;
    let g = Macho::parse(x86_64_slice(&fs::read(f[3])?).context("IOGraphicsFamily has no x86_64 slice")?)?;
    let word = |data: &[u8], at: usize| Some(u64::from_le_bytes(data.get(at..at.checked_add(8)?)?.try_into().ok()?));
    screen_guard_fits(
        (&|n| k.find_sym(n).ok()?, &|va| word(kernel, va_to_off(&k, va).ok()?)),
        (&|n| Some(g.find_sym(n).ok()?? + load), &|va| word(&linked.xkc, (va.checked_sub(base)? + XKC_HEADER) as usize)),
    )
}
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
pub const OPTIONAL_KEXTS: [(&str, &str); 15] = [
    ("AnathemaDriveGuard.kext", DRIVE_GUARD),
    ("AnathemaUSBMap.kext", "net.summyt.anathema.usbmap"),
    ("AnathemaGbE.kext", "net.summyt.anathema.gbe"),
    ("AnathemaEM.kext", "net.summyt.anathema.em"),
    ("AnathemaIGC.kext", "net.summyt.anathema.igc"),
    ("AnathemaRE.kext", "net.summyt.anathema.re"),
    ("AnathemaRGE.kext", "net.summyt.anathema.rge"),
    ("AnathemaHDA.kext", "net.summyt.anathema.hda"),
    ("AnathemaFB.kext", "net.summyt.anathema.fb"),
    // Intel Xe-LP graphics, experimental: it does nothing without the boot argument anametal
    ("AnathemaXe.kext", "net.summyt.anathema.xe"),
    // a laptop's own keyboard and touchpad: PS/2, HID over I2C, and the GPIO controller an AMD laptop's touchpad
    // interrupts through. Each looks for its device in ACPI first and touches nothing on a PC without it
    ("AnathemaPS2.kext", "net.summyt.anathema.ps2"),
    ("AnathemaI2CHID.kext", "net.summyt.anathema.i2chid"),
    ("AnathemaAMDGPIO.kext", "net.summyt.anathema.amdgpio"),
    // Wi-Fi, one of the two (both match the same cards): a real Wi-Fi interface, or a plain Ethernet one to try a card
    ("AnxWiFi80211.kext", IO80211_DRIVER),
    ("AnathemaWiFi.kext", "net.summyt.anathema.wifi"),
];
/// Our network drivers: any one of them in the assets adds Apple's networking stack. GbE and EM match the same Intel
/// cards, so a bundle carries one of the two.
const NET_DRIVERS: [&str; 7] = ["net.summyt.anathema.gbe", "net.summyt.anathema.em", "net.summyt.anathema.igc", "net.summyt.anathema.re", "net.summyt.anathema.rge", IO80211_DRIVER, "net.summyt.anathema.wifi"];
const IO80211_DRIVER: &str = "net.summyt.anathema.io80211";
/// Keeps the volumes of a firmware RAID's member drives from being mounted: macOS writes on each half of a mirror by itself.
const DRIVE_GUARD: &str = "net.summyt.anathema.driveguard";
/// What the native Wi-Fi driver is linked against; without that driver nothing in the collection needs them.
const IO80211_ROOTS: [&str; 3] = ["com.apple.iokit.IOSkywalkFamily", "com.apple.driver.corecapture", "com.apple.iokit.IO80211Family"];
/// The networking stack (with the entitlement shim below) and Apple's own drivers: RTL8125CP, USB adapters, VirtIO.
/// AppleEthernetRL matches every RTL8125/8126 but refuses all revisions except the CP, so a common RTL8125B board has no
/// en0 without AnathemaRGE. Both can be in one collection: AnathemaRGE's probe reads the chip's revision and wins only
/// for those it drives.
const NET_ROOTS: [&str; 5] = [
    "com.apple.iokit.IONetworkingFamily",
    "com.apple.driver.AppleEthernetRL",
    "com.apple.driver.usb.cdc.ecm",
    "com.apple.driver.usb.ethernet.asix",
    "com.apple.driver.AppleVirtIO",
];
const NET_UNDEFER: [&str; 2] = ["com.apple.driver.usb.cdc", "com.apple.driver.usb.cdc.ecm"];
/// The PCI devices Apple's VirtIO driver may take: 0x1000-0x100f and 0x1040-0x107f of vendor 0x1af4 (the VirtIO
/// specification's transitional and modern ids) without the random number device, 0x1005 and 0x1044. Its own match is
/// the whole vendor, and on QEMU's virtio-rng its start never returns: one processor busy for good, about 80 MB of
/// kernel memory more every minute, and a device tree that stays busy. The kernel does not need that device, it has RDRAND.
const VIRTIO_PCI_MATCH: &str = "0x10001af4&0xfffcffff 0x10041af4 0x10061af4&0xfffeffff 0x10081af4&0xfff8ffff \
     0x10401af4&0xfffcffff 0x10451af4 0x10461af4&0xfffeffff 0x10481af4&0xfff8ffff 0x10501af4&0xfff0ffff 0x10601af4&0xffe0ffff";
const AUDIO_ROOT: &str = "com.apple.iokit.IOAudioFamily";
const AHCI: &str = "com.apple.driver.AppleAHCIPort";

/// What decides the kernel step's output, for its stamp.
const LINK_REV: u32 = 7;

pub fn stamp() -> String {
    // bump LINK_REV whenever the link options in `build` change
    format!("{} {} r{}", KDK_27.sha256, env!("CARGO_PKG_VERSION"), LINK_REV)
}

/// The Kernel Debug Kit `build` is made from, into the cache, ahead of the kernel step.
pub fn fetch_kdk(ctx: &Ctx) -> Result<()> {
    kdk(&ctx.cache, &KDK_27).map(|_| ())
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
    // a dmg somebody already put there (no network: `collection` on the machine itself) is used without asking the server
    let name = k.url.rsplit('/').next().unwrap_or("");
    let dmg = cache.join("kdk").join(format!("{}.dmg", k.build));
    if let Some(ix) = anathema_media::chunkindex::find("kdk", name, k.size).filter(|_| !dmg.is_file()) {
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
    if !dmg.is_file() {
        ev::log(format!("downloading Kernel Debug Kit {} from {}", k.build, k.url));
    }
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

/// AnathemaRGE has Realtek's microcode compiled in, which may be passed on only together with Realtek's notice: a bundle
/// whose kext lacks it is not built (AnathemaRGE/build.sh puts it there).
fn realtek_notice(assets: &Path) -> Result<()> {
    let kext = assets.join("AnathemaRGE.kext");
    if kext.join("Contents/Info.plist").is_file() {
        let t = fs::read_to_string(kext.join("Contents/Resources/rge-license")).unwrap_or_default();
        ensure!(t.contains("Realtek Semiconductor"), "{} lacks Contents/Resources/rge-license, Realtek's notice for the microcode in it: build it with tools/m27/kext/AnathemaRGE/build.sh", kext.display());
    }
    Ok(())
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

/// Intel SATA controllers in RAID mode (PCI class 0x0104) of the 4th to 11th generation chipsets that are AHCI controllers all the
/// same: each is one that Linux's ahci or FreeBSD's ahci(4) drives as plain AHCI. RAID ids that neither lists (a355, a357, 9dd5, 9dd7,
/// 02d5, 06d5, a384, 34d5, 34d7, a0d7) stay out until a real one has shown that it is. compat.json has the same.
const INTEL_RAID_IDS: [u16; 41] = [
    0x2822, 0x2826, 0x282a, // shared by many chipsets
    0x8c04, 0x8c05, 0x8c06, 0x8c07, 0x8c0e, 0x8c0f, 0x9c04, 0x9c05, 0x9c06, 0x9c07, 0x9c0e, 0x9c0f, // 8 series (Lynx Point)
    0x8c84, 0x8c85, 0x8c86, 0x8c87, 0x8c8e, 0x8c8f, 0x9c85, 0x9c87, 0x9c8f, // 9 series (Wildcat Point)
    0x9d05, 0x9d07, 0xa105, 0xa106, 0xa107, 0xa10f, // 100 series (Sunrise Point)
    0xa286, 0xa28e, // 200 series (Union Point)
    0xa356, // 300 series (Cannon Point)
    0x02d7, 0x06d6, 0x06d7, 0xa386, // 400 series (Comet Lake)
    0x43d4, 0x43d5, 0x43d6, 0x43d7, // 500 series (Rocket and Tiger Lake)
];

/// GenericAHCI for those ids in place of its class. Without the guard of the drives behind them (an older set of drivers) only the
/// three that every version so far had.
fn raid_personality(generic: &plist::Dictionary, guarded: bool) -> plist::Dictionary {
    let mut raid = generic.clone();
    raid.remove("IOPCIClassMatch");
    let ids: Vec<String> = INTEL_RAID_IDS[..if guarded { INTEL_RAID_IDS.len() } else { 3 }].iter().map(|id| format!("0x{id:04x}8086")).collect();
    raid.insert("IOPCIPrimaryMatch".into(), Value::String(ids.join(" ")));
    raid
}

fn overrides(k27: &Path, out: &Path, extra: &[&str], guarded: bool) -> Result<Vec<(String, PathBuf)>> {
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
    // Intel SATA controllers left in RAID mode are plain AHCI (INTEL_RAID_IDS), but only the class 0x0106 matches
    let src = find_kext(k27, AHCI).context("AppleAHCIPort is not in the 27.3 KDK")?;
    let dst = out.join("AppleAHCIPort.kext");
    let (ip, _) = bundle_copy(&src, &dst)?;
    let mut v = Value::from_file(&ip)?;
    let pers = v
        .as_dictionary_mut()
        .and_then(|d| d.get_mut("IOKitPersonalities"))
        .and_then(Value::as_dictionary_mut)
        .context("AppleAHCIPort has no personalities")?;
    let raid = raid_personality(pers.get("GenericAHCI").and_then(Value::as_dictionary).context("no GenericAHCI personality")?, guarded);
    pers.insert("IntelRAIDModeAHCI".into(), Value::Dictionary(raid));
    v.to_file_xml(&ip)?;
    list.push((AHCI.to_string(), dst));
    Ok(list)
}

/// `--test-vm`: what the engine's headless sticks add for a shell over the VirtIO console (M27_HEADLESS).
pub const TEST_VM_ROOTS: [&str; 3] = ["com.apple.iokit.IOSerialFamily", "com.apple.driver.AppleVirtIO", "com.apple.driver.ApplePVPanic"];

/// `collection`: a driver tried on an installed system without reinstalling. The loader takes xkc-try.bin for one start
/// (docs/boot-report.md), so a collection that doesn't start costs one restart. `--installed-xkc` is that system's own xkc.bin:
/// its list of system programs describes the installed volume, and only it goes into the new collection. A driver set that
/// lacks one of its kexts is refused ([`fits`]). `--made XKC`: only check a collection made before, on another computer.
pub fn try_once(a: &crate::Args) -> Result<()> {
    let installed = a.path("installed-xkc").context("collection needs --installed-xkc XKC, the installed system's anathema/xkc.bin: its list of system programs goes into the new one")?;
    let read = |p: &Path| fs::read(p).with_context(|| format!("reading {}", p.display()));
    let old = read(&installed)?;
    let list = installed_list(&old, &installed)?;
    if let Some(made) = a.path("made") {
        let new = read(&made)?;
        fits(&old, &new)?;
        if installed_list(&new, &made)? != list {
            return crate::fail("other-system", "This driver file was made for another installation of Anathema", "make it again from this system's xkc.bin");
        }
        return Ok(());
    }
    let out = PathBuf::from(a.need("out")?);
    let ctx = Ctx {
        cache: a.path("cache").unwrap_or_else(crate::default_cache),
        out: out.clone(),
        assets: crate::build::assets_dir(a)?,
        jobs: 1,
        store: anathema_media::m27::Store::Tree,
        image_from_entries: false,
        clang: None,
        aot_backend: String::new(),
        aot_glue: String::new(),
        test_vm: false,
        gpu: false,
        // the person asked for the drivers of this set, often on another computer: all of them. A set without the Wi-Fi
        // driver is refused for a system that has it (`fits`)
        wifi: true,
    };
    fs::create_dir_all(&out)?;
    let held = out.join(crate::build::TRUST_CACHE);
    ensure!(!held.exists(), "{} exists already: use an empty folder for --out", held.display());
    fs::write(&held, list)?;
    let work = out.join("collection-work");
    let parts_dir = out.join("parts");
    let made = parts(&ctx, &parts_dir).and_then(|()| build(&ctx, &parts_dir, &work));
    fs::remove_file(&held)?;
    let new = made.and_then(|()| read(&work.join("xkc.bin")));
    let ok = new.and_then(|new| fits(&old, &new));
    let file = out.join("xkc-try.bin");
    if ok.is_ok() {
        fs::copy(work.join("xkc.bin"), &file)?;
    }
    let _ = fs::remove_dir_all(&work);
    // `--with-parts`: OUT/parts stays, as an installation keeps it for its driver manager
    if ok.is_err() || !a.flag("with-parts") {
        let _ = fs::remove_dir_all(&parts_dir);
    }
    ok?;
    ev::emit(serde_json::json!({"event": "collection", "path": file.display().to_string(), "sha256": hash::sha256(&fs::read(&file)?)}));
    Ok(())
}

/// The installed system runs with the kexts of its own collection: without its sandbox kext, for one, launchd restarts the
/// PC. So everything in it has to be in the new one too: Apple's kexts in the same version, ours not in an older one.
fn fits(installed: &[u8], new: &[u8]) -> Result<()> {
    use anathema_kc::drvcov::catalog::{xkc_versions, ANATHEMA_PREFIX};
    let number = |v: &str| v.split('.').map(|p| p.parse::<u64>().unwrap_or(0)).collect::<Vec<_>>();
    let new: std::collections::HashMap<String, String> = xkc_versions(new).context("the new collection")?.into_iter().collect();
    let mut lacks = Vec::new();
    for (id, had) in xkc_versions(installed).context("the installed collection")? {
        match new.get(&id) {
            None => lacks.push(id),
            Some(v) if id.starts_with(ANATHEMA_PREFIX) && number(v) >= number(&had) => {}
            Some(v) if *v == had => {}
            Some(v) => lacks.push(format!("{id} {had} (it has {v})")),
        }
    }
    if !lacks.is_empty() {
        let text = format!("This driver set was made for another version of Anathema. The installed system uses drivers that it lacks: {}", lacks.join(", "));
        return crate::fail("other-system", text, "use a driver set made for the installed version");
    }
    Ok(())
}

fn installed_list(image: &[u8], xkc: &Path) -> Result<Vec<u8>> {
    anathema_media::trustcache::embedded(image)
        .with_context(|| format!("the list of system programs in {}", xkc.display()))?
        .with_context(|| format!("{} has no list of system programs: that system is older than {} and needs a test kit made for it", xkc.display(), anathema_rootapply::FIRST_WITH_LIST))
}

/// OUT gets parts.tgz and parts.json: the patched kernel and kexts of the collection, all but the volume's list of system
/// programs. They are made before the volume, which takes them along (Library/Anathema/Drivers/parts): with them the
/// installed system can add a driver by itself. They stay on this PC, they are mostly Apple's.
pub fn parts(ctx: &Ctx, out: &Path) -> Result<()> {
    let _ = fs::remove_dir_all(out);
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
    // accel comes first in the search path, so AnathemaSandbox wins over the KDK's arm64-only Sandbox.kext
    for k in ["AnathemaAccel.kext", "AnathemaACPIPlatform.kext", "AnathemaAMFI.kext", "AnathemaSandbox.kext"] {
        ensure!(ctx.assets.join(k).join("Contents/Info.plist").is_file(), "the assets lack the prebuilt {k} (build it with tools/m27/kext/*/build.sh on macOS)");
        copy_dir(&ctx.assets.join(k), &accel.join(k))?;
    }
    let have: Vec<(&str, &str)> = OPTIONAL_KEXTS.iter().copied().filter(|(k, id)| (ctx.wifi || *id != IO80211_DRIVER) && ctx.assets.join(k).join("Contents/Info.plist").is_file()).collect();
    realtek_notice(&ctx.assets)?;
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
    let guarded = have.iter().any(|(_, id)| *id == DRIVE_GUARD);
    if !guarded {
        ev::log("no AnathemaDriveGuard in the assets: volumes on a firmware RAID's member drives will be mounted, and only the common RAID mode ids get a driver");
    }
    let ov = overrides(&ext27, &work.join("overrides"), &shim, guarded)?;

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
    if have.iter().any(|(_, id)| *id == IO80211_DRIVER) {
        roots.extend(IO80211_ROOTS.map(str::to_string));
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
        ext: vec![accel.clone(), ext27],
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
        personality_string: vec![(
            "com.apple.driver.AppleVirtIO".into(),
            "AppleVirtIOPCITransport".into(),
            "IOPCIPrimaryMatch".into(),
            VIRTIO_PCI_MATCH.into(),
        )],
        codeless: vec!["com.apple.driver.AppleMobileFileIntegrity".into()],
        undefer,
        ..Default::default()
    };
    ev::log("linking the kernel collection");
    let (record, linked) = parts::pack(&cfg, out).context("linking the kexts")?;
    for l in &linked.report.lines {
        eprintln!("{l}");
    }
    keystore_answered(&linked.report.lines)?;
    nothing_missing(&linked.map, &accel)?;
    screen_guarded(&fs::read(&cfg.kernel)?, &linked, cfg.base)?;
    let waits = linked.xkc.windows(parts::IONDRV_WAITS.len()).filter(|w| *w == parts::IONDRV_WAITS).count();
    ensure!(waits == 2, "expected 2 IONDRV timing sites, found {waits}");
    ev::log(format!("the parts of the kernel collection: {} kexts, {} bytes packed", record.kexts, out.join(parts::ARCHIVE).metadata()?.len()));
    fs::remove_file(out.join("xkernel"))?;
    fs::remove_dir_all(work)?;
    Ok(())
}

/// OUT gets xkernel and xkc.bin, linked from the `made` parts: the very files the installed system keeps.
pub fn build(ctx: &Ctx, made: &Path, out: &Path) -> Result<()> {
    // without its list AnathemaAMFI marks nothing as a platform program: a kernel collection without one is not made
    let list = usable_trust_list(&ctx.out.join(crate::build::TRUST_CACHE)).context("AnathemaAMFI would go in without the trust cache")?;
    fs::create_dir_all(out)?;
    let work = out.join("work");
    let _ = fs::remove_dir_all(&work);
    let record = parts::unpack(made, &work)?;
    let cfg = parts::config(&work)?;
    let xkc = parts::complete(link(&cfg).context("linking the kexts")?, &list)?;
    ensure!(parts::bare(&xkc)? == record.collection, "the parts did not make the collection they are for");
    ev::log("the kernel collection is linked from the parts, with the trust cache in AnathemaAMFI");
    fs::copy(&cfg.kernel, out.join("xkernel"))?;
    fs::write(out.join("xkc.bin"), xkc)?;
    fs::remove_dir_all(work)?;
    Ok(())
}

/// The list of this install's programs, read and checked: none, a damaged one or one that would mark nothing fails,
/// and the caller does not link a collection whose AnathemaAMFI would mark nothing.
fn usable_trust_list(list: &Path) -> Result<Vec<u8>> {
    use anathema_media::trustcache as tc;
    let list = fs::read(list).with_context(|| format!("reading {}", list.display()))?;
    // a list that decodes but would mark nothing is as bad as none: AnathemaAMFI checks the same kinds
    let marks = tc::decode(&list)
        .context("the trust cache")?
        .1
        .iter()
        .filter(|e| e.flags & tc::FLAG_NO_PLATFORM == 0 && e.flags & (tc::FLAG_M27AOT | tc::FLAG_APPLE | tc::FLAG_APPLE_PATCHED) != 0)
        .count();
    ensure!(marks > 0, "the trust cache lists no program that would be marked as part of the system");
    Ok(list)
}

/// A second copy of the kext collection, where an update would leave the one it replaced, with the record the loader
/// needs to use it (anathema-xboot update.rs, `undo_damaged`). The collection carries this volume's own list of system
/// programs, so no other installation and no download has a replacement: without a copy, a fresh installation whose
/// file goes bad could only be installed again. The first update that brings a collection replaces the spare.
fn spare_collection(a: &Path) -> Result<()> {
    fs::copy(a.join("xkc.bin"), a.join("xkc.bin.prev"))?;
    let v = anathema_rootapply::SYSTEM_VERSION;
    fs::write(a.join("update-undo"), format!("version={v}\nprevious={v}\ntries=0\ntarget=anathema/xkc.bin\nend\n"))?;
    Ok(())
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
    spare_collection(&a)?;
    for (name, data) in [("xcp.bin", XCP), ("xcp2.bin", XCP2), ("xcp3.bin", XCP3), ("xmark.bin", XMARK)] {
        fs::write(a.join(name), data)?;
    }
    let args = format!("-v keepsyms=1 debug=0x14e npci=0x3000 dart=0 kt_fixed_zones=200 kt_var_heaps=6 rd=uuid boot-uuid={volume_uuid} ipc_control_port_options=0 serial=3 anxlog=1 dk=0x8001");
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

    struct Dir(std::path::PathBuf);
    impl anathema_xboot::update::Esp for Dir {
        fn read(&mut self, p: &str) -> Option<Vec<u8>> {
            fs::read(self.0.join(p)).ok()
        }
        fn exists(&mut self, p: &str) -> Option<bool> {
            Some(self.0.join(p).exists())
        }
        fn write(&mut self, p: &str, data: &[u8]) -> bool {
            fs::write(self.0.join(p), data).is_ok()
        }
        fn remove(&mut self, p: &str) -> bool {
            fs::remove_file(self.0.join(p)).is_ok()
        }
        fn rename(&mut self, from: &str, to: &str) -> bool {
            fs::rename(self.0.join(from), self.0.join(to)).is_ok()
        }
    }

    /// A fresh installation has a spare kext collection, and the loader takes it when the first one is damaged
    #[test]
    fn the_loader_uses_the_spare_collection_of_a_fresh_install() {
        use anathema_xboot::update::{undo_damaged, Outcome};
        let d = std::env::temp_dir().join(format!("anx-spare-{}", std::process::id()));
        let a = d.join("anathema");
        fs::create_dir_all(&a).unwrap();
        fs::write(a.join("xkc.bin"), b"good").unwrap();
        spare_collection(&a).unwrap();
        fs::write(a.join("xkc.bin"), b"damaged").unwrap();
        let mut log = String::new();
        assert_eq!(undo_damaged(&mut Dir(d.clone()), |kc| kc == b"good", &mut log), Outcome::RolledBack, "{log}");
        assert_eq!(fs::read(a.join("xkc.bin")).unwrap(), b"good");
        assert!(!a.join("xkc.bin.prev").exists() && !a.join("update-undo").exists());
        fs::remove_dir_all(&d).unwrap();
    }

    /// Every RAID mode id gets Apple's AHCI driver, no other id does, and the hardware check agrees
    #[test]
    fn every_intel_raid_id_is_driven_as_ahci() {
        use anathema_kc::drvcov::{catalog::Personality, inventory::PciDev, matching::match_pci};
        let personality = |d: plist::Dictionary| {
            let mut x = Vec::new();
            Value::Dictionary(d).to_writer_xml(&mut x).unwrap();
            Personality::new(AHCI, "p", &anathema_media::plist::parse(std::str::from_utf8(&x).unwrap()).unwrap()).unwrap()
        };
        let mut generic = plist::Dictionary::new();
        for (k, v) in [("IOClass", "AppleAHCI"), ("IOProviderClass", "IOPCIDevice"), ("IOPCIClassMatch", "0x01060100&0xffffff00")] {
            generic.insert(k.into(), Value::String(v.into()));
        }
        let raid = personality(raid_personality(&generic, true));
        let unguarded = personality(raid_personality(&generic, false));
        let generic = personality(generic);
        let dev = |vendor, device| PciDev { bdf: "0000:00:17.0".into(), vendor, device, class: 0x010400, prog_if_known: true, ..Default::default() };
        for id in INTEL_RAID_IDS {
            assert!(match_pci(0, &raid, &dev(0x8086, id)).is_some(), "{id:04x} finds no driver");
            assert!(match_pci(0, &generic, &dev(0x8086, id)).is_none(), "{id:04x} has a driver by its class already");
            assert!(match_pci(0, &raid, &dev(0x1022, id)).is_none(), "{id:04x} of another maker");
            assert_eq!(match_pci(0, &unguarded, &dev(0x8086, id)).is_some(), [0x2822, 0x2826, 0x282a].contains(&id), "{id:04x} without the guard");
        }
        let taken: Vec<u16> = (0..=0xffff).filter(|&id| match_pci(0, &raid, &dev(0x8086, id)).is_some()).collect();
        let mut want = INTEL_RAID_IDS.to_vec();
        want.sort();
        assert_eq!(taken, want);

        let compat: serde_json::Value = serde_json::from_str(include_str!("../data/compat.json")).unwrap();
        let rule = compat["storage"].as_array().unwrap().iter().find(|r| r["match"]["class"] == 0x104 && r["match"]["vendor"] == 0x8086).unwrap();
        assert_eq!(rule["match"]["device"], serde_json::json!(INTEL_RAID_IDS.to_vec()));
        // the older pipeline builds its sticks without the guard
        assert!(include_str!("../../../tools/m27/r273/pipeline/gen_ahci_override.py").contains("RAID_IDS = '0x28228086 0x28268086 0x282a8086'"));
    }

    /// AppleKeyStore is linked, and a link that would send its entitlement question to the stub stops the build
    #[test]
    fn keystore_question_must_resolve() {
        assert!(EXTRA_ROOTS.contains(&"com.apple.driver.AppleKeyStore"));
        let ok = ["kexts selected: 96 (with code: 77)".to_string(), "UNRESOLVED symbols (1):".into(),
            "   __ZN24AppleMobileFileIntegrity22AMFIEntitlementGetBoolEP4procPKcPb ['com.apple.iokit.IOUSBHostFamily']".into()];
        assert!(keystore_answered(&ok).is_ok());
        assert!(keystore_answered(&ok[..1]).is_ok());
        let mut bad = ok.to_vec();
        bad.push(format!("   {AKS_ENTITLEMENT_QUERY} ['com.apple.driver.AppleKeyStore']"));
        assert!(keystore_answered(&bad).is_err());
    }

    /// Each of the kexts nothing stands in for any more: with one missing no collection is written
    #[test]
    fn a_collection_with_a_kext_missing_is_not_made() {
        let line = |id: &str| format!("{id} 0xffffff8002000000 0x4000 /w/accel/{id}.kext/Contents/MacOS/x\n");
        let map: String = ["com.apple.driver.DiskImagesX", "com.apple.kpi.bsd"].into_iter().chain(MUST_BE_LINKED.map(|(id, _)| id)).map(line).collect();
        let ours = Path::new("/w/accel");
        nothing_missing(&map, ours).unwrap();
        for (id, _) in MUST_BE_LINKED {
            let why = nothing_missing(&map.replace(&line(id), ""), ours).unwrap_err().to_string();
            assert!(why.contains(&format!("lacks {id} (")), "{why}");
        }
        for id in ["com.apple.security.quarantine", "com.apple.driver.DiskImages"] {
            assert!(KC_ROOTS.lines().any(|l| l.trim() == id) || EXTRA_ROOTS.contains(&id), "{id} is a root");
        }
        // Apple's own Sandbox.kext, should a KDK have one for x86 again
        assert!(nothing_missing(&map, Path::new("/w/ext27")).unwrap_err().to_string().contains("not AnathemaSandbox"));
    }

    /// the kernel's table at 0x1000, the shared connection's at 0x9000, n functions each, clientMemoryForType in the slots given
    fn guard_with(n: u64, kernel_slot: u64, shared_slot: u64) -> Result<()> {
        let sym = |table: u64, function: u64| move |s: &str| Some(if s.starts_with("__ZTV") { table } else { function });
        let word = |va: u64| {
            let (table, function, slot) = if va < 0x9000 { (0x1000, 0xaaaa, kernel_slot) } else { (0x9000, 0xbbbb, shared_slot) };
            let i = (va - table) / 8 - 2;
            Some(if i >= n { 0 } else if i == slot { function } else { 0x10_0000 + i })
        };
        screen_guard_fits((&sym(0x1000, 0xaaaa), &word), (&sym(0x9000, 0xbbbb), &word))
    }

    #[test]
    fn the_kext_and_the_build_mean_the_same_slot_and_room() {
        let kext = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tools/m27/kext/AnathemaAMFI");
        let (h, cpp) = (fs::read_to_string(format!("{kext}/screen.h")).unwrap(), fs::read_to_string(format!("{kext}/screen.cpp")).unwrap());
        assert!(h.lines().any(|l| l == format!("#define ANX_SHARED_MAP_SLOT {SHARED_MAP_SLOT}")), "screen.h has another slot than {SHARED_MAP_SLOT}");
        assert!(cpp.contains("u.w[0] == ANX_SHARED_MAP_SLOT * 8 + 1") && cpp.contains(&format!("anx_shared_table, {SHARED_TABLE_ROOM},")));
    }

    #[test]
    fn a_table_that_the_screens_guard_does_not_fit_stops_the_build() {
        guard_with(334, 292, 292).unwrap();
        for (n, k, g) in [(334, 292, 291), (334, 292, 293), (334, 291, 292), (292, 292, 292), (512, 292, 292), (334, 292, 400)] {
            assert!(guard_with(n, k, g).is_err(), "{n} functions, kernel {k}, shared {g}");
        }
        let missing = screen_guard_fits((&|_| None, &|_| None), (&|_| None, &|_| None)).unwrap_err().to_string();
        assert!(missing.contains("__ZTV12IOUserClient"), "{missing}");
    }

    /// ANATHEMA_KDK=.../kdk/26C60: Apple's kernel and IOGraphicsFamily, linked; then the same collection with one entry of the table moved.
    #[test]
    #[ignore = "needs the KDK"]
    fn the_screens_guard_fits_the_real_table() {
        let kdk = PathBuf::from(std::env::var("ANATHEMA_KDK").expect("ANATHEMA_KDK"));
        let kernel = x86_64_slice(&fs::read(kdk.join(KERNEL_PATH)).unwrap()).unwrap();
        let path = std::env::temp_dir().join(format!("anathema-guard-{}", std::process::id()));
        fs::write(&path, &kernel).unwrap();
        let cfg = Config {
            kernel: path.clone(),
            ext: vec![kdk.join("System/Library/Extensions")],
            base: 0xffff_ff80_0200_0000,
            roots: vec!["com.apple.iokit.IOGraphicsFamily".into()],
            ..Default::default()
        };
        let linked = link(&cfg);
        fs::remove_file(&path).unwrap();
        let mut linked = linked.unwrap();
        screen_guarded(&kernel, &linked, cfg.base).unwrap();
        let line = linked.map.lines().find(|l| l.starts_with("com.apple.iokit.IOGraphicsFamily ")).unwrap().to_string();
        let f: Vec<&str> = line.splitn(4, ' ').collect();
        let load = u64::from_str_radix(&f[1][2..], 16).unwrap();
        let g = Macho::parse(x86_64_slice(&fs::read(f[3]).unwrap()).unwrap()).unwrap();
        let at = (g.find_sym("__ZTV29IOFramebufferSharedUserClient").unwrap().unwrap() + load - cfg.base + XKC_HEADER) as usize + 8 * (2 + SHARED_MAP_SLOT as usize);
        let (a, b) = linked.xkc[at - 8..at + 8].split_at_mut(8);
        a.swap_with_slice(b);
        let e = screen_guarded(&kernel, &linked, cfg.base).unwrap_err().to_string();
        assert!(e.contains("clientMemoryForType is at [291]"), "{e}");
        println!("real table: fits; moved by one: {e}");
    }

    /// a kernel collection is not made with an AnathemaAMFI that would mark nothing: no list, a damaged one, or one
    /// with no program it would mark is an error, not a warning
    #[test]
    fn amfi_needs_a_usable_trust_cache() {
        use anathema_media::trustcache as tc;
        let d = std::env::temp_dir().join(format!("anathema-kc-tc-{}", std::process::id()));
        fs::create_dir_all(&d).unwrap();
        let (list, kext) = (d.join("trustcache.bin"), d.join("AnathemaAMFI"));
        let mut image = b"code".to_vec();
        image.extend_from_slice(b"AnathemaTCSlot1\0");
        image.extend_from_slice(&4096u32.to_le_bytes());
        image.extend_from_slice(&0u32.to_le_bytes());
        image.extend(std::iter::repeat(0).take(4096));
        let entry = |b: u8, flags| tc::Entry { cdhash: [b; 20], hash_type: tc::HASH_SHA256, flags };
        let put = |entries: Option<&[tc::Entry]>| {
            fs::write(&kext, &image).unwrap();
            let _ = fs::remove_file(&list);
            if let Some(e) = entries {
                fs::write(&list, tc::encode(&[7; 16], e).unwrap()).unwrap();
            }
            let mut exe = fs::read(&kext)?;
            tc::embed(&mut exe, &usable_trust_list(&list)?)?;
            fs::write(&kext, exe)?;
            Ok::<_, anyhow::Error>(())
        };
        assert!(put(None).is_err(), "no list");
        // the option takes a value: `--installed` is a switch of `check`, and a clash only showed on a real command line
        let words = ["--out", "o", "--installed-xkc", "x"].map(String::from);
        assert_eq!(crate::Args::parse(&words, &crate::FLAGS).unwrap().path("installed-xkc"), Some(PathBuf::from("x")));
        // `collection --installed-xkc`: the list comes out of the installed collection as it went in
        put(Some(&[entry(1, tc::FLAG_M27AOT)])).unwrap();
        assert_eq!(installed_list(&fs::read(&kext).unwrap(), &kext).unwrap(), fs::read(&list).unwrap());
        assert!(installed_list(&image, &kext).is_err(), "an installed collection without its list");
        assert!(format!("{:#}", installed_list(b"a collection from before 0.1.3", &kext).unwrap_err()).contains("older than 0.1.3"));
        assert!(put(Some(&[])).is_err(), "an empty list");
        assert!(put(Some(&[entry(1, tc::FLAG_APPLE | tc::FLAG_NO_PLATFORM), entry(2, 0)])).is_err(), "nothing it would mark");
        let mut bad = tc::encode(&[7; 16], &[entry(1, tc::FLAG_M27AOT)]).unwrap();
        let last = bad.len() - 1;
        bad[last] ^= 1;
        fs::write(&kext, &image).unwrap();
        fs::write(&list, &bad).unwrap();
        assert!(usable_trust_list(&list).is_err(), "a damaged list");
        assert!(put(Some(&[entry(1, tc::FLAG_M27AOT), entry(2, tc::FLAG_NO_PLATFORM)])).is_ok());
        assert_ne!(fs::read(&kext).unwrap(), image, "the list went in");
        fs::remove_dir_all(&d).unwrap();
    }

    /// An xkc.bin's header and prelink info, and in place of the kexts a trust cache
    fn collection(kexts: &[(&str, &str)], list: &[u8]) -> Vec<u8> {
        let mut block = b"AnathemaTCSlot1\0".to_vec();
        block.extend_from_slice(&4096u32.to_le_bytes());
        block.extend_from_slice(&0u32.to_le_bytes());
        block.resize(block.len() + 4096, 0);
        anathema_media::trustcache::embed(&mut block, list).unwrap();
        let infos: Vec<String> = kexts.iter().map(|(id, v)| format!("<dict><key>CFBundleIdentifier</key><string>{id}</string><key>CFBundleVersion</key><string>{v}</string></dict>")).collect();
        let plist = format!("<plist version=\"1.0\"><dict><key>_PrelinkInfoDictionary</key><array>{}</array></dict></plist>", infos.concat());
        let words = [anathema_kc::link::MAGIC, 0, 0, block.len() as u64, plist.len() as u64, 0, 0, 0];
        [words.iter().flat_map(|w| w.to_le_bytes()).collect(), block, plist.into_bytes()].concat()
    }

    /// A driver set for another version is refused before anything is put on the boot partition. The one that lacked
    /// 5dced19d's sandbox kext made launchd restart the PC.
    #[test]
    fn a_collection_that_lacks_an_installed_kext_is_refused() {
        use anathema_media::trustcache as tc;
        let list = |b| tc::encode(&[b; 16], &[tc::Entry { cdhash: [b; 20], hash_type: tc::HASH_SHA256, flags: tc::FLAG_M27AOT }]).unwrap();
        let (l1, l2) = (list(1), list(2));
        let had = [("com.apple.security.sandbox", "300.0"), ("net.summyt.anathema.re", "1.9.0")];
        let old = collection(&had, &l1);
        let d = std::env::temp_dir().join(format!("anathema-kc-fits-{}", std::process::id()));
        fs::create_dir_all(&d).unwrap();
        fs::write(d.join("old"), &old).unwrap();
        // through the command, as try-driver.sh runs it for a finished file
        let check = |kexts: &[(&str, &str)], list: &[u8]| {
            fs::write(d.join("new"), collection(kexts, list)).unwrap();
            let words = ["--installed-xkc", d.join("old").to_str().unwrap(), "--made", d.join("new").to_str().unwrap()].map(String::from);
            try_once(&crate::Args::parse(&words, &crate::FLAGS).unwrap()).map_err(|e| {
                assert_eq!(e.downcast_ref::<crate::Fail>().expect("a refusal, not a fault").code, "other-system");
                e.to_string()
            })
        };
        check(&had, &l1).unwrap();
        check(&[had[0], ("net.summyt.anathema.re", "1.10.0"), ("net.summyt.anathema.rge", "1.0.0")], &l1).unwrap();
        assert!(check(&had[1..], &l1).unwrap_err().ends_with("lacks: com.apple.security.sandbox"));
        assert!(check(&[("com.apple.security.sandbox", "301.0"), had[1]], &l1).unwrap_err().contains("sandbox 300.0 (it has 301.0)"), "another macOS");
        assert!(check(&[had[0], ("net.summyt.anathema.re", "1.8.0")], &l1).unwrap_err().contains("re 1.9.0"), "ours, older");
        assert!(check(&had, &l2).unwrap_err().contains("another installation"), "another volume's list");
        fs::remove_dir_all(&d).unwrap();
    }

    /// IOPCIFamily's rule: each word is VALUE or VALUE&MASK, compared with device id << 16 | vendor id
    fn pci_match(rule: &str, device: u32, vendor: u32) -> bool {
        let hex = |s: &str| u32::from_str_radix(s.trim_start_matches("0x"), 16).unwrap();
        rule.split_whitespace().any(|w| {
            let (v, m) = w.split_once('&').map_or_else(|| (hex(w), u32::MAX), |(v, m)| (hex(v), hex(m)));
            (device << 16 | vendor) & m == v & m
        })
    }

    #[test]
    fn virtio_driver_leaves_the_random_number_device_alone() {
        assert!(pci_match("0x00001af4&0x0000FFFF", 0x1005, 0x1af4), "the driver's own rule takes it");
        for d in 0..=0xffff {
            let virtio = (0x1000..=0x100f).contains(&d) || (0x1040..=0x107f).contains(&d);
            assert_eq!(pci_match(VIRTIO_PCI_MATCH, d, 0x1af4), virtio && d != 0x1005 && d != 0x1044, "{d:#x}");
        }
        assert!(!pci_match(VIRTIO_PCI_MATCH, 0x1000, 0x8086));
    }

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

    #[test]
    fn anathemarge_needs_realteks_notice() {
        let d = std::env::temp_dir().join(format!("anathema-rge-notice-{}", std::process::id()));
        fs::create_dir_all(&d).unwrap();
        realtek_notice(&d).expect("no AnathemaRGE, nothing to ask for");
        let c = d.join("AnathemaRGE.kext/Contents");
        fs::create_dir_all(c.join("Resources")).unwrap();
        fs::write(c.join("Info.plist"), "").unwrap();
        assert!(realtek_notice(&d).unwrap_err().to_string().contains("rge-license"));
        fs::write(c.join("Resources/rge-license"), "").unwrap();
        assert!(realtek_notice(&d).is_err(), "an empty file is no notice");
        fs::write(c.join("Resources/rge-license"), "Copyright (c) 2011-2013, Realtek Semiconductor Corporation\n").unwrap();
        realtek_notice(&d).unwrap();
        fs::remove_dir_all(&d).unwrap();
    }
}
