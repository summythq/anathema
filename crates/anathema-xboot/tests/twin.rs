// the check for exact copies of a drive, on image files made by our own APFS writer
use anathema_media::apfs_tree_write::{self as apfs, Ino, Kind, Opts, Tree};
use anathema_xboot::twin::{ata_names, choice, copies, drive_controller, drive_path, identify, nvme_names, port, screen, scsi_names, Blocks, Choice, Names, Place};
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

struct Image {
    file: File,
    start: u64,
    size: u64,
    block: u32,
    fails: bool,
    reads: usize,
}

impl Blocks for Image {
    fn block_size(&self) -> u32 {
        self.block
    }
    fn last_block(&self) -> u64 {
        self.size / self.block.max(1) as u64 - 1
    }
    fn read(&mut self, len: usize) -> Result<Vec<u8>, String> {
        assert_eq!(len % self.block as usize, 0, "firmware only reads whole blocks");
        self.reads += 1;
        if self.fails {
            return Err("DEVICE_ERROR".into());
        }
        let mut b = vec![0; len];
        self.file.seek(SeekFrom::Start(self.start)).and_then(|_| self.file.read_exact(&mut b)).map_err(|e| e.to_string())?;
        Ok(b)
    }
}

struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Dir {
        let d = std::env::temp_dir().join(format!("anathema-twin-{}-{name}", std::process::id()));
        fs::create_dir_all(&d).unwrap();
        Dir(d)
    }
    /// A drive with one APFS partition at 1 MiB, with fresh identifiers as an install makes them.
    fn install(&self, name: &str) -> PathBuf {
        let path = self.0.join(name);
        let vol_uuid = apfs::random_uuid(name.as_bytes());
        let o = Opts { size: Some(64 << 20), vol_uuid, nx_uuid: apfs::random_uuid(&vol_uuid), volname: "M27".into(), case_sensitive: false, role: 0, preboot: None, gpt: true, time: None };
        let mut tree = Tree::default();
        tree.inodes.push(Ino::new(Kind::Dir));
        apfs::write(&tree, &path, &o).unwrap();
        path
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn part(path: &Path, start: u64, block: u32) -> Image {
    let file = File::open(path).unwrap();
    let size = file.metadata().unwrap().len() - start;
    Image { file, start, size, block, fails: false, reads: 0 }
}

fn check(parts: &mut [Image]) -> (Vec<Vec<usize>>, String) {
    let mut log = String::new();
    let found: Vec<_> = parts.iter_mut().enumerate().map(|(i, p)| (vec![i as u8 + 1], identify(&format!("drive {i}"), p, &mut log))).collect();
    (copies(&found), log)
}

const APFS: u64 = 1 << 20;

#[test]
fn one_drive_and_two_installs_start() {
    let d = Dir::new("different");
    let (a, b) = (d.install("a.img"), d.install("b.img"));
    // the whole drive is looked at too: its first block is the partition table
    let (groups, log) = check(&mut [part(&a, 0, 512), part(&a, APFS, 512)]);
    assert!(groups.is_empty() && log.is_empty(), "{groups:?} {log}");
    let (groups, _) = check(&mut [part(&a, APFS, 512), part(&b, APFS, 512)]);
    assert!(groups.is_empty());
}

#[test]
fn exact_copies_are_found_in_any_order_and_with_any_block_size() {
    let d = Dir::new("copy");
    let (a, b, c) = (d.install("a.img"), d.install("b.img"), d.0.join("c.img"));
    fs::copy(&a, &c).unwrap();
    for block in [512, 520, 2048, 4096, 65536] {
        let (groups, log) = check(&mut [part(&b, APFS, 512), part(&c, APFS, block), part(&a, APFS, 512)]);
        assert_eq!(groups, [[1, 2]], "blocks of {block}");
        assert!(log.is_empty());
        let (groups, _) = check(&mut [part(&a, APFS, 512), part(&b, APFS, 512), part(&c, APFS, block)]);
        assert_eq!(groups, [[0, 2]]);
    }
    // the copy was used since: its checkpoint number moved on, it is still the same container
    let mut f = fs::OpenOptions::new().write(true).open(&c).unwrap();
    f.seek(SeekFrom::Start(APFS + 16)).unwrap();
    f.write_all(&77u64.to_le_bytes()).unwrap();
    assert_eq!(check(&mut [part(&a, APFS, 512), part(&c, APFS, 512)]).0, [[0, 1]]);
}

#[test]
fn one_partition_listed_twice_is_no_copy_but_two_paths_are() {
    let d = Dir::new("listed");
    let a = d.install("a.img");
    let groups = |paths: &[&[u8]]| copies(&paths.iter().map(|p| (p.to_vec(), identify("", &mut part(&a, APFS, 512), &mut String::new()))).collect::<Vec<_>>());
    assert!(groups(&[b"usb1", b"usb1"]).is_empty());
    assert_eq!(groups(&[b"usb1", b"usb2", b"usb1", b"usb2"]), [[0, 1]]);
    // without a path nobody can say that it is the same one
    assert_eq!(groups(&[b"", b""]), [[0, 1]]);
}

#[test]
fn the_two_drives_of_a_fusion_drive_are_no_copies() {
    let d = Dir::new("fusion");
    let (ssd, hdd, clone) = (d.install("ssd.img"), d.0.join("hdd.img"), d.0.join("clone.img"));
    // one container on two drives: the superblocks differ in the highest bit of nx_fusion_uuid (offset 1280)
    let fusion = |path: &Path, first: u8| {
        let mut f = fs::OpenOptions::new().write(true).open(path).unwrap();
        f.seek(SeekFrom::Start(APFS + 1280)).unwrap();
        f.write_all(&[&[first][..], &[0x22; 15]].concat()).unwrap();
    };
    fs::copy(&ssd, &hdd).unwrap();
    fusion(&ssd, 0x91);
    fusion(&hdd, 0x11);
    assert!(check(&mut [part(&ssd, APFS, 512), part(&hdd, APFS, 512)]).0.is_empty());
    fs::copy(&hdd, &clone).unwrap();
    assert_eq!(check(&mut [part(&ssd, APFS, 512), part(&hdd, APFS, 512), part(&clone, APFS, 512)]).0, [[1, 2]]);
}

#[test]
fn a_drive_that_cannot_be_read_never_stops_the_start() {
    let d = Dir::new("bad");
    let a = d.install("a.img");
    for block in [0, 1, 511, 1 << 20] {
        let (groups, log) = check(&mut [part(&a, APFS, 512), part(&a, APFS, block)]);
        assert!(groups.is_empty());
        assert!(log.contains("drive 1: not checked"), "{log}");
    }
    let mut bad = part(&a, APFS, 512);
    bad.fails = true;
    let (groups, log) = check(&mut [part(&a, APFS, 512), bad]);
    assert!(groups.is_empty());
    assert!(log.contains("drive 1: not checked, cannot be read (DEVICE_ERROR)"), "{log}");
    // too small for a container: not even read
    let mut tiny = part(&a, APFS, 512);
    tiny.size = 2048;
    let mut parts = [tiny];
    assert!(check(&mut parts).0.is_empty());
    assert_eq!(parts[0].reads, 0);
}

#[test]
fn an_install_does_not_count_as_a_copy_of_the_stick_it_came_from() {
    let d = Dir::new("stick");
    let (stick, installed) = (d.install("stick.img"), d.install("installed.img"));
    let linux_stick = d.0.join("linux.img");
    fs::write(&linux_stick, vec![0x5a; 8 << 20]).unwrap();
    // two partitions without a container are no copies of each other either
    let (groups, _) = check(&mut [part(&stick, APFS, 512), part(&installed, APFS, 512), part(&linux_stick, 0, 512), part(&linux_stick, 0, 512)]);
    assert!(groups.is_empty());
}

#[test]
fn paths_ports_and_names() {
    // PciRoot/Pci/NVMe/HD(2), as OVMF builds it (ids shortened to what is read)
    let nvme = [[2, 1, 12, 0, 0xd0, 0x41, 3, 10, 0, 0, 0, 0].as_slice(), &[1, 1, 6, 0, 0, 4], &[3, 23, 16, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]].concat();
    let hd = [[4u8, 1, 42, 0, 2, 0, 0, 0].as_slice(), &[0; 34]].concat();
    let whole = [nvme.clone(), hd].concat();
    assert_eq!(drive_path(&whole), (nvme.as_slice(), Some(2)));
    assert_eq!(drive_path(&nvme), (nvme.as_slice(), None));
    assert_eq!(port(&nvme, Some((1, 0, 0))), "NVMe at PCI 01:00.0");
    assert_eq!(port(&[3, 18, 10, 0, 2, 0, 0xff, 0xff, 0, 0], Some((0, 0x1f, 2))), "SATA port 2 (the first is 0) at PCI 00:1f.2");
    assert_eq!(port(&[3, 5, 6, 0, 0, 0, 3, 5, 6, 0, 2, 0], None), "USB port 1.3");
    // a broken path ends the walk
    for bad in [&[][..], &[4], &[3, 18, 0, 0], &[3, 18, 200, 0, 1], &[3, 5, 3, 0]] {
        drive_path(bad);
        port(bad, None);
    }

    let mut ata = [0u8; 512];
    for (at, padded) in [(54, format!("{:40}", "Samsung SSD 860 EVO")), (20, format!("{:>20}", "S3Z9NB0K123456A"))] {
        for (to, from) in ata[at..].chunks_mut(2).zip(padded.as_bytes().chunks(2)) {
            to.copy_from_slice(&[from[1], from[0]]);
        }
    }
    let names = |m: &str, s: Option<&str>| Names { model: Some(m.into()), serial: s.map(Into::into) };
    assert_eq!(ata_names(&ata), names("Samsung SSD 860 EVO", Some("S3Z9NB0K123456A")));
    let mut id = [0u8; 4096];
    id[24..64].copy_from_slice(format!("{:40}", "QEMU NVMe Ctrl").as_bytes());
    id[4..24].copy_from_slice(format!("{:20}", "COPY").as_bytes());
    assert_eq!(nvme_names(&id), names("QEMU NVMe Ctrl", Some("COPY")));
    let mut inq = [0u8; 96];
    inq[8..32].copy_from_slice(format!("{:24}", "SanDisk Ultra USB 3.0").as_bytes());
    assert_eq!(scsi_names(&inq), names("SanDisk Ultra USB 3.0", None));
    assert_eq!(nvme_names(&[0; 4096]), Names::default());
    assert_eq!(ata_names(&[0; 10]), Names::default());
}

#[test]
fn the_screen_says_what_to_do_and_fits() {
    let place = |model: Option<&str>, serial: Option<&str>, port: &str, started_from| Place { names: Names { model: model.map(Into::into), serial: serial.map(Into::into) }, bytes: 1_000_204_886_016, port: port.into(), partition: Some(2), started_from };
    let s = screen(&[vec![
        place(Some("Samsung SSD 860 EVO 1TB"), Some("S3Z9NB0K123456A"), "SATA port 2 (the first is 0) at PCI 00:1f.2", true),
        place(None, Some("AB1"), "NVMe at PCI 01:00.0", false),
        place(None, None, "USB port 3", false),
    ]]);
    assert!(s.contains("  - Samsung SSD 860 EVO 1TB, 1000 GB, SATA port 2 (the first is 0) at PCI 00:1f.2, partition 2\n    serial ending 23456A\n    (this PC started Anathema from this drive)\n"), "{s}");
    assert!(s.contains("  - Drive without a name, 1000 GB, NVMe at PCI 01:00.0, partition 2\n    serial ending AB1\n"));
    assert!(s.contains("USB port 3, partition 2\n\nmacOS"), "{s}");
    assert!(s.contains("disconnect all but one"));
    assert!(s.contains("press C. macOS may then change any of these drives."));
    assert!(s.is_ascii(), "the firmware's font");
    assert!(s.lines().filter(|l| !l.starts_with("  - ")).all(|l| l.len() < 80), "{s}");
}

#[test]
fn only_whole_words_change_what_is_done() {
    assert_eq!(choice("-v anxtwin=1 serial=3"), Choice::GoOn);
    assert_eq!(choice("-v anxtwin=0\r\n"), Choice::Off);
    assert_eq!(choice("anxtwin=1 -v anxtwin=0"), Choice::Off);
    for args in ["", "-v", "anxtwin=10", "anxtwin=2", "xanxtwin=1", "anxtwin"] {
        assert_eq!(choice(args), Choice::Ask, "{args}");
    }
}

#[test]
fn only_controllers_that_can_have_drives_are_connected_usb_last() {
    let mut list = [0x0c0330, 0x080501, 0x010400, 0x010802, 0x0c0320, 0x010601, 0x010700];
    list.sort_by_key(|c| drive_controller(*c).unwrap().0);
    assert_eq!(list, [0x010802, 0x010601, 0x010400, 0x010700, 0x080501, 0x0c0330, 0x0c0320]);
    // graphics, network, bridge, sound, smbus, usb4 router, usb device mode
    for class in [0x030000, 0x020000, 0x028000, 0x060400, 0x040300, 0x0c0500, 0x0c0340, 0x0c03fe] {
        assert_eq!(drive_controller(class), None, "{class:06x}");
    }
}
