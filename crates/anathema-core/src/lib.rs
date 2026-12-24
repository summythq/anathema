//! anathema-core: the one program every installer front end drives (docs/installer-spec.md).
//!
//! As a binary, stdout carries JSON-lines events only and free text goes to stderr. As a library, call
//! [`check`], [`disks`], [`fetch`], [`build`], [`write_stick`] and [`report`], and receive the same events
//! through the callback given to [`set_event_sink`]. The functions return `Err` where the binary would print an
//! `error` event (downcast to [`Fail`] for its code and hint) and Ok where it would print `done`; the library
//! never emits `done` or `error` itself ([`run_cli`] does).

mod build;
mod check;
mod compare;
mod disks;
mod drivers;
mod ev;
mod fetch;
mod importcheck;
mod inputs;
mod direct;
mod kc;
mod media;
mod media_manifest;
mod payload;
mod report;
mod root;
mod rt;
mod stick;

use anyhow::{bail, Context, Result};
use serde_json::json;
use std::collections::HashMap;
use std::path::PathBuf;

const USAGE: &str = "usage: anathema-core <command>
  check
  driver-list             drivers people made for parts of this PC (reading only)
  disks
  fetch --accept-license [--license-sha256 HEX] [--cache DIR] [--full] [--lazy] [--media PATH]
  build --cache DIR --out DIR --password-stdin [--assets DIR] [--source PKG|URL] [--aot all|minimal|none] [--aot-backend cranelift|c] [--aot-glue clang|cranelift] [--aot-from DIR] [--jobs N] [--size BYTES] [--user NAME] [--full-name TEXT] [--keyboard LAYOUT] [--timezone ZONE] [--region CC] [--language TAG] [--test-autologin] [--allow-dev-rt] [--installed] [--keep-store] [--aot-during-extract] [--target PARTITION [--target-reserve BYTES] [--store target]] [--gpu]
  write-stick --disk image:PATH --confirm image:PATH --out DIR
  collection --out DIR --installed-xkc XKC [--cache DIR] [--assets DIR]    only the kernel collection, as DIR/xkc-try.bin: an
                          installed system whose loader finds it in \\anathema starts with it once, then goes back to its own.
                          XKC is that system's anathema/xkc.bin: its list of system programs is taken over,
                          and a driver set that lacks one of its kexts is refused (--made FILE: only check FILE)
  report [--out DIR] [--esp MOUNTPOINT] [--zip FILE]
  licenses                the third party notices (ship them as LICENSES/THIRD_PARTY.txt with this program)
write-stick makes an image file; anathema-flash puts one on a USB drive";

/// The notices that have to go with a copy of this program and its bundle: THIRD_PARTY.md, the licence text the
/// ACPI kext's code asks for, and those of the Rust crates compiled into our programs (tools/notices/crates.py). A bundle's LICENSES/THIRD_PARTY.txt is this (`anathema-core licenses`).
pub fn third_party_notices() -> String {
    format!(
        "{}\n## ACPICA licence (AnathemaACPIPlatform.kext)\n\n{}\n{}",
        include_str!("../../../THIRD_PARTY.md"),
        include_str!("../../../tools/m27/kext/AnathemaACPIPlatform/acpica/LICENSE.BSD-3-Clause"),
        include_str!("../../../THIRD_PARTY_CRATES.txt")
    )
}

/// A failure with a code the front end can act on.
#[derive(Debug)]
pub struct Fail {
    pub code: &'static str,
    pub text: String,
    pub hint: String,
}

impl std::fmt::Display for Fail {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.text)
    }
}
impl std::error::Error for Fail {}

pub fn fail<T>(code: &'static str, text: impl Into<String>, hint: impl Into<String>) -> Result<T> {
    Err(Fail { code, text: text.into(), hint: hint.into() }.into())
}

/// The options that take no value.
const FLAGS: [&str; 16] = ["accept-license", "allow-fixed", "password-stdin", "test-autologin", "allow-dev-rt", "no-compress", "deterministic", "keep", "carry-meta", "test-vm", "installed", "full", "lazy", "keep-store", "aot-during-extract", "gpu"];

