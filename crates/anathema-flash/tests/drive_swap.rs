//! Drives that come and go around a write, and drives that look the same. Plain files stand in for the drives; nothing
//! here opens a device. The stand-in computer does what real ones do: a name belongs to whatever is plugged in now,
//! while an open handle stays with the drive it was opened on.

use anathema_flash::disks::Disk;
use anathema_flash::event::{Collect, Event, Failure, Sink};
use anathema_flash::flow::{self, Env, Held, WriteRequest};
use anathema_flash::identity::{self, Identity};
use anathema_flash::safety::{self, Alike, Picked, Policy, Refusal};
use anathema_flash::write::{Dest, FileDest, Target};
use sha2::{Digest, Sha256};
use std::fs;
use std::io::{self, Read, Seek, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

const FILL: u8 = 0xAB;
const POLICY: Policy = Policy { allow_fixed: false, image_len: 0 };

/// What is plugged in, and what was done to it, in order.
#[derive(Default)]
struct Computer {
    drives: Vec<Disk>,
    done: Vec<String>,
    /// how often drives were pulled and plugged in: a handle held before is no good after
    plugs: u32,
}

type Shared = Arc<Mutex<Computer>>;

fn usb(dir: &Path, id: &str, file: &str, model: &str, serial: &str, attachment: &str) -> Disk {
    let path = dir.join(file);
    if !path.exists() {
        fs::write(&path, vec![FILL; 1 << 20]).unwrap();
    }
    Disk {
        id: id.into(),
        path: path.display().to_string(),
        model: model.into(),
        size: 32_000_000_000,
        bus: "usb".into(),
        removable: true,
        serial: serial.into(),
        attachment: attachment.into(),
        ..Default::default()
    }
}

fn untouched(d: &Disk) -> bool {
    fs::read(&d.path).unwrap().iter().all(|b| *b == FILL)
}

/// Opens by name: whatever has that name at this moment.
struct ByName(Shared, String);

impl Dest for ByName {
    fn is_device(&self) -> bool {
        true
    }
    fn name(&self) -> String {
        self.1.clone()
    }
    fn open(&self, _len: u64) -> io::Result<Box<dyn Target>> {
        let mut c = self.0.lock().unwrap();
        let d = c.drives.iter().find(|d| d.id == self.1).cloned().ok_or(io::ErrorKind::NotFound)?;
        c.done.push("open".into());
        Ok(Box::new(Open { f: fs::OpenOptions::new().read(true).write(true).open(&d.path)?, is: d.identity(), computer: self.0.clone() }))
    }
}

struct Open {
    f: fs::File,
    is: Identity,
    computer: Shared,
}

impl Read for Open {
    fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
        self.f.read(b)
    }
}

impl Seek for Open {
    fn seek(&mut self, to: io::SeekFrom) -> io::Result<u64> {
        self.f.seek(to)
    }
}

impl Write for Open {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        self.computer.lock().unwrap().done.push("write".into());
        self.f.write(b)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.f.flush()
    }
}

impl Target for Open {
    fn identity(&self) -> Result<Identity, String> {
        self.computer.lock().unwrap().done.push("identity".into());
        Ok(self.is.clone())
    }
    fn geometry(&self) -> io::Result<(u64, u64)> {
        Ok((self.is.size, 512))
    }
    fn clear(&mut self) -> io::Result<()> {
        self.computer.lock().unwrap().done.push("clear".into());
        Ok(())
    }
    fn sync(&mut self) -> io::Result<()> {
        self.f.sync_all()
    }
    fn to_start(&mut self) -> io::Result<()> {
        self.f.rewind()
    }
}

/// A handle held on a drive: it answers only while that drive stays plugged in, as on a real computer.
struct Hold(Shared, u32, String);

impl Held for Hold {
    fn still_there(&self, d: &Disk) -> Result<(), String> {
        let c = self.0.lock().unwrap();
        if c.plugs != self.1 || d.path != self.2 {
            return Err("unplugged".into());
        }
        Ok(())
    }
}

/// When the drives are swapped.
#[derive(Clone, Copy, PartialEq, Debug)]
enum When {
    Never,
    /// while the image is hashed
    Hash,
    /// after the listing that the gate looked at, before the drive is opened
    BeforeOpen,
    /// after the write, before the read back
    ReadBack,
}

