//! anathema-bootfix may only touch the APFS container `/` is in. Runs the script's Data volume part against stand-ins
//! for the macOS tools, with other drives listed first.
#![cfg(unix)]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::Command;

const SCRIPT: &str = include_str!("../../../tools/m27/r273/pipeline/guest/anathema-bootfix.sh");
const DATA: &str = "/System/Volumes/Data";
/// A Mac's drive and another Anathema, both listed before the drive `/` is on.
const FOREIGN: &[(&str, &str, &str)] = &[
    ("disk1s1", "AAAA-1", "Macintosh HD"),
    ("disk1s2", "AAAA-2", "Data"),
    ("disk2s1", "BBBB-1", "M27"),
    ("disk2s4", "BBBB-4", "AnxData"),
];

struct Mac {
    dir: PathBuf,
}

struct Ran {
    /// every call that changes a drive
    calls: String,
    log: String,
    fstab: String,
    mounts: String,
}

impl Mac {
    fn new(name: &str, vols: &[(&str, &str, &str)], mounts: &str, fstab: &str, bootuuid: &str) -> Mac {
        let dir = std::env::temp_dir().join(format!("anx-datavol-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("bin")).unwrap();
        for (f, s) in [("calls", ""), ("log", ""), ("fstab", fstab), ("mounts", mounts), ("bootuuid", bootuuid)] {
            fs::write(dir.join(f), s).unwrap();
        }
        let m = Mac { dir };
        let all: String = vols.iter().map(|(d, u, n)| ioreg(d, u, n)).collect();
        fs::write(m.dir.join("ioreg"), all).unwrap();
        fs::write(m.dir.join("added"), ioreg("disk3s5", "CCCC-5", "AnxData")).unwrap();
        let d = m.dir.display();
        for (tool, body) in [
            ("ioreg", format!("cat {d}/ioreg")),
            ("mount", format!("cat {d}/mounts")),
            ("sysctl", format!("cat {d}/bootuuid; [ -s {d}/bootuuid ]")),
            ("diskutil", format!("[ \"$1\" = list ] && exit 0; echo \"diskutil $*\" >> {d}/calls; cat {d}/added >> {d}/ioreg")),
            ("mount_apfs", format!("echo \"mount_apfs $*\" >> {d}/calls; echo \"$1 on $2 (apfs, local, journaled)\" >> {d}/mounts")),
            (
                "umount",
                format!("echo \"umount $*\" >> {d}/calls; [ -e {d}/busy ] && exit 1; grep -v -e \"^$1 on \" -e \" on $1 (\" {d}/mounts > {d}/m2; mv {d}/m2 {d}/mounts"),
            ),
            ("defaults", "exit 1".into()),
            ("pmset", "exit 0".into()),
            ("launchctl", "exit 0".into()),
            ("sleep", "exit 0".into()),
        ] {
            let p = m.dir.join("bin").join(tool);
            fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
            fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
        }
        m
    }

    fn run(&self) -> Ran {
        let d = self.dir.display().to_string();
        // the same script, only with its absolute paths moved into our folder
        let sh = SCRIPT
            .replace("PATH=/usr/bin:/bin:/usr/sbin:/sbin", &format!("PATH={d}/bin:/usr/bin:/bin"))
            .replace("> /dev/console", &format!(">> {d}/log"))
            .replace("/etc/fstab", &format!("{d}/fstab"))
            .replace("/var/run/", &format!("{d}/"))
            .replace("L=/System/", &format!("L={d}/System/"))
            .replace("mkdir -p $M", ":");
        assert_eq!(sh.matches(" /System/").count(), SCRIPT.matches(" /System/").count());
        fs::write(self.dir.join("script"), sh).unwrap();
        let st = Command::new("/bin/sh").arg(self.dir.join("script")).status().unwrap();
        assert!(st.success());
        let get = |f: &str| fs::read_to_string(self.dir.join(f)).unwrap();
        let r = Ran { calls: get("calls"), log: get("log"), fstab: get("fstab"), mounts: get("mounts") };
        fs::remove_dir_all(&self.dir).unwrap();
        r
    }
}

fn ioreg(dev: &str, uuid: &str, name: &str) -> String {
    format!(
        "+-o {name}@5  <class AppleAPFSVolume, id 0x1000004c1, registered, matched, active, busy 0 (0 ms), retain 12>\n    \
         {{\n      \"FullName\" = \"{name}\"\n      \"BSD Name\" = \"{dev}\"\n      \"Role\" = (\"None\")\n      \"UUID\" = \"{uuid}\"\n    }}\n    \n"
    )
}

fn with_root(extra: &[(&'static str, &'static str, &'static str)]) -> Vec<(&'static str, &'static str, &'static str)> {
    [FOREIGN, &[("disk3s1", "CCCC-1", "M27")], extra].concat()
}

const ROOT: &str = "/dev/disk3s1 on / (apfs, local, journaled)\ndevfs on /dev (devfs, local, nobrowse)\n";

#[test]
fn adds_the_volume_to_the_root_container_only() {
    let r = Mac::new("add", &with_root(&[]), ROOT, "", "cccc-1").run();
    assert_eq!(r.calls, format!("diskutil apfs addVolume disk3 APFS AnxData -nomount\nmount_apfs /dev/disk3s5 {DATA}\n"));
    assert!(r.log.contains("left disk2s4 alone"), "{}", r.log);
    assert_eq!(r.fstab, "");
}

#[test]
fn mounts_its_own_volume_and_drops_a_line_for_another_drive() {
    let fstab = format!("UUID=BBBB-4 {DATA} apfs rw,nobrowse\nUUID=DDDD-1 /Users/x/disk apfs rw\n");
    let r = Mac::new("own", &with_root(&[("disk3s5", "CCCC-5", "AnxData")]), ROOT, &fstab, "CCCC-1").run();
    assert_eq!(r.calls, format!("mount_apfs /dev/disk3s5 {DATA}\n"));
    assert_eq!(r.fstab, "UUID=DDDD-1 /Users/x/disk apfs rw\n");
}

#[test]
fn a_bit_for_bit_copy_of_this_install_is_not_taken_for_it() {
    let copy = [("disk1s1", "CCCC-1", "M27"), ("disk1s5", "CCCC-5", "AnxData"), ("disk3s1", "CCCC-1", "M27"), ("disk3s5", "CCCC-5", "AnxData")];
    let r = Mac::new("copy", &copy, ROOT, "", "CCCC-1").run();
    assert_eq!(r.calls, format!("mount_apfs /dev/disk3s5 {DATA}\n"));
    // disk30 is not disk3
    let near = [("disk30s5", "EEEE-5", "AnxData"), ("disk3s1", "CCCC-1", "M27"), ("disk3s5", "CCCC-5", "AnxData")];
    let r = Mac::new("near", &near, ROOT, "", "CCCC-1").run();
    assert_eq!(r.calls, format!("mount_apfs /dev/disk3s5 {DATA}\n"));
}

#[test]
fn another_drives_volume_is_taken_off_our_mount_point() {
    let mounts = format!("{ROOT}/dev/disk2s4 on {DATA} (apfs, local, journaled, nobrowse)\n");
    let own = with_root(&[("disk3s5", "CCCC-5", "AnxData")]);
    let r = Mac::new("off", &own, &mounts, "", "CCCC-1").run();
    assert_eq!(r.calls, format!("umount {DATA}\nmount_apfs /dev/disk3s5 {DATA}\n"));
    assert!(!r.mounts.contains("disk2s4"));
    let m = Mac::new("busy", &own, &mounts, "", "CCCC-1");
    fs::write(m.dir.join("busy"), "").unwrap();
    assert_eq!(m.run().calls, format!("umount {DATA}\n"));
}

#[test]
fn changes_nothing_when_the_container_is_not_certain() {
    let fstab = format!("UUID=BBBB-4 {DATA} apfs rw,nobrowse\n");
    let own = with_root(&[("disk3s5", "CCCC-5", "AnxData")]);
    let two_roots = format!("{ROOT}/dev/disk1s1 on / (apfs, local)\n");
    for (name, vols, mounts, bootuuid) in [
        ("no-bootuuid", &own[..], ROOT, ""),
        ("other-bootuuid", &own[..], ROOT, "AAAA-1"),
        ("no-root", &own[..], "root_device on / (apfs, local)\n", "CCCC-1"),
        ("two-roots", &own[..], &two_roots[..], "CCCC-1"),
        ("root-not-listed", FOREIGN, ROOT, "CCCC-1"),
        ("nothing-listed", &[], ROOT, "CCCC-1"),
    ] {
        let r = Mac::new(name, vols, mounts, &fstab, bootuuid).run();
        assert_eq!(r.calls, "", "{name}");
        assert_eq!(r.fstab, fstab, "{name}");
        assert_eq!(r.log.matches("changed nothing").count(), 1, "{name}: {}", r.log);
    }
}

#[test]
fn two_of_ours_mount_none() {
    let r = Mac::new("two", &with_root(&[("disk3s5", "CCCC-5", "AnxData"), ("disk3s6", "CCCC-6", "AnxData")]), ROOT, "", "CCCC-1").run();
    assert_eq!(r.calls, "");
}
