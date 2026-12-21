//! The three jobs every front end runs, as the CLI names them:
//!   `disks`  list the drives and say which may be written
//!   `fetch`  get the signed image (no privileges needed)
//!   `write`  write it to the picked drive and check it (administrator)
//! The functions take what they touch from the system through `Env`, so tests can put fakes in its place.

use crate::disks::{self, Disk};
use crate::download::{self, Source};
use crate::event::{Event, Failure, Sink};
use crate::safety::{self, Picked, Policy, Refusal};
use crate::write::{self, Dest, Device};
use crate::NEXT_STEPS;
use std::path::{Path, PathBuf};

pub struct Env<'a> {
    pub list: &'a dyn Fn() -> Result<Vec<Disk>, String>,
    pub release: &'a dyn Fn(&Disk) -> Result<(), String>,
    pub dest: &'a dyn Fn(&Disk) -> Box<dyn Dest>,
    /// Keeps hold of the picked drive while the image is checked (`Held`).
    pub hold: &'a dyn Fn(&Disk) -> Result<Box<dyn Held>, String>,
}

/// A handle on the picked drive, taken before the image check and asked again before anything on the drive is changed.
/// It answers only while the drive it was taken on stays plugged in, also when the same stick or one that looks the
/// same (serial number, model, size) comes back: that one is a new device, and a handle never moves to a new device.
/// This is what catches a swap where the attachment does not change (Windows, see `identity::Identity::attachment`).
pub trait Held {
    /// Ok while the drive it was taken on is still plugged in and is the one at `d.path`.
    fn still_there(&self, d: &Disk) -> Result<(), String>;
}

struct Nothing;
impl Held for Nothing {
    fn still_there(&self, _: &Disk) -> Result<(), String> {
        Ok(())
    }
}

/// For systems whose attachment changes with every plug-in (Linux `diskseq`, the macOS registry entry), and for tests.
pub fn hold_nothing(_: &Disk) -> Result<Box<dyn Held>, String> {
    Ok(Box::new(Nothing))
}

#[cfg(windows)]
fn system_hold(d: &Disk) -> Result<Box<dyn Held>, String> {
    struct Handle(std::fs::File, String);
    impl Held for Handle {
        fn still_there(&self, d: &Disk) -> Result<(), String> {
            if d.path != self.1 {
                return Err("it has another device path now".into());
            }
            // Once a drive is pulled, its disk driver fails every request on the handles still open to it, and those
            // handles stay with the removed device when it comes back ("Handling an IRP_MN_SURPRISE_REMOVAL Request",
            // learn.microsoft.com/windows-hardware/drivers/kernel/handling-an-irp-mn-surprise-removal-request).
            crate::identity::of_handle(&self.0).map(|_| ()).map_err(|e| format!("it was unplugged ({e})"))
        }
    }
    use std::os::windows::fs::OpenOptionsExt;
    // no access to what is on it (CreateFileW with dwDesiredAccess 0), so it is no administrator's handle and does not
    // stand in the way of the writer's
    let f = std::fs::OpenOptions::new().access_mode(0).share_mode(3).open(&d.path).map_err(|e| e.to_string())?;
    Ok(Box::new(Handle(f, d.path.clone())))
}

#[cfg(not(windows))]
use hold_nothing as system_hold;

fn system_dest(d: &Disk) -> Box<dyn Dest> {
    Box::new(Device { disk: d.clone() })
}

impl Env<'static> {
    pub fn system() -> Env<'static> {
        #[cfg(debug_assertions)]
        if let Some(p) = std::env::var_os("ANATHEMA_FLASH_FAKE_DISK").filter(|v| !v.is_empty()) {
            return fake_env(PathBuf::from(p));
        }
        Env { list: &disks::list, release: &disks::release, dest: &system_dest, hold: &system_hold }
    }
}

