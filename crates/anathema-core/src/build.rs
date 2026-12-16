//! `build --cache DIR --out DIR`: extract Apple's installer, recompile the arm64e-only binaries, assemble and patch
//! the root, write the APFS image, link the kernel collection and lay out the EFI partition. Each step leaves a
//! stamp in OUT/.done and is skipped on the next run while its inputs are the same.

use crate::{ev, fail, fetch, kc, payload, root, Args};
use anathema_media::{apfs_tree, apfs_tree_write, m27};
use anyhow::{Context, Result};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

pub struct Ctx {
    pub cache: PathBuf,
    pub out: PathBuf,
    pub assets: PathBuf,
    pub jobs: usize,
}

/// Every build records this instead of the clock (a file that still has Apple's own mtime keeps it).
const BUILD_TIME_NS: u64 = 1_796_594_400_000_000_000;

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
        if std::fs::read_to_string(&stamp).is_ok_and(|s| s == key) {
            ev::log(format!("{id}: already done"));
            return Ok(());
        }
        let _ = std::fs::remove_file(&stamp);
        f().with_context(|| format!("step {id}"))?;
        std::fs::write(&stamp, key)?;
        Ok(())
    }
}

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

/// Free space the live system gets in its volume (caches, logs, the account's first files).
const HEADROOM: u64 = 2 << 30;

/// The APFS container: the writer's own block estimate of data and metadata and HEADROOM. The estimate is rough: it
/// leaves out the checkpoint areas and the space manager, and for a tree of small files with long names the writer
/// used 30 % more (the test below: 8291 blocks, 6402 estimated, some of the difference those fixed areas). HEADROOM
/// is many times that shortfall for a macOS root, whose blocks are nearly all file data. It used to be the host tree's bytes per name + 10 % + 3 GiB, at least 28 GiB, which no 32 GB stick holds with
/// 26C62.
fn container_size(t: &apfs_tree_write::Tree) -> u64 {
    let est = apfs_tree_write::estimate_blocks(t) * 4096;
    (est + HEADROOM).div_ceil(1 << 20) << 20
}

/// The smallest stick the front ends offer (CONTRACT.md: a "32 GB" stick, >= 30.5 GB) and what the stick layout
/// takes besides the container (1 MiB, the 200 MiB ESP, 1 MiB at the end).
const SMALLEST_STICK: u64 = 30_500_000_000;
const STICK_OVERHEAD: u64 = 202 << 20;

fn executable(name: &str) -> String {
    format!("{name}{}", std::env::consts::EXE_SUFFIX)
}

