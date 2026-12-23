//! The writer against real Linux block devices: loop devices over files. Everything runs the library's own flow with the
//! real handles; only the listing is made here, as the program's own never offers a loop device. Needs root.
#![cfg(target_os = "linux")]

mod device;

use anathema_flash::disks::{self, Disk};
use anathema_flash::flow::Env;
use anathema_flash::safety::Picked;
use anathema_flash::{identity, platform, Event};
use device::{assert_written, changed_nothing, say, skip, Files, DRIVE};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Mutex, MutexGuard};

fn alone() -> MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

fn run(cmd: &str, args: &[&str]) -> String {
    let o = Command::new(cmd).args(args).output().unwrap_or_else(|e| panic!("{cmd}: {e}"));
    assert!(o.status.success(), "{cmd} {args:?} failed: {}", String::from_utf8_lossy(&o.stderr));
    String::from_utf8_lossy(&o.stdout).trim().to_string()
}

/// A loop device, detached (and its mount let go) when it goes out of scope, also after a failure.
struct Loop {
    dev: String,
    mounted: Option<PathBuf>,
}

impl Drop for Loop {
    fn drop(&mut self) {
        if let Some(at) = &self.mounted {
            let _ = Command::new("umount").arg("-l").arg(at).output();
        }
        let _ = Command::new("losetup").args(["-d", &self.dev]).output();
    }
}

impl Loop {
    fn attach(file: &Path) -> Loop {
        Loop { dev: run("losetup", &["--find", "--show", "--partscan", file.to_str().unwrap()]), mounted: None }
    }

    fn name(&self) -> &str {
        self.dev.trim_start_matches("/dev/")
    }

    /// One MBR partition with a FAT file system, mounted, with a file on it. Gives the file.
    fn fill(&mut self, dir: &Path) -> PathBuf {
        run("sh", &["-c", &format!("echo 'start=2048, size=1228800, type=c' | sfdisk -q {}", self.dev)]);
        let part = format!("{}p1", self.dev);
        run("udevadm", &["settle"]);
        run("mkfs.vfat", &["-F", "32", &part]);
        let at = dir.join("mnt");
        std::fs::create_dir_all(&at).unwrap();
        run("mount", &[&part, at.to_str().unwrap()]);
        self.mounted = Some(at.clone());
        let file = at.join("keep.txt");
        std::fs::write(&file, b"somebody's file").unwrap();
        run("sync", &[]);
        file
    }

    /// What a listing would say of it, offered as removable. Mount points are read from /proc/mounts.
    fn disk(&self) -> Disk {
        let is = identity::of_sysfs(&Path::new("/sys/block").join(self.name()));
        let mounts = std::fs::read_to_string("/proc/mounts").unwrap();
        let volumes = mounts.lines().filter(|l| l.starts_with(&format!("{}p", self.dev))).filter_map(|l| l.split_whitespace().nth(1).map(String::from)).collect();
        Disk {
            id: self.name().into(),
            path: identity::path_of(Path::new("/dev/disk"), self.name(), &is),
            model: is.model,
            size: is.size,
            sector: 512,
            bus: "usb".into(),
            removable: true,
            serial: is.serial,
            attachment: is.attachment,
            volumes,
            ..Default::default()
        }
    }
}

fn env<'a>(list: &'a dyn Fn() -> Result<Vec<Disk>, String>) -> Env<'a> {
    let system = Env::system();
    Env { list, release: system.release, dest: system.dest, hold: system.hold }
}

fn front(dev: &str) -> Vec<u8> {
    device::read_at(&mut std::fs::File::open(dev).unwrap(), DRIVE, 0, 34 * 512)
}

fn setup() -> Option<(MutexGuard<'static, ()>, tempfile::TempDir, Files)> {
    if !platform::is_elevated() {
        skip("this is not root, so no loop device can be set up and written");
        return None;
    }
    if !Command::new("losetup").arg("--find").output().is_ok_and(|o| o.status.success()) {
        skip("losetup finds no loop device here");
        return None;
    }
    let lock = alone();
    let tmp = tempfile::tempdir().unwrap();
    let files = Files::in_dir(tmp.path());
    Some((lock, tmp, files))
}

fn backing(dir: &Path, name: &str) -> PathBuf {
    let p = dir.join(name);
    std::fs::File::create(&p).unwrap().set_len(DRIVE).unwrap();
    p
}

