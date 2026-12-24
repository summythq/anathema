//! The three jobs every front end runs, as the CLI names them:
//!   `disks`  list the drives and say which may be written
//!   `fetch`  get the signed image (no privileges needed)
//!   `write`  write it to the picked drive and check it (administrator)
//! The functions take what they touch from the system through `Env`, so tests can put fakes in its place.

use crate::disks::{self, Disk};
use crate::download::{self, Source};
use crate::event::{Event, Failure, Sink};
use crate::macos;
use crate::texts;
use crate::safety::{self, Picked, Policy, Refusal};
use crate::write::{self, Dest, Device};
use crate::NEXT_STEPS;
use anathema_mediapack::Manifest;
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
    Box::new(Device { disk: d.clone(), authopen: None })
}

#[cfg(target_os = "macos")]
fn authorized_dest(d: &Disk) -> Box<dyn Dest> {
    Box::new(Device { disk: d.clone(), authopen: Some(crate::platform::AUTHOPEN.into()) })
}

impl Env<'static> {
    pub fn system() -> Env<'static> {
        #[cfg(debug_assertions)]
        if let Some(p) = std::env::var_os("ANATHEMA_FLASH_FAKE_DISK").filter(|v| !v.is_empty()) {
            return fake_env(PathBuf::from(p));
        }
        Env { list: &disks::list, release: &disks::release, dest: &system_dest, hold: &system_hold }
    }

    /// `system` for a writer without rights of its own, as the Mac app runs it: the drive is opened through `authopen`.
    /// The same on other systems.
    pub fn system_authorized() -> Env<'static> {
        let env = Env::system();
        #[cfg(target_os = "macos")]
        {
            #[cfg(debug_assertions)]
            if std::env::var_os("ANATHEMA_FLASH_FAKE_DISK").is_some_and(|v| !v.is_empty()) {
                return env;
            }
            return Env { dest: &authorized_dest, ..env };
        }
        #[allow(unreachable_code)]
        env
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
            sector: 512,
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
    use std::io::{self, Read, Seek, SeekFrom, Write};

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
        fn open_sized(&self, len: u64) -> io::Result<Box<dyn Target>> {
            Ok(Box::new(Open(FileDest { path: self.path.clone() }.open_sized(len)?, self.identity.clone())))
        }
    }

    struct Open(Box<dyn Target>, Identity);

    impl Read for Open {
        fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
            self.0.read(b)
        }
    }
    impl Seek for Open {
        fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
            self.0.seek(to)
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
        fn geometry(&self) -> io::Result<(u64, u64)> {
            self.0.geometry()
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
    let all = (env.list)().map_err(|e| texts::no_listing().details(e))?;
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
        None => {
            let c = download::latest_version().map_err(|e| texts::download("release").details(e))?;
            if let Some(own) = &c.instead_of {
                out.emit(Event::Warn(format!("Installer {own}, which belongs to this app, isn't published. Using {} instead.", c.version)));
            }
            c.version
        }
    };
    let mut src = Source::release(&version);
    if let Some(b) = base {
        src.base = if b.ends_with('/') || !b.starts_with("http") { b.to_string() } else { format!("{b}/") };
    }
    let needs = download::needs(&src).map_err(|e| texts::download("fetch").details(e))?;
    if !needs.allows(download::OWN_VERSION) {
        return Err(texts::app_too_old());
    }
    let mut f = download::fetch(&src, cache, out).map_err(|e| texts::download("fetch").details(e))?;
    f.needs = needs;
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
    let held = hold_picked(env, req);
    let image = write::check_image(req.image, req.sha256, out)?;
    gate_and_write(env, req, held, image, None, out)
}

/// `write_disk` with the copy of macOS in `pack`. The image and the pack are both checked before the drive is looked
/// up, so the gate knows how large the drive has to be.
pub fn write_disk_macos(env: &Env, req: &WriteRequest, manifest: Manifest, pack: &Path, out: &mut dyn Sink) -> Result<(), Failure> {
    let held = hold_picked(env, req);
    let image = write::check_image(req.image, req.sha256, out)?;
    let copy = macos::PackCopy::check(manifest, pack, out)?;
    gate_and_write(env, req, held, image, Some(copy), out)
}

/// Taken before the image and the pack are checked, which is when sticks get swapped; nothing on the drive is changed by
/// it. A failure is told only after the gate, which may have more to say.
fn hold_picked(env: &Env, req: &WriteRequest) -> Result<Box<dyn Held>, String> {
    (env.list)().map_err(|e| format!("listing the drives: {e}")).and_then(|all| {
        let d = all.iter().find(|d| Picked::of(d) == req.picked).ok_or("the drive picked is not plugged in")?;
        (env.hold)(d)
    })
}

