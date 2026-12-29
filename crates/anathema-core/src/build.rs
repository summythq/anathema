//! `build --cache DIR --out DIR`: extract Apple's installer, recompile the arm64e-only binaries, assemble and patch
//! the root, write the APFS image, link the kernel collection and lay out the EFI partition. Each step leaves a
//! stamp in OUT/.done and is skipped on the next run while its inputs are the same.

use crate::{direct, ev, fail, fetch, kc, payload, root, Args};
use anathema_media::{apfs_tree, apfs_tree_write, m27};
use anyhow::{Context, Result};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

#[derive(Clone)]
pub struct Ctx {
    pub cache: PathBuf,
    pub out: PathBuf,
    pub assets: PathBuf,
    pub jobs: usize,
    /// How `extract` keeps the installer's files: named (tree) or as content blobs (see `m27::Store`).
    pub store: m27::Store,
    /// The volume is written straight from the entry lists (`direct`), never as a tree on the host.
    pub image_from_entries: bool,
    /// The clang m27aot compiles with: the installer's own (assets/clang/bin/clang[.exe], or --clang), else PATH.
    pub clang: Option<PathBuf>,
    /// m27aot's backend (`--aot-backend`, root::BACKENDS)
    pub aot_backend: String,
    /// who makes the glue of a Cranelift build (`--aot-glue`, root::GLUES)
    pub aot_glue: String,
    /// `--test-vm` (test machines only): the headless kexts, the boot marker and nocry-adbd, an unauthenticated
    /// root shell (assets/nocry-adbd)
    pub test_vm: bool,
    /// A bundle that lost its program stops the build (ours, and test installations: `--need-every-program`). Not on a
    /// user's own PC: one odd service must not make macOS impossible to install there
    pub every_program: bool,
    /// `--installed`, so this PC is the one macOS will run on: its PCI functions. None: another PC, or not known
    pub pci: Option<Vec<(u16, u16)>>,
    /// the classes of the same cards
    pub classes: Vec<u32>,
}

/// Every build records this instead of the clock (a file that still has Apple's own mtime keeps it).
pub(crate) const BUILD_TIME_NS: u64 = 1_796_594_400_000_000_000;
/// `--deterministic` (tests): the login account's generated uid and the volume and container UUIDs are these
/// instead of the ones derived from the account.
pub(crate) const TEST_USER_UUID: &str = "A1B2C3D4-0000-4000-8000-000000000001";
pub(crate) const TEST_VOL_UUID: [u8; 16] = [0x4e, 0x41, 0x54, 0x49, 0x56, 0x45, 0x40, 0x00, 0x80, 0, 0, 0, 0, 0, 0, 1];
pub(crate) const TEST_NX_UUID: [u8; 16] = [0x4e, 0x41, 0x54, 0x49, 0x56, 0x45, 0x40, 0x00, 0x80, 0, 0, 0, 0, 0, 0, 2];
pub(crate) const TEST_PREBOOT_UUID: [u8; 16] = [0x4e, 0x41, 0x54, 0x49, 0x56, 0x45, 0x40, 0x00, 0x80, 0, 0, 0, 0, 0, 0, 3];

/// An identifier that is the same every time this account builds this macOS, and different for another account
/// (the account stamp covers the password's random salt, kept in OUT/creds).
fn derived_uuid(account_stamp: &str, what: &str) -> [u8; 16] {
    let mut u = [0u8; 16];
    u.copy_from_slice(&Sha256::digest(format!("anathema {what} {} {account_stamp}", fetch::BUILD))[..16]);
    u[6] = (u[6] & 0x0f) | 0x40;
    u[8] = (u[8] & 0x3f) | 0x80;
    u
}

struct Steps {
    done: PathBuf,
    key: String,
}

impl Steps {
    /// Runs `f` unless it already finished with the same key. The key chains, so a step that changes reruns every
    /// later one.
    fn run(&mut self, id: &str, title: &str, params: &str, f: impl FnOnce() -> Result<()>) -> Result<()> {
        let key = format!("{:x}", Sha256::digest(format!("{}\n{id}\n{params}", self.key)));
        self.key = key.clone();
        let stamp = self.done.join(id);
        ev::step(id, title);
        let t = std::time::Instant::now();
        if std::fs::read_to_string(&stamp).is_ok_and(|s| s == key) {
            ev::log(format!("{id}: already done"));
            ev::step_end(id, 0.0, true);
            return Ok(());
        }
        let _ = std::fs::remove_file(&stamp);
        f().with_context(|| format!("step {id}"))?;
        std::fs::write(&stamp, key)?;
        ev::step_end(id, t.elapsed().as_secs_f64(), false);
        Ok(())
    }
}

/// The folder of files the installer ships: `--assets`, else `assets` next to the program.
pub(crate) fn assets_dir(a: &Args) -> Result<PathBuf> {
    Ok(match a.path("assets") {
        Some(p) => p,
        None => std::env::current_exe()?.parent().context("no program folder")?.join("assets"),
    })
}

/// The on-stick disk installer, in the assets folder (tools/m27/r273/usb/app/build.sh, on a Mac).
pub(crate) const INSTALLER_APP: &str = "M27Installer.app";

/// The companion app every system ships, in the assets folder: apps/companion/make-app.sh's arm64 bundle with its
/// update helper, built on a Mac. The aot step translates its programs.
pub(crate) const COMPANION_APP: &str = "Anathema.app";
pub(crate) const COMPANION_PROGRAMS: [&str; 4] = ["Anathema", "anathema-update-helper", "anathema-driver", "anathema-flash"];

/// Size, and sha256 for the small asset files, so that a replaced loader or kext rebuilds what uses it.
fn fingerprint(p: &Path) -> String {
    let Ok(m) = p.metadata() else { return "missing".into() };
    if m.is_dir() {
        let mut names: Vec<PathBuf> = std::fs::read_dir(p).map(|r| r.flatten().map(|e| e.path()).collect()).unwrap_or_default();
        names.sort();
        return names.iter().map(|n| fingerprint(n)).collect();
    }
    if m.len() < 64 << 20 {
        format!("{:x}", Sha256::digest(std::fs::read(p).unwrap_or_default()))
    } else {
        format!("{}:{:?}", m.len(), m.modified().ok())
    }
}

/// The root step's parameters with what the person chose in the installer. A choice left out here is not applied when a
/// build is carried on in the same folder: the finished root step is kept (a merge lost the region that way).
fn with_choices(params: &str, keyboard: &str, region: &str) -> String {
    format!("{params}{keyboard}{region}")
}

/// The language the installed system really starts in, from payload::region's stamp: a language without a country is not
/// set at all, macOS stays English then. The icon store must name the localization that gives, macOS empties it otherwise.
fn system_language(region: &str) -> String {
    let mut parts = region.trim_start_matches(" region ").split(',');
    let mut next = || parts.next().unwrap_or_default();
    let (zone, country, language) = (next(), next(), next());
    anathema_rootapply::region::choice(zone, country, language).locale.map_or_else(|| "en".into(), |(l, c)| anathema_rootapply::region::localization(&l, &c).to_string())
}

/// What the kernel step is made from.
fn kernel_params(assets: &Path, test_vm: bool, pci: Option<&[(u16, u16)]>, classes: &[u32]) -> String {
    format!("{}{} {} {} {}", kc::stamp(), if test_vm { " test-vm" } else { "" }, fingerprint(&assets.join("AnathemaAccel.kext")), fingerprint(&assets.join("AnathemaACPIPlatform.kext")), fingerprint(&assets.join("AnathemaAMFI.kext")) + " " + &fingerprint(&assets.join("AnathemaSandbox.kext")))
        + &crate::kexts::linkable().map(|k| fingerprint(&assets.join(k.folder()))).collect::<String>()
        // a PC with the card of a new driver gets a second collection, and the parts know it
        + &format!(" {:?} ", crate::kexts::untried(assets, pci, classes))
}

