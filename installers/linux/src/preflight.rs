//! What `build` needs from this PC and from the app's own folder, checked before the 19 GB download.

use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

/// The first of the files `build` needs that is not in the assets folder.
pub fn missing_asset(assets: &Path) -> Option<&'static str> {
    [
        "BOOTX64.EFI",
        "AnathemaAccel.kext/Contents/Info.plist",
        "AnathemaACPIPlatform.kext/Contents/Info.plist",
        "AnathemaAMFI.kext/Contents/Info.plist",
        "m27aot",
        "rt/rt.manifest",
        "rt/aot_rt.c.o",
        "rt/aot.h",
    ]
    .into_iter()
    .find(|f| !assets.join(f).exists())
}

const NEED_CLANG: &str = "A required tool is missing. Install \u{201C}clang\u{201D} (version 17 or later) from your software app, then choose Check again.";

fn stdout_of(cmd: &str, arg: &str) -> Option<String> {
    let o = Command::new(cmd).arg(arg).output().ok()?;
    o.status.success().then(|| String::from_utf8_lossy(&o.stdout).trim().to_string())
}

fn major(version: &str) -> Option<u32> {
    version.split('.').next()?.parse().ok()
}

/// The clang m27aot compiles with (version 17 or newer, tried in the order m27aot itself uses), as (command, major).
/// `Err` is the sentence for the person.
pub fn compiler(assets: &Path) -> Result<(String, u32), String> {
    let found = ["clang", "clang-21", "clang-20", "clang-19", "clang-18", "clang-17"]
        .into_iter()
        .find_map(|c| major(&stdout_of(c, "-dumpversion")?).filter(|v| *v >= 17).map(|v| (c.to_string(), v)));
    let Some((cc, version)) = found else { return Err(NEED_CLANG.into()) };
    let resource = stdout_of(&cc, "-print-resource-dir").unwrap_or_default();
    let child = Command::new(&cc)
        .args(["-target", "x86_64-apple-macos14.0", "-mcx16", "-nostdinc", "-isystem"])
        .arg(Path::new(&resource).join("include"))
        .arg("-I")
        .arg(assets.join("rt"))
        .args(["-fsyntax-only", "-x", "c", "-"])
        .env_remove("CPATH")
        .env_remove("C_INCLUDE_PATH")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    let ok = child.ok().and_then(|mut c| {
        c.stdin.take()?.write_all(b"#include \"aot.h\"\n").ok()?;
        c.wait().ok()
    });
    match ok {
        Some(s) if s.success() => Ok((cc, version)),
        _ => Err(NEED_CLANG.into()),
    }
}

/// The macOS download, about.
const PACKAGE: u64 = 19_000_000_000;
/// What the core wants free where it builds.
const WORK: u64 = 40 << 30;

/// Free space needed where the installer is built and, when it is another filesystem, where the download goes.
/// `have` is what is already downloaded; `same` says both folders share a filesystem.
pub fn space_need(have: u64, complete: bool, same: bool) -> (u64, u64) {
    let download = if complete { 0 } else { PACKAGE.saturating_sub(have) };
    if same {
        (WORK + download, 0)
    } else {
        (WORK, download)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn space_counts_the_rest_of_the_download_once() {
        assert_eq!(space_need(0, false, true), (WORK + PACKAGE, 0));
        assert_eq!(space_need(4_000_000_000, false, false), (WORK, PACKAGE - 4_000_000_000));
        assert_eq!(space_need(0, true, true), (WORK, 0));
    }

    #[test]
    fn versions_and_missing_files() {
        assert_eq!(major("19.1.7"), Some(19));
        assert_eq!(major(""), None);
        assert_eq!(missing_asset(Path::new("/nonexistent")), Some("BOOTX64.EFI"));
    }
}
