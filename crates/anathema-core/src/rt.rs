//! The runtime objects every recompiled binary embeds (m27aot's rt/*.o) must be a pinned, Mac/CI-built set.
//!
//! The same sources built on Linux without the Apple SDK (`m27aot --build-rt --sdkfree`) produce different code
//! (no stack probes for large frames, other libc++ and libc imports) and a system recompiled with it never got
//! past launchd's early boot (boot 8, 2026-12-12). So the installer ships the objects built by the macOS CI job
//! together with `rt.manifest`, and `build` refuses anything else before spending hours on it.
//!
//! rt.manifest, written by tools/m27/rt-manifest.sh (only on macOS, from a real SDK build):
//!   format 1
//!   built macos-sdk
//!   commit <40 hex digits of the anathema commit the objects were built from>
//!   sha256 <hex> <file name>        (one line each for the .o files and rt.stamp)

use crate::{ev, fail};
use anyhow::Result;
use sha2::{Digest, Sha256};
use std::path::Path;

pub const FILES: [&str; 9] = ["aot_rt.c.o", "aot_abi.c.o", "aot_eh.c.o", "aot_x86.s.o", "aot_cxx.cpp.o", "aot_swlayout.c.o", "aot_swhook.c.o", "aot_spatial.s.o", "rt.stamp"];

/// Checks a clang for m27aot: version 17 or newer, and its own headers (stdint.h, stddef.h) where the generated code
/// looks for them (`-print-resource-dir`/include). Returns the version.
pub fn check_clang(clang: &Path) -> Result<String> {
    use anyhow::Context;
    let run = |arg: &str| -> Result<String> {
        let o = std::process::Command::new(clang).arg(arg).output().with_context(|| format!("running {}", clang.display()))?;
        anyhow::ensure!(o.status.success(), "{} {arg} failed", clang.display());
        Ok(String::from_utf8_lossy(&o.stdout).trim().to_string())
    };
    let version = run("-dumpversion")?;
    let major: u32 = version.split('.').next().and_then(|m| m.parse().ok()).with_context(|| format!("{}: unreadable version {version:?}", clang.display()))?;
    anyhow::ensure!(major >= 17, "{} is clang {version}; m27aot needs 17 or newer", clang.display());
    let inc = std::path::PathBuf::from(run("-print-resource-dir")?).join("include");
    for h in ["stdint.h", "stddef.h"] {
        anyhow::ensure!(inc.join(h).is_file(), "{} has no {h} in {}", clang.display(), inc.display());
    }
    Ok(version)
}

/// Checks `dir` (the assets' rt folder). `dev` only downgrades a failure to a warning (for building the runtime
/// yourself on a development machine); the shipped installer never passes it.
pub fn verify(dir: &Path, dev: bool) -> Result<()> {
    match check(dir) {
        Ok(commit) => {
            ev::log(format!("runtime objects: macOS build of commit {commit}"));
            Ok(())
        }
        Err(why) if dev => {
            ev::warn(format!("runtime objects are not a pinned macOS build ({why}); continuing because of --allow-dev-rt. Do not ship a system built this way"));
            Ok(())
        }
        Err(why) => fail(
            "rt",
            format!("the runtime objects in {} are not a pinned macOS build: {why}", dir.display()),
            "the installer must ship the rt folder built by the macOS CI job (tools/m27/rt-manifest.sh); a Linux or SDK-free build does not boot",
        ),
    }
}

/// The short hash of the commit the runtime objects in `dir` were built from, for the image's install.json: the same
/// on every host that builds from the same assets.
pub(crate) fn commit(dir: &Path) -> String {
    check(dir).map(|c| c[..8].to_string()).unwrap_or_else(|_| "unknown".into())
}

/// The pinned commit when `dir` holds a verified set, otherwise what is wrong with it.
fn check(dir: &Path) -> std::result::Result<String, String> {
    let manifest = std::fs::read_to_string(dir.join("rt.manifest")).map_err(|_| "rt.manifest is missing".to_string())?;
    let (mut format, mut built, mut commit) = (None, None, None);
    let mut sums = std::collections::HashMap::new();
    for line in manifest.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
        let parts: Vec<&str> = line.split_whitespace().collect();
        match parts.as_slice() {
            ["format", v] => format = Some(*v),
            ["built", v] => built = Some(*v),
            ["commit", v] => commit = Some(*v),
            ["sha256", h, f] => {
                sums.insert(f.to_string(), h.to_string());
            }
            _ => return Err(format!("unreadable manifest line {line:?}")),
        }
    }
    if format != Some("1") {
        return Err("rt.manifest is not format 1".into());
    }
    if built != Some("macos-sdk") {
        return Err(format!("built is {:?}, not macos-sdk", built.unwrap_or("missing")));
    }
    let commit = commit.filter(|c| c.len() == 40 && c.bytes().all(|b| b.is_ascii_hexdigit())).ok_or("commit is not a 40 digit hash")?;
    for f in FILES {
        let want = sums.get(f).ok_or_else(|| format!("{f} has no checksum in rt.manifest"))?;
        let bytes = std::fs::read(dir.join(f)).map_err(|_| format!("{f} is missing"))?;
        let got: String = Sha256::digest(&bytes).iter().map(|b| format!("{b:02x}")).collect();
        if &got != want {
            return Err(format!("{f} does not match its checksum"));
        }
    }
    Ok(commit.to_string())
}

#[cfg(test)]
mod tests {

    #[test]
    fn clang_checks() {
        // the host's clang, when there is one (CI and the Linux build machine have it)
        if let Ok(o) = std::process::Command::new("clang").arg("-dumpversion").output() {
            if o.status.success() {
                assert!(super::check_clang(std::path::Path::new("clang")).is_ok());
            }
        }
        assert!(super::check_clang(std::path::Path::new("/nonexistent/clang")).is_err());
    }
    use super::*;

    fn set(dir: &Path, built: &str, tamper: bool) {
        let mut m = format!("format 1\nbuilt {built}\ncommit {}\n", "a".repeat(40));
        for f in FILES {
            let body = format!("contents of {f}");
            std::fs::write(dir.join(f), if tamper && f == "aot_rt.c.o" { "changed".to_string() } else { body.clone() }).unwrap();
            let h: String = Sha256::digest(body.as_bytes()).iter().map(|b| format!("{b:02x}")).collect();
            m.push_str(&format!("sha256 {h} {f}\n"));
        }
        std::fs::write(dir.join("rt.manifest"), m).unwrap();
    }

    fn tmp(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("anathema-rt-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn pinned_set_passes() {
        let d = tmp("ok");
        set(&d, "macos-sdk", false);
        assert_eq!(check(&d).unwrap(), "a".repeat(40));
        verify(&d, false).unwrap();
    }

    #[test]
    fn sdkfree_changed_or_unpinned_sets_fail() {
        let d = tmp("sdkfree");
        set(&d, "linux-sdkfree", false);
        assert!(check(&d).unwrap_err().contains("macos-sdk"));
        let err = verify(&d, false).unwrap_err();
        assert_eq!(err.downcast_ref::<crate::Fail>().unwrap().code, "rt");
        verify(&d, true).unwrap();

        let d = tmp("tamper");
        set(&d, "macos-sdk", true);
        assert!(check(&d).unwrap_err().contains("aot_rt.c.o"));

        let d = tmp("nomanifest");
        set(&d, "macos-sdk", false);
        std::fs::remove_file(d.join("rt.manifest")).unwrap();
        assert!(check(&d).unwrap_err().contains("missing"));
    }
}