/// What the boot partition is made from. It holds a copy of the kernel collection, and the kernel step has its own
/// stamps, so its parameters are here too. The volume uuid is part of the boot arguments: a new apfs volume needs a
/// new esp.
fn esp_params(assets: &Path, kernel_params: &str, vol_uuid: &str) -> String {
    format!("{} {} {} {} {kernel_params}", fingerprint(&assets.join("BOOTX64.EFI")), fingerprint(&assets.join("anfb")), fingerprint(&assets.join("AnathemaFB.kext")), vol_uuid.trim())
}

/// Free space the live system gets in its volume (caches, logs, the account's first files).
pub(crate) const HEADROOM: u64 = 3328 << 20; // 3.25 GiB: the stick keeps >= 1.5 GB free after install-to-disk (v6.4 gate: 2.3 GB used)

/// The APFS container: the writer's own block estimate of data and metadata and HEADROOM. The estimate is rough: it
/// leaves out the checkpoint areas and the space manager, and for a tree of small files with long names the writer
/// used 30 % more (the test below: 8291 blocks, 6402 estimated, some of the difference those fixed areas). HEADROOM
/// is many times that shortfall for a macOS root, whose blocks are nearly all file data. It used to be the host tree's bytes per name + 10 % + 3 GiB, at least 28 GiB, which no 32 GB stick holds with
/// 26C62.
pub(crate) fn container_size(t: &apfs_tree_write::Tree) -> u64 {
    let est = apfs_tree_write::estimate_blocks(t) * 4096;
    (est + HEADROOM).div_ceil(1 << 20) << 20
}

/// The smallest stick the front ends offer (CONTRACT.md: a "32 GB" stick, >= 30.5 GB) and what the stick layout
/// takes besides the container (1 MiB, the 200 MiB ESP, 1 MiB at the end).
pub(crate) const SMALLEST_STICK: u64 = 30_500_000_000;
pub(crate) const STICK_OVERHEAD: u64 = 202 << 20;

fn executable(name: &str) -> String {
    format!("{name}{}", std::env::consts::EXE_SUFFIX)
}

/// The volume's tree from the host tree. Never a time read off the host, with or without --deterministic.
fn host_tree(tree: &Path, manifest: &str) -> Result<(apfs_tree_write::Tree, apfs_tree::LoadStats)> {
    apfs_tree::load_pinned(tree, &apfs_tree::parse_manifest(manifest)?, Some(BUILD_TIME_NS))
}

/// The volume's identifiers and times: derived from the account and build, or the fixed test ones.
fn volume_opts(account_stamp: &str, deterministic: bool, size: u64) -> apfs_tree_write::Opts {
    let id = |what: &str, test: [u8; 16]| if deterministic { test } else { derived_uuid(account_stamp, what) };
    apfs_tree_write::Opts {
        size: Some(size),
        vol_uuid: id("volume", TEST_VOL_UUID),
        nx_uuid: id("container", TEST_NX_UUID),
        volname: "M27".into(),
        case_sensitive: false,
        role: 0,
        // every Mac has one; without it init_featureflags aborts at boot
        preboot: Some(id("preboot", TEST_PREBOOT_UUID)),
        gpt: false,
        time: Some(BUILD_TIME_NS),
    }
}

