//! Helpers shared by the apfs-edit tests.
#![allow(dead_code)]

use anathema_media::apfs_write::{mkfs, MemTree, Params};
use std::path::{Path, PathBuf};
use std::process::Command;

pub const T0: u64 = 1_700_000_000_000_000_000;

pub struct Tmp(pub PathBuf);
impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
pub fn tmpdir(tag: &str) -> Tmp {
    let base = std::env::var_os("APFS_EDIT_TMP").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    let d = base.join(format!("apfs-edit-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    Tmp(d)
}

/// Build an image from a MemTree into `path` (sparse).
pub fn build(path: &Path, blocks: u64, tree: &mut MemTree) {
    let f = std::fs::File::create(path).unwrap();
    f.set_len(blocks * 4096).unwrap();
    let p = Params { blocks, name: "Data".into(), vol_uuid: [7; 16], cont_uuid: [9; 16], time_ns: T0, sparse: true, preboot: None };
    mkfs(f, &p, tree).unwrap();
}

/// Linux CI installs the outside checkers, so a missing one fails there instead of skipping the check.
pub fn checkers_required() -> bool {
    cfg!(target_os = "linux") && std::env::var("CI").is_ok_and(|v| v == "true")
}

pub fn apfsck(path: &Path) {
    apfsck_with(path, "-cw");
}

pub fn apfsck_with(path: &Path, opts: &str) {
    let tool = std::env::var("APFSCK").unwrap_or_else(|_| "apfsck".into());
    if Command::new(&tool).arg("-v").output().is_err() {
        assert!(!checkers_required(), "CI: apfsck not found (set APFSCK)");
        return;
    }
    let out = Command::new(&tool).arg(opts).arg(path).output().unwrap();
    assert!(out.status.success(), "apfsck {opts} {}: {}{}", path.display(), String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
}
