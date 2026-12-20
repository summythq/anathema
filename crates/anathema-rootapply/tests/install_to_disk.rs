//! install-to-disk.sh, the installer on the stick, run against stand-ins for the macOS tools.
#![cfg(unix)]

use std::fs;
use std::path::Path;
use std::process::Command;

const SCRIPT: &str = include_str!("../../../tools/m27/r273/usb/agent/install-to-disk.sh");

fn scratch(name: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("anx-inst-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

fn sh(script: &Path, args: &[&Path]) -> bool {
    Command::new("/bin/sh").arg(script).args(args).status().unwrap().success()
}

#[test]
fn the_copy_does_not_name_the_sticks_data_volume() {
    let from = SCRIPT.find("drop_data_line() {").unwrap();
    let func = &SCRIPT[from..from + SCRIPT[from..].find("\n}\n").unwrap() + 3];
    let d = scratch("fstab");
    fs::write(d.join("f.sh"), format!("{func}drop_data_line \"$1\"\n")).unwrap();
    let f = d.join("fstab");
    let keep = "# comment\nUUID=AAAA /Users/x/disk apfs rw\n";
    for (before, after) in [
        (format!("UUID=BBBB /System/Volumes/Data apfs rw,nobrowse\n{keep}LABEL=AnxData\t/System/Volumes/Data\tapfs rw\n"), keep),
        (keep.to_string(), keep),
        ("UUID=BBBB /System/Volumes/Data apfs rw,nobrowse\n".to_string(), ""),
    ] {
        fs::write(&f, before).unwrap();
        assert!(sh(&d.join("f.sh"), &[&f]));
        assert_eq!(fs::read_to_string(&f).unwrap(), after);
    }
    fs::remove_file(&f).unwrap();
    assert!(sh(&d.join("f.sh"), &[&f]) && !f.exists(), "no fstab: nothing to do");
    fs::remove_dir_all(&d).unwrap();
    // after the copy, on the copy
    let copy = SCRIPT.find("/usr/bin/tar -xpf -").unwrap();
    assert!(SCRIPT[copy..].contains("  drop_data_line \"$DST/private/etc/fstab\" || fail "));
}

/// Runs the whole script up to the erase, which the `diskutil` stand-in only notes down; it then stops there, because
/// the stand-in has no new volume to show. `stores` is what `diskutil apfs list` says, one slice per container, and
/// `later` what it says from the second time on. Returns the calls that change a drive, and what the script printed.
fn erase(name: &str, target: &str, stores: Option<&[&[&str]]>, later: Option<&[&[&str]]>) -> (String, String) {
    let d = scratch(name);
    let p = d.display().to_string();
    fs::create_dir_all(d.join("private/var/tmp")).unwrap();
    // "key=value" lines in place of a plist: both sides of the pipe are stand-ins
    let list = |c: Option<&[&[&str]]>| -> String {
        let Some(c) = c else { return String::new() };
        let mut t = format!("Containers={}\n", c.len());
        for (i, st) in c.iter().enumerate() {
            t += &format!("Containers.{i}.ContainerReference=disk{}\nContainers.{i}.PhysicalStores={}\n", 20 + i, st.len());
            for (j, s) in st.iter().enumerate() {
                t += &format!("Containers.{i}.PhysicalStores.{j}.DeviceIdentifier={s}\n");
            }
        }
        t
    };
    fs::write(d.join("apfs1"), list(stores)).unwrap();
    fs::write(d.join("apfs2"), list(later)).unwrap();
    let part = |n: &str, content: &str| format!("WholeDisk=false\nVirtualOrPhysical=Physical\nContent={content}\nTotalSize=100000000000\nParentWholeDisk={n}\n");
    for (f, t) in [
        ("info-_", "VolumeName=M27\nAPFSPhysicalStores.0.APFSPhysicalStore=disk9s2\n".to_string()),
        ("info-disk1", "WholeDisk=true\nVirtualOrPhysical=Physical\nTotalSize=200000000000\nMediaName=Drive\n".to_string()),
        ("info-disk1s1", part("disk1", "EFI")),
        ("info-disk1s2", part("disk1", "Apple_APFS")),
        ("info-disk9s1", part("disk9", "EFI")),
        ("info-disk9s2", part("disk9", "Apple_APFS")),
        ("list-disk1", TABLE.replace("diskN", "disk1")),
        ("list-disk9", TABLE.replace("diskN", "disk9")),
    ] {
        fs::write(d.join(f), t).unwrap();
    }
    let tools = [
        (
            "/usr/sbin/diskutil",
            format!(
                "case \"$1 $2\" in\n'info -plist') cat \"{p}/info-$(echo \"${{3#/dev/}}\" | tr / _)\" 2>/dev/null ;;\n\
                 'list -plist') cat \"{p}/list-$3\" 2>/dev/null ;;\n\
                 'apfs list') if [ -e {p}/asked ]; then cat {p}/apfs2; else : > {p}/asked; cat {p}/apfs1; fi ;;\n\
                 unmount*) ;;\n*) echo \"$*\" >> {p}/calls ;;\nesac"
            ),
        ),
        ("/usr/bin/plutil", "while IFS= read -r l; do case $l in \"$2=\"*) echo \"${l#*=}\"; exit 0 ;; esac; done; exit 1".to_string()),
        ("/usr/sbin/sysctl", "case $2 in machdep.cpu.vendor) echo GenuineIntel ;; *) echo 0 ;; esac".to_string()),
        ("/usr/bin/sw_vers", "case $1 in -buildVersion) echo 26C62 ;; *) echo 27.3 ;; esac".to_string()),
        ("/usr/bin/id", "echo 0".to_string()),
        ("/usr/bin/stat", "echo 100000000000".to_string()),
        ("/bin/dd", "for a; do case $a in of=*) echo empty > \"${a#of=}\" ;; esac; done".to_string()),
    ];
    let mut text = SCRIPT.replace("/private/var/tmp", &format!("{p}/private/var/tmp")).replace("/usr/local/m27/installer-mode", &format!("{p}/apfs1"));
    for (path, body) in &tools {
        let f = d.join(path.rsplit('/').next().unwrap());
        fs::write(&f, format!("{body}\n")).unwrap();
        assert!(text.contains(path));
        text = text.replace(path, &format!("/bin/sh {}", f.display()));
    }
    fs::write(d.join("script"), text).unwrap();
    fs::write(d.join("calls"), "").unwrap();
    let out = Command::new("/bin/sh").arg(d.join("script")).arg(target).env("M27_INNER", "1").env("M27_LOG", d.join("log")).output().unwrap();
    let r = (fs::read_to_string(d.join("calls")).unwrap(), String::from_utf8_lossy(&out.stdout).into_owned());
    fs::remove_dir_all(&d).unwrap();
    r
}

const TABLE: &str = "AllDisksAndPartitions.0.Partitions.0.DeviceIdentifier=diskNs1\nAllDisksAndPartitions.0.Partitions.0.Content=EFI\n\
    AllDisksAndPartitions.0.Partitions.1.DeviceIdentifier=diskNs2\nAllDisksAndPartitions.0.Partitions.1.Content=Apple_APFS\n";

#[test]
fn erases_a_container_that_lies_on_the_chosen_target_alone() {
    let c: &[&[&str]] = &[&["disk9s2"], &["disk1s2"], &["disk10s2", "disk11s2"]];
    let (calls, out) = erase("part", "disk1s2", Some(c), Some(c));
    assert_eq!(calls, "apfs deleteContainer disk21 M27TMP\neraseVolume APFS M27 /dev/disk1s2\n", "{out}");
    let (calls, out) = erase("disk", "disk1", Some(c), Some(c));
    assert_eq!(calls, "eraseDisk APFS M27 GPT /dev/disk1\n", "{out}");
}

#[test]
fn refuses_a_container_that_reaches_another_drive() {
    for c in [&[&["disk9s2"][..], &["disk1s2", "disk2s2"]][..], &[&["disk9s2"], &["disk2s2", "disk1s2"]], &[&["disk10s2", "disk1s2"]]] {
        for target in ["disk1s2", "disk1"] {
            let (calls, out) = erase("fusion", target, Some(c), Some(c));
            assert_eq!(calls, "", "{target} {c:?}");
            assert!(out.contains("also lies on disk") && out.contains("nothing was erased") && !out.contains("erasing now"), "{out}");
        }
    }
}

#[test]
fn refuses_when_the_list_is_unreadable_or_changes_before_the_erase() {
    let one: &[&[&str]] = &[&["disk1s2"]];
    for (first, later) in [(None, None), (Some(one), None), (Some(one), Some(&[&["disk1s2", "disk2s2"][..]][..])), (Some(one), Some(&[][..]))] {
        for target in ["disk1s2", "disk1"] {
            let (calls, out) = erase("changed", target, first, later);
            assert_eq!(calls, "", "{target} {first:?} {later:?}");
            assert!(out.contains("nothing was erased"), "{out}");
        }
    }
}