pub fn run(a: &Args) -> Result<()> {
    if !cfg!(unix) && (a.opt("store") == Some("tree") || a.opt("image-from") == Some("tree")) {
        return fail("platform", "a tree store and an image from a tree need symbolic links and Unix file modes", "leave --store and --image-from at their defaults");
    }
    let assets = assets_dir(a)?;
    let ctx = Ctx {
        cache: PathBuf::from(a.need("cache")?),
        out: PathBuf::from(a.need("out")?),
        assets,
        jobs: match a.opt("jobs") {
            Some(j) => j.parse().context("--jobs")?,
            None => std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4),
        },
        // a Windows host cannot hold Apple's names, symlinks and modes: blobs there
        store: match a.opt("store") {
            Some("tree") => m27::Store::Tree,
            Some("blobs") => m27::Store::Blobs,
            Some("packs") => m27::Store::Packs,
            // what the volume keeps as it is goes onto the target while it is extracted, the rest into packs
            Some("target") => m27::Store::Packs,
            // a few large files: a virus scanner looks at every new file, and 300,000 blobs cost 12-20x there
            None if cfg!(windows) => m27::Store::Packs,
            None => m27::Store::Tree,
            Some(o) => return fail("args", format!("--store is tree, blobs, packs or target, not {o}"), ""),
        },
        image_from_entries: match a.opt("image-from") {
            Some("entries") => true,
            Some("tree") => false,
            // a volume written onto its partition needs no host tree either: the same volume (26C62, checked byte for
            // byte), 11 GB less scratch space and a root step of 27 s instead of 38-102 s
            None => cfg!(windows) || a.opt("target").is_some(),
            Some(o) => return fail("args", format!("--image-from is entries or tree, not {o}"), ""),
        },
        clang: None,
        aot_backend: a.opt("aot-backend").unwrap_or(root::BACKENDS[0]).to_string(),
        aot_glue: String::new(),
        test_vm: a.flag("test-vm"),
        every_program: !a.flag("installed") || a.flag("need-every-program"),
        pci: if a.flag("installed") { crate::check::pci() } else { None },
        classes: if a.flag("installed") { crate::check::pci_classes() } else { Vec::new() },
    };
    let mut ctx = ctx;
    ctx.clang = a.path("clang").or_else(|| Some(ctx.assets.join("clang").join("bin").join(executable("clang"))).filter(|p| p.is_file()));
    if !root::BACKENDS.contains(&ctx.aot_backend.as_str()) {
        return fail("args", format!("--aot-backend is {}", root::BACKENDS.join(" or ")), "");
    }
    // the glue of a Cranelift build (entry stubs, tables, bridges): through clang when the caller brought one, as
    // the release bundles do; by m27aot itself when there is none (an installer image without a compiler)
    ctx.aot_glue = match a.opt("aot-glue") {
        Some(g) if root::GLUES.contains(&g) => g.to_string(),
        Some(_) => return fail("args", format!("--aot-glue is {}", root::GLUES.join(" or ")), ""),
        None if ctx.clang.is_some() => "clang".to_string(),
        None => "cranelift".to_string(),
    };
    if ctx.aot_backend == "c" || ctx.aot_glue == "clang" {
        if ctx.clang.is_none() && a.opt("aot-glue").is_some() {
            return fail("args", "--aot-glue clang needs a compiler", "pass --clang PATH, or leave --aot-glue out");
        }
    }
    // --target: the volume is written onto that partition (or a file standing in for one) instead of apfs.img
    let target = a.path("target");
    // --target-reserve BYTES: the end of the target the build's scratch space occupies (inside the container's free
    // space, never written)
    let reserve: u64 = match a.opt("target-reserve") {
        Some(r) if target.is_some() => r.parse().context("--target-reserve is a number of bytes")?,
        Some(_) => return fail("args", "--target-reserve goes with --target", ""),
        None => 0,
    };
    let size_arg = a.opt("size").map(str::to_string);
    // --store target: file contents go to their place in the volume while they are extracted (media's apfs_place)
    let placing = if a.opt("store") == Some("target") {
        let Some(t) = &target else { return fail("args", "--store target goes with --target", "") };
        if !ctx.image_from_entries || a.flag("no-compress") {
            return fail("args", "--store target writes the volume from the entry lists, compressed", "leave out --image-from tree and --no-compress");
        }
        let t = t.canonicalize().with_context(|| format!("opening {}", t.display()))?;
        let size = match &size_arg {
            Some(s) => s.parse::<u64>().context("--size is a number of bytes")?,
            None => target_size(&t)?,
        };
        Some((t, size))
    } else {
        None
    };
    let target = placing.as_ref().map(|p| p.0.clone()).or(target);
    let aot_mode = a.opt("aot").unwrap_or("all").to_string();
    if let Some(f) = aot_mode.strip_prefix("list:") {
        if !Path::new(f).is_file() {
            return fail("args", "--aot list:FILE names a file of program paths (a test-only subset)", f);
        }
    } else if !["all", "minimal", "none"].contains(&aot_mode.as_str()) {
        return fail("args", "--aot is all, minimal or none", "");
    }
    // asked for before hours of work; a library caller hands it over, the program reads it from stdin so it never shows
    // in the process list
    let mut password = String::new();
    match a.secret() {
        Some(p) => password = p.to_string(),
        None => {
            if !a.flag("password-stdin") {
                return fail("args", "--password-stdin is required: the account gets the password its owner chose", "write the password and a newline to standard input");
            }
            std::io::stdin().read_line(&mut password).context("reading the password")?;
        }
    }
    let password = password.trim_end_matches(['\r', '\n']);
    let user = a.opt("user").unwrap_or("anathema").to_string();
    let account = ctx.out.join("creds");
    // --full-name: what the login window and the system call the person ("Ada Lovelace"); default: the account name
    let account_stamp = match payload::credentials(&account, &user, a.opt("full-name").unwrap_or(""), password, a.flag("test-autologin")) {
        Ok(s) => s,
        Err(e) => return fail("args", format!("{e:#}"), ""),
    };
    let keyboard_stamp = payload::keyboard(&account, a.opt("keyboard"))?;
    let region_stamp = payload::region(&account, a.opt("timezone"), a.opt("region"), a.opt("language"))?;
    let grow_stamp = payload::grow(&account, a.opt("grow-to"))?;
    let source = match a.opt("source") {
        Some(s) => s.to_string(),
        // a whole package when there is one (fetch --full, or an older fetch), else the block store
        None if ctx.cache.join(fetch::PKG_NAME).exists() || !anathema_media::blockstore::Store::is_store(&ctx.cache.join(fetch::STORE_NAME)) => ctx.cache.join(fetch::PKG_NAME).display().to_string(),
        None => ctx.cache.join(fetch::STORE_NAME).display().to_string(),
    };
    // the store this cache had, removed after it was extracted (see release_store): enough to match the finished
    // extract step, not to extract again
    let consumed = a.opt("source").is_none() && !Path::new(&source).exists() && consumed_identity(&ctx.cache).is_some();
    let source = if consumed { ctx.cache.join(fetch::STORE_NAME).display().to_string() } else { source };
    if !source.starts_with("http") && !Path::new(&source).exists() && !consumed {
        return fail("fetch", format!("{source} is not there"), "run `anathema-core fetch --accept-license` first");
    }
    // everything the later steps need from the installer itself, checked before hours of work
    let need = |p: PathBuf, hint: &str| -> Result<PathBuf> {
        if !p.exists() {
            return fail("assets", format!("{} is missing", p.display()), hint);
        }
        Ok(p)
    };
    need(ctx.assets.join("BOOTX64.EFI"), "the anathema-xboot loader; pass --assets")?;
    need(ctx.assets.join("AnathemaAccel.kext/Contents/Info.plist"), "the prebuilt AnathemaAccel.kext")?;
    need(ctx.assets.join("AnathemaACPIPlatform.kext/Contents/Info.plist"), "the prebuilt AnathemaACPIPlatform.kext (the platform driver)")?;
    need(ctx.assets.join("AnathemaAMFI.kext/Contents/Info.plist"), "the prebuilt AnathemaAMFI.kext (without it third-party apps do not start)")?;
    need(ctx.assets.join("AnathemaSandbox.kext/Contents/Info.plist"), "the prebuilt AnathemaSandbox.kext (the Sandbox policy Quarantine.kext links against)")?;
    // --installed: the volume goes straight onto the target disk (the online installer), so it gets no on-stick disk
    // installer: no app, no installer-mode marker, no agent, DiskArbitrationAgent left on
    let installed = a.flag("installed");
    let installer = ctx.assets.join(INSTALLER_APP);
    if !installed {
        need(installer.join("Contents/MacOS/M27Installer"), "the on-stick disk installer, built on macOS (tools/m27/r273/usb/app/build.sh)")?;
    }
    let app = (!installed).then_some(installer.as_path());
    let companion = ctx.assets.join(COMPANION_APP);
    let companion_hint = "the companion app with its update helper, built on macOS (apps/companion/make-app.sh)";
    need(companion.join("Contents/Info.plist"), companion_hint)?;
    for name in COMPANION_PROGRAMS {
        need(companion.join("Contents/MacOS").join(name), companion_hint)?;
    }
    if aot_mode != "none" {
        need(ctx.assets.join(executable("m27aot")), "the m27aot recompiler")?;
        need(ctx.assets.join("rt/aot_rt.c.o"), "m27aot's runtime objects (tools/m27/rt-manifest.sh)")?;
        crate::rt::verify(&ctx.assets.join("rt"), &ctx.assets.join(executable("m27aot")), a.flag("allow-dev-rt"))?;
        root::check_backend(&ctx.assets.join(executable("m27aot")), &ctx.aot_backend)?;
        // front ends show this and tests check it: a build must never fall back to the slow backend unnoticed
        ev::emit(json!({"event": "translator", "backend": ctx.aot_backend, "glue": if ctx.aot_backend == "cranelift" { ctx.aot_glue.as_str() } else { "clang" }, "clang": ctx.clang.as_ref().map(|c| c.display().to_string()).unwrap_or_default()}));
        match &ctx.clang {
            Some(c) => match crate::rt::check_clang(c) {
                Ok(v) => ev::log(format!("compiler: {} (clang {v})", c.display())),
                Err(e) => return fail("assets", format!("{e:#}"), "the installer's clang (assets/clang) is damaged; reinstall"),
            },
            // the installer never asks the user to install a compiler: Windows builds use the bundled one
            None if cfg!(windows) => return fail("assets", "the bundled clang is missing (assets/clang/bin/clang.exe)", "reinstall the installer"),
            None => {}
        }
    }
    std::fs::create_dir_all(ctx.out.join(".done"))?;
    ev::log_to(&ctx.out.join("build.log"));
    ev::media_progress();
    if let Some((t, size)) = &placing {
        // said now, before anything is unpacked, not after half an hour. A build that was started before has used some of
        // the room already and is not judged.
        let begun = ctx.out.join("inputs").exists();
        if let Some(text) = placed_room(size.saturating_sub(reserve), fetch::free_space(&ctx.out).filter(|_| !begun)) {
            return fail("space", format!("{text} ({}, {})", t.display(), ctx.out.display()), "nothing was written; choose a larger partition or build folder");
        }
    } else if let Some(free) = fetch::free_space(&ctx.out) {
        if free < 40 << 30 && !ctx.out.join(".done/apfs").exists() {
            ev::warn(format!("only {} GB free in {}: a full build needs about 90 GB", free >> 30, ctx.out.display()));
        }
    }
    let mut steps = Steps { done: ctx.out.join(".done"), key: env!("CARGO_PKG_VERSION").into() };
    // the kernel collection holds the trust cache, which is made from the finished volume, so it is linked after the
    // volume, and its parts, which the volume holds, are made before it; the Kernel Debug Kit it is made from (the long part) is fetched beside the extraction and translation
    let kdk_job = {
        let ctx = ctx.clone();
        std::thread::spawn(move || kc::fetch_kdk(&ctx))
    };

    let inputs = ctx.out.join("inputs");
    let source_id = if source.starts_with("http") {
        source.clone()
    } else if consumed {
        consumed_identity(&ctx.cache).unwrap_or_default()
    } else if anathema_media::blockstore::Store::is_store(Path::new(&source)) {
        // the store's identity, not its files: they grow as blocks arrive
        anathema_media::blockstore::Store::identity(Path::new(&source))?
    } else {
        fingerprint(Path::new(&source))
    };
    // the parts are in the stamp, so an earlier extraction that lacks one is made again
    let parts = root::INPUT_PARTS.join(" ");
    let extract_params = match ctx.store {
        m27::Store::Tree => format!("{source_id} {parts}"),
        m27::Store::Blobs => format!("{source_id} {parts} blobs"),
        m27::Store::Packs => format!("{source_id} {parts} packs"),
    };
    let extract_params = match &placing {
        Some((t, size)) => format!("{extract_params} onto {} {size} reserving {reserve}", t.display()),
        None => extract_params,
    };
    let placed_file = inputs.join("placed.json");
    if placing.is_some() && ctx.out.join(".done/extract").exists() {
        // the stamp is in OUT, the contents are on the target: something else may have been written there since
        let intact = anathema_media::apfs_place::Placed::load(&placed_file).and_then(|p| p.intact(32)).unwrap_or(false);
        if !intact {
            ev::log("the target no longer holds the files extracted onto it: extracting them again");
            std::fs::remove_file(ctx.out.join(".done/extract"))?;
        }
    }
    // the store is only read by this step: once it has gone through (every needed block read and checked) the
    // 10 GB of blocks go, unless --keep-store; a failed extraction keeps them for the next try
    let store_dir = (a.opt("source").is_none() && source == ctx.cache.join(fetch::STORE_NAME).display().to_string()).then(|| ctx.cache.join(fetch::STORE_NAME));
    let keep_store = a.flag("keep-store") || store_dir.is_none();
    let aot_dir = ctx.out.join("aot");
    // translating while extracting: when both steps have to run, the programs go to m27aot as they come out of the
    // installer (half the jobs, the extraction has the rest), the cryptexes first so it is known which they replace.
    // The aot step then builds what is left; its outputs are the same either way.
    // Opt-in (--aot-during-extract): on a CPU-bound machine (an NVMe disk, 8 jobs) it slowed the extraction from 233 to
    // 417 s and the two steps took 759 s instead of ~550 s; it is for machines whose extraction waits on the disk
    // (a SATA SSD or a virtual disk unpacked in 648-901 s), where the translators would otherwise sit idle.
    let early_ok = a.flag("aot-during-extract") && aot_mode != "none" && ctx.store == m27::Store::Tree && a.opt("aot-from").is_none() && !ctx.out.join(".done/aot").exists();
    extract_and_release(&ctx.cache, keep_store, || steps.run("extract", "Extracting macOS from Apple's installer", &extract_params, || {
        if consumed {
            return fail("fetch", "the download store was removed after an earlier extraction, and the inputs have to be extracted again", "run `anathema-core fetch --accept-license` again (build --keep-store keeps the store)");
        }
        // m27-extract wants new folders; a half extracted part is started over
        for part in ["system", "cryptex-os", "cryptex-app", "cryptex-rosetta"] {
            let _ = std::fs::remove_dir_all(inputs.join(part));
        }
        // of cryptex-os (the arm64 system cryptex) only the few programs that are nowhere else are taken
        let opts = m27::ExtractOpts {
            parts: root::INPUT_PARTS.map(str::to_string).to_vec(),
            part_as: None,
            // m27-extract keeps the cryptex images here and reuses them, so each build has its own folder
            work: Some(ctx.cache.join("work").join(fetch::BUILD)),
            keep_going: false,
            systemos: None,
            plan: false,
            filter: Vec::new(),
            skip: root::ROSETTA_UNUSED.iter().map(|p| ("cryptex-rosetta".to_string(), p.to_string())).collect(),
            only: root::CRYPTEX_OS_PROGRAMS.iter().map(|p| ("cryptex-os".to_string(), p.to_string())).collect(),
            store: ctx.store,
            full_images: false,
            cryptexes_first: early_ok,
            on_file: None,
            place: match &placing {
                Some((t, size)) => {
                    let start = apfs_tree_write::place_start(*size)?;
                    let place = anathema_media::apfs_place::Place::new(t, start, size.saturating_sub(reserve + PLACE_ROOM), Box::new(root::stays_as_is))?;
                    Some(std::sync::Arc::new(place))
                }
                None => None,
            },
        };
        let place = opts.place.clone();
        let mut opts = opts;
        let early = if early_ok {
            let (e, hook) = root::Early::start(&ctx, &aot_mode, &aot_dir, &inputs, root::aot_workers(ctx.jobs, 2, usize::MAX, root::mem_available()))?;
            opts.on_file = Some(hook);
            Some(e)
        } else {
            None
        };
        let r = m27::extract(&source, &inputs, &opts).and_then(|()| match &place {
            Some(p) => p.finish(&placed_file),
            None => Ok(()),
        });
        // the hook holds the translators' queue open: it goes first
        drop(opts);
        if let Some(e) = early {
            let t = std::time::Instant::now();
            // what has not started yet goes to the aot step, which uses all the jobs
            let n = e.finish(true);
            ev::log(format!("{n} programs recompiled while extracting ({:.0} s after the extraction for those still running)", t.elapsed().as_secs_f64()));
        }
        r
    }))?;

    let aot_from = a.opt("aot-from").map(PathBuf::from);
    // AOT_REV: bumped when importcheck's output changes for the same inputs (2: re-signing keeps the identifier and
    // the entitlements; before, every weakened build lost them) or the programs it takes change for the same lists
    // (3: every program inside an app; 4: that and 0.1.3's final state in one; 5: a name the named library lacks is
    // bound to the one other linked library that has it; 6: every program of an app, extension or XPC service)
    const AOT_REV: u32 = 6;
    let aot_params = format!("r{AOT_REV} {aot_mode} {} {} {} {} {} {:?}", ctx.aot_backend, ctx.aot_glue, fingerprint(&ctx.assets.join(executable("m27aot"))), fingerprint(&ctx.assets.join("rt")), fingerprint(&companion), aot_from);
    let fma = if root::x86_fma() { " x86-fma" } else { "" };
    let aot_params = format!("{aot_params}{fma}");
    steps.run("aot", "Recompiling Apple's arm64 programs for this PC", &aot_params, || root::aot(&ctx, &aot_mode, aot_from.as_deref(), &aot_dir))?;

    let tree = ctx.out.join("tree");
    let manifest = ctx.out.join("manifest.jsonl");
    let pay = ctx.out.join("payload");
    // nothing from the clock or the random generator goes into the image, so the same inputs, account and OUT
    // directory give the same bytes; --deterministic (tests) also takes the account out of the identifiers
    let deterministic = a.flag("deterministic");
    let fixed = anathema_rootapply::Fixed {
        uuid: Some(if deterministic { TEST_USER_UUID.into() } else { apfs_tree_write::fmt_uuid(&derived_uuid(&account_stamp, "user")).to_uppercase() }),
        now: Some(BUILD_TIME_NS as f64 / 1e9),
    };
    let from_entries = ctx.image_from_entries;
    // opt-in: the installer's BSD flags and xattrs on the volume (only the entry-list path can carry them)
    let carry = a.flag("carry-meta");
    if carry && !from_entries {
        return fail("args", "--carry-meta needs --image-from entries", "");
    }
    // ROOT_REV 2: System/x86Support is left out of the volume; 3: no clock or random values; 4: the disk installer; 5: the companion app; 6: the Bluetooth stub; 7 and
    // 8: app extensions, a light screen saver, the still picture for every account (numbered apart on two branches); 9: both
    // branches in one, with the keyboard layout; 10: WindowServer draws with the graphics card wherever a driver of ours offers it;
    // 11: that and 0.1.3 (the driver manager and the parts of the collection) in one; 12: that and aot/left.tsv, which names what is left out;
    // 13: that and 0.1.3's final state (the icon service draws with our library, the installer draws the apps' icons);
    // 14: DriverKit's half of the shared cache calls dyld one slot further; 15: the silent output, the first account's Public Folder share;
    // 16: anathema-bootfix turns FileVault's switch off, the root programs lie in /Library/Anathema; 17: the empty
    // battery's shutdown job; 18: our background jobs in System/Library/LaunchDaemons, which Login Items does not list;
    // 19: the default wallpaper's name and preview; 20: AirPlay's two helpers are on; 21: the login window's picture is
    // the JPEG; 22: airportd starts anew when a Wi-Fi card comes back, Installer Progress stays as a service and the start script ends a transfer;
    // 23: Sleep greyed out where the display cannot come back from it, audiomxd held back at an empty login window;
    // 24: without Metal, windows are minimised with the Scale effect into the application's icon;
    // 25: WebKit draws into bitmaps also where only the processor's Metal layer for programs is there;
    // 26: a laptop's brightness is kept over a restart; 27: the wallpaper thumbnails, FSKit's extensions leave at SIGTERM (cache patch);
    // 28: Apple's Bluetooth service starts through our launcher when an adapter is there
    const ROOT_REV: u32 = 28;
    let installer_stamp = if installed {
        "installed".to_string()
    } else {
        format!("{} {:x}", fingerprint(&installer), Sha256::digest(anathema_rootapply::INSTALLER_SCRIPTS.concat()))
    };
    let companion_build = crate::rt::commit(&ctx.assets.join("rt"));
    let companion_stamp = format!("{} {companion_build}", fingerprint(&companion));
    let root_params = format!("r{ROOT_REV} {account_stamp} {} {deterministic} {installer_stamp} {companion_stamp}{}{}", if from_entries { "entries dcache" } else { "tree" }, if carry { " carry" } else { "" }, if ctx.test_vm { " test-vm" } else { "" });
    // a volume that a lenient run finished is none for a strict one
    let root_params = root_params + if ctx.every_program { " every-program" } else { "" };
    let root_params = with_choices(&root_params, &keyboard_stamp, &region_stamp) + &grow_stamp;
    // the Metal layer goes into every system whose assets have it (the installers' do); without it apps get no Metal
    let metal = payload::has_metal_layer(&ctx.assets);
    if !metal {
        ev::log(&format!("no Metal layer in the assets (assets/{} and assets/{}): the system gets no Metal", payload::GPU_VULKAN, payload::GPU_METAL));
    }
    let root_params = if metal { format!("{root_params} metal {} {}", fingerprint(&ctx.assets.join(payload::GPU_VULKAN)), fingerprint(&ctx.assets.join(payload::GPU_METAL))) } else { root_params };
    // the volume takes the parts of the kernel collection along, so they are made before it. The Debug Kit is long here
    let parts_params = kernel_params(&ctx.assets, ctx.test_vm, ctx.pci.as_deref(), &ctx.classes);
    let root_params = format!("{root_params} {parts_params}");
    if metal {
        if let Err(e) = crate::metal::fits(&ctx.assets) {
            return fail("assets", format!("the Metal layer in the assets: {e:#}"), "the installer is damaged or put together from two builds; without the layer's two files the system is built without Metal");
        }
    }
    let root_params = if metal && payload::has_nvk(&ctx.assets) { format!("{root_params} nvk {}", fingerprint(&ctx.assets.join(payload::GPU_NVK))) } else { root_params };
    let root_params = if metal && payload::has_hasvk(&ctx.assets) { format!("{root_params} hasvk {}", fingerprint(&ctx.assets.join(payload::GPU_HASVK))) } else { root_params };
    let root_params = if metal && payload::has_radv(&ctx.assets) { format!("{root_params} radv {}", fingerprint(&ctx.assets.join(payload::GPU_RADV))) } else { root_params };
    let root_params = format!("{root_params}{}", crate::firmware::stamp(&ctx.cache));
    if ctx.test_vm && !ctx.assets.join("nocry-adbd").is_file() {
        return fail("assets", "--test-vm needs assets/nocry-adbd (tools/m27/adbd)", "");
    }
    let parts = ctx.out.join("kernel-parts");
    kdk_job.join().map_err(|_| anyhow::anyhow!("fetching the Kernel Debug Kit panicked"))??;
    steps.run("kernel-parts", "Preparing the drivers", &parts_params, || kc::parts(&ctx, &parts))?;
    steps.run("root", "Assembling and patching the system", &root_params, || {
        let _ = std::fs::remove_dir_all(&tree);
        let _ = std::fs::remove_file(&manifest);
        if from_entries {
            // the root is put together in memory when the volume is written; only the payload goes to disk
            payload::make(&inputs, &aot_dir, &pay, &account, app, &companion, &companion_build, true)?;
            payload::collection_parts(&pay, &parts)?;
            if ctx.test_vm {
                payload::test_vm(&pay, &ctx.assets.join("nocry-adbd"))?;
            }
            if metal {
                payload::metal_layer(&pay, &ctx.assets)?;
            }
            crate::firmware::payload(&pay, &ctx.cache)?;
            return Ok(());
        }
        let base = ctx.out.join("base.jsonl");
        root::assemble(&inputs, &aot_dir, &tree, &base, ctx.every_program)?;
        payload::make(&inputs, &aot_dir, &pay, &account, app, &companion, &companion_build, false)?;
        payload::collection_parts(&pay, &parts)?;
        if ctx.test_vm {
            payload::test_vm(&pay, &ctx.assets.join("nocry-adbd"))?;
        }
        if metal {
            payload::metal_layer(&pay, &ctx.assets)?;
        }
        crate::firmware::payload(&pay, &ctx.cache)?;
        let applied = ctx.out.join("apply.jsonl");
        let mut t = anathema_rootapply::Tree::new(&tree, anathema_rootapply::tree::load_manifest(&base)?);
        t.open_up()?;
        let t = anathema_rootapply::apply(t, &pay, None, true, &fixed)?;
        t.write_manifest(&applied)?;
        let mut all = std::fs::read(&base)?;
        all.extend(std::fs::read(&applied)?);
        std::fs::write(&manifest, all)?;
        Ok(())
    })?;

    let apfs = ctx.out.join("apfs.img");
    let uuid_file = ctx.out.join("volume-uuid");
    // files decmpfs-compressed (LZVN) as macOS 27.3 compresses them (anathema_media::compress), only the kinds
    // compress::compressible allows (text the system never maps); --no-compress writes them all plain
    let compress = !a.flag("no-compress");
    // "auto5": sized from the writer's block estimate + HEADROOM (3.25 GiB since auto5); no clock or random values
    let apfs_params = format!("trust-cache1 icons2 {}{}{}", size_arg.as_deref().unwrap_or("auto5"), match (compress, target.is_some()) { (true, true) => " compress-lzvn8 allowlist2 fused", (true, false) => " compress-lzvn8 allowlist2", _ => "" }, target.as_ref().map(|t| format!(" onto {} reserving {reserve}", t.display())).unwrap_or_default());
    steps.run("apfs", "Writing the macOS volume", &apfs_params, || {
        // a stale value must never describe a new image
        let _ = std::fs::remove_file(ctx.out.join("apfs.used"));
        let mut t = if from_entries {
            let (t, _) = direct::build(&inputs, &aot_dir, &pay, &fixed, BUILD_TIME_NS, carry, ctx.every_program)?;
            ev::log(format!("{} inodes, straight from the entry lists", t.inodes.len()));
            t
        } else {
            let (t, stats) = host_tree(&tree, &std::fs::read_to_string(&manifest)?)?;
            ev::log(format!("{} inodes ({} with ownership from the installer)", t.inodes.len(), stats.from_manifest));
            t
        };
        // the first login shows the Dock without waiting for hundreds of icon drawings; without them it is only slower
        let language = system_language(&region_stamp);
        let account = anathema_media::icons::Account { uuid: fixed.uuid.as_deref().unwrap_or_default(), uid: 501, gid: 20 };
        let free = root::mem_available();
        let drawn = match anathema_media::icons::at_once(free) {
            0 => "too little to draw icons".to_string(),
            n => format!("drawing {n} at once"),
        };
        ev::log(format!("icons: built {}; {} MB of memory free, {drawn}", anathema_media::icons::PACKED, free.map_or("unknown".into(), |b| (b >> 20).to_string())));
        let t0 = std::time::Instant::now();
        match anathema_media::icons::add(&mut t, &account, fetch::BUILD, &language, BUILD_TIME_NS, free) {
            // the release checks look for these lines
            Ok(r) => {
                let seconds = t0.elapsed().as_secs_f32();
                for (what, m) in [("icon preparation", &r.containers), ("app icons", &r.apps)] {
                    let of = if what == "app icons" { "apps" } else { "programs" };
                    ev::log(format!("{what}: {} {of}, {} entries, {} pictures, {} MB in {seconds:.1} s; {} left to macOS: {}", m.icons, m.entries, m.pictures, m.bytes >> 20, m.left.len(), m.left.join("; ")));
                }
            }
            Err(e) => ev::log(format!("icon preparation FAILED, macOS draws all icons itself: {e:#}")),
        }
        // before the files are compressed. Without a list nothing on the volume is a platform program, so Apple's own
        // daemons would lose the keys AnathemaAMFI keeps for platform code: no list, no install
        trust_cache(&ctx, &inputs, &aot_dir, &t, &volume_opts(&account_stamp, deterministic, 0).vol_uuid)
            .context("the trust cache (the list of the system's programs) could not be made")?;
        let spill = ctx.out.join("compress.spill");
        // onto a partition the container's size is known up front, so the files are compressed while the volume is
        // written (no spill file); an image is sized from the compressed files, so it is compressed first
        let fused = compress && target.is_some();
        if compress && !fused {
            let t0 = std::time::Instant::now();
            let st = anathema_media::compress::compress(&mut t, &spill, ctx.jobs)?;
            ev::log(format!(
                "compressed {} files (LZVN, type 8; {} left as they were, {} files ({:.2} GB) left plain as not on the allowlist): {:.2} GB of blocks -> {:.2} GB, {:.0} s",
                st.files,
                st.kept,
                st.plain,
                (st.plain_blocks * 4096) as f64 / 1e9,
                (st.blocks_before * 4096) as f64 / 1e9,
                (st.blocks_after * 4096) as f64 / 1e9,
                t0.elapsed().as_secs_f64()
            ));
        }
        let size = match &size_arg {
            Some(s) => s.parse::<u64>().context("--size is a number of bytes")?,
            None if target.is_some() => target_size(target.as_deref().unwrap())?,
            None => container_size(&t),
        };
        let opts = volume_opts(&account_stamp, deterministic, size);
        let vol_uuid = opts.vol_uuid;
        let r = match &target {
            // straight onto the partition: no image in the scratch space, no copy and read-back of it afterwards
            Some(dev) => {
                let _ = std::fs::remove_file(&apfs);
                let t0 = std::time::Instant::now();
                let (r, ip) = if fused {
                    let (r, ip, st) = match &placing {
                        Some(_) => apfs_tree_write::write_in_place_placed(&t, dev, &opts, reserve, ctx.jobs, &anathema_media::apfs_place::Placed::load(&placed_file)?)?,
                        None => apfs_tree_write::write_in_place_compressing(&t, dev, &opts, reserve, ctx.jobs)?,
                    };
                    if placing.is_some() {
                        ev::log(format!("{:.2} GB of the volume's files stayed where they were extracted; {:.2} GB extracted there is not part of it (free space)", ip.placed_bytes as f64 / 1e9, ip.placed_free as f64 / 1e9));
                    }
                    ev::log(format!(
                        "compressed {} files while writing (LZVN, type 8; {} left as they were): {:.2} GB of blocks -> {:.2} GB, {:.0} s with the write",
                        st.files,
                        st.kept,
                        (st.blocks_before * 4096) as f64 / 1e9,
                        (st.blocks_after * 4096) as f64 / 1e9,
                        t0.elapsed().as_secs_f64()
                    ));
                    (r, ip)
                } else {
                    apfs_tree_write::write_in_place(&t, dev, &opts, reserve)?
                };
                ev::log(format!(
                    "wrote the volume onto {}: {:.2} GB used ({:.3} GB of it zeros where an image has holes); read back and checked {} pieces, {:.2} GB",
                    dev.display(),
                    ip.used_bytes as f64 / 1e9,
                    ip.zeroed as f64 / 1e9,
                    ip.samples,
                    ip.sampled_bytes as f64 / 1e9
                ));
                r
            }
            None => {
                let part = apfs.with_extension("img.part");
                let r = apfs_tree_write::write(&t, &part, &opts)?;
                // a stick's limit: an installed volume goes onto its own disk
                if !installed && size + STICK_OVERHEAD > SMALLEST_STICK {
                    ev::warn(format!("the stick needs {:.2} GB: more than the {:.1} GB of the smallest 32 GB stick", (size + STICK_OVERHEAD) as f64 / 1e9, SMALLEST_STICK as f64 / 1e9));
                }
                std::fs::rename(&part, &apfs)?;
                r
            }
        };
        // the writer allocates linearly: everything from here to the end of the container is free space
        let used = ctx.out.join("apfs.used");
        let used_part = ctx.out.join("apfs.used.part");
        std::fs::write(&used_part, format!("{}\n", r.used_blocks * 4096 + r.part_offset))?;
        std::fs::rename(&used_part, &used)?;
        // the volume holds the compressed resource forks now
        let _ = std::fs::remove_file(&spill);
        std::fs::write(&uuid_file, apfs_tree_write::fmt_uuid(&vol_uuid).to_uppercase())?;
        ev::log(format!(
            "{} files, {:.1} GB, container {:.2} GB of which {:.2} GB used ({:.2} GB free; estimate {:.2} GB)",
            r.files,
            r.data_bytes as f64 / 1e9,
            size as f64 / 1e9,
            (r.used_blocks * 4096) as f64 / 1e9,
            size.saturating_sub(r.used_blocks * 4096) as f64 / 1e9,
            (apfs_tree_write::estimate_blocks(&t) * 4096) as f64 / 1e9
        ));
        Ok(())
    })?;

    // the kernel step (the kernel collection, from the parts the volume took along and with its trust cache)
    let kernel = ctx.out.join("kernel");
    let kc_params = kernel_step(&ctx, &mut steps, &parts, &kernel)?;

    let esp = ctx.out.join("esp");
    let vol_uuid_now = std::fs::read_to_string(&uuid_file).unwrap_or_default();
    let esp_params = format!("{}{fma}", esp_params(&ctx.assets, &kc_params, &vol_uuid_now));
    steps.run("esp", "Laying out the boot partition", &esp_params, || {
        let _ = std::fs::remove_dir_all(&esp);
        let uuid = std::fs::read_to_string(&uuid_file)?;
        kc::esp(&ctx, &kernel, &esp, uuid.trim())
    })?;
    ev::emit(json!({"event": "built", "out": ctx.out.display().to_string(), "user": user}));
    Ok(())
}

