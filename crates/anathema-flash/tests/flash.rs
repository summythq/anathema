//! The flasher against files standing in for drives: the real write, read back and refusal paths, no hardware.

use anathema_flash::disks::{self, Disk};
use anathema_flash::download::{self, Source};
use anathema_flash::event::{Collect, Event};
use anathema_flash::flow::{self, Env, WriteRequest};
use anathema_flash::safety::{self, Picked, Policy, Refusal};
use anathema_flash::identity::Identity;
use anathema_flash::write::{self, Dest, FileDest, Target};
use base64::Engine;
use ed25519_dalek::{Signer, SigningKey};
use sha2::{Digest, Sha256};
use std::cell::{Cell, RefCell};
use std::fs;
use std::io::{self, Read, Seek, Write};
use std::path::{Path, PathBuf};

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// not a multiple of the chunk or of a sector, so the padding and the last chunk are exercised
fn image(dir: &Path, len: usize) -> (PathBuf, String) {
    let data: Vec<u8> = (0..len as u32).map(|i| (i.wrapping_mul(2654435761) >> 13) as u8).collect();
    let p = dir.join("image.img");
    fs::write(&p, &data).unwrap();
    (p, hex(&Sha256::digest(&data)))
}

fn disk(id: &str, size: u64, bus: &str, removable: bool, system: bool) -> Disk {
    Disk { id: id.into(), path: format!("/dev/{id}"), model: format!("Model {id}"), size, bus: bus.into(), removable, system, serial: format!("SN0{id}"), attachment: "1".into(), ..Default::default() }
}

const GB: u64 = 1_000_000_000;

#[test]
fn writes_and_reads_back_a_file() {
    let dir = tempfile::tempdir().unwrap();
    let (img, sha) = image(dir.path(), 9_000_001);
    let to = dir.path().join("drive.bin");
    let mut sink = Collect::default();
    write::write_verified(&img, &sha, &FileDest { path: to.clone() }, &mut sink).unwrap();
    assert_eq!(fs::read(&to).unwrap(), fs::read(&img).unwrap());
    let ev = sink.0.lock().unwrap();
    let steps: Vec<_> = ev.iter().filter_map(|e| if let Event::Step { id, .. } = e { Some(*id) } else { None }).collect();
    assert_eq!(steps, ["verify-image", "write", "readback"]);
    assert!(ev.iter().any(|e| matches!(e, Event::Progress { done, total, .. } if done == total && *total == 9_000_001)));
}

#[test]
fn a_wrong_checksum_writes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let (img, _) = image(dir.path(), 100_000);
    let to = dir.path().join("drive.bin");
    let f = write::write_verified(&img, &"0".repeat(64), &FileDest { path: to.clone() }, &mut Collect::default()).unwrap_err();
    assert_eq!(f.code, "image-hash");
    assert!(!to.exists(), "the drive was opened although the image was wrong");
}

/// A drive that is a file and misbehaves: it has a place that stores a byte wrong, or ends early when it is read.
struct Bad {
    path: PathBuf,
    flip: Option<u64>,
    ends_at: u64,
}

struct OpenBad {
    f: fs::File,
    flip: Option<u64>,
    ends_at: u64,
}

impl Write for OpenBad {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        let mut c = b.to_vec();
        let at = self.f.stream_position()?;
        if let Some(i) = self.flip.and_then(|x| x.checked_sub(at)).filter(|i| *i < b.len() as u64) {
            c[i as usize] ^= 0x40;
        }
        self.f.write_all(&c)?;
        Ok(b.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        self.f.flush()
    }
}

impl Read for OpenBad {
    fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
        let n = (self.f.read(b)? as u64).min(self.ends_at);
        self.ends_at -= n;
        Ok(n as usize)
    }
}

impl Seek for OpenBad {
    fn seek(&mut self, to: io::SeekFrom) -> io::Result<u64> {
        self.f.seek(to)
    }
}

