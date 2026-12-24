#![cfg(unix)]
//! The repair of a home made by an older installer, in a temp folder as the user who runs the test.
use anathema_update::home::{repair, repair_all, repair_once};
use anathema_update::state::Paths;
use std::cell::Cell;
use std::fs;
use std::os::unix::fs::{symlink, MetadataExt, PermissionsExt};
use std::path::Path;

fn uid() -> u32 {
    unsafe { libc::getuid() }
}

fn dir(p: &Path, mode: u32) {
    fs::create_dir_all(p).unwrap();
    chmod(p, mode);
}

fn chmod(p: &Path, mode: u32) {
    fs::set_permissions(p, fs::Permissions::from_mode(mode)).unwrap();
}

fn mode(p: impl AsRef<Path>) -> u32 {
    fs::symlink_metadata(p).unwrap().mode() & 0o7777
}

/// What installers up to 2026-12 left after a first login: no Movies, Music, Pictures or Public.
fn old_home(root: &Path) -> std::path::PathBuf {
    let h = root.join("Users/ada");
    dir(&h, 0o755);
    dir(&h.join("Library"), 0o755);
    for d in ["Preferences", "Caches", "Application Support", "Safari"] {
        dir(&h.join("Library").join(d), 0o755);
    }
    dir(&h.join("Library/Containers"), 0o700);
    for d in ["Desktop", "Documents", "Downloads"] {
        dir(&h.join(d), 0o700);
    }
    h
}

#[test]
fn closes_what_the_installer_left_open_and_makes_what_it_left_out() {
    let t = tempfile::tempdir().unwrap();
    let h = old_home(t.path());
    fs::write(h.join("Library/Safari/History.db"), b"x").unwrap();
    chmod(&h.join("Library/Safari/History.db"), 0o644);
    dir(&h.join("mine"), 0o755);
    let r = repair(&t.path().join("Users"), "ada", uid()).unwrap();
    assert!(r.failed.is_empty(), "{r:?}");
    assert_eq!(mode(&h), 0o750);
    for d in ["Library", "Library/Preferences", "Library/Caches", "Library/Containers", "Desktop", "Movies", "Music", "Pictures"] {
        assert_eq!(mode(h.join(d)), 0o700, "{d}");
    }
    assert_eq!(mode(h.join("Public")), 0o755);
    assert_eq!(mode(h.join("Public/Drop Box")), 0o733);
    assert_eq!(mode(h.join("Pictures/.localized")), 0o644);
    // not ours, or below a folder of ours: as they were
    for d in ["mine", "Library/Application Support", "Library/Safari"] {
        assert_eq!(mode(h.join(d)), 0o755, "{d}");
    }
    assert_eq!(mode(h.join("Library/Safari/History.db")), 0o644);
    assert!(r.changed.contains(&"~ 755 -> 750".to_string()) && r.changed.contains(&"~/Library 755 -> 700".to_string()), "{r:?}");
    assert!(repair(&t.path().join("Users"), "ada", uid()).unwrap().changed.is_empty());
}

/// An installed 0.1.2 after a login: the photo library's program made Pictures, open to every account.
#[test]
fn closes_the_folders_programs_made_because_the_installer_had_not() {
    let t = tempfile::tempdir().unwrap();
    let h = old_home(t.path());
    for d in ["Desktop", "Documents", "Downloads"] {
        chmod(&h.join(d), 0o755);
    }
    for d in ["Pictures", "Music", "Pictures/Photos Library.photoslibrary"] {
        dir(&h.join(d), 0o755);
    }
    let r = repair(&t.path().join("Users"), "ada", uid()).unwrap();
    for d in ["Desktop", "Documents", "Downloads", "Music", "Pictures"] {
        assert_eq!(mode(h.join(d)), 0o700, "{d}");
        assert!(r.changed.contains(&format!("~/{d} 755 -> 700")), "{r:?}");
    }
    assert_eq!(mode(h.join("Pictures/Photos Library.photoslibrary")), 0o755);
}

#[test]
fn a_choice_of_the_user_stays() {
    let t = tempfile::tempdir().unwrap();
    let h = old_home(t.path());
    chmod(&h, 0o711);
    chmod(&h.join("Library"), 0o750);
    chmod(&h.join("Documents"), 0o711);
    dir(&h.join("Pictures"), 0o775);
    dir(&h.join("Public"), 0o700);
    repair(&t.path().join("Users"), "ada", uid()).unwrap();
    assert_eq!((mode(&h), mode(h.join("Library")), mode(h.join("Documents")), mode(h.join("Pictures")), mode(h.join("Public"))), (0o711, 0o750, 0o711, 0o775, 0o700));
}

/// The user owns the home, the repair runs as root: a link in it must not lead anywhere.
#[test]
fn follows_no_links() {
    let t = tempfile::tempdir().unwrap();
    let h = old_home(t.path());
    let out = t.path().join("outside");
    dir(&out, 0o755);
    fs::rename(h.join("Library"), t.path().join("lib")).unwrap();
    symlink(&out, h.join("Library")).unwrap();
    symlink(&out, h.join("Pictures")).unwrap();
    symlink(t.path().join("nowhere"), h.join("Music")).unwrap();
    let r = repair(&t.path().join("Users"), "ada", uid()).unwrap();
    assert_eq!(mode(&out), 0o755);
    assert_eq!(fs::read_dir(&out).unwrap().count(), 0);
    assert!(!t.path().join("nowhere").exists());
    assert!(r.failed.iter().any(|f| f.starts_with("~/Library:")), "{r:?}");

    symlink(&h, t.path().join("Users/link")).unwrap();
    assert!(repair(&t.path().join("Users"), "link", uid()).is_err());
}