/// What extraction leaves free on the target for what comes after it: the translated programs (3.3 GB), the
/// compressed files (0.6 GB), other new files and the volume's metadata. Files that do not fit go to the scratch space.
const PLACE_ROOM: u64 = 4608 << 20;

/// The room of the target `--store target` needs: the finished 26C62 volume is 24.7 GiB, and 3.7 GiB of what
/// is unpacked there (files that end up compressed or replaced) become free space in front of its end.
const PLACED_VOLUME: u64 = 29 << 30;
/// The room the build folder needs when the build starts. Measured with 26C62: 7.0 GiB at its fullest, in the root step;
/// while unpacking it is 5.0 GiB beside the download (9.1 GiB), which is gone after that.
const PLACED_SCRATCH: u64 = 15 << 29;

/// What is too small for a `--store target` build, if anything is: the target without its reserved end, or the build folder.
fn placed_room(target: u64, scratch: Option<u64>) -> Option<String> {
    let gib = |n: u64| n as f64 / (1u64 << 30) as f64;
    if target < PLACED_VOLUME {
        return Some(format!("the target has {:.1} GiB for the macOS volume, and {:.1} are needed", gib(target), gib(PLACED_VOLUME)));
    }
    scratch.filter(|&s| s < PLACED_SCRATCH).map(|s| format!("the build folder has {:.1} GiB free, and {:.1} are needed", gib(s), gib(PLACED_SCRATCH)))
}

