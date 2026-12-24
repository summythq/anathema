//! anathema-started takes the loader's xstarted away at a shutdown in good order, and only then. Runs the script against
//! stand-ins for the macOS tools; the boot partition is a directory that "mounting" links into place.
#![cfg(unix)]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const STARTED: &str = include_str!("../../../tools/m27/r273/pipeline/guest/anathema-started.sh");

struct Mac(PathBuf);

impl Mac {
    /// `mark`: what the loader left in xstarted.
    fn new(name: &str, mark: &str) -> Mac {
        let dir = std::env::temp_dir().join(format!("anx-started-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("bin")).unwrap();
        fs::create_dir_all(dir.join("esp")).unwrap();
        let d = dir.display();
        for (tool, body) in [
            ("diskutil", "case $1 in info) ;; *) echo ' 1: EFI EFI 209.7 MB disk0s1' ;; esac".to_string()),
            ("plutil", "echo disk0s2".into()),
            // msdosfs is gone when nothing was mounted for a while ("idle"), and no kext is loaded once macOS shuts down
            (
                "mount_msdos",
                format!(
                    "[ ! -e {d}/down ] || [ -e {d}/msdosfs ] || exit 1\n[ ! -e {d}/mnt/anathema ] || exit 1\n\
                     case $* in *rdonly*) chmod 555 {d}/esp ;; *) chmod 755 {d}/esp ;; esac\n\
                     : > {d}/msdosfs; ln -s {d}/esp {d}/mnt/anathema"
                ),
            ),
            ("umount", format!("rm {d}/mnt/anathema 2>/dev/null")),
            ("sync", "exit 0".into()),
        ] {
            let p = dir.join("bin").join(tool);
            fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
            fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
        }
        let sh = STARTED
            .replace("PATH=/usr/bin:/bin:/usr/sbin:/sbin", &format!("PATH={d}/bin:/usr/bin:/bin"))
            .replace("M=/private/var/run/anathema-esp", &format!("M={d}/mnt"));
        fs::write(dir.join("job"), sh).unwrap();
        fs::write(dir.join("esp/xargs-safe.txt"), "-v").unwrap();
        fs::write(dir.join("esp/xstarted"), mark).unwrap();
        Mac(dir)
    }

    fn command(&self, what: &str) -> Command {
        let mut c = Command::new("/bin/sh");
        c.arg(self.0.join("job")).arg(what).stdout(Stdio::null()).stderr(Stdio::null());
        c
    }

    fn mounted(&self) -> bool {
        self.0.join("mnt/anathema").exists()
    }

    fn wait_mounted(&self) {
        let t = Instant::now();
        while !self.mounted() {
            assert!(t.elapsed() < Duration::from_secs(10), "the boot partition was never mounted");
            std::thread::sleep(Duration::from_millis(20));
        }
        // the traps are set right after
        std::thread::sleep(Duration::from_millis(300));
    }

    fn run(&self) -> Child {
        let c = self.command("run").spawn().unwrap();
        self.wait_mounted();
        c
    }

    /// A long session, then launchd's SIGTERM; what is left of the mark.
    fn shut_down(&self, mut job: Child) -> Option<String> {
        if !self.mounted() {
            let _ = fs::remove_file(self.0.join("msdosfs"));
        }
        fs::write(self.0.join("down"), "").unwrap();
        signal(&job, "TERM");
        assert!(job.wait().unwrap().success());
        fs::read_to_string(self.0.join("esp/xstarted")).ok()
    }
}

impl Drop for Mac {
    fn drop(&mut self) {
        let _ = fs::set_permissions(self.0.join("esp"), fs::Permissions::from_mode(0o755));
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn signal(job: &Child, name: &str) {
    assert!(Command::new("/bin/sh").arg("-c").arg(format!("kill -{name} {}", job.id())).status().unwrap().success());
}

#[test]
fn a_good_end_takes_the_mark_of_a_full_start() {
    for mark in ["1", "3"] {
        let m = Mac::new(&format!("good{mark}"), mark);
        let job = m.run();
        assert_eq!(fs::read_to_string(m.0.join("esp/xstarted")).unwrap(), mark, "a crash from here on has to leave it");
        assert_eq!(m.shut_down(job), None);
    }
}

#[test]
fn a_safe_start_keeps_the_count() {
    for mark in ["2", "4"] {
        let m = Mac::new(&format!("safe{mark}"), mark);
        let job = m.run();
        assert_eq!(m.shut_down(job).as_deref(), Some(mark));
    }
}

#[test]
fn by_hand() {
    let m = Mac::new("hand", "1");
    let job = m.run();
    assert!(m.command("safe").status().unwrap().success());
    assert_eq!(m.shut_down(job).as_deref(), Some("4"));

    let m = Mac::new("hand-full", "4");
    let job = m.run();
    assert!(m.command("full").status().unwrap().success());
    assert_eq!(m.shut_down(job), None);
}

#[test]
fn the_update_helper_gets_the_partition_and_gives_it_back() {
    let m = Mac::new("update", "1");
    let job = m.run();
    // what mac.rs of anathema-update does around an update
    assert!(Command::new(m.0.join("bin/umount")).status().unwrap().success());
    assert!(!m.mounted());
    signal(&job, "USR1");
    m.wait_mounted();
    assert_eq!(m.shut_down(job), None);
}

#[test]
fn nothing_to_do_without_the_file() {
    let m = Mac::new("none", "1");
    fs::remove_file(m.0.join("esp/xargs-safe.txt")).unwrap();
    assert!(m.command("run").status().unwrap().success());
    assert!(!m.mounted());
    assert_eq!(fs::read_to_string(m.0.join("esp/xstarted")).unwrap(), "1");
}