impl Target for OpenBad {
    fn identity(&self) -> Result<Identity, String> {
        Err("a test file".into())
    }
    fn geometry(&self) -> io::Result<(u64, u64)> {
        Ok((self.f.metadata()?.len(), 512))
    }
    fn sync(&mut self) -> io::Result<()> {
        self.f.sync_all()
    }
    fn to_start(&mut self) -> io::Result<()> {
        self.f.rewind()
    }
}

impl Dest for Bad {
    fn is_device(&self) -> bool {
        false
    }
    fn name(&self) -> String {
        "bad".into()
    }
    fn open(&self, _len: u64) -> io::Result<Box<dyn Target>> {
        let f = fs::OpenOptions::new().read(true).write(true).create(true).truncate(true).open(&self.path)?;
        Ok(Box::new(OpenBad { f, flip: self.flip, ends_at: self.ends_at }))
    }
}

#[test]
fn a_bad_drive_is_caught_by_the_read_back() {
    let dir = tempfile::tempdir().unwrap();
    let (img, sha) = image(dir.path(), 5_000_000);
    // in the first part, which is written last, in the middle and at the very end
    for at in [10, 2_500_000, 4_999_999] {
        let f = write::write_verified(&img, &sha, &Bad { path: dir.path().join("d.bin"), flip: Some(at), ends_at: u64::MAX }, &mut Collect::default()).unwrap_err();
        assert_eq!(f.code, "readback", "byte {at}");
    }
}

#[test]
fn a_drive_shorter_than_the_image_fails_the_read_back() {
    let dir = tempfile::tempdir().unwrap();
    let (img, sha) = image(dir.path(), 5_000_000);
    let f = write::write_verified(&img, &sha, &Bad { path: dir.path().join("d.bin"), flip: None, ends_at: 2_000_000 }, &mut Collect::default()).unwrap_err();
    assert_eq!(f.code, "io");
}

#[test]
fn which_drives_may_be_offered() {
    let p = Policy { allow_fixed: false, image_len: 1_500_000_000 };
    assert_eq!(safety::check(&disk("sdb", 16 * GB, "usb", true, false), &p), Ok(()));
    assert_eq!(safety::check(&disk("sda", 500 * GB, "sata", false, true), &p), Err(Refusal::System));
    assert_eq!(safety::check(&disk("nvme0n1", 500 * GB, "nvme", false, false), &p), Err(Refusal::Internal));
    assert!(matches!(safety::check(&disk("sdc", GB, "usb", true, false), &p), Err(Refusal::TooSmall { .. })));
    // the advanced switch lets an inside drive through, never the system one
    let adv = Policy { allow_fixed: true, ..p };
    assert_eq!(safety::check(&disk("nvme1n1", 500 * GB, "nvme", false, false), &adv), Ok(()));
    assert_eq!(safety::check(&disk("sda", 500 * GB, "sata", false, true), &adv), Err(Refusal::System));
}

/// A file that answers as a drive.
struct Drive {
    file: PathBuf,
    identity: Identity,
}

struct OpenDrive(fs::File, Identity);

impl Dest for Drive {
    fn is_device(&self) -> bool {
        false
    }
    fn name(&self) -> String {
        "drive".into()
    }
    fn open(&self, _len: u64) -> io::Result<Box<dyn Target>> {
        let f = fs::OpenOptions::new().read(true).write(true).create(true).truncate(true).open(&self.file)?;
        Ok(Box::new(OpenDrive(f, self.identity.clone())))
    }
}

impl Read for OpenDrive {
    fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
        self.0.read(b)
    }
}