/// Debug builds only (the release binary has no such switch): `ANATHEMA_FLASH_FAKE_DISK=/path/file` makes the one
/// drive of this machine a plain file, so the apps and the TUI can be driven end to end in CI without hardware or
/// administrator rights. A path that is not a plain file (or does not exist yet) is ignored, so it cannot name a device.
#[cfg(debug_assertions)]
fn fake_env(path: PathBuf) -> Env<'static> {
    fn fake_path() -> Option<PathBuf> {
        let p = PathBuf::from(std::env::var_os("ANATHEMA_FLASH_FAKE_DISK")?);
        match std::fs::symlink_metadata(&p) {
            Ok(m) if m.file_type().is_file() => Some(p),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Some(p),
            _ => None,
        }
    }
    fn list() -> Result<Vec<Disk>, String> {
        let p = fake_path().ok_or("ANATHEMA_FLASH_FAKE_DISK must name a plain file")?;
        Ok(vec![Disk {
            id: "testfile".into(),
            path: p.display().to_string(),
            model: "Test drive (file)".into(),
            size: 16_000_000_000,
            bus: "usb".into(),
            removable: true,
            serial: "TEST-FILE".into(),
            attachment: "1".into(),
            ..Default::default()
        }])
    }
    fn dest(d: &Disk) -> Box<dyn Dest> {
        Box::new(fake::Stick { path: fake_path().expect("checked by list"), identity: d.identity() })
    }
    let _ = path;
    Env { list: &list, release: &|_| Ok(()), dest: &dest, hold: &hold_nothing }
}

/// The file of `ANATHEMA_FLASH_FAKE_DISK` with the identity of a drive.
#[cfg(debug_assertions)]
mod fake {
    use crate::identity::Identity;
    use crate::write::{Dest, FileDest, Target};
    use std::io::{self, Read, Write};

    pub struct Stick {
        pub path: std::path::PathBuf,
        pub identity: Identity,
    }

    impl Dest for Stick {
        fn is_device(&self) -> bool {
            false
        }
        fn name(&self) -> String {
            self.path.display().to_string()
        }
        fn open(&self, len: u64) -> io::Result<Box<dyn Target>> {
            Ok(Box::new(Open(FileDest { path: self.path.clone() }.open(len)?, self.identity.clone())))
        }
    }

    struct Open(Box<dyn Target>, Identity);

    impl Read for Open {
        fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
            self.0.read(b)
        }
    }
    impl Write for Open {
        fn write(&mut self, b: &[u8]) -> io::Result<usize> {
            self.0.write(b)
        }
        fn flush(&mut self) -> io::Result<()> {
            self.0.flush()
        }
    }
    impl Target for Open {
        fn identity(&self) -> Result<Identity, String> {
            Ok(self.1.clone())
        }
        fn sync(&mut self) -> io::Result<()> {
            self.0.sync()
        }
        fn to_start(&mut self) -> io::Result<()> {
            self.0.to_start()
        }
    }
}

/// Emits one `disk` event per drive with `ok` (may be written) and, when not, `reason` (a refusal code) and `why`.
/// `confirm` is what the person has to type to agree to the erase.
pub fn list_disks(env: &Env, policy: &Policy, out: &mut dyn Sink) -> Result<(), Failure> {
    let all = (env.list)().map_err(|e| Failure::new("disks", format!("Could not list the drives: {e}"), "Run it again, or as administrator."))?;
    for d in &all {
        let mut v = d.json();
        v["confirm"] = safety::confirm_text(&all, d).into();
        match safety::check_among(&all, d, policy) {
            Ok(()) => v["ok"] = true.into(),
            Err(r) => {
                v["ok"] = false.into();
                v["reason"] = r.code().into();
                v["why"] = r.text().into();
            }
        }
        out.emit(Event::Disk { disk: v });
    }
    Ok(())
}

pub fn refuse(r: Refusal) -> Failure {
    Failure::new(r.code(), r.text(), r.hint())
}

