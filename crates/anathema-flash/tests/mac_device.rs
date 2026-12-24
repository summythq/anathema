//! A drive is not a file: on a Mac it refuses the flush that files take, and writing one then failed at the very end.
//! This writes to a real block device, a disk image attached without mounting it.
#![cfg(target_os = "macos")]

#[allow(dead_code)]
mod device;

use anathema_flash::disks::{self, Disk};
use anathema_flash::flow::{self, Env};
use anathema_flash::write::{Dest, Device};
use anathema_flash::{identity, platform};
use device::{assert_written, changed_nothing, Files, DRIVE};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::Command;

struct Attached(String);
impl Drop for Attached {
    fn drop(&mut self) {
        let _ = Command::new("/usr/bin/hdiutil").args(["detach", "-force", &self.0]).output();
    }
}

#[test]
fn what_is_written_to_a_drive_can_be_flushed_and_read_back() {
    let t = tempfile::tempdir().unwrap();
    let image = t.path().join("drive.img");
    std::fs::File::create(&image).unwrap().set_len(8 << 20).unwrap();
    let o = Command::new("/usr/bin/hdiutil").args(["attach", "-nomount", "-imagekey", "diskimage-class=CRawDiskImage"]).arg(&image).output().unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let dev = Attached(String::from_utf8_lossy(&o.stdout).split_whitespace().next().unwrap().to_string());
    let raw = dev.0.replace("/dev/disk", "/dev/rdisk");
    let mut f = platform::open_for_write(raw.as_ref(), true).unwrap();
    assert_eq!(platform::geometry(&f).unwrap(), (8 << 20, 512));
    f.write_all(&[0xA5; 1 << 20]).unwrap();
    platform::flush_to_media(&f).unwrap();
    f.seek(SeekFrom::Start(0)).unwrap();
    let mut back = vec![0; 1 << 20];
    f.read_exact(&mut back).unwrap();
    assert!(back.iter().all(|b| *b == 0xA5));
}

// ---- the app's way: `authopen`. The owner of an attached image needs no password for it, so Apple's own runs here ----

fn attach(image: &Path) -> Attached {
    let o = Command::new("/usr/bin/hdiutil").args(["attach", "-nomount", "-imagekey", "diskimage-class=CRawDiskImage"]).arg(image).output().unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    Attached(String::from_utf8_lossy(&o.stdout).split_whitespace().next().unwrap().to_string())
}

fn blank(dir: &Path, name: &str) -> PathBuf {
    let image = dir.join(name);
    std::fs::File::create(&image).unwrap().set_len(DRIVE).unwrap();
    image
}

impl Attached {
    fn id(&self) -> String {
        self.0.trim_start_matches("/dev/").to_string()
    }
    fn raw(&self) -> String {
        format!("/dev/r{}", self.id())
    }
}

/// The attached image `id` as the listing would show a stick: `diskutil` lists no images among the physical drives.
fn as_listed(id: &str) -> Option<Disk> {
    let media = identity::attached().unwrap().into_iter().find(|m| m.name == id)?;
    Some(Disk {
        id: id.into(),
        path: format!("/dev/r{id}"),
        model: disks::media_name(id).unwrap(),
        size: DRIVE,
        sector: 512,
        bus: "usb".into(),
        removable: true,
        serial: media.serial,
        attachment: format!("{:x}", media.entry),
        ..Default::default()
    })
}

/// `write_disk` on the image `id` through `program`, with `release` run where the drive is unmounted. Gives the listing
/// entry that was picked, the result and the events.
fn write_through(files: &Files, id: &str, program: &Path, copy: bool, release: &dyn Fn(&Disk), on: &mut (dyn FnMut(&anathema_flash::Event) + Send)) -> (Result<(), anathema_flash::event::Failure>, Vec<anathema_flash::Event>) {
    let picked = as_listed(id).expect("the image is not attached");
    let list = || Ok(as_listed(id).into_iter().collect());
    let free = |d: &Disk| {
        disks::release(d)?;
        release(d);
        Ok(())
    };
    let dest = |d: &Disk| -> Box<dyn Dest> { Box::new(Device { disk: d.clone(), authopen: Some(program.to_path_buf()) }) };
    let env = Env { list: &list, release: &free, dest: &dest, hold: &flow::hold_nothing };
    files.write(&env, &picked, copy, on)
}

fn untouched(raw: &str) -> bool {
    device::read_at(&mut std::fs::File::open(raw).unwrap(), DRIVE, 0, 4 << 20).iter().all(|b| *b == 0)
}

