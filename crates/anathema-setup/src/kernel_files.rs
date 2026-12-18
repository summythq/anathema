//! The kernel files anathema-xboot boots from: `xkernel` (the macOS 27.3 x86_64 kernel) and
//! `xkc.bin` (the linked kext collection). Both are made on the user's machine from Apple's
//! 27.3 Kernel Debug Kit, downloaded from dortania's GitHub releases; nothing Apple-made ships
//! with setup.

use crate::fat32::FileSpec;
use crate::{XCP, XCP2, XCP3};
use anathema_kc::macho::{x86_64_slice, Macho};
use anathema_kc::{link, Config};
use anathema_media::download::download_verified;
use anathema_media::hash::sha256;
use anathema_media::kdk::extract::{extract, MARKER};
use anathema_media::kdk::pin::{Kdk, KDK_27, KERNEL_PATH, KERNEL_SHA256, KERNEL_UUID};
use std::io;
use std::path::{Path, PathBuf};

pub struct KernelFiles {
    pub xkernel: Vec<u8>,
    pub xkc: Vec<u8>,
}

/// Written into an unpacked KDK folder: the sha256 of the dmg it came from.
pub const PIN_FILE: &str = ".anathema-pin";
/// About what one KDK's kexts and kernel take once unpacked (1.01 and 1.06 GB measured).
const UNPACKED_BYTES: u64 = 1_100_000_000;
/// Roughly what is downloaded, for the review page.
pub const DOWNLOAD_BYTES: u64 = KDK_27.size;

const ROOTS: [&str; 8] = [
    "com.apple.kec.corecrypto",
    "com.apple.kec.AppleEncryptedArchive",
    "com.apple.kec.XrtHostedXnu",
    "com.apple.kec.Libm",
    "com.apple.kec.Compression",
    "com.apple.kec.pthread",
    "com.apple.security.AppleImage4",
    "com.apple.kext.CoreTrust",
];
/// The extra roots the collaborator boots with; `mkkc.sh $(cat tools/kc-roots.txt)`.
const KC_ROOTS: &str = include_str!("../../../tools/kc-roots.txt");
/// The USB keyboard and mouse drivers, as the 27.3 stick build passes them to kcbuild.py --undefer:
/// their personalities wait for a DriverKit handoff that never comes, so nothing binds.
const UNDEFER: [&str; 4] = [
    "com.apple.driver.usb.IOUSBHostHIDDevice",
    "com.apple.driver.usb.IOUSBHostHIDDeviceSafeBoot",
    "com.apple.iokit.IOHIDEventDriver",
    "com.apple.iokit.IOHIDEventDriverSafeBoot",
];

/// OSBundleLibraries entries naming Intel platform kexts 27.3 does not ship.
const DROP_LIB: [&str; 2] = ["com.apple.driver.AppleEFINVRAM", "com.apple.driver.AppleBusPowerController"];

const DROP_PERSONALITY: [(&str, &str); 2] = [
    ("com.apple.iokit.IOUSBHostFamily", "AppleUSBHostResourcesTypeC"),
    ("com.apple.iokit.IOUSBHostFamily", "AppleUSBHostResourcesTypeCBPC"),
];