pub struct Args {
    opts: HashMap<String, String>,
    flags: Vec<String>,
    /// The account password when a library caller passes it directly instead of through stdin.
    secret: Option<String>,
}

impl Args {
    fn parse(argv: &[String], flags: &[&str]) -> Result<Self> {
        let mut a = Args { opts: HashMap::new(), flags: Vec::new(), secret: None };
        let mut it = argv.iter();
        while let Some(x) = it.next() {
            let Some(k) = x.strip_prefix("--") else { bail!("unexpected argument {x}\n{USAGE}") };
            if flags.contains(&k) {
                a.flags.push(k.to_string());
            } else {
                a.opts.insert(k.to_string(), it.next().with_context(|| format!("--{k} needs a value"))?.clone());
            }
        }
        Ok(a)
    }
    fn empty() -> Self {
        Args { opts: HashMap::new(), flags: Vec::new(), secret: None }
    }
    fn set(&mut self, k: &str, v: String) {
        self.opts.insert(k.to_string(), v);
    }
    pub fn secret(&self) -> Option<&str> {
        self.secret.as_deref()
    }
    pub fn flag(&self, k: &str) -> bool {
        self.flags.iter().any(|f| f == k)
    }
    pub fn opt(&self, k: &str) -> Option<&str> {
        self.opts.get(k).map(String::as_str)
    }
    pub fn path(&self, k: &str) -> Option<PathBuf> {
        self.opt(k).map(PathBuf::from)
    }
    pub fn need(&self, k: &str) -> Result<&str> {
        self.opt(k).with_context(|| format!("--{k} is required\n{USAGE}"))
    }
}

/// The folder `fetch` downloads into when --cache is not given.
pub fn default_cache() -> PathBuf {
    let home = |v: &str| std::env::var_os(v).map(PathBuf::from);
    if cfg!(windows) {
        home("LOCALAPPDATA").unwrap_or_else(std::env::temp_dir).join("Anathema").join("cache")
    } else if cfg!(target_os = "macos") {
        home("HOME").unwrap_or_else(std::env::temp_dir).join("Library/Caches/Anathema")
    } else {
        home("XDG_CACHE_HOME").or_else(|| home("HOME").map(|h| h.join(".cache"))).unwrap_or_else(std::env::temp_dir).join("anathema")
    }
}

fn run(argv: &[String]) -> Result<i32> {
    let Some(cmd) = argv.first() else { bail!("{USAGE}") };
    let a = Args::parse(&argv[1..], &FLAGS)?;
    match cmd.as_str() {
        "check" => check::run()?,
        "driver-list" => drivers::run()?,
        "disks" => disks::run()?,
        "fetch" => return fetch::run(&a),
        "build" => build::run(&a)?,
        "write-stick" => stick::run(&a)?,
        "report" => report::run(&a)?,
        "collection" => kc::try_once(&a)?,
        // maintainers: writes crates/anathema-mediapack/data/macos.txt
        "media-manifest" => media_manifest::run(&a)?,
        // development: the volume from the entry lists against the host tree (compare.rs)
        "compare-direct" => compare::run(&a)?,
        _ => bail!("{USAGE}"),
    }
    Ok(0)
}

/// The command line program: runs `argv` (without the program name), prints the events, a final `done` or `error`
/// event, and returns the exit code.
pub fn run_cli(argv: &[String]) -> i32 {
    // plain text, no events: its output is saved as a file
    if argv.first().is_some_and(|c| c == "licenses") {
        print!("{}", third_party_notices());
        return 0;
    }
    match run(argv) {
        Ok(0) => {
            ev::emit(json!({"event": "done"}));
            0
        }
        Ok(c) => c,
        Err(e) => {
            match e.downcast_ref::<Fail>() {
                Some(f) => ev::error(f.code, &f.text, &f.hint),
                None if out_of_room(&e) => ev::error("space", &format!("the build folder is full: {e:#}"), "make room there and run the same command again: finished steps are kept"),
                None if anathema_media::http::is_network(&e) => ev::error("fetch", &format!("{e:#}"), "check the network connection and try again; what was downloaded is kept"),
                None => ev::error("failed", &format!("{e:#}"), ""),
            }
            1
        }
    }
}