struct OnStep<F: FnMut(&'static str) + Send>(F);
impl<F: FnMut(&'static str) + Send> Sink for OnStep<F> {
    fn emit(&mut self, e: Event) {
        if let Event::Step { id, .. } = e {
            (self.0)(id);
        }
    }
}

struct Ran {
    result: Result<(), Failure>,
    done: Vec<String>,
}

/// Picks `first`, agrees with `confirm`, and starts the write. At `when` the computer has `then` plugged in instead.
fn run(dir: &Path, first: &[Disk], confirm: &str, when: When, then: &[Disk]) -> Ran {
    let img = dir.join("image.img");
    fs::write(&img, vec![0x11; 300_000]).unwrap();
    let sha: String = Sha256::digest(fs::read(&img).unwrap()).iter().map(|b| format!("{b:02x}")).collect();
    let c: Shared = Arc::new(Mutex::new(Computer { drives: first.to_vec(), ..Default::default() }));
    let swap = |c: &Shared, then: &[Disk]| {
        let mut c = c.lock().unwrap();
        c.drives = then.to_vec();
        c.plugs += 1;
    };
    let list = || Ok(c.lock().unwrap().drives.clone());
    let hold = |d: &Disk| -> Result<Box<dyn Held>, String> { Ok(Box::new(Hold(c.clone(), c.lock().unwrap().plugs, d.path.clone()))) };
    let release = |_: &Disk| {
        if when == When::BeforeOpen {
            swap(&c, then);
        }
        Ok(())
    };
    let dest = |d: &Disk| -> Box<dyn Dest> { Box::new(ByName(c.clone(), d.id.clone())) };
    let (c2, then2) = (c.clone(), then.to_vec());
    let mut sink = OnStep(move |step| {
        if (when, step) == (When::Hash, "verify-image") || (when, step) == (When::ReadBack, "readback") {
            swap(&c2, &then2);
        }
    });
    let req = WriteRequest { image: &img, sha256: &sha, picked: Picked::of(&first[0]), confirm, policy: POLICY };
    let result = flow::write_disk(&Env { list: &list, release: &release, dest: &dest, hold: &hold }, &req, &mut sink);
    let done = c.lock().unwrap().done.clone();
    Ran { result, done }
}

fn written(d: &Disk) -> bool {
    fs::read(&d.path).unwrap()[..300_000].iter().all(|b| *b == 0x11)
}

#[test]
fn the_drive_is_identified_before_it_is_cleared_and_written() {
    let t = tempfile::tempdir().unwrap();
    let stick = usb(t.path(), "sdb", "a", "Stick", "AAA1", "5");
    let r = run(t.path(), std::slice::from_ref(&stick), "Stick AAA1", When::Never, &[]);
    r.result.unwrap();
    assert!(written(&stick));
    assert_eq!(r.done[..5], ["open", "identity", "clear", "identity", "write"]);
    assert_eq!(r.done.iter().filter(|d| *d == "open").count(), 1, "the drive was opened by name a second time");
}

/// The stick is pulled while the image is hashed, and a backup drive comes up under the same name.
#[test]
fn a_drive_that_takes_the_name_during_the_image_check_is_not_written() {
    let t = tempfile::tempdir().unwrap();
    let stick = usb(t.path(), "sdb", "a", "Stick", "AAA1", "5");
    let backup = usb(t.path(), "sdb", "b", "Backup", "BBB2", "6");
    let r = run(t.path(), &[stick.clone()], "Stick AAA1", When::Hash, &[backup.clone()]);
    let f = r.result.unwrap_err();
    assert_eq!(f.code, "disk-changed");
    assert!(f.hint.contains("Nothing was written") && f.hint.contains("Plug in only"), "{}", f.hint);
    assert!(untouched(&stick) && untouched(&backup));
    assert!(r.done.is_empty(), "{:?}", r.done);
}

/// The same, but the other drive comes up in the short time between the last listing and the open.
#[test]
fn a_drive_that_takes_the_name_between_the_listing_and_the_open_is_not_written() {
    let t = tempfile::tempdir().unwrap();
    let stick = usb(t.path(), "sdb", "a", "Stick", "AAA1", "5");
    let backup = usb(t.path(), "sdb", "b", "Backup", "BBB2", "6");
    let r = run(t.path(), &[stick.clone()], "Stick AAA1", When::BeforeOpen, &[backup.clone()]);
    assert_eq!(r.result.unwrap_err().code, "disk-changed");
    assert!(untouched(&stick) && untouched(&backup));
    assert_eq!(r.done, ["open", "identity"], "something was done to a drive that is not the one picked");
}

#[test]
fn a_drive_pulled_before_the_open_is_reported_as_gone() {
    let t = tempfile::tempdir().unwrap();
    let stick = usb(t.path(), "sdb", "a", "Stick", "AAA1", "5");
    let f = run(t.path(), std::slice::from_ref(&stick), "Stick AAA1", When::BeforeOpen, &[]).result.unwrap_err();
    assert_eq!(f.code, "disk-gone");
    assert!(f.hint.contains("Nothing was written") && untouched(&stick));
}

/// Two sticks of the same make and size, with different, equal and missing serial numbers, swapped at both moments.
#[test]
fn an_identical_second_stick_is_told_apart() {
    for (one, two) in [("AAA1", "BBB2"), ("SAME1", "SAME1"), ("", "")] {
        for when in [When::Hash, When::BeforeOpen] {
            let t = tempfile::tempdir().unwrap();
            let a = usb(t.path(), "sdb", "a", "Ultra", one, "5");
            let b = usb(t.path(), "sdb", "b", "Ultra", two, "6");
            let text = safety::confirm_text(std::slice::from_ref(&a), &a);
            let r = run(t.path(), &[a.clone()], &text, when, &[b.clone()]);
            assert_eq!(r.result.unwrap_err().code, "disk-changed", "serials {one:?} {two:?}, swapped at {when:?}");
            assert!(untouched(&a) && untouched(&b), "serials {one:?} {two:?}, swapped at {when:?}");
            assert!(!r.done.iter().any(|d| d == "clear" || d == "write"));
        }
    }
}

/// Windows: the attachment can stay the same over a swap (the device GUID comes from the drive's id, the media change
/// count starts again), so a stick with the same serial number, one without any, and the same stick plugged in again
/// all look like the one picked. Only the handle held since before the image check tells.
#[test]
fn a_swap_that_keeps_the_attachment_is_caught_by_the_held_handle() {
    for (one, two, file) in [("SAME1", "SAME1", "b"), ("", "", "b"), ("AAA1", "AAA1", "a")] {
        for when in [When::Hash, When::BeforeOpen] {
            let t = tempfile::tempdir().unwrap();
            let a = usb(t.path(), "PhysicalDrive2", "a", "Ultra", one, "guid.0");
            let b = usb(t.path(), "PhysicalDrive2", file, "Ultra", two, "guid.0");
            // they look the same to everything but the handle; `b` has the device path of `a` as Windows would give it
            let b = Disk { path: a.path.clone(), ..b };
            assert_eq!(a.identity(), b.identity());
            let text = safety::confirm_text(std::slice::from_ref(&a), &a);
            let r = run(t.path(), &[a.clone()], &text, when, &[b.clone()]);
            assert_eq!(r.result.unwrap_err().code, "disk-changed", "serials {one:?} {two:?}, swapped at {when:?}");
            assert!(untouched(&a), "serials {one:?} {two:?}, swapped at {when:?}");
            assert!(!r.done.iter().any(|d| d == "clear" || d == "write"), "{:?}", r.done);
        }
    }
    // and without a swap it is written
    let t = tempfile::tempdir().unwrap();
    let a = usb(t.path(), "PhysicalDrive2", "a", "Ultra", "", "guid.0");
    run(t.path(), std::slice::from_ref(&a), "Ultra", When::Never, &[]).result.unwrap();
    assert!(written(&a));
}

/// A system that gives no attachment: the serial number alone has to do, and without one the drive is not offered.
#[test]
fn without_an_attachment_the_serial_decides_and_without_both_the_drive_is_refused() {
    let t = tempfile::tempdir().unwrap();
    let a = usb(t.path(), "sdb", "a", "Ultra", "AAA1", "");
    let b = usb(t.path(), "sdb", "b", "Ultra", "BBB2", "");
    let r = run(t.path(), &[a.clone()], "Ultra AAA1", When::BeforeOpen, &[b.clone()]);
    assert_eq!(r.result.unwrap_err().code, "disk-changed");
    let unknown = usb(t.path(), "sdb", "c", "Ultra", "", "");
    assert_eq!(safety::check(&unknown, &POLICY), Err(Refusal::Unidentified));
    let r = run(t.path(), &[unknown.clone()], "Ultra", When::Never, &[]);
    assert_eq!(r.result.unwrap_err().code, "disk-unknown");
    assert!(r.done.is_empty() && untouched(&a) && untouched(&b) && untouched(&unknown));
}

/// The name goes to another drive during the write: the read back is of the drive that was written.
#[test]
fn the_read_back_reads_the_drive_that_was_written() {
    let t = tempfile::tempdir().unwrap();
    let stick = usb(t.path(), "sdb", "a", "Stick", "AAA1", "5");
    let backup = usb(t.path(), "sdb", "b", "Backup", "BBB2", "6");
    let r = run(t.path(), &[stick.clone()], "Stick AAA1", When::ReadBack, &[backup.clone()]);
    r.result.unwrap();
    assert!(written(&stick) && untouched(&backup));
}

#[test]
fn the_confirmation_is_unlike_that_of_every_other_drive() {
    let t = tempfile::tempdir().unwrap();
    let text = |serials: &[&str]| {
        let all: Vec<Disk> = serials.iter().enumerate().map(|(i, s)| usb(t.path(), &format!("sd{i}"), "a", "Ultra", s, "5")).collect();
        safety::confirm_text(&all, &all[0])
    };
    assert_eq!(text(&["4C530001270C41"]), "Ultra 0C41");
    assert_eq!(text(&["4C530001270C41", "4C530001270C42"]), "Ultra 0C41");
    // the same end: as much more as it takes
    assert_eq!(text(&["4C530001270C41", "4C530001990C41"]), "Ultra 70C41");
    assert_eq!(text(&["1234", "991234"]), "Ultra 1234");
    assert_eq!(text(&["991234", "1234"]), "Ultra 91234");
    // capitals do not make a difference a person can be asked to see
    assert_eq!(text(&["11ab41", "22AB41"]), "Ultra 1ab41");
    assert_eq!(text(&["A1"]), "Ultra A1");
    assert_eq!(text(&["AB 1 2"]), "Ultra AB12");
    assert_eq!(text(&["AB%1\"2&"]), "Ultra AB12");
    assert_eq!(text(&[""]), "Ultra");
}

/// The text typed was right when it was typed. Then a drive with the same end of the serial number is plugged in.
#[test]
fn a_confirmation_that_is_no_longer_unique_is_refused() {
    let t = tempfile::tempdir().unwrap();
    let a = usb(t.path(), "sdb", "a", "Ultra", "110C41", "5");
    let b = usb(t.path(), "sdc", "b", "Ultra", "220C41", "6");
    let r = run(t.path(), &[a.clone()], "Ultra 0C41", When::Hash, &[a.clone(), b.clone()]);
    let f = r.result.unwrap_err();
    assert_eq!(f.code, "not-confirmed");
    assert!(f.hint.contains("Plug in only"));
    assert!(r.done.is_empty() && untouched(&a) && untouched(&b));
    let r = run(t.path(), &[a.clone(), b.clone()], "Ultra 10C41", When::Never, &[]);
    r.result.unwrap();
    assert!(written(&a) && untouched(&b));
}

#[test]
fn drives_with_a_missing_or_shared_serial_number_have_to_be_alone() {
    let t = tempfile::tempdir().unwrap();
    let one = usb(t.path(), "sdb", "a", "Ultra", "", "5");
    let other = usb(t.path(), "sdc", "b", "Ultra", "BBB2", "6");
    let both = [one.clone(), other.clone()];
    let no_serial = Err(Refusal::NotAlone(Alike::NoSerial));
    assert_eq!(safety::gate(&both, &Picked::of(&one), "Ultra", &POLICY), no_serial);
    assert_eq!(safety::gate(&both, &Picked::of(&one), "sdb", &POLICY), no_serial, "the id alone must not be enough");
    // the one that has a number can be told apart
    assert!(safety::gate(&both, &Picked::of(&other), "Ultra BBB2", &POLICY).is_ok());
    // a disk inside the computer is never offered, so it is not in the way
    let inside = Disk { removable: false, ..other.clone() };
    assert!(safety::gate(&[one.clone(), inside], &Picked::of(&one), "Ultra", &POLICY).is_ok());

    let same = [usb(t.path(), "sdb", "a", "Stick", "123456", "5"), usb(t.path(), "sdc", "b", "Card reader", "123456", "6")];
    for (d, text) in same.iter().zip(["Stick 3456", "Card reader 3456"]) {
        assert_eq!(safety::gate(&same, &Picked::of(d), text, &POLICY), Err(Refusal::NotAlone(Alike::SameSerial)));
    }

    // the second one is plugged in after the person agreed
    for (first, text) in [(&one, "Ultra"), (&same[0], "Stick 3456")] {
        let r = run(t.path(), std::slice::from_ref(first), text, When::Hash, &[first.clone(), Disk { id: "sdd".into(), ..first.clone() }]);
        let f = r.result.unwrap_err();
        assert_eq!(f.code, "not-alone");
        assert!(f.hint.contains("Plug in only"));
        assert!(r.done.is_empty() && untouched(first));
    }
    // alone, it is written
    let r = run(t.path(), std::slice::from_ref(&one), "Ultra", When::Never, &[]);
    r.result.unwrap();
    assert!(written(&one));
}

/// What the lists of the apps are made of.
#[test]
fn the_listing_says_what_to_type() {
    let t = tempfile::tempdir().unwrap();
    let mut a = usb(t.path(), "sdb", "a", "Ultra", "AAA1", "5");
    a.volumes = vec!["/media/me/PHOTOS".into()];
    a.labels = vec!["BACKUP".into()];
    let all = vec![a, usb(t.path(), "sdc", "b", "Ultra", "BBB2", "6"), usb(t.path(), "sdd", "c", "Other", "", "7")];
    let mut sink = Collect::default();
    let list = || Ok(all.clone());
    flow::list_disks(&Env { list: &list, release: &|_| Ok(()), dest: &|_| unreachable!(), hold: &flow::hold_nothing }, &POLICY, &mut sink).unwrap();
    let ev: Vec<_> = sink.0.lock().unwrap().iter().map(Event::to_json).collect();
    assert_eq!((ev[0]["confirm"].as_str(), ev[0]["serial"].as_str()), (Some("Ultra AAA1"), Some("AAA1")));
    assert_eq!(ev[1]["confirm"], "Ultra BBB2");
    assert_eq!(ev[0]["volumes"], serde_json::json!(["/media/me/PHOTOS", "BACKUP"]));
    // not offered, and the reason is there to be shown
    assert_eq!((ev[2]["ok"].as_bool(), ev[2]["reason"].as_str()), (Some(false), Some("not-alone")));
    assert!(ev[2]["why"].as_str().unwrap().contains("Leave only this one plugged in"));
    for (e, d) in ev.iter().zip(&all) {
        assert_eq!(identity::from_token(e["identity"].as_str().unwrap()), Some((d.serial.clone(), d.attachment.clone())));
    }
}

/// A handle that cannot say which drive it is, such as a plain file that appeared in place of the device.
#[test]
fn what_is_not_a_drive_is_not_written() {
    let t = tempfile::tempdir().unwrap();
    let stick = usb(t.path(), "sdb", "a", "Stick", "AAA1", "5");
    let img = t.path().join("i.img");
    fs::write(&img, vec![0x11; 300_000]).unwrap();
    let sha: String = Sha256::digest(fs::read(&img).unwrap()).iter().map(|b| format!("{b:02x}")).collect();
    let list = || Ok(vec![stick.clone()]);
    let dest = |d: &Disk| -> Box<dyn Dest> { Box::new(FileDest { path: PathBuf::from(&d.path) }) };
    let req = WriteRequest { image: &img, sha256: &sha, picked: Picked::of(&stick), confirm: "Stick AAA1", policy: POLICY };
    let f = flow::write_disk(&Env { list: &list, release: &|_| Ok(()), dest: &dest, hold: &flow::hold_nothing }, &req, &mut Collect::default()).unwrap_err();
    assert_eq!(f.code, "disk-unknown");
    assert!(untouched(&stick));
}

#[test]
fn the_cli_wants_to_know_which_drive_was_picked() {
    for identity in [None, Some("nonsense")] {
        let mut c = std::process::Command::new(env!("CARGO_BIN_EXE_anathema-flash"));
        c.args(["write", "--json", "--image", "/nonexistent", "--sha256", "00", "--disk", "none", "--model", "x", "--size", "1", "--confirm", "x"]);
        c.args(identity.iter().flat_map(|i| ["--identity", i]));
        let o = c.output().unwrap();
        assert_eq!(o.status.code(), Some(2));
        assert!(String::from_utf8_lossy(&o.stderr).contains("--identity"));
    }
}