/// The kext collection link: only 27.3's own x86_64 kexts (the 27 KDK). The 9 Intel platform kexts 27.3
/// no longer ships (AppleACPIPlatform, AppleAPIC, AppleHPET, AppleRTC, AppleSMBIOS, AppleEFIRuntime,
/// AppleEFINVRAM, AppleBusPowerController, hfs.encodings) are not linked; see tools/m27/r273/NO_TAHOE.md.
pub fn kc_config(k27_ext: &Path, kernel: &Path) -> Config {
    let s = |v: &str| v.to_string();
    let mut roots: Vec<String> = ROOTS.iter().map(|r| s(r)).collect();
    roots.extend(KC_ROOTS.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')).map(s));
    Config {
        kernel: kernel.to_path_buf(),
        ext: vec![k27_ext.to_path_buf()],
        base: 0xffff_ff80_0200_0000,
        roots,
        strip: vec![
            (s("com.apple.security.AppleImage4"), s("AppleSecurityExtension")),
            (s("com.apple.kext.CoreTrust"), s("AppleSecurityExtension")),
        ],
        // these wait without a timeout for an Apple SMC whenever ACPI has an embedded controller (PNP0C09), which
        // every laptop has and no PC has an SMC for: USB never starts. the plain AppleUSBHostResources takes over.
        // declared by apfs and IOUSBHostFamily, kexts 27.3 does not ship for x86 (not linked, no Tahoe)
        drop_lib: DROP_LIB.iter().map(|r| s(r)).collect(),
        drop_personality: DROP_PERSONALITY.iter().map(|(b, p)| (s(b), s(p))).collect(),
        codeless: vec![s("com.apple.driver.AppleMobileFileIntegrity")],
        undefer: UNDEFER.iter().map(|r| s(r)).collect(),
        ..Default::default()
    }
}

/// Everything that decides the output: the pins, the link options, the linker's source and this
/// version.
pub fn stamp_inputs() -> String {
    let mut text = format!("{} {}\n", KDK_27.build, KDK_27.sha256);
    text.push_str(&format!("kernel {KERNEL_SHA256}\n"));
    text.push_str(&format!("{:?}\n", kc_config(Path::new("k27"), Path::new("kernel"))));
    text.push_str(&format!("apfs {APFS_PATCHES:?}\n"));
    text.push_str(&format!("linker-source {}\n", env!("ANATHEMA_LINKER_SOURCE")));
    text.push_str(env!("CARGO_PKG_VERSION"));
    text
}

pub fn stamp() -> String {
    sha256(stamp_inputs().as_bytes())
}

/// Keep the bytes we verified for linking and the output cache.
fn checked_kernel(tree: &Path) -> io::Result<Vec<u8>> {
    let kernel_path = tree.join(KERNEL_PATH);
    let xkernel = std::fs::read(&kernel_path)?;
    if sha256(&xkernel) != KERNEL_SHA256 {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "kernel sha256 differs from the pinned kernel"));
    }
    let uuid = x86_64_slice(&xkernel).and_then(|s| Macho::parse(s).ok()).and_then(|m| m.uuid());
    if uuid != Some(KERNEL_UUID) {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "kernel has the wrong UUID"));
    }
    Ok(xkernel)
}

/// The completion markers can outlive the extracted files. Transient I/O errors
/// must not cause a reinstall over a potentially good tree.
fn cached_kernel(tree: &Path) -> io::Result<Option<Vec<u8>>> {
    let check = || -> io::Result<Option<Vec<u8>>> {
        if !std::fs::metadata(tree.join(MARKER))?.is_file() || std::fs::read_to_string(tree.join(PIN_FILE))?.trim() != KDK_27.sha256 {
            return Ok(None);
        }
        checked_kernel(tree).map(Some)
    };
    match check() {
        Err(e) if matches!(e.kind(), io::ErrorKind::NotFound | io::ErrorKind::InvalidData) => Ok(None),
        result => result,
    }
}

const MARGIN: u64 = 200_000_000;

/// The verified DMG and unpacked tree coexist until extraction completes.
pub fn space_needed(cache: &Path) -> u64 {
    if matches!(cached_kernel(&cache.join(KDK_27.build)), Ok(Some(_))) {
        MARGIN
    } else {
        unpack_space(cache)
    }
}

fn unpack_space(cache: &Path) -> u64 {
    let dmg = cache.join(format!("{}.dmg", KDK_27.build));
    let part = cache.join(format!("{}.dmg.part", KDK_27.build));
    let have = [dmg, part].iter().filter_map(|p| std::fs::metadata(p).ok()).map(|m| m.len()).max().unwrap_or(0);
    DOWNLOAD_BYTES.saturating_sub(have) + UNPACKED_BYTES + MARGIN
}

pub fn space_check(free: u64, need: u64, cache: &Path) -> Result<(), String> {
    if free >= need {
        return Ok(());
    }
    Err(format!(
        "Not enough free space for the kernel files: {:.1} GB needed, {:.1} GB free on {}",
        need as f64 / 1e9,
        free as f64 / 1e9,
        cache.display()
    ))
}

