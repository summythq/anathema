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
