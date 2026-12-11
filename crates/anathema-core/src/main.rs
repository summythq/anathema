//! anathema-core: the one binary every installer front end drives (docs/installer-spec.md).
//! stdout carries JSON-lines events only; free text goes to stderr.

mod build;
mod check;
mod disks;
mod ev;
mod fetch;
mod kc;
mod payload;
mod report;
mod root;
mod stick;

use anyhow::{bail, Context, Result};
use serde_json::json;
use std::collections::HashMap;
use std::path::PathBuf;

const USAGE: &str = "usage: anathema-core <command>
  check
  disks
  fetch --accept-license [--cache DIR]
  build --cache DIR --out DIR --password-stdin [--assets DIR] [--source PKG|URL] [--aot all|minimal|none] [--aot-from DIR] [--jobs N] [--size BYTES] [--user NAME] [--test-autologin]
  write-stick --disk ID --confirm ID --out DIR [--allow-fixed]
  report [--out DIR] [--esp MOUNTPOINT] [--zip FILE]
disk ids come from `disks`; image:PATH writes a stick image file instead of a disk";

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

pub struct Args {
    opts: HashMap<String, String>,
    flags: Vec<String>,
}

impl Args {
    fn parse(argv: &[String], flags: &[&str]) -> Result<Self> {
        let mut a = Args { opts: HashMap::new(), flags: Vec::new() };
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
    let a = Args::parse(&argv[1..], &["accept-license", "allow-fixed", "password-stdin", "test-autologin"])?;
    match cmd.as_str() {
        "check" => check::run()?,
        "disks" => disks::run()?,
        "fetch" => return fetch::run(&a),
        "build" => build::run(&a)?,
        "write-stick" => stick::run(&a)?,
        "report" => report::run(&a)?,
        _ => bail!("{USAGE}"),
    }
    Ok(0)
}

fn main() {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let code = match run(&argv) {
        Ok(0) => {
            ev::emit(json!({"event": "done"}));
            0
        }
        Ok(c) => c,
        Err(e) => {
            match e.downcast_ref::<Fail>() {
                Some(f) => ev::error(f.code, &f.text, &f.hint),
                None => ev::error("failed", &format!("{e:#}"), ""),
            }
            1
        }
    };
    std::process::exit(code);
}