/// `%LOCALAPPDATA%\Anathema\kdk`.
pub fn default_cache() -> Result<PathBuf, String> {
    let base = std::env::var_os("LOCALAPPDATA").ok_or("LOCALAPPDATA is not set")?;
    Ok(PathBuf::from(base).join("Anathema").join("kdk"))
}

/// Records the stamp and the hashes of the two outputs; written after them, so a stamp means
/// both files are complete.
pub fn write_stamp(out: &Path, stamp: &str, xkernel: &[u8], xkc: &[u8]) -> Result<(), String> {
    let text = format!("{stamp}\nxkernel {}\nxkc {}\n", sha256(xkernel), sha256(xkc));
    let tmp = out.join("stamp.tmp");
    std::fs::write(&tmp, text).map_err(|e| format!("cannot write {}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, out.join("stamp")).map_err(|e| format!("cannot write the stamp: {e}"))
}

fn read_cache(out: &Path) -> Option<KernelFiles> {
    let text = std::fs::read_to_string(out.join("stamp")).ok()?;
    let mut lines = text.lines();
    if lines.next()? != stamp() {
        return None;
    }
    let want_kernel = lines.next()?.strip_prefix("xkernel ")?.to_string();
    let want_kc = lines.next()?.strip_prefix("xkc ")?.to_string();
    let xkernel = std::fs::read(out.join("xkernel")).ok()?;
    let xkc = std::fs::read(out.join("xkc.bin")).ok()?;
    (sha256(&xkernel) == want_kernel && sha256(&xkc) == want_kc).then_some(KernelFiles { xkernel, xkc })
}

/// Replacement trees are staged in `<cache>/repair-XXXXXX` and removed when the run ends, whether it
/// succeeds or fails. A run that was cut off (power loss, a killed process) cannot do that, and its
/// staging tree of about 1 GB would stay forever.
const REPAIR_PREFIX: &str = "repair-";

fn tree_bytes(dir: &Path) -> u64 {
    let Ok(entries) = std::fs::read_dir(dir) else { return 0 };
    entries
        .flatten()
        .map(|e| match e.file_type() {
            Ok(t) if t.is_dir() => tree_bytes(&e.path()),
            // (symlinks are counted as links, never followed)
            _ => std::fs::symlink_metadata(e.path()).map(|m| m.len()).unwrap_or(0),
        })
        .sum()
}

/// Removes every `repair-*` directory directly in `cache` and returns the bytes that freed. The
/// caller has to know that no other run is using one (see [`enter_cache`]).
fn remove_stale_repairs(cache: &Path, log: &mut dyn FnMut(String)) -> u64 {
    let Ok(entries) = std::fs::read_dir(cache) else { return 0 };
    let mut freed = 0;
    for e in entries.flatten() {
        let stale = e.file_type().is_ok_and(|t| t.is_dir()) && e.file_name().to_string_lossy().starts_with(REPAIR_PREFIX);
        if !stale {
            continue;
        }
        let path = e.path();
        let bytes = tree_bytes(&path);
        match std::fs::remove_dir_all(&path) {
            Ok(()) => {
                freed += bytes;
                log(format!("Removed an unfinished replacement left by an interrupted run ({:.2} GB): {}", bytes as f64 / 1e9, path.display()));
            }
            Err(err) => log(format!("Could not remove the unfinished replacement {}: {err}", path.display())),
        }
    }
    freed
}

/// The file in the cache that running preparations hold a lock on.
pub const LOCK_FILE: &str = ".anathema-lock";

/// Marks this run as using `cache`, and first removes what interrupted runs left there. Returns the
/// lock to hold until the run ends, and the bytes freed.
///
/// Every run holds a shared lock while it works, and the system drops it when the process dies,
/// however it dies. So an exclusive lock can be had only when no run is alive, and then every
/// staging tree is a leftover. While another run is alive nothing is removed: deleting a tree that
/// is being linked loses kexts from that run's collection without an error. Where files cannot be
/// locked (some network drives) nothing is removed either.
fn enter_cache(cache: &Path, log: &mut dyn FnMut(String)) -> (Option<std::fs::File>, u64) {
    if std::fs::create_dir_all(cache).is_err() {
        return (None, 0); // the caller reports an unusable cache
    }
    let open = std::fs::File::options().read(true).write(true).create(true).truncate(false).open(cache.join(LOCK_FILE));
    let Ok(lock) = open else { return (None, 0) };
    let mut freed = 0;
    if lock.try_lock().is_ok() {
        freed = remove_stale_repairs(cache, log);
        let _ = lock.unlock();
    }
    // (another run may clean up between the two locks: this one has no staging tree yet)
    match lock.lock_shared() {
        Ok(()) => (Some(lock), freed),
        Err(_) => (None, freed),
    }
}

type Fetch<'a> = dyn FnMut(&Kdk, &Path, &mut dyn FnMut(u64, u64)) -> Result<(), String> + 'a;

/// Makes (or reuses) the kernel files in `cache`, downloading through `fetch`. `free_bytes` is
/// the free space on the cache's drive. `progress` gets 0.0 to 1.0.
pub fn prepare_with(
    cache: &Path,
    free_bytes: u64,
    fetch: &mut Fetch,
    progress: &mut dyn FnMut(f32, &str),
    log: &mut dyn FnMut(String),
) -> Result<KernelFiles, String> {
    // Before the early return below: a run cut off after it saved the outputs leaves its tree as well.
    // The caller measured `free_bytes` with any leftover still there.
    let (_lock, freed) = enter_cache(cache, log);
    let free_bytes = free_bytes.saturating_add(freed);
    let out = cache.join("out");
    if let Some(k) = read_cache(&out) {
        log(format!("Kernel files already prepared in {}", out.display()));
        progress(1.0, "Kernel files ready");
        return Ok(k);
    }
    let k = &KDK_27;
    let original = cache.join(k.build);
    let cached = cached_kernel(&original).map_err(|e| format!("cannot check {}: {e}", original.display()))?;
    let dmg = cache.join(format!("{}.dmg", k.build));
    let mut repair = None;
    let mut tree = original.as_path();
    let xkernel = if let Some(kernel) = cached {
        log(format!("Kernel Debug Kit {} already unpacked", k.build));
        kernel
    } else {
        let replacing = tree.try_exists().map_err(|e| format!("cannot check {}: {e}", tree.display()))?;
        if replacing {
            log(format!("Cached Kernel Debug Kit {} is incomplete or outdated, preparing a replacement", k.build));
        }
        space_check(free_bytes, unpack_space(cache), cache)?;
        std::fs::create_dir_all(cache).map_err(|e| format!("cannot create {}: {e}", cache.display()))?;
        log(format!("Downloading Kernel Debug Kit {} ({:.2} GB) from {}", k.build, k.size as f64 / 1e9, k.url));
        let stage = format!("Downloading Kernel Debug Kit {}", k.build);
        fetch(k, &dmg, &mut |have, len| progress(0.6 * (have as f32 / len.max(1) as f32), &stage))?;
        // Keep the previous tree and the verified DMG until the replacement
        // links and both outputs have been written. Drop failed staging trees.
        if replacing {
            let stage = tempfile::Builder::new().prefix(REPAIR_PREFIX).tempdir_in(cache)
                .map_err(|e| format!("cannot stage a replacement in {}: {e}", cache.display()))?;
            tree = repair.insert(stage).path();
        }
        let stage = format!("Unpacking Kernel Debug Kit {}", k.build);
        let r = extract(&dmg, tree, &mut |done, total| progress(0.6 + 0.2 * done as f32 / total.max(1) as f32, &stage))
            .map_err(|e| format!("unpacking {}: {e:#}", k.build))?;
        progress(0.8, "Checking the kernel");
        let kernel = checked_kernel(tree).map_err(|e| format!("checking {}: {e}", tree.join(KERNEL_PATH).display()))?;
        if !replacing {
            std::fs::write(tree.join(PIN_FILE), k.sha256).map_err(|e| format!("cannot write {}: {e}", tree.display()))?;
            let _ = std::fs::remove_file(&dmg);
        }
        log(format!("Unpacked {} files ({:.2} GB) from {}", r.files, r.bytes as f64 / 1e9, k.build));
        kernel
    };

    let kernel_path = tree.join(KERNEL_PATH);
    progress(0.85, "Linking the kext collection");
    let ext = tree.join("System").join("Library").join("Extensions");
    log(apfs_no_aks_wait(&ext)?);
    let linked = link(&kc_config(&ext, &kernel_path)).map_err(|e| format!("linking the kexts: {e:#}"))?;
    for line in &linked.report.lines {
        log(line.clone());
    }
    std::fs::create_dir_all(&out).map_err(|e| format!("cannot create {}: {e}", out.display()))?;
    for (name, data) in [("xkernel", &xkernel), ("xkc.bin", &linked.xkc)] {
        std::fs::write(out.join(name), data).map_err(|e| format!("cannot write {name}: {e}"))?;
    }
    write_stamp(&out, &stamp(), &xkernel, &linked.xkc)?;
    if repair.is_some() {
        let _ = std::fs::remove_file(&dmg);
    }
    let _ = std::fs::remove_dir_all(original);
    log(format!("Kernel files ready: xkernel {} bytes, xkc.bin {} bytes", xkernel.len(), linked.xkc.len()));
    progress(1.0, "Kernel files ready");
    Ok(KernelFiles { xkernel, xkc: linked.xkc })
}

/// A byte patch at `symbol + at` in a kext's x86_64 executable, applied only where the bytes are
/// `expect` (or already `replace`).
#[derive(Debug)]
pub struct KextPatch {
    pub symbol: &'static str,
    pub at: u64,
    pub expect: &'static [u8],
    pub replace: &'static [u8],
}

/// The Tahoe KDK's apfs.kext. `AKS_service` asks the platform expert for AppleKeyStore's
/// "AKSFileVaultServices" / "AKSFileSystemKeyServices" with waitForFunction set, which waits for
/// a resource of that name. AppleKeyStore is not in the collection, so the first mount that needs
/// a volume key (an encrypted volume, such as a FileVault Data volume on an internal disk) blocks
/// mount_apfs forever; diskarbitrationd and authd queue behind it and the recovery UI never
/// appears. Without the wait the call answers unsupported and `AKS_service` returns NULL, as it
/// already does when there is no platform expert. Encrypted volumes then stay locked and
/// unmounted; nothing is decrypted or unlocked without a key.
pub const APFS_PATCHES: [KextPatch; 1] = [KextPatch {
    symbol: "__ZL11AKS_servicePKc",
    at: 0xbd,
    // mov edx, 1 (waitForFunction)
    expect: &[0xba, 0x01, 0x00, 0x00, 0x00],
    replace: &[0xba, 0x00, 0x00, 0x00, 0x00],
}];

/// The x86_64 slice of `data` (fat or thin) with `patches` applied. Errors name the first patch
/// whose symbol is missing or whose bytes are neither `expect` nor `replace`.
pub fn patch_kext(data: &[u8], patches: &[KextPatch]) -> Result<Vec<u8>, String> {
    let slice = x86_64_slice(data).ok_or("no x86_64 slice")?;
    let m = Macho::parse(slice).map_err(|e| format!("{e:#}"))?;
    let mut out = m.data.clone();
    for p in patches {
        let va = m.find_sym(p.symbol).map_err(|e| format!("{e:#}"))?.ok_or(format!("{} not found", p.symbol))? + p.at;
        let seg = m.segs.iter().find(|s| s.vm <= va && va < s.vm + s.fs).ok_or(format!("{} is not in the file", p.symbol))?;
        let off = (seg.fo + va - seg.vm) as usize;
        let have = out.get(off..off + p.expect.len()).ok_or(format!("{} runs past the end", p.symbol))?;
        if have != p.expect && have != p.replace {
            return Err(format!("{}+{:#x}: bytes differ from the pinned kext", p.symbol, p.at));
        }
        out[off..off + p.replace.len()].copy_from_slice(p.replace);
    }
    Ok(out)
}

/// Applies `APFS_PATCHES` to apfs.kext under an unpacked KDK's Extensions folder, leaving the
/// executable thin. Returns a log line.
pub fn apfs_no_aks_wait(extensions: &Path) -> Result<String, String> {
    let exe = extensions.join("apfs.kext").join("Contents").join("MacOS").join("apfs");
    let data = std::fs::read(&exe).map_err(|e| format!("cannot read {}: {e}", exe.display()))?;
    let out = patch_kext(&data, &APFS_PATCHES).map_err(|e| format!("{}: {e}", exe.display()))?;
    std::fs::write(&exe, out).map_err(|e| format!("cannot write {}: {e}", exe.display()))?;
    Ok(format!("apfs: {} ({} patches)", exe.display(), APFS_PATCHES.len()))
}

/// `prepare_with` downloading from the pinned dortania releases.
pub fn prepare(cache: &Path, free_bytes: u64, progress: &mut dyn FnMut(f32, &str), log: &mut dyn FnMut(String)) -> Result<KernelFiles, String> {
    let mut fetch = |k: &Kdk, path: &Path, p: &mut dyn FnMut(u64, u64)| download_verified(k.url, path, k.size, k.sha256, p).map_err(|e| format!("{e:#}"));
    prepare_with(cache, free_bytes, &mut fetch, progress, log)
}

/// Everything that goes on the EFI partition.
pub fn esp_files<'a>(efi: &'a [u8], k: &'a KernelFiles) -> Vec<FileSpec<'a>> {
    vec![
        FileSpec { path: "EFI/BOOT/BOOTX64.EFI", data: efi },
        FileSpec { path: "anathema/xkernel", data: &k.xkernel },
        FileSpec { path: "anathema/xkc.bin", data: &k.xkc },
        FileSpec { path: "anathema/xcp.bin", data: XCP },
        FileSpec { path: "anathema/xcp2.bin", data: XCP2 },
        FileSpec { path: "anathema/xcp3.bin", data: XCP3 },
    ]
}

/// The order update-boot writes in: the kernel files first and the loader last, so a failure
/// part way leaves the old loader in place.
pub fn update_order<'a>(files: &[FileSpec<'a>]) -> Vec<FileSpec<'a>> {
    let mut v = files.to_vec();
    v.sort_by_key(|f| f.path == "EFI/BOOT/BOOTX64.EFI");
    v
}