/// The kernel step: the kernel and the kernel collection, which carries the volume's trust list. Without a usable list
/// it fails, and so does the build. Returns the step's parameters (the boot partition's step builds on them).
fn kernel_step(ctx: &Ctx, steps: &mut Steps, parts: &Path, kernel: &Path) -> Result<String> {
    let kc_params = kernel_params(&ctx.assets, ctx.test_vm, ctx.pci.as_deref(), &ctx.classes) + &fingerprint(&ctx.out.join(TRUST_CACHE));
    steps.run("kernel", "Preparing the kernel", &kc_params, || kc::build(ctx, parts, kernel))?;
    Ok(kc_params)
}

/// The list of the programs on the volume, for AnathemaAMFI (kc::build puts it there).
pub(crate) const TRUST_CACHE: &str = "trustcache.bin";

/// Lists the programs of the finished system that are Apple's or our builds of Apple's, by the rules of the r273
/// pipeline's step 81. RELAXES A SECURITY CHECK: they pass `anchor apple` and are platform programs to the kernel.
fn trust_cache(ctx: &Ctx, inputs: &Path, aot_dir: &Path, t: &apfs_tree_write::Tree, volume: &[u8; 16]) -> Result<()> {
    use anathema_media::trustcache as tc;
    let bin = ctx.out.join(TRUST_CACHE);
    // a list always belongs to the volume that is written now
    let _ = std::fs::remove_file(&bin);
    let ours = format!("Applications/{COMPANION_APP}/");
    let aot = tc::read_aot_except(&aot_dir.join("list.tsv"), |rel| rel.starts_with(&ours))?;
    let (entries, rows) = tc::build(&tc::ImageTree::new(t)?, &aot, Some(&root::AppleFiles::load(inputs)?), ctx.jobs.min(4))?;
    let list = tc::encode(volume, &entries)?;
    std::fs::write(ctx.out.join("trustcache.tsv"), tc::report(&rows))?;
    std::fs::write(&bin, &list)?;
    let count = |c: tc::Class| rows.iter().filter(|r| r.class == c).count();
    ev::log(format!(
        "trust cache: {} entries for volume {} ({} recompiled programs, {} of Apple's unchanged, {} of Apple's patched by this build)",
        tc::decode(&list)?.1.len(),
        tc::uuid_text(volume),
        count(tc::Class::M27aot),
        count(tc::Class::Apple),
        count(tc::Class::ApplePatched)
    ));
    Ok(())
}