#[test]
fn a_drive_opened_through_authopen_is_written_with_and_without_the_copy() {
    let t = tempfile::tempdir().unwrap();
    let files = Files::in_dir(t.path());
    for copy in [false, true] {
        let dev = attach(&blank(t.path(), &format!("drive{copy}.img")));
        assert_written(&write_through(&files, &dev.id(), platform::AUTHOPEN.as_ref(), copy, &|_| {}, &mut |_| {}), copy);
        files.check(&dev.raw(), DRIVE, copy);
    }
}

#[test]
fn a_drive_swapped_for_another_is_refused_through_authopen() {
    let t = tempfile::tempdir().unwrap();
    let files = Files::in_dir(t.path());
    let (a, b) = (blank(t.path(), "a.img"), blank(t.path(), "b.img"));
    // during the image check, and after the last listing, right before the drive is opened
    for before_open in [false, true] {
        let first = std::sync::Mutex::new(Some(attach(&a)));
        let second = std::sync::Mutex::new(None);
        let id = first.lock().unwrap().as_ref().unwrap().id();
        let swap = || {
            drop(first.lock().unwrap().take());
            // most of the time it gets the name the first one had
            *second.lock().unwrap() = Some(attach(&b));
        };
        let (result, events) = write_through(
            &files,
            &id,
            platform::AUTHOPEN.as_ref(),
            false,
            &|_| {
                if before_open {
                    swap();
                }
            },
            &mut |e| {
                if !before_open && matches!(e, anathema_flash::Event::Step { id: "verify-image", .. }) {
                    swap();
                }
            },
        );
        let code = result.unwrap_err().code;
        assert!(code == "disk-changed" || code == "disk-gone", "{before_open}: {code}");
        assert!(changed_nothing(&events));
        assert!(untouched(&second.lock().unwrap().as_ref().unwrap().raw()), "{before_open}: the second drive was written");
    }
}

/// A program in `authopen`'s place.
fn stand_in(dir: &Path, name: &str, script: &str) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let path = dir.join(name);
    std::fs::write(&path, script).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path
}

#[test]
fn what_authopen_refuses_is_said_and_nothing_is_written() {
    let t = tempfile::tempdir().unwrap();
    let files = Files::in_dir(t.path());
    let dev = attach(&blank(t.path(), "drive.img"));
    // what Apple's sends: two bytes of errno on the socket that is its standard output, and words on standard error
    let refuses = |name: &str, errno: &str, said: &str| stand_in(t.path(), name, &format!("#!/bin/sh\nprintf '\\000\\{errno}'\necho \"{said}\" >&2\nexit 1\n"));
    for (program, code, words) in [
        (refuses("cancel", "015", "AuthorizationCopyRights failed: The authorization was canceled by the user."), "admin", "canceled by the user"),
        (refuses("password", "015", "AuthorizationCopyRights failed: The authorization was denied."), "admin", "was denied"),
        (refuses("privacy", "001", "authopen: couldn't open /dev/rdisk9: Operation not permitted"), "privacy", "Privacy & Security"),
        (refuses("busy", "020", "authopen: couldn't open /dev/rdisk9: Resource busy"), "unmount", "Resource busy"),
        (stand_in(t.path(), "dies", "#!/bin/sh\nexit 3\n"), "io", "gave no drive"),
    ] {
        let (result, events) = write_through(&files, &dev.id(), &program, false, &|_| {}, &mut |_| {});
        let f = result.unwrap_err();
        assert_eq!(f.code, code, "{}", f.text);
        assert!(f.hint.contains(words) || f.details.contains(words), "{} {}", f.hint, f.details);
        assert!(changed_nothing(&events));
        assert!(untouched(&dev.raw()));
    }
}

/// Whatever descriptor comes back, the checks on it are the ones of a drive this process opened itself.
#[test]
fn a_descriptor_of_another_drive_is_refused() {
    let t = tempfile::tempdir().unwrap();
    let files = Files::in_dir(t.path());
    let (picked, other) = (attach(&blank(t.path(), "picked.img")), attach(&blank(t.path(), "other.img")));
    let script = format!(
        "#!/usr/bin/python3\nimport array, os, socket\nfd = os.open('{}', os.O_RDWR)\nsocket.socket(fileno=1).sendmsg([bytes(2)], [(socket.SOL_SOCKET, socket.SCM_RIGHTS, array.array('i', [fd]))])\n",
        other.raw()
    );
    let (result, events) = write_through(&files, &picked.id(), &stand_in(t.path(), "wrong", &script), false, &|_| {}, &mut |_| {});
    assert_eq!(result.unwrap_err().code, "disk-changed");
    assert!(changed_nothing(&events));
    assert!(untouched(&picked.raw()) && untouched(&other.raw()));
}