/// Deletes `anathema\\xcpu.txt` from an existing EFI partition when the new files do not write one. It names what the
/// image on the partition needs from the processor, so a leftover would make the loader refuse an image that needs
/// nothing. Returns whether a file was deleted.
pub fn remove_stale_xcpu(esp: &Path, files: &[FileSpec]) -> Result<bool, String> {
    if files.iter().any(|f| f.path.eq_ignore_ascii_case("anathema/xcpu.txt")) {
        return Ok(false);
    }
    let path = esp.join("anathema").join("xcpu.txt");
    match std::fs::remove_file(&path) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(format!("cannot delete {}: {e}", path.display())),
    }
}

/// Checks that updating an existing EFI partition fits, before anything is written. Each file
/// is written next to the old one and then renamed over it, so the old copy is only freed after
/// the new one exists. Sizes are rounded up to 64 KiB for cluster slack.
pub fn update_plan(esp_free: u64, existing: &[(String, u64)], files: &[FileSpec]) -> Result<(), String> {
    const SLACK: u64 = 64 << 10;
    let round = |n: u64| n.div_ceil(SLACK) * SLACK;
    let (mut delta, mut peak) = (0i128, 0i128);
    for f in files {
        let new = round(f.data.len() as u64) as i128;
        let old = existing.iter().find(|(p, _)| p == f.path).map(|(_, n)| round(*n) as i128).unwrap_or(0);
        peak = peak.max(delta + new);
        delta += new - old;
    }
    let need = peak.max(0) as u64 + (1 << 20);
    if need > esp_free {
        return Err(format!("The EFI partition is too small: {} MB needed, {} MB free", need.div_ceil(1 << 20), esp_free >> 20));
    }
    Ok(())
}