/// Where [`release_store`] leaves the identity of the store it removed.
fn consumed_marker(cache: &Path) -> PathBuf {
    cache.join(format!("{}.consumed", fetch::STORE_NAME))
}

/// The identity of the store this cache had before [`release_store`] removed it.
pub(crate) fn consumed_identity(cache: &Path) -> Option<String> {
    std::fs::read_to_string(consumed_marker(cache)).ok().filter(|s| !s.is_empty())
}

/// Removes the download store in `cache` (its blocks are all in the inputs now), keeping its identity so the
/// extract step's stamp still matches. Returns whether there was one.
pub(crate) fn release_store(cache: &Path) -> Result<bool> {
    let dir = cache.join(fetch::STORE_NAME);
    if !anathema_media::blockstore::Store::is_store(&dir) {
        return Ok(false);
    }
    let id = anathema_media::blockstore::Store::identity(&dir)?;
    std::fs::write(consumed_marker(cache), id)?;
    std::fs::remove_dir_all(&dir).with_context(|| format!("removing {}", dir.display()))?;
    Ok(true)
}

/// Runs the extraction, then (only when it went through and `keep` is off) releases the store.
fn extract_and_release(cache: &Path, keep: bool, extract: impl FnOnce() -> Result<()>) -> Result<()> {
    extract()?;
    if !keep && release_store(cache)? {
        ev::log("removed the download store: the inputs hold everything the build needs from it (--keep-store keeps it)");
    }
    Ok(())
}