#[test]
fn someone_elses_home_is_left_alone() {
    let t = tempfile::tempdir().unwrap();
    let h = old_home(t.path());
    assert!(repair(&t.path().join("Users"), "ada", uid() + 1).is_err());
    assert_eq!((mode(&h), mode(h.join("Library"))), (0o755, 0o755));
}

#[test]
fn runs_once_and_says_so() {
    let t = tempfile::tempdir().unwrap();
    let h = old_home(t.path());
    dir(&t.path().join("Library/Anathema"), 0o755);
    let paths = Paths::new(t.path());
    // no account yet: nothing done, and the next start tries again
    repair_once(&paths, uid(), &|_| None);
    assert_eq!(mode(&h), 0o755);
    let asked = Cell::new(0);
    let home_of = |_| {
        asked.set(asked.get() + 1);
        Some("/Users/ada".to_string())
    };
    repair_once(&paths, uid(), &home_of);
    assert_eq!((mode(&h), mode(h.join("Library"))), (0o750, 0o700));
    let log = fs::read_to_string(paths.log()).unwrap();
    assert!(log.contains("home rights of ada: ~ 755 -> 750, ") && log.contains("~/Library 755 -> 700") && log.contains("~/Pictures made"), "{log}");
    // the user opens it again: their choice from now on
    chmod(&h, 0o755);
    chmod(&h.join("Pictures"), 0o755);
    repair_once(&paths, uid(), &home_of);
    assert_eq!((mode(&h), mode(h.join("Pictures")), asked.get()), (0o755, 0o755, 1));
}

/// Accounts are found by the folders they own in /Users, and each has a mark of its own.
#[test]
fn every_account_has_its_own_mark() {
    let t = tempfile::tempdir().unwrap();
    let h = old_home(t.path());
    dir(&t.path().join("Library/Anathema"), 0o755);
    let paths = Paths::new(t.path());
    let home_of = |u| (u == uid()).then(|| "/Users/ada".to_string());
    // an account made earlier was done long ago
    fs::write(paths.home_repaired(uid() + 1), b"1\n").unwrap();
    // everybody below the first account belongs to macOS
    repair_all(&paths, uid() + 1, &home_of);
    assert_eq!(mode(&h), 0o755);
    repair_all(&paths, uid(), &home_of);
    assert_eq!((mode(&h), mode(h.join("Library")), paths.home_repaired(uid()).exists()), (0o750, 0o700, true));
    chmod(&h, 0o755);
    repair_all(&paths, uid(), &home_of);
    assert_eq!(mode(&h), 0o755);
}

/// A link in /Users is nobody's home, and an account without a record is left for the next start.
#[test]
fn links_and_folders_without_an_account_are_left_alone() {
    let t = tempfile::tempdir().unwrap();
    let h = old_home(t.path());
    dir(&t.path().join("Library/Anathema"), 0o755);
    let paths = Paths::new(t.path());
    repair_all(&paths, uid(), &|_| None);
    assert!(mode(&h) == 0o755 && !paths.home_repaired(uid()).exists());
    fs::rename(&h, t.path().join("outside")).unwrap();
    symlink(t.path().join("outside"), &h).unwrap();
    repair_all(&paths, uid(), &|_| Some("/Users/ada".into()));
    assert!(mode(t.path().join("outside")) == 0o755 && !paths.home_repaired(uid()).exists());
}

#[test]
fn a_home_elsewhere_is_left_alone() {
    let t = tempfile::tempdir().unwrap();
    dir(&t.path().join("Library/Anathema"), 0o755);
    let paths = Paths::new(t.path());
    for h in ["/Volumes/x/ada", "/Users/../etc", "/Users/a/b", "/Users/..", "/Users/Shared"] {
        repair_once(&paths, uid(), &|_| Some(h.into()));
        assert!(fs::read_to_string(paths.log()).unwrap().contains("left alone"), "{h}");
        assert!(fs::remove_file(paths.home_repaired(uid())).is_ok(), "{h}");
        fs::remove_file(paths.log()).unwrap();
    }
}

/// `ls -le` must show what it shows for a new account on macOS 27.3.
#[cfg(target_os = "macos")]
#[test]
fn the_access_control_lists_are_a_new_homes() {
    let t = tempfile::tempdir().unwrap();
    let h = old_home(t.path());
    let r = repair(&t.path().join("Users"), "ada", uid()).unwrap();
    assert!(r.failed.is_empty(), "{r:?}");
    let acl = |p: &Path| -> Vec<String> {
        let o = std::process::Command::new("/bin/ls").arg("-lde").arg(p).output().unwrap();
        String::from_utf8(o.stdout).unwrap().lines().skip(1).map(|l| l.trim().to_string()).collect()
    };
    let keep = "0: group:everyone deny delete";
    for d in ["", "Library", "Library/Preferences", "Desktop", "Documents", "Downloads", "Music", "Pictures", "Public"] {
        assert_eq!(acl(&h.join(d)), [keep], "{d}");
    }
    assert!(acl(&h.join("Movies")).is_empty() && acl(&h.join("Library/Caches")).is_empty());
    let me = String::from_utf8(std::process::Command::new("/usr/bin/id").arg("-un").output().unwrap().stdout).unwrap();
    let drop = format!("1: user:{} allow list,add_file,search,delete,add_subdirectory,delete_child,readattr,writeattr,readextattr,writeextattr,readsecurity,writesecurity,chown,file_inherit,directory_inherit", me.trim());
    assert_eq!(acl(&h.join("Public/Drop Box")), [keep.to_string(), drop]);
}