pub fn run(a: &Args) -> Result<()> {
    if !cfg!(unix) {
        return fail("platform", "`build` needs symbolic links and Unix file modes", "build the stick on Linux or macOS");
    }
    let assets = match a.path("assets") {
        Some(p) => p,
        None => std::env::current_exe()?.parent().context("no program folder")?.join("assets"),
    };
    let ctx = Ctx {
        cache: PathBuf::from(a.need("cache")?),
        out: PathBuf::from(a.need("out")?),
        assets,
        jobs: match a.opt("jobs") {
            Some(j) => j.parse().context("--jobs")?,
            None => std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4),
        },
    };
    let aot_mode = a.opt("aot").unwrap_or("all").to_string();
    if !["all", "minimal", "none"].contains(&aot_mode.as_str()) {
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
    let account_stamp = match payload::credentials(&account, &user, password, a.flag("test-autologin")) {
        Ok(s) => s,
        Err(e) => return fail("args", format!("{e:#}"), ""),
    };
    let source = match a.opt("source") {
        Some(s) => s.to_string(),
        None => ctx.cache.join(fetch::PKG_NAME).display().to_string(),
    };
    if !source.starts_with("http") && !Path::new(&source).exists() {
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
    if aot_mode != "none" {
        need(ctx.assets.join(executable("m27aot")), "the m27aot recompiler")?;
        need(ctx.assets.join("rt/aot_rt.c.o"), "m27aot's runtime objects, built on macOS (tools/m27/rt-manifest.sh)")?;
        crate::rt::verify(&ctx.assets.join("rt"), a.flag("allow-dev-rt"))?;
    }
    std::fs::create_dir_all(ctx.out.join(".done"))?;
    ev::log_to(&ctx.out.join("build.log"));
    if let Some(free) = fetch::free_space(&ctx.out) {
        if free < 40 << 30 && !ctx.out.join(".done/apfs").exists() {
            ev::warn(format!("only {} GB free in {}: a full build needs about 90 GB", free >> 30, ctx.out.display()));
        }
    }
    let mut steps = Steps { done: ctx.out.join(".done"), key: env!("CARGO_PKG_VERSION").into() };

    let inputs = ctx.out.join("inputs");
    let source_id = if source.starts_with("http") { source.clone() } else { fingerprint(Path::new(&source)) };
    steps.run("extract", "Extracting macOS from Apple's installer", &source_id, || {
        // m27-extract wants new folders; a half extracted part is started over
        for part in ["system", "cryptex-os", "cryptex-rosetta"] {
            let _ = std::fs::remove_dir_all(inputs.join(part));
        }
        let opts = m27::ExtractOpts {
            parts: Vec::new(),
            part_as: None,
            // m27-extract keeps the cryptex images here and reuses them, so each build has its own folder
            work: Some(ctx.cache.join("work").join(fetch::BUILD)),
            keep_going: false,
            systemos: None,
            plan: false,
            filter: Vec::new(),
            full_images: false,
        };
        m27::extract(&source, &inputs, &opts)
    })?;

    let aot_dir = ctx.out.join("aot");
    let aot_from = a.opt("aot-from").map(PathBuf::from);
    // AOT_REV: bumped when importcheck's output changes for the same inputs (2: re-signing keeps the identifier and
    // the entitlements; before, every weakened build lost them)
    const AOT_REV: u32 = 2;
    let aot_params = format!("r{AOT_REV} {aot_mode} {} {} {:?}", fingerprint(&ctx.assets.join(executable("m27aot"))), fingerprint(&ctx.assets.join("rt")), aot_from);
    steps.run("aot", "Recompiling Apple's arm64 programs for this PC", &aot_params, || root::aot(&ctx, &aot_mode, aot_from.as_deref(), &aot_dir))?;

    let tree = ctx.out.join("tree");
    let manifest = ctx.out.join("manifest.jsonl");
    // ROOT_REV 2: System/x86Support is left out of the volume; 3: no clock or random values
    const ROOT_REV: u32 = 3;
    let root_params = format!("r{ROOT_REV} {account_stamp}");
    steps.run("root", "Assembling and patching the system", &root_params, || {
        let _ = std::fs::remove_dir_all(&tree);
        let base = ctx.out.join("base.jsonl");
        root::assemble(&inputs, &aot_dir, &tree, &base)?;
        let pay = ctx.out.join("payload");
        payload::make(&inputs, &aot_dir, &pay, &account)?;
        let applied = ctx.out.join("apply.jsonl");
        let args: Vec<String> = [
            tree.display().to_string(),
            pay.display().to_string(),
            "--manifest".into(),
            applied.display().to_string(),
            "--base-manifest".into(),
            base.display().to_string(),
            "--move-cache".into(),
            "--uuid".into(),
            apfs_tree_write::fmt_uuid(&derived_uuid(&account_stamp, "user")),
            "--time".into(),
            (BUILD_TIME_NS / 1_000_000_000).to_string(),
        ]
        .into();
        anathema_rootapply::run(&args)?;
        let mut all = std::fs::read(&base)?;
        all.extend(std::fs::read(&applied)?);
        std::fs::write(&manifest, all)?;
        Ok(())
    })?;

    let apfs = ctx.out.join("apfs.img");
    let uuid_file = ctx.out.join("volume-uuid");
    let size_arg = a.opt("size").map(str::to_string);
    // "auto4": sized from the writer's block estimate + HEADROOM; no clock or random values
    steps.run("apfs", "Writing the macOS volume", size_arg.as_deref().unwrap_or("auto4"), || {
        // a stale value must never describe a new image
        let _ = std::fs::remove_file(ctx.out.join("apfs.used"));
        let m = apfs_tree::parse_manifest(&std::fs::read_to_string(&manifest)?)?;
        let (t, stats) = apfs_tree::load_pinned(&tree, &m, Some(BUILD_TIME_NS))?;
        ev::log(format!("{} inodes ({} with ownership from the installer)", t.inodes.len(), stats.from_manifest));
        let size = match &size_arg {
            Some(s) => s.parse::<u64>().context("--size is a number of bytes")?,
            None => container_size(&t),
        };
        let vol_uuid = derived_uuid(&account_stamp, "volume");
        let opts = apfs_tree_write::Opts {
            size: Some(size),
            vol_uuid,
            nx_uuid: derived_uuid(&account_stamp, "container"),
            volname: "M27".into(),
            case_sensitive: false,
            role: 0,
            // every Mac has one; without it init_featureflags aborts at boot
            preboot: Some(derived_uuid(&account_stamp, "preboot")),
            gpt: false,
            time: Some(BUILD_TIME_NS),
        };
        let part = apfs.with_extension("img.part");
        let r = apfs_tree_write::write(&t, &part, &opts)?;
        if size + STICK_OVERHEAD > SMALLEST_STICK {
            ev::warn(format!("the stick needs {:.2} GB: more than the {:.1} GB of the smallest 32 GB stick", (size + STICK_OVERHEAD) as f64 / 1e9, SMALLEST_STICK as f64 / 1e9));
        }
        std::fs::rename(&part, &apfs)?;
        // the writer allocates linearly: everything from here to the end of the container is free space
        let used = ctx.out.join("apfs.used");
        let used_part = ctx.out.join("apfs.used.part");
        std::fs::write(&used_part, format!("{}\n", r.used_blocks * 4096 + r.part_offset))?;
        std::fs::rename(&used_part, &used)?;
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

    let kernel = ctx.out.join("kernel");
    let kc_params = format!("{} {} {} {}", kc::stamp(), fingerprint(&ctx.assets.join("AnathemaAccel.kext")), fingerprint(&ctx.assets.join("AnathemaACPIPlatform.kext")), fingerprint(&ctx.assets.join("AnathemaAMFI.kext")))
        + &kc::OPTIONAL_KEXTS.iter().map(|(k, _)| fingerprint(&ctx.assets.join(k))).collect::<String>();
    steps.run("kernel", "Preparing the kernel", &kc_params, || kc::build(&ctx, &kernel))?;

    let esp = ctx.out.join("esp");
    // the volume uuid is part of the boot arguments, so a new apfs volume needs a new esp
    let vol_uuid_now = std::fs::read_to_string(&uuid_file).unwrap_or_default();
    let esp_params = format!("{} {} {} {}", fingerprint(&ctx.assets.join("BOOTX64.EFI")), fingerprint(&ctx.assets.join("anfb")), fingerprint(&ctx.assets.join("AnathemaFB.kext")), vol_uuid_now.trim());
    steps.run("esp", "Laying out the boot partition", &esp_params, || {
        let _ = std::fs::remove_dir_all(&esp);
        let uuid = std::fs::read_to_string(&uuid_file)?;
        kc::esp(&ctx, &kernel, &esp, uuid.trim())
    })?;
    ev::emit(json!({"event": "built", "out": ctx.out.display().to_string(), "user": user}));
    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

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
}