#[test]
fn a_device_with_a_mounted_volume_is_written_and_stays_written_after_reattaching() {
    let Some((_lock, tmp, files)) = setup() else { return };
    say("LINUX 1: a mounted FAT32 volume");
    let file = backing(tmp.path(), "a.img");
    let mut a = Loop::attach(&file);
    let kept = a.fill(tmp.path());
    let before = front(&a.dev);

    say(" the program itself neither lists nor writes a loop device");
    assert!(!disks::list().unwrap().iter().any(|d| d.id == a.name()));
    let (result, events) = files.write(&Env::system(), &a.disk(), false, &mut |_| {});
    assert_eq!(result.unwrap_err().code, "disk-gone");
    assert!(changed_nothing(&events));
    let fixed = || Ok(vec![Disk { removable: false, ..a.disk() }]);
    let (result, events) = files.write(&env(&fixed), &Disk { removable: false, ..a.disk() }, false, &mut |_| {});
    assert_eq!(result.unwrap_err().code, "internal-disk");
    assert!(changed_nothing(&events));
    assert_eq!(front(&a.dev), before);

    say(" a mounted volume the listing does not name keeps the device from being opened");
    let unnamed = || Ok(vec![Disk { volumes: vec![], ..a.disk() }]);
    let (result, events) = files.write(&env(&unnamed), &Disk { volumes: vec![], ..a.disk() }, false, &mut |_| {});
    assert_eq!(result.unwrap_err().code, "unmount");
    assert!(changed_nothing(&events));
    assert_eq!(std::fs::read(&kept).unwrap(), b"somebody's file");

    say(" hold, open, identity and geometry of the handle");
    let list = || Ok(vec![a.disk()]);
    let env = env(&list);
    let d = a.disk();
    say(format!("  path={} attachment={:?} volumes={:?}", d.path, d.attachment, d.volumes));
    assert_eq!(d.volumes.len(), 1);
    // released first: the program opens a block device exclusively
    (env.release)(&d).unwrap();
    let d = a.disk();
    let held = (env.hold)(&d).unwrap();
    held.still_there(&d).unwrap();
    let w = (env.dest)(&d).open(files.img.len() as u64).unwrap();
    assert_eq!(w.identity().unwrap(), d.identity());
    assert_eq!(w.geometry().unwrap(), (DRIVE, 512));
    drop((w, held));
    run("mount", &[&format!("{}p1", a.dev), a.mounted.as_ref().unwrap().to_str().unwrap()]);

    say(" the write with the copy of macOS");
    assert_written(&files.write(&env, &a.disk(), true, &mut |_| {}), true);
    files.check(&a.dev, DRIVE, true);
    say(" compared: image, pack and both tables are right");
    drop(a);
    let a = Loop::attach(&file);
    files.check(&a.dev, DRIVE, true);
    say(" detached, attached again and compared: still right");
}

#[test]
fn a_device_swapped_during_the_image_check_is_refused_and_left_alone() {
    let Some((_lock, tmp, files)) = setup() else { return };
    say("LINUX 2: another file on the same loop device during the check");
    let (first, second) = (backing(tmp.path(), "a.img"), backing(tmp.path(), "b.img"));
    let a = Loop::attach(&first);
    let picked = a.disk();
    let list = || Ok(vec![a.disk()]);
    let env = env(&list);
    let mut swapped = false;
    let (result, events) = files.write(&env, &picked, false, &mut |e| {
        if !swapped && matches!(e, Event::Step { id: "verify-image", .. }) {
            swapped = true;
            run("losetup", &["-d", &a.dev]);
            // udev can hold the device for a moment, and the detach is only done when it lets go
            let attach = || Command::new("losetup").args(["--partscan", &a.dev, second.to_str().unwrap()]).output().unwrap().status.success();
            assert!((0..50).any(|_| attach() || { std::thread::sleep(std::time::Duration::from_millis(200)); false }), "could not attach the second file");
            say(format!("  swapped: diskseq {} -> {}", picked.attachment, a.disk().attachment));
        }
    });
    assert!(swapped);
    assert_ne!(Picked::of(&a.disk()), Picked::of(&picked));
    assert_eq!(result.unwrap_err().code, "disk-changed");
    assert!(changed_nothing(&events));
    run("sync", &[]);
    assert!(std::fs::read(&second).unwrap().iter().all(|b| *b == 0), "the second device was changed");
    say("  the second device is untouched: every byte");
}

struct Holder(Child);
impl Drop for Holder {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn a_volume_another_process_keeps_open_is_refused_until_it_lets_go() {
    let Some((_lock, tmp, files)) = setup() else { return };
    say("LINUX 3: a file on the volume held open by another process");
    let file = backing(tmp.path(), "busy.img");
    let mut a = Loop::attach(&file);
    let kept = a.fill(tmp.path());
    let mut holder = Holder(Command::new("sh").args(["-c", "exec 3<\"$0\"; echo open; exec sleep 900"]).arg(&kept).stdout(Stdio::piped()).spawn().unwrap());
    let mut line = String::new();
    BufReader::new(holder.0.stdout.take().unwrap()).read_line(&mut line).unwrap();
    assert_eq!(line.trim(), "open");
    let list = || Ok(vec![a.disk()]);
    let env = env(&list);
    let (result, events) = files.write(&env, &a.disk(), false, &mut |_| {});
    assert_eq!(result.unwrap_err().code, "unmount");
    assert!(changed_nothing(&events));
    assert_eq!(std::fs::read(&kept).unwrap(), b"somebody's file");
    drop(holder);
    assert_written(&files.write(&env, &a.disk(), false, &mut |_| {}), false);
    files.check(&a.dev, DRIVE, false);
    say(" written once the other process let go");
}

#[test]
fn a_blank_device_is_written() {
    let Some((_lock, tmp, files)) = setup() else { return };
    say("LINUX 4: a blank device, no partition table and no volume");
    let file = backing(tmp.path(), "blank.img");
    let a = Loop::attach(&file);
    let list = || Ok(vec![a.disk()]);
    let env = env(&list);
    assert_written(&files.write(&env, &a.disk(), true, &mut |_| {}), true);
    files.check(&a.dev, DRIVE, true);
    drop(a);
    let a = Loop::attach(&file);
    files.check(&a.dev, DRIVE, true);
    say(" written, and still right after reattaching");
}