fn gate_and_write(env: &Env, req: &WriteRequest, held: Result<Box<dyn Held>, String>, image: write::Scan, mut copy: Option<macos::PackCopy>, out: &mut dyn Sink) -> Result<(), Failure> {
    out.emit(Event::Step { id: "disks", title: "Checking the drive".into() });
    let fresh = (env.list)().map_err(|e| texts::no_listing().details(e))?;
    // now the length of what goes on the drive is known, not only that of the file
    let len = copy.as_ref().map_or(image.raw_len, |c| c.drive_len(image.raw_len));
    let policy = Policy { image_len: req.policy.image_len.max(len), ..req.policy };
    let d = safety::gate(&fresh, &req.picked, req.confirm, &policy).map_err(refuse)?;
    // a second look at the one drive chosen: a system disk is never written, whatever `gate` was told
    if d.system {
        return Err(refuse(Refusal::System));
    }
    if copy.is_some() && d.sector != 512 {
        return Err(refuse(Refusal::Sector(d.sector)));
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
    out.emit(Event::Step { id: "unmount", title: "Getting the drive ready".into() });
    let busy = |e: String| texts::in_use().details(e);
    (env.release)(d).map_err(busy)?;
    let dest = (env.dest)(d);
    let mut open = match &copy {
        None => write::open(&image, dest.as_ref())?,
        Some(c) => write::open_for_copy(&image, c, dest.as_ref())?,
    };
    match open.identity() {
        Ok(is) if is == d.identity() => {}
        Ok(_) => return Err(refuse(Refusal::Changed)),
        Err(e) => {
            out.emit(Event::Log(format!("which drive was opened could not be read: {e}")));
            return Err(refuse(Refusal::Unidentified));
        }
    }
    // before `clear`, so that a drive that cannot take the copy is left as it was
    let size = match &copy {
        // a file standing in for a drive has no size of its own
        Some(c) => Some(write::room_for_copy(open.as_ref(), &image, c, dest.as_ref(), dest.is_device().then_some(d.size))?),
        None => None,
    };
    // asked again now that the writer's handle is open: the held drive was there all along, so that is what was opened
    still(out)?;
    let geometry = open.geometry().ok();
    open.clear().map_err(|e| if write::not_ready(&e) { write::drive_failure(out, "freeing the drive", "clearing the drive", 0, false, e) } else { busy(e.to_string()) })?;
    // Removing the table can make removable media drop out for a moment, and "not ready" can also mean that another
    // medium is in the drive now. So: wait for it, then ask the handle again which drive it is.
    let mut check = |w: &mut dyn write::Target, out: &mut dyn Sink| {
        write::wait_only(w, out)?;
        let is = w.identity();
        if is.as_ref() != Ok(&d.identity()) || w.geometry().ok() != geometry {
            out.emit(Event::Log(format!("after clearing it, the drive opened is not as it was: picked {:?}, now {is:?}", d.identity())));
            return Err(refuse(Refusal::Changed));
        }
        still(out)
    };
    check(open.as_mut(), out)?;
    match copy.as_mut().zip(size) {
        None => write::write_open(req.image, &image, dest.as_ref(), open, &mut check, out)?,
        Some((c, size)) => write::write_open_with_copy(req.image, &image, c, dest.as_ref(), open, size, &mut check, out)?,
    }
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

/// `write_file` with the copy of macOS: a file as large as the smallest drive that takes both.
pub fn write_file_macos(image: &Path, sha256: &str, to: &Path, manifest: Manifest, pack: &Path, out: &mut dyn Sink) -> Result<(), Failure> {
    let same = |a: &Path| std::fs::canonicalize(to).ok().is_some_and(|t| std::fs::canonicalize(a).ok() == Some(t));
    if same(image) || same(pack) {
        return Err(Failure::new("io", "The file to write is one of the files to read. Nothing was written.", "Give another name."));
    }
    let scan = write::check_image(image, sha256, out)?;
    let mut copy = macos::PackCopy::check(manifest, pack, out)?;
    let dest = write::FileDest { path: to.to_path_buf() };
    let w = write::open_for_copy(&scan, &copy, &dest)?;
    let size = write::room_for_copy(w.as_ref(), &scan, &copy, &dest, None)?;
    write::write_open_with_copy(image, &scan, &mut copy, &dest, w, size, &mut write::wait_only, out)?;
    out.emit(Event::Done);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::event::Collect;
    use sha2::{Digest, Sha256};

    /// The gate's number comes from the image's unpacked length and the pack, not from the file's length. Handed to the
    /// gate directly: an image past 2 GB, under which every drive is refused anyway, would take minutes to hash here.
    #[test]
    fn the_gate_asks_for_room_for_both() {
        let data = [7u8; 5000];
        let sha: String = Sha256::digest(data).iter().map(|b| format!("{b:02x}")).collect();
        let m = Manifest::parse(&format!("build b\nproduct p\nfile 5000 plain 4096 n https://x\nblock 0 5000 {sha}\n")).unwrap();
        let mut pack = vec![0u8; m.pack_len as usize];
        pack[..anathema_mediapack::HEAD].copy_from_slice(&m.head());
        pack[m.blocks[0].at as usize..][..5000].copy_from_slice(&data);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("p.pack");
        std::fs::write(&path, pack).unwrap();

        let raw_len = 3_000_000_000;
        let need = anathema_mediapack::gpt::drive_len(raw_len, m.pack_len);
        let disk = Disk { id: "sdb".into(), model: "Stick".into(), size: need - 512, sector: 512, removable: true, ..Default::default() };
        let list = || Ok(vec![disk.clone()]);
        let env = Env { list: &list, release: &|_| panic!("unmounted"), dest: &|_| panic!("opened"), hold: &hold_nothing };
        let req = WriteRequest { image: Path::new("unused"), sha256: "", picked: Picked::of(&disk), confirm: "Stick", policy: Policy { allow_fixed: false, image_len: 5 } };
        let copy = macos::PackCopy::check(m, &path, &mut Collect::default()).unwrap();
        let scan = write::Scan { file_sha: String::new(), raw_len, raw_sha: String::new() };
        let e = gate_and_write(&env, &req, hold_nothing(&disk), scan, Some(copy), &mut Collect::default()).unwrap_err();
        assert_eq!((e.code.as_str(), e.text), ("too-small", Refusal::TooSmall { need }.text()));
    }
}