impl Write for OpenDrive {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        self.0.write(b)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

impl Seek for OpenDrive {
    fn seek(&mut self, to: io::SeekFrom) -> io::Result<u64> {
        self.0.seek(to)
    }
}

impl Target for OpenDrive {
    fn identity(&self) -> Result<Identity, String> {
        Ok(self.1.clone())
    }
    fn geometry(&self) -> io::Result<(u64, u64)> {
        Ok((self.0.metadata()?.len(), 512))
    }
    fn sync(&mut self) -> io::Result<()> {
        self.0.sync_all()
    }
    fn to_start(&mut self) -> io::Result<()> {
        self.0.rewind()
    }
}

/// A fake machine: its drives, and what was freed and opened.
struct Fake {
    disks: RefCell<Vec<Disk>>,
    released: Cell<u32>,
    opened: Cell<u32>,
    target: PathBuf,
}

fn run(fake: &Fake, image: &Path, sha: &str, picked: Picked, confirm: &str, p: Policy) -> Result<(), anathema_flash::event::Failure> {
    let list = || Ok(fake.disks.borrow().clone());
    let release = |_: &Disk| {
        fake.released.set(fake.released.get() + 1);
        Ok(())
    };
    let dest = |d: &Disk| -> Box<dyn Dest> {
        fake.opened.set(fake.opened.get() + 1);
        Box::new(Drive { file: fake.target.clone(), identity: d.identity() })
    };
    let env = Env { list: &list, release: &release, dest: &dest, hold: &flow::hold_nothing };
    flow::write_disk(&env, &WriteRequest { image, sha256: sha, picked, confirm, policy: p }, &mut Collect::default())
}

#[test]
fn the_wrong_drive_is_refused_before_anything_is_touched() {
    let dir = tempfile::tempdir().unwrap();
    let (img, sha) = image(dir.path(), 3_000_000);
    let usb = disk("sdb", 16 * GB, "usb", true, false);
    let fake = Fake {
        disks: RefCell::new(vec![usb.clone(), disk("sda", 500 * GB, "sata", false, true), disk("nvme0n1", 1000 * GB, "nvme", false, false), disk("sdc", GB, "usb", true, false)]),
        released: Cell::new(0),
        opened: Cell::new(0),
        target: dir.path().join("out.bin"),
    };
    let pol = Policy { allow_fixed: false, image_len: 3_000_000 };
    let pick = |d: &Disk| Picked::of(d);
    let all = fake.disks.borrow().clone();
    let name = |d: &Disk| safety::confirm_text(&all, d);

    // the system disk, even with its name typed correctly
    let e = run(&fake, &img, &sha, pick(&all[1]), &name(&all[1]), pol).unwrap_err();
    assert_eq!(e.code, "system-disk");
    // an inside disk, and one that is too small
    assert_eq!(run(&fake, &img, &sha, pick(&all[2]), &name(&all[2]), pol).unwrap_err().code, "internal-disk");
    assert_eq!(run(&fake, &img, &sha, pick(&all[3]), &name(&all[3]), pol).unwrap_err().code, "too-small");
    // not in the listing
    assert_eq!(run(&fake, &img, &sha, Picked { id: "sdz".into(), ..pick(&usb) }, "x", pol).unwrap_err().code, "disk-gone");
    // the right drive, the wrong name typed
    assert_eq!(run(&fake, &img, &sha, pick(&usb), "something else", pol).unwrap_err().code, "not-confirmed");
    // the drive picked had another size when the person looked
    assert_eq!(run(&fake, &img, &sha, Picked { size: 32 * GB, ..pick(&usb) }, &name(&usb), pol).unwrap_err().code, "disk-changed");
    assert_eq!((fake.released.get(), fake.opened.get()), (0, 0), "a refused drive was unmounted or opened");
    assert!(!fake.target.exists());

    // the drive picked turns into the system disk after the person looked: refused as that
    fake.disks.borrow_mut()[0].system = true;
    assert_eq!(run(&fake, &img, &sha, pick(&usb), &name(&usb), pol).unwrap_err().code, "system-disk");
    assert_eq!((fake.released.get(), fake.opened.get()), (0, 0));

    // and finally the right one
    fake.disks.borrow_mut()[0].system = false;
    run(&fake, &img, &sha, pick(&usb), &name(&usb), pol).unwrap();
    assert_eq!((fake.released.get(), fake.opened.get()), (1, 1));
    assert_eq!(fs::read(&fake.target).unwrap(), fs::read(&img).unwrap());
}

#[test]
fn only_the_text_asked_for_confirms() {
    let d = disk("sdb", 16 * GB, "usb", true, false);
    let p = Policy { allow_fixed: false, image_len: 1 };
    assert!(safety::gate(std::slice::from_ref(&d), &Picked::of(&d), "Model sdb 0sdb", &p).is_ok());
    for other in ["", "sdb", "Model sdb", "Model sdb 0SDB"] {
        assert_eq!(safety::gate(std::slice::from_ref(&d), &Picked::of(&d), other, &p), Err(Refusal::NotConfirmed), "{other}");
    }
}

/// Firmware reads the table at the drive's second sector, and the installer's is made for sectors of 512 bytes.
#[test]
fn a_drive_no_pc_could_start_from_is_refused_before_anything_else_happens() {
    let p = Policy { allow_fixed: false, image_len: 1 };
    let with = |sector: u64| Disk { sector, ..disk("sdb", 16 * GB, "usb", true, false) };
    let e = safety::check(&with(4096), &p).unwrap_err();
    assert_eq!((e.clone(), e.code()), (Refusal::Sector(4096), "sector-size"));
    assert!(e.text().contains("can't start") && e.hint().contains("another USB drive") && !e.text().contains("copy"), "{} {}", e.text(), e.hint());
    // also when a fixed disk is let through on purpose
    assert_eq!(safety::check(&with(4096), &Policy { allow_fixed: true, image_len: 1 }), Err(Refusal::Sector(4096)));
    assert_eq!(safety::check(&with(512), &p), Ok(()));
    // one that does not say is written as before, only not with a copy of macOS
    assert_eq!(safety::check(&with(0), &p), Ok(()));
    // the running system's drive is still refused as that
    assert_eq!(safety::check(&Disk { system: true, ..with(4096) }, &p), Err(Refusal::System));
}

fn signed_release(dir: &Path, image_name: &str, data: &[u8], sk: &SigningKey, version: &str) -> Source {
    let rel = dir.join("release");
    fs::create_dir_all(&rel).unwrap();
    fs::write(rel.join(image_name), data).unwrap();
    let sums = format!("version: {version}\n{}  {image_name}\n", hex(&Sha256::digest(data)));
    fs::write(rel.join("SHA256SUMS"), &sums).unwrap();
    fs::write(rel.join("SHA256SUMS.sig"), base64::engine::general_purpose::STANDARD.encode(sk.sign(sums.as_bytes()).to_bytes())).unwrap();
    Source { base: rel.display().to_string(), version: version.into(), image: image_name.into() }
}

#[test]
fn fetch_checks_the_signature_and_the_digest() {
    let dir = tempfile::tempdir().unwrap();
    let sk = SigningKey::from_bytes(&[5u8; 32]);
    let data: Vec<u8> = (0..2_500_000u32).map(|i| (i % 253) as u8).collect();
    let src = signed_release(dir.path(), "anathema-online-installer-0.1.0-x86_64.img", &data, &sk, "0.1.0");
    let cache = dir.path().join("cache");
    let got = download::fetch_with_key(&src, &cache, &mut Collect::default(), &sk.verifying_key()).unwrap();
    assert_eq!(fs::read(&got.path).unwrap(), data);
    // the second time the image is already there and is only hashed
    let mut sink = Collect::default();
    download::fetch_with_key(&src, &cache, &mut sink, &sk.verifying_key()).unwrap();
    assert!(!sink.0.lock().unwrap().iter().any(|e| matches!(e, Event::Step { id: "download", .. })));

    // another key: refused
    let other = SigningKey::from_bytes(&[6u8; 32]);
    assert!(download::fetch_with_key(&src, &dir.path().join("c2"), &mut Collect::default(), &other.verifying_key()).is_err());
    // the real key: refused too, the test key is not the project's
    assert!(download::fetch(&src, &dir.path().join("c3"), &mut Collect::default()).is_err());

    // the image changed after signing: thrown away, not kept
    fs::write(Path::new(&src.base).join(&src.image), b"tampered").unwrap();
    let cache4 = dir.path().join("c4");
    assert!(download::fetch_with_key(&src, &cache4, &mut Collect::default(), &sk.verifying_key()).is_err());
    assert!(!cache4.join(&src.image).exists());
    assert!(!cache4.join(format!("{}.part", src.image)).exists());
}

#[test]
fn a_release_that_says_another_version_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let sk = SigningKey::from_bytes(&[5u8; 32]);
    let src = signed_release(dir.path(), "a.img", b"data", &sk, "0.0.9");
    let asked = Source { version: "0.1.0".into(), ..src };
    assert!(download::signed_sums_with(&asked, &sk.verifying_key()).unwrap_err().contains("0.0.9"));
}

