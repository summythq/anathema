//! anathema-datavol may only touch the APFS container `/` is in, both as a boot task and when anathema-bootfix repeats
//! it. Runs the scripts against stand-ins for the macOS tools, with other drives listed first.
#![cfg(unix)]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::Command;

const BOOTFIX: &str = include_str!("../../../tools/m27/r273/pipeline/guest/anathema-bootfix.sh");
const DATAVOL: &str = include_str!("../../../tools/m27/r273/pipeline/guest/anathema-datavol.sh");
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
            ("newfs_apfs", format!("echo \"newfs_apfs $*\" >> {d}/calls; cat {d}/added >> {d}/ioreg; [ ! -e {d}/hang ] || exec /bin/sleep 60")),
            (
                "umount",
                format!("echo \"umount $*\" >> {d}/calls; [ -e {d}/busy ] && exit 1; grep -v -e \"^$1 on \" -e \" on $1 (\" {d}/mounts > {d}/m2; mv {d}/m2 {d}/mounts"),
            ),
            ("defaults", "exit 1".into()),
            ("pmset", format!("echo \"$*\" >> {d}/pmset")),
            ("launchctl", "exit 0".into()),
            // "late": the volume shows up while the script waits
            ("sleep", format!("[ ! -e {d}/late ] || {{ rm {d}/late; cat {d}/added >> {d}/ioreg; }}")),
        ] {
            let p = m.dir.join("bin").join(tool);
            fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
            fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
        }
        m
    }

    fn run(&self) -> Ran {
        self.start("bootfix", &[])
    }

    fn command(&self, script: &str, args: &[&str]) -> Command {
        let d = self.dir.display().to_string();
        // the same scripts, only with their absolute paths moved into our folder
        for (name, text) in [("bootfix", BOOTFIX), ("datavol", DATAVOL)] {
            let sh = text
                .replace("PATH=/usr/bin:/bin:/usr/sbin:/sbin", &format!("PATH={d}/bin:/usr/bin:/bin"))
                .replace("> /dev/console", &format!(">> {d}/log"))
                .replace("/etc/fstab", &format!("{d}/fstab"))
                .replace("/var/run/", &format!("{d}/"))
                .replace("/var/db/", &format!("{d}/"))
                .replace("L=/System/", &format!("L={d}/System/"))
                .replace("/usr/local/sbin/anathema-datavol", &format!("/bin/sh {d}/datavol"))
                .replace("mkdir -p $M", ":");
            fs::write(self.dir.join(name), sh).unwrap();
        }
        let mut c = Command::new("/bin/sh");
        c.arg(self.dir.join(script)).args(args);
        c
    }

    fn start(&self, script: &str, args: &[&str]) -> Ran {
        let st = self.command(script, args).status().unwrap();
        assert!(script != "bootfix" || st.success());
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
        let r = Mac::new(name, vols, mounts, &fstab, bootuuid).start("datavol", &["early"]);
        assert_eq!((&r.calls[..], &r.fstab[..]), ("", &fstab[..]), "{name} early");
    }
}

#[test]
fn two_of_ours_mount_none() {
    let r = Mac::new("two", &with_root(&[("disk3s5", "CCCC-5", "AnxData"), ("disk3s6", "CCCC-6", "AnxData")]), ROOT, "", "CCCC-1").run();
    assert_eq!(r.calls, "");
}

#[test]
fn early_needs_no_diskutil_and_bootfix_then_has_nothing_to_do() {
    let r = Mac::new("early", &with_root(&[]), ROOT, "", "CCCC-1").start("datavol", &["early"]);
    assert_eq!(r.calls, format!("newfs_apfs -A -v AnxData /dev/disk3\nmount_apfs /dev/disk3s5 {DATA}\n"));
    let own = with_root(&[("disk3s5", "CCCC-5", "AnxData")]);
    assert_eq!(Mac::new("again", &own, &r.mounts, "", "CCCC-1").run().calls, "");
}

#[test]
fn a_volume_that_shows_up_late_is_not_added_again() {
    let m = Mac::new("late", &with_root(&[]), ROOT, "", "CCCC-1");
    fs::write(m.dir.join("late"), "").unwrap();
    assert_eq!(m.start("datavol", &["early"]).calls, format!("mount_apfs /dev/disk3s5 {DATA}\n"));
}

#[test]
fn bootfix_mounts_what_a_stopped_newfs_apfs_left() {
    let m = Mac::new("hang", &with_root(&[]), ROOT, "", "CCCC-1");
    fs::write(m.dir.join("hang"), "").unwrap();
    // the wrapper's timeout signals the process group
    let mut c = m.command("datavol", &["early"]).process_group(0).spawn().unwrap();
    while !fs::read_to_string(m.dir.join("ioreg")).unwrap().contains("CCCC-5") {
        assert!(c.try_wait().unwrap().is_none(), "ended without adding a volume");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert!(Command::new("/bin/kill").args(["-TERM", "--", &format!("-{}", c.id())]).status().unwrap().success());
    assert!(!c.wait().unwrap().success());
    assert_eq!(m.run().calls, format!("newfs_apfs -A -v AnxData /dev/disk3\nmount_apfs /dev/disk3s5 {DATA}\n"));
}

/// apply.sh over a system that has an older wrapper: new text, and Apple's program stays what .real is.
#[test]
fn apply_sh_replaces_an_older_wrapper() {
    let apply = include_str!("../../../tools/m27/r273/pipeline/guest/apply.sh").replace("\r\n", "\n");
    let from = apply.find("F=$MP/usr/libexec/init_featureflags\n").unwrap();
    let part = &apply[from..from + apply[from..].find("/usr/sbin/chown").unwrap()];
    let dir = std::env::temp_dir().join(format!("anx-wrapper-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let f = dir.join("usr/libexec/init_featureflags");
    fs::create_dir_all(f.parent().unwrap()).unwrap();
    fs::write(&f, "#!/bin/sh\n/usr/libexec/init_featureflags.real \"$@\"\nexit 0\n").unwrap();
    fs::write(f.with_extension("real"), "apple").unwrap();
    for _ in 0..2 {
        assert!(Command::new("/bin/sh").args(["-ec", part]).env("MP", &dir).status().unwrap().success());
        assert!(fs::read_to_string(&f).unwrap().contains("/usr/local/sbin/anathema-datavol early\n"));
        assert_eq!(fs::read_to_string(f.with_extension("real")).unwrap(), "apple");
    }
    fs::remove_dir_all(&dir).unwrap();
}

/// Sleep is switched off at the first start only: a setting made afterwards survives a restart.
#[test]
fn sleep_settings_are_left_alone_after_the_first_start() {
    let m = Mac::new("sleep", &with_root(&[("disk3s5", "CCCC-5", "AnxData")]), ROOT, "", "CCCC-1");
    let asked = || fs::read_to_string(m.dir.join("pmset")).unwrap_or_default().lines().filter(|l| l.contains("displaysleep")).count();
    for start in 1..=2 {
        assert!(m.command("bootfix", &[]).status().unwrap().success());
        assert!(m.dir.join("anathema-bootfix.done").exists());
        // /var/run is empty after a restart
        fs::remove_file(m.dir.join("anathema-bootfix.done")).unwrap();
        assert_eq!(asked(), 1, "start {start}");
    }
    fs::remove_dir_all(&m.dir).unwrap();
}