/// Bytes of a partition or file (seeking to its end: a block device's metadata says 0).
fn target_size(p: &Path) -> Result<u64> {
    use std::io::Seek;
    Ok(std::fs::File::open(p).with_context(|| format!("opening {}", p.display()))?.seek(std::io::SeekFrom::End(0))?)
}

pub(crate) fn dir_bytes(p: &Path) -> Result<u64> {
    let mut n = 0;
    for e in std::fs::read_dir(p)? {
        let e = e?;
        let m = e.metadata()?;
        if m.is_dir() {
            n += dir_bytes(&e.path())?;
        } else {
            n += m.len().div_ceil(4096) * 4096;
        }
    }
    Ok(n)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn too_little_room_is_said_before_the_work() {
        assert_eq!(placed_room(PLACED_VOLUME, Some(PLACED_SCRATCH)), None);
        assert_eq!(placed_room(PLACED_VOLUME, None), None, "a build that was begun is not judged");
        assert!(placed_room(PLACED_VOLUME - 1, None).unwrap().contains("the target has"));
        assert!(placed_room(PLACED_VOLUME, Some(PLACED_SCRATCH - 1)).unwrap().contains("the build folder has"));
    }

    /// No usable trust list, no kernel collection and no build: the kernel step fails before the KDK is touched, and
    /// its stamp is not written (a rerun tries again)
    #[test]
    fn the_kernel_step_fails_without_a_usable_trust_list() {
        use anathema_media::trustcache as tc;
        let d = std::env::temp_dir().join(format!("anathema-kstep-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("out/.done")).unwrap();
        // a cache that cannot hold a KDK: should the list check ever come after the KDK, this fails without a download
        std::fs::write(d.join("cache"), b"not a folder").unwrap();
        let ctx = Ctx {
            cache: d.join("cache/x"),
            out: d.join("out"),
            assets: d.join("assets"),
            jobs: 1,
            store: m27::Store::Tree,
            image_from_entries: false,
            clang: None,
            aot_backend: String::new(),
            aot_glue: String::new(),
            test_vm: false,
            every_program: true,
            pci: None,
            classes: Vec::new(),
        };
        let entry = |flags| tc::Entry { cdhash: [1; 20], hash_type: tc::HASH_SHA256, flags };
        let mut damaged = tc::encode(&[7; 16], &[entry(tc::FLAG_M27AOT)]).unwrap();
        let last = damaged.len() - 1;
        damaged[last] ^= 1;
        for (what, list) in [
            ("no list", None),
            ("a damaged list", Some(damaged)),
            ("a list that marks nothing", Some(tc::encode(&[7; 16], &[entry(tc::FLAG_APPLE | tc::FLAG_NO_PLATFORM)]).unwrap())),
        ] {
            let _ = std::fs::remove_file(ctx.out.join(TRUST_CACHE));
            if let Some(l) = list {
                std::fs::write(ctx.out.join(TRUST_CACHE), l).unwrap();
            }
            let mut steps = Steps { done: ctx.out.join(".done"), key: "k".into() };
            let e = kernel_step(&ctx, &mut steps, &ctx.out.join("kernel-parts"), &ctx.out.join("kernel")).expect_err(what);
            assert!(format!("{e:#}").contains("without the trust cache"), "{what}: {e:#}");
            assert!(!ctx.out.join(".done/kernel").exists() && !ctx.out.join("kernel").exists(), "{what}");
        }
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// Many small files with long names: the metadata-heavy case. The writer must fit in the size it is given.
    #[test]
    fn the_estimated_container_holds_the_tree() {
        let d = std::env::temp_dir().join(format!("anathema-size-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("tree")).unwrap();
        for i in 0..5000 {
            std::fs::write(d.join(format!("tree/{i:0>200}")), b"x").unwrap();
        }
        let (t, _) = apfs_tree::load(&d.join("tree"), &Default::default()).unwrap();
        let size = container_size(&t);
        let opts = apfs_tree_write::Opts {
            size: Some(size),
            vol_uuid: [1; 16],
            nx_uuid: [2; 16],
            volname: "M27".into(),
            case_sensitive: false,
            role: 0,
            preboot: Some([3; 16]),
            gpt: false,
            time: None,
        };
        let r = apfs_tree_write::write(&t, &d.join("apfs.img"), &opts).unwrap();
        let est = apfs_tree_write::estimate_blocks(&t);
        std::fs::remove_dir_all(&d).unwrap();
        println!("estimate {est} blocks, used {} blocks, container {} blocks", r.used_blocks, size / 4096);
        assert!(r.used_blocks * 4096 < size - HEADROOM / 2);
    }

    /// A default build (no --deterministic): the host tree written twice gives the same bytes, though its files were
    /// made and read at different times.
    #[test]
    fn a_default_build_writes_the_host_tree_the_same_twice() {
        let d = std::env::temp_dir().join(format!("anathema-twice-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("tree/usr/bin")).unwrap();
        std::fs::write(d.join("tree/usr/bin/made-by-the-build"), b"x").unwrap();
        let write = |img: &str| {
            let (t, _) = host_tree(&d.join("tree"), "").unwrap();
            apfs_tree_write::write(&t, &d.join(img), &volume_opts("account", false, container_size(&t))).unwrap();
            std::fs::read(d.join(img)).unwrap()
        };
        let first = write("first.img");
        let later = std::time::SystemTime::now() + std::time::Duration::from_secs(100);
        std::fs::File::options().write(true).open(d.join("tree/usr/bin/made-by-the-build")).unwrap()
            .set_times(std::fs::FileTimes::new().set_accessed(later).set_modified(later)).unwrap();
        let second = write("second.img");
        std::fs::remove_dir_all(&d).unwrap();
        assert!(first == second, "two default writes differ");
    }

    /// The Wi-Fi driver is in every collection, so a card that comes later finds it there.
    #[test]
    fn a_wifi_card_does_not_change_the_kernel_step() {
        let d = std::env::temp_dir();
        let (without, with) = ([(0x8086, 0x15bc)], [(0x8086, 0x15bc), (0x8086, 0x2723)]);
        let of = |pci: &[(u16, u16)]| kernel_params(&d, false, Some(pci), &[]);
        assert_eq!(of(&without), of(&with));
        assert_eq!(of(&with), kernel_params(&d, false, None, &[]), "a PC nobody could ask");
    }

    /// The kernel collection is copied onto the boot partition: a changed kext has to lay that out again.
    #[test]
    fn a_changed_kext_reruns_the_esp_step() {
        let d = std::env::temp_dir().join(format!("anathema-esp-stamp-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("done")).unwrap();
        std::fs::create_dir_all(d.join("assets/AnathemaAccel.kext")).unwrap();
        let kext = d.join("assets/AnathemaAccel.kext/binary");
        let esp_runs = || {
            let assets = d.join("assets");
            let params = esp_params(&assets, &kernel_params(&assets, false, None, &[]), "uuid");
            let mut ran = false;
            Steps { done: d.join("done"), key: "k".into() }.run("esp", "esp", &params, || {
                ran = true;
                Ok(())
            }).unwrap();
            ran
        };
        std::fs::write(&kext, b"one").unwrap();
        assert!(esp_runs());
        assert!(!esp_runs());
        std::fs::write(&kext, b"two").unwrap();
        assert!(esp_runs());
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn the_icon_store_names_the_language_the_system_starts_in() {
        for (region, language) in [
            ("", "en"),
            (" region Europe/Berlin,DE,de", "de"),
            (" region Europe/Berlin,,de", "de"),
            (" region ,BR,pt-BR", "pt-BR"),
            (" region Asia/Shanghai,CN,zh-Hans", "zh-Hans"),
            (" region Europe/Berlin,,", "en-GB"),
            (" region America/New_York,,", "en"),
            (" region America/Mexico_City,MX,es", "es-419"),
            // no country to be found: the root step leaves the language out
            (" region UTC,,de", "en"),
            (" region ,,de", "en"),
        ] {
            assert_eq!(system_language(region), language, "{region:?}");
        }
    }

    /// "Try again" in the same build folder with another keyboard, time zone, region or language: the root step runs
    /// again. With the same ones it is kept.
    #[test]
    fn another_choice_runs_the_root_step_again() {
        let d = std::env::temp_dir().join(format!("anathema-choices-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let account = d.join("creds");
        std::fs::create_dir_all(&account).unwrap();
        std::fs::create_dir_all(d.join(".done")).unwrap();
        let ran = |keyboard, zone, region, language| {
            let keyboard = payload::keyboard(&account, keyboard).unwrap();
            let region = payload::region(&account, zone, region, language).unwrap();
            let mut steps = Steps { done: d.join(".done"), key: "k".into() };
            let mut ran = false;
            steps.run("root", "", &with_choices("r1", &keyboard, &region), || {
                ran = true;
                Ok(())
            }).unwrap();
            ran
        };
        let (de, berlin) = (Some("de"), Some("Europe/Berlin"));
        assert!(ran(de, berlin, Some("DE"), de), "the first build");
        assert!(!ran(de, berlin, Some("DE"), de), "the same choices again");
        assert!(ran(de, Some("Europe/Vienna"), Some("DE"), de), "another time zone");
        assert!(ran(de, Some("Europe/Vienna"), Some("AT"), de), "another region");
        assert!(ran(de, Some("Europe/Vienna"), Some("AT"), Some("fr")), "another language");
        assert!(ran(Some("us"), Some("Europe/Vienna"), Some("AT"), Some("fr")), "another keyboard");
        assert!(ran(Some("us"), None, None, None), "no region chosen any more");
        assert!(!ran(Some("us"), None, None, None), "still none");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn the_store_goes_only_after_a_good_extraction() {
        let cache = std::env::temp_dir().join(format!("anathema-release-{}", std::process::id()));
        let make = || {
            let d = cache.join(fetch::STORE_NAME);
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join("meta"), "url u\nlen 10\netag \"e\"\nlayout chunklist abc\n").unwrap();
            std::fs::write(d.join("data"), [0u8; 10]).unwrap();
        };
        let store = cache.join(fetch::STORE_NAME);
        make();
        // a failed extraction keeps every block for the next try
        assert!(extract_and_release(&cache, false, || anyhow::bail!("network gone")).is_err());
        assert!(store.join("data").exists() && consumed_identity(&cache).is_none());
        // --keep-store keeps it after a good one
        extract_and_release(&cache, true, || Ok(())).unwrap();
        assert!(store.join("data").exists());
        // otherwise it goes, and its identity stays for the extract step's stamp
        extract_and_release(&cache, false, || Ok(())).unwrap();
        assert!(!store.exists());
        assert_eq!(consumed_identity(&cache).as_deref(), Some("10 \"e\" chunklist abc"));
        // nothing left to release: no error
        extract_and_release(&cache, false, || Ok(())).unwrap();
        let _ = std::fs::remove_dir_all(&cache);
    }

}
