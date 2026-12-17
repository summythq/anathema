//! The target builds are set once for shell and Python (tools/m27/r273/pipeline/builds.conf) and once for Rust
//! (kdk/pin.rs). Fails when the two disagree, or when a copy in a file that runs away from the repository is stale.

use anathema_media::kdk::pin;

fn repo_file(rel: &str) -> String {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").join(rel);
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

#[test]
fn shell_and_python_builds_match_the_pin() {
    let conf = repo_file("tools/m27/r273/pipeline/builds.conf");
    let value = |key: &str| conf.lines().find_map(|l| l.strip_prefix(key)?.strip_prefix('=')).unwrap_or_else(|| panic!("no {key}"));
    assert_eq!(value("M27_BUILD"), pin::M27_BUILD);
    assert_eq!(value("M27_KDK_BUILD"), pin::KDK_27.build);
}

/// The install guard of the USB stick runs on the stick, with no repository: it carries the system build itself.
#[test]
fn detached_copies_of_the_build_match_the_pin() {
    for rel in ["tools/m27/r273/usb/agent/install-to-disk.sh", "tools/m27/r273/usb/app/Sources/M27InstallerKit/Gate.swift"] {
        let text = repo_file(rel);
        // every 27.x build number in the file, "26C" and what follows it
        let builds: Vec<String> = text
            .match_indices("26C")
            .map(|(at, _)| text[at..].chars().take_while(char::is_ascii_alphanumeric).collect())
            .collect();
        assert!(!builds.is_empty(), "{rel} has no build check");
        assert!(builds.iter().all(|b| b == pin::M27_BUILD), "{rel}: {builds:?}, pin.rs says {}", pin::M27_BUILD);
    }
}