/// Signed sums, then the image. `version` None asks GitHub for the newest installer release; `base` is a folder or URL
/// that replaces the release address (offline copies, tests).
pub fn fetch(version: Option<&str>, base: Option<&str>, cache: &Path, out: &mut dyn Sink) -> Result<download::Fetched, Failure> {
    let version = match version {
        Some(v) => v.to_string(),
        None => download::latest_version().map_err(|e| Failure::new("release", e, "Check your internet connection."))?,
    };
    let mut src = Source::release(&version);
    if let Some(b) = base {
        src.base = if b.ends_with('/') || !b.starts_with("http") { b.to_string() } else { format!("{b}/") };
    }
    let f = download::fetch(&src, cache, out).map_err(|e| Failure::new("fetch", e, "Check your internet connection and try again."))?;
    out.emit(Event::Fetched { path: f.path.display().to_string(), sha256: f.sha256.clone(), version: f.version.clone() });
    Ok(f)
}

pub struct WriteRequest<'a> {
    pub image: &'a Path,
    pub sha256: &'a str,
    pub picked: Picked,
    /// what the person typed to agree to the erase
    pub confirm: &'a str,
    pub policy: Policy,
}

/// Check the image, then the gate, unmount, open, write, read back. Checking the image takes minutes, in which drives
/// come and go, so it is over before the drive is looked up. Nothing the front end said earlier is trusted, and neither
/// is the name after the gate: what was opened is compared with what was picked before anything on it is changed.
pub fn write_disk(env: &Env, req: &WriteRequest, out: &mut dyn Sink) -> Result<(), Failure> {
    // taken before the image check, which is when sticks get swapped; nothing on the drive is changed by it
    let held = (env.list)().map_err(|e| format!("listing the drives: {e}")).and_then(|all| {
        let d = all.iter().find(|d| Picked::of(d) == req.picked).ok_or("the drive picked is not plugged in")?;
        (env.hold)(d)
    });
    let image = write::check_image(req.image, req.sha256, out)?;
    out.emit(Event::Step { id: "disks", title: "Checking the drive".into() });
    let fresh = (env.list)().map_err(|e| Failure::new("disks", format!("Could not list the drives: {e}"), "Run it again as administrator."))?;
    // now the length of what goes on the drive is known, not only that of the file
    let policy = Policy { image_len: req.policy.image_len.max(image.raw_len), ..req.policy };
    let d = safety::gate(&fresh, &req.picked, req.confirm, &policy).map_err(refuse)?;
    // a second look at the one drive chosen: a system disk is never written, whatever `gate` was told
    if d.system {
        return Err(refuse(Refusal::System));
    }
    let still = |out: &mut dyn Sink| match &held {
        Ok(h) => h.still_there(d).map_err(|e| {
            out.emit(Event::Log(format!("the drive picked is not the one plugged in now: {e}")));
            refuse(Refusal::Changed)
        }),
        Err(e) => {
            out.emit(Event::Log(format!("the drive picked could not be held during the image check: {e}")));
            Err(refuse(Refusal::Changed))
        }
    };
    still(out)?;
    out.emit(Event::Step { id: "unmount", title: "Freeing the drive".into() });
    let busy = |e: String| Failure::new("unmount", format!("Could not free the drive: {e}"), "Close any window showing it, then try again.");
    (env.release)(d).map_err(busy)?;
    let dest = (env.dest)(d);
    let mut open = write::open(&image, dest.as_ref())?;
    match open.identity() {
        Ok(is) if is == d.identity() => {}
        Ok(_) => return Err(refuse(Refusal::Changed)),
        Err(e) => {
            out.emit(Event::Log(format!("which drive was opened could not be read: {e}")));
            return Err(refuse(Refusal::Unidentified));
        }
    }
    // asked again now that the writer's handle is open: the held drive was there all along, so that is what was opened
    still(out)?;
    open.clear().map_err(|e| busy(e.to_string()))?;
    write::write_open(req.image, &image, dest.as_ref(), open, out)?;
    out.emit(Event::Next(NEXT_STEPS.iter().map(|s| s.to_string()).collect()));
    out.emit(Event::Done);
    Ok(())
}

/// Same as `write_disk` for a plain file (CI, tests, and making a copy of the image): no drive, no gate.
pub fn write_file(image: &Path, sha256: &str, to: &Path, out: &mut dyn Sink) -> Result<(), Failure> {
    let dest = write::FileDest { path: to.to_path_buf() };
    write::write_verified(image, sha256, &dest, out)?;
    out.emit(Event::Done);
    Ok(())
}