/// Whether a write failed because the drive it went to is full, wherever in the chain that is.
fn out_of_room(e: &anyhow::Error) -> bool {
    e.chain().any(|c| c.downcast_ref::<std::io::Error>().is_some_and(|i| i.kind() == std::io::ErrorKind::StorageFull))
}

/// Sends the events of every later call to `f` instead of stdout (see the crate docs). Call once, before the work.
pub fn set_event_sink(f: impl Fn(&serde_json::Value) + Send + Sync + 'static) {
    ev::set_sink(f);
}

/// Events go to stdout again.
pub fn clear_event_sink() {
    ev::clear_sink();
}

/// What the machine can do (`check`).
pub fn check() -> Result<()> {
    check::run()
}

/// The disks a stick can be written to (`disks`).
pub fn disks() -> Result<()> {
    disks::run()
}

#[derive(Clone, Debug, Default)]
pub struct FetchOptions {
    /// Where the download goes; [`default_cache`] when unset.
    pub cache: Option<PathBuf>,
    /// The user has read Apple's license (shown in the `license` event) and accepted it. Without it `fetch` stops after
    /// that event and returns exit code 3.
    pub accept_license: bool,
}

/// Downloads macOS 27.3 from Apple (`fetch`). Returns the exit code the binary would: 0, or 3 when the license was not
/// accepted.
pub fn fetch(o: &FetchOptions) -> Result<i32> {
    let mut a = Args::empty();
    if let Some(c) = &o.cache {
        a.set("cache", c.display().to_string());
    }
    if o.accept_license {
        a.flags.push("accept-license".into());
    }
    fetch::run(&a)
}

#[derive(Clone, Debug)]
pub struct BuildOptions {
    pub cache: PathBuf,
    pub out: PathBuf,
    /// The password of the account on the new system (the installed system never logs in on its own).
    pub password: String,
    /// The installer's prebuilt files (loader, kexts, m27aot and its Mac-built runtime); next to the program when unset.
    pub assets: Option<PathBuf>,
    pub source: Option<String>,
    /// `all`, `minimal` or `none`; `all` when unset.
    pub aot: Option<String>,
    pub aot_from: Option<PathBuf>,
    pub jobs: Option<usize>,
    pub size: Option<u64>,
    pub user: Option<String>,
    /// Test machines only: the account logs in without a password.
    pub test_autologin: bool,
    /// Development only: accept a runtime that is not a pinned Mac/CI build (see `rt.rs`).
    pub allow_dev_rt: bool,
    /// `tree`, `blobs` or `packs`: how the installer's files are kept (packs on Windows when unset).
    pub store: Option<String>,
    /// `entries` or `tree`: write the volume straight from the entry lists, or from a tree on the host (entries on
    /// Windows when unset).
    pub image_from: Option<String>,
    /// Tests only: fixed UUIDs and times, so two builds can be compared byte for byte.
    pub deterministic: bool,
    /// The clang for m27aot; the installer's own (assets/clang/bin/clang[.exe]) when unset.
    pub clang: Option<PathBuf>,
    /// Opt-in: the installer's BSD flags and extended attributes on the volume (needs the entry-list path).
    pub carry_meta: bool,
}

impl BuildOptions {
    pub fn new(cache: impl Into<PathBuf>, out: impl Into<PathBuf>, password: impl Into<String>) -> Self {
        BuildOptions {
            cache: cache.into(),
            out: out.into(),
            password: password.into(),
            assets: None,
            source: None,
            aot: None,
            aot_from: None,
            jobs: None,
            size: None,
            user: None,
            test_autologin: false,
            allow_dev_rt: false,
            store: None,
            image_from: None,
            deterministic: false,
            clang: None,
            carry_meta: false,
        }
    }
}