/// The release says which program may write its installer, and which copy of macOS the installer knows.
#[test]
fn a_release_can_ask_for_a_newer_program() {
    let dir = tempfile::tempdir().unwrap();
    let sk = SigningKey::from_bytes(&[5u8; 32]);
    let src = signed_release(dir.path(), "a.img", b"data", &sk, "0.3.0");
    let needs = || download::needs_with(&src, &sk.verifying_key());
    // a release up to 0.1.1: nothing said, everything fits
    let n = needs().unwrap();
    assert!(n.allows("0.1.0") && n.takes_copy(&[1; 32]));

    let rel = Path::new(&src.base);
    let sign = |manifest: &str| {
        fs::write(rel.join("installer-manifest.json"), manifest).unwrap();
        let sums = format!("version: 0.3.0\n{}  a.img\n{}  installer-manifest.json\n", hex(&Sha256::digest(b"data")), hex(&Sha256::digest(manifest)));
        fs::write(rel.join("SHA256SUMS"), &sums).unwrap();
        fs::write(rel.join("SHA256SUMS.sig"), base64::engine::general_purpose::STANDARD.encode(sk.sign(sums.as_bytes()).to_bytes())).unwrap();
    };
    sign(r#"{"installer": "0.3.0", "notes": "", "sha256": {}}"#);
    assert!(needs().unwrap().allows("0.1.0"));
    sign(&format!(r#"{{"installer": "0.3.0", "min_app": "0.2.0", "macos_copy": "{}"}}"#, "01".repeat(32)));
    let n = needs().unwrap();
    assert!(n.allows("0.2.0") && n.allows("0.10.0") && !n.allows("0.1.9"));
    assert!(n.takes_copy(&[1; 32]) && !n.takes_copy(&[2; 32]));
    sign(r#"{"min_app": "soon"}"#);
    assert!(!needs().unwrap().allows("9.0.0"));
    // changed after signing
    fs::write(rel.join("installer-manifest.json"), "{}").unwrap();
    assert!(needs().unwrap_err().contains("signed checksum"));
}

#[test]
fn the_cli_writes_a_file_and_prints_events() {
    let dir = tempfile::tempdir().unwrap();
    let (img, sha) = image(dir.path(), 2_000_003);
    let to = dir.path().join("out.img");
    let o = std::process::Command::new(env!("CARGO_BIN_EXE_anathema-flash"))
        .args(["write", "--json", "--image", img.to_str().unwrap(), "--sha256", &sha, "--to-file", to.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let last = String::from_utf8_lossy(&o.stdout).lines().last().unwrap().to_string();
    assert_eq!(last, r#"{"event":"done"}"#);
    assert_eq!(fs::read(&to).unwrap(), fs::read(&img).unwrap());

    // a wrong checksum: exit 1 and an error event
    let o = std::process::Command::new(env!("CARGO_BIN_EXE_anathema-flash"))
        .args(["write", "--json", "--image", img.to_str().unwrap(), "--sha256", &"1".repeat(64), "--to-file", dir.path().join("x.img").to_str().unwrap()])
        .output()
        .unwrap();
    assert_eq!(o.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&o.stdout).contains(r#""code":"image-hash""#));
}

#[test]
fn the_cli_refuses_a_system_disk_by_name() {
    // whatever this machine's system disk is called, naming it must not write: the listing marks it, `write` refuses
    let Ok(all) = disks::list() else { return };
    let Some(sys) = all.iter().find(|d| d.system) else { return };
    let dir = tempfile::tempdir().unwrap();
    let (img, sha) = image(dir.path(), 1_000_000);
    let o = std::process::Command::new(env!("CARGO_BIN_EXE_anathema-flash"))
        .args(["write", "--json", "--image", img.to_str().unwrap(), "--sha256", &sha, "--disk", &sys.id, "--model", &sys.model, "--size", &sys.size.to_string(), "--identity", &anathema_flash::identity::token(&sys.serial, &sys.attachment), "--confirm", &safety::confirm_text(&all, sys)])
        .output()
        .unwrap();
    assert_eq!(o.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&o.stdout).contains("system-disk"), "{}", String::from_utf8_lossy(&o.stdout));
}

/// a zstd frame made of raw and RLE blocks: valid zstd, no compressor needed
fn zstd_frame(data: &[u8]) -> Vec<u8> {
    let mut f = vec![0x28, 0xB5, 0x2F, 0xFD, 0x00, 0x38];
    let blocks: Vec<&[u8]> = data.chunks(100_000).collect();
    for (i, b) in blocks.iter().enumerate() {
        let last = (i + 1 == blocks.len()) as u32;
        let rle = b.iter().all(|x| *x == b[0]);
        let header = last | ((rle as u32) << 1) | ((b.len() as u32) << 3);
        f.extend_from_slice(&header.to_le_bytes()[..3]);
        if rle {
            f.push(b[0]);
        } else {
            f.extend_from_slice(b);
        }
    }
    f
}

#[test]
fn a_zstd_image_is_unpacked_while_it_is_written() {
    let dir = tempfile::tempdir().unwrap();
    let mut raw: Vec<u8> = (0..450_000u32).map(|i| (i.wrapping_mul(2654435761) >> 11) as u8).collect();
    raw.extend(std::iter::repeat_n(0u8, 300_000)); // a run, so RLE blocks occur
    let z = zstd_frame(&raw);
    let img = dir.path().join("a.img.zst");
    fs::write(&img, &z).unwrap();
    let want = hex(&Sha256::digest(&z));
    let to = dir.path().join("drive.bin");
    write::write_verified(&img, &want, &FileDest { path: to.clone() }, &mut Collect::default()).unwrap();
    assert_eq!(fs::read(&to).unwrap(), raw);
    // the digest of the unpacked bytes is not the one signed: refused
    let f = write::write_verified(&img, &hex(&Sha256::digest(&raw)), &FileDest { path: dir.path().join("x.bin") }, &mut Collect::default()).unwrap_err();
    assert_eq!(f.code, "image-hash");
    // a damaged file is not valid zstd, and nothing is written
    let mut bad = z.clone();
    bad.truncate(z.len() - 50_000);
    let badp = dir.path().join("b.img.zst");
    fs::write(&badp, &bad).unwrap();
    let nowhere = dir.path().join("nowhere.bin");
    assert!(write::write_verified(&badp, &hex(&Sha256::digest(&bad)), &FileDest { path: nowhere.clone() }, &mut Collect::default()).is_err());
    assert!(!nowhere.exists());
}

#[test]
fn an_image_from_the_zstd_tool_is_unpacked() {
    // real compressed blocks, when the tool is on this machine (CI has it)
    let Ok(_) = std::process::Command::new("zstd").arg("--version").output() else { return };
    let dir = tempfile::tempdir().unwrap();
    let mut raw = Vec::new();
    for i in 0..3_000_000u32 {
        raw.push(if i % 7 == 0 { (i >> 8) as u8 } else { b'a' + (i % 13) as u8 });
    }
    fs::write(dir.path().join("a.img"), &raw).unwrap();
    assert!(std::process::Command::new("zstd").args(["-q", "-3", "-f"]).arg(dir.path().join("a.img")).status().unwrap().success());
    let img = dir.path().join("a.img.zst");
    let z = fs::read(&img).unwrap();
    assert!(z.len() < raw.len() / 2, "the test data should compress");
    let to = dir.path().join("out.bin");
    write::write_verified(&img, &hex(&Sha256::digest(&z)), &FileDest { path: to.clone() }, &mut Collect::default()).unwrap();
    assert_eq!(fs::read(&to).unwrap(), raw);
}
