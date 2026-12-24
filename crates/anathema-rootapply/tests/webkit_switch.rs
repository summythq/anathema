//! anathema-bootfix sets WebKit's switch for drawing into bitmaps where there is no Metal, takes it away again where
//! there is, and leaves a value alone that isn't its own. Runs the script against stand-ins for the macOS tools.
#![cfg(unix)]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::Command;

const BOOTFIX: &str = include_str!("../../../tools/m27/r273/pipeline/guest/anathema-bootfix.sh");

struct Mac(PathBuf);

impl Mac {
    fn new(name: &str) -> Mac {
        let dir = std::env::temp_dir().join(format!("anx-webkit-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("bin")).unwrap();
        let d = dir.display();
        for (tool, body) in [
            ("ioreg", format!("cat {d}/ioreg 2>/dev/null")),
            ("sysctl", format!("cat {d}/bootargs 2>/dev/null")),
            ("pgrep", format!("[ -e {d}/windowserver ]")),
            // only our key; what loginwindow's preferences hold is asked first and isn't there
            (
                "defaults",
                format!(
                    "[ \"$3\" = WebKitDebugAcceleratedDrawingEnabled ] || exit 1\ncase $1 in read) cat {d}/key 2>/dev/null ;; \
                     write) [ \"$4 $5\" = '-bool false' ] && echo 0 > {d}/key ;; delete) rm {d}/key ;; esac"
                ),
            ),
            ("chmod", "exit 0".into()),
        ] {
            let p = dir.join("bin").join(tool);
            fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
            fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
        }
        // the parts for once per boot are done
        fs::write(dir.join("anathema-bootfix.done"), "").unwrap();
        let sh = BOOTFIX
            .replace("PATH=/usr/bin:/bin:/usr/sbin:/sbin", &format!("PATH={d}/bin:/usr/bin:/bin"))
            .replace("> /dev/console", "> /dev/null")
            .replace("/var/run/", &format!("{d}/"))
            .replace("/var/db/", &format!("{d}/"));
        fs::write(dir.join("bootfix"), sh).unwrap();
        let m = Mac(dir);
        m.set("windowserver", Some(""));
        m
    }

    fn set(&self, file: &str, text: Option<&str>) {
        match text {
            Some(t) => fs::write(self.0.join(file), t).unwrap(),
            None => fs::remove_file(self.0.join(file)).unwrap(),
        }
    }

    fn metal(&self, on: bool) {
        self.set("ioreg", Some(if on { "      \"MetalPluginName\" = \"AnathemaMetal\"\n" } else { "" }));
    }

    /// one run of the job; the key's value after it
    fn run(&self) -> Option<String> {
        assert!(Command::new("/bin/sh").arg(self.0.join("bootfix")).status().unwrap().success());
        fs::read_to_string(self.0.join("key")).ok().map(|s| s.trim().to_string())
    }
}

impl Drop for Mac {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn follows_the_card() {
    let m = Mac::new("card");
    let zero = Some("0".to_string());
    m.metal(false);
    assert_eq!(m.run(), zero);
    assert_eq!(m.run(), zero);
    // a card with a driver goes in
    m.metal(true);
    assert_eq!(m.run(), None);
    assert_eq!(m.run(), None);
    // the driver gives up, or the next start is a plain one: the card is there, Metal isn't
    m.metal(false);
    assert_eq!(m.run(), zero);
    // Metal for listed programs only: none for WebKit
    m.metal(true);
    m.set("bootargs", Some("-v anametal=1 dk=0x8001"));
    assert_eq!(m.run(), zero);
    m.set("bootargs", Some("-v anametal=12"));
    assert_eq!(m.run(), None);
}

#[test]
fn waits_for_windowserver() {
    let m = Mac::new("early");
    m.metal(false);
    m.set("windowserver", None);
    assert_eq!(m.run(), None);
    m.set("windowserver", Some(""));
    assert_eq!(m.run().as_deref(), Some("0"));
    m.metal(true);
    m.set("windowserver", None);
    assert_eq!(m.run().as_deref(), Some("0"));
}

#[test]
fn leaves_somebody_elses_value_alone() {
    for theirs in ["0", "1"] {
        let m = Mac::new(&format!("own{theirs}"));
        m.set("key", Some(theirs));
        for metal in [false, true, false, true] {
            m.metal(metal);
            assert_eq!(m.run().as_deref(), Some(theirs), "Metal {metal}");
        }
    }
    // ours, then changed by somebody: theirs from then on
    let m = Mac::new("changed");
    m.metal(false);
    m.run();
    m.set("key", Some("1"));
    for metal in [false, true, false, true] {
        m.metal(metal);
        assert_eq!(m.run().as_deref(), Some("1"), "Metal {metal}");
    }
}