/// Builds the system for the stick under `out` (`build`). Long: hours the first time, minutes after, since finished
/// steps are kept in `out`.
pub fn build(o: &BuildOptions) -> Result<()> {
    let mut a = Args::empty();
    a.set("cache", o.cache.display().to_string());
    a.set("out", o.out.display().to_string());
    a.secret = Some(o.password.clone());
    if let Some(v) = &o.assets {
        a.set("assets", v.display().to_string());
    }
    if let Some(v) = &o.source {
        a.set("source", v.clone());
    }
    if let Some(v) = &o.aot {
        a.set("aot", v.clone());
    }
    if let Some(v) = &o.aot_from {
        a.set("aot-from", v.display().to_string());
    }
    if let Some(v) = o.jobs {
        a.set("jobs", v.to_string());
    }
    if let Some(v) = o.size {
        a.set("size", v.to_string());
    }
    if let Some(v) = &o.user {
        a.set("user", v.clone());
    }
    if let Some(v) = &o.store {
        a.set("store", v.clone());
    }
    if let Some(v) = &o.image_from {
        a.set("image-from", v.clone());
    }
    if let Some(v) = &o.clang {
        a.set("clang", v.display().to_string());
    }
    for (on, name) in [(o.test_autologin, "test-autologin"), (o.allow_dev_rt, "allow-dev-rt"), (o.deterministic, "deterministic"), (o.carry_meta, "carry-meta")] {
        if on {
            a.flags.push(name.into());
        }
    }
    build::run(&a)
}

#[derive(Clone, Debug)]
pub struct WriteStickOptions {
    /// `image:PATH`, the stick image file to write. Drives are refused (`anathema-flash` writes those).
    pub disk: String,
    /// The same text again.
    pub confirm: String,
    pub out: PathBuf,
}

/// Writes the built system to an image file (`write-stick`).
pub fn write_stick(o: &WriteStickOptions) -> Result<()> {
    let mut a = Args::empty();
    a.set("disk", o.disk.clone());
    a.set("confirm", o.confirm.clone());
    a.set("out", o.out.display().to_string());
    stick::run(&a)
}

#[derive(Clone, Debug, Default)]
pub struct ReportOptions {
    pub out: Option<PathBuf>,
    pub esp: Option<PathBuf>,
    /// `anathema-report.zip` in the current folder when unset.
    pub zip: Option<PathBuf>,
}

/// Collects the logs of a failed build or boot into a zip file (`report`).
pub fn report(o: &ReportOptions) -> Result<()> {
    let mut a = Args::empty();
    for (k, v) in [("out", &o.out), ("esp", &o.esp), ("zip", &o.zip)] {
        if let Some(v) = v {
            a.set(k, v.display().to_string());
        }
    }
    report::run(&a)
}

#[cfg(test)]
mod notices_tests {
    #[test]
    fn the_shipped_notices_carry_the_licence_texts() {
        let n = super::third_party_notices();
        assert!(n.contains("Intel Corp") && n.contains("Redistributions in binary form"));
        // the microcode inside AnathemaRGE.kext
        assert!(n.contains("Realtek Semiconductor Corporation") && n.contains("provided this copyright\nnotice is accompanying it"));
        assert!(n.contains("## The Rust standard library") && n.contains("The Rust Project Developers"));
        assert!(n.contains("## Rust crates compiled into") && n.contains("- sha2 ") && n.contains("Apache License"));
    }
}

#[cfg(test)]
mod room_tests {
    use anyhow::Context;

    #[test]
    fn a_full_drive_is_told_from_other_failures() {
        let full = Err::<(), _>(std::io::Error::from(std::io::ErrorKind::StorageFull)).context("writing inputs/pack").unwrap_err();
        assert!(super::out_of_room(&full));
        let other = Err::<(), _>(std::io::Error::from(std::io::ErrorKind::NotFound)).context("reading").unwrap_err();
        assert!(!super::out_of_room(&other));
    }
}
