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

/// The APFS container: big enough for the root and for macOS to run in, small enough for a 32 GB stick.
fn container_size(tree_bytes: u64) -> u64 {
    const FITS_32GB: u64 = 28 << 30;
    let need = tree_bytes + tree_bytes / 10 + (3 << 30);
    (FITS_32GB.max(need)).div_ceil(1 << 20) << 20
}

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
        };
        m27::extract(&source, &inputs, &opts)
    })?;

    let aot_dir = ctx.out.join("aot");
    let aot_from = a.opt("aot-from").map(PathBuf::from);
    let aot_params = format!("{aot_mode} {} {} {:?}", fingerprint(&ctx.assets.join(executable("m27aot"))), fingerprint(&ctx.assets.join("rt")), aot_from);
    steps.run("aot", "Recompiling Apple's arm64 programs for this PC", &aot_params, || root::aot(&ctx, &aot_mode, aot_from.as_deref(), &aot_dir))?;

    let tree = ctx.out.join("tree");
    let manifest = ctx.out.join("manifest.jsonl");
    steps.run("root", "Assembling and patching the system", &account_stamp, || {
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
    steps.run("apfs", "Writing the macOS volume", size_arg.as_deref().unwrap_or("auto"), || {
        // a stale value must never describe a new image
        let _ = std::fs::remove_file(ctx.out.join("apfs.used"));
        let m = apfs_tree::parse_manifest(&std::fs::read_to_string(&manifest)?)?;
        let (t, stats) = apfs_tree::load(&tree, &m)?;
        ev::log(format!("{} inodes ({} with ownership from the installer)", t.inodes.len(), stats.from_manifest));
        let bytes: u64 = dir_bytes(&tree)?;
        let size = match &size_arg {
            Some(s) => s.parse::<u64>().context("--size is a number of bytes")?,
            None => container_size(bytes),
        };
        let vol_uuid = apfs_tree_write::random_uuid(source_id.as_bytes());
        let opts = apfs_tree_write::Opts {
            size: Some(size),
            vol_uuid,
            nx_uuid: apfs_tree_write::random_uuid(&vol_uuid),
            volname: "M27".into(),
            case_sensitive: false,
            role: 0,
            // every Mac has one; without it init_featureflags aborts at boot
            preboot: Some(apfs_tree_write::random_uuid(b"preboot")),
            gpt: false,
        };
        let part = apfs.with_extension("img.part");
        let r = apfs_tree_write::write(&t, &part, &opts)?;
        std::fs::rename(&part, &apfs)?;
        // the writer allocates linearly: everything from here to the end of the container is free space
        let used = ctx.out.join("apfs.used");
        let used_part = ctx.out.join("apfs.used.part");
        std::fs::write(&used_part, format!("{}\n", r.used_blocks * 4096 + r.part_offset))?;
        std::fs::rename(&used_part, &used)?;
        std::fs::write(&uuid_file, apfs_tree_write::fmt_uuid(&vol_uuid).to_uppercase())?;
        ev::log(format!("{} files, {:.1} GB, container {} GiB", r.files, r.data_bytes as f64 / 1e9, size >> 30));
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

fn dir_bytes(p: &Path) -> Result<u64> {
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
