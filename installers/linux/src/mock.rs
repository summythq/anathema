//! `--mock`: replays canned events with the same shape and exit codes as the core (apps/shared/mock/anathema-core).
//! Nothing is downloaded, built or written. ANATHEMA_MOCK_SPEED scales the delays (default 1, 0 = instant).

use crate::backend::{Dirs, Job, Msg, Outcome};
use async_channel::Sender;
use serde_json::{json, Value};
use std::time::Duration;

const LICENSE: &str = include_str!("../../../apps/shared/mock/license.txt");
const LIMITATIONS: &str = include_str!("../../../apps/shared/mock/limitations.json");

fn speed() -> f64 {
    std::env::var("ANATHEMA_MOCK_SPEED").ok().and_then(|v| v.parse().ok()).unwrap_or(1.0)
}

fn pause(secs: f64) {
    let s = secs * speed();
    if s > 0.0 {
        std::thread::sleep(Duration::from_secs_f64(s));
    }
}

fn ev(tx: &Sender<Msg>, v: Value) {
    let _ = tx.send_blocking(Msg::Event(v));
}

fn progress(tx: &Sender<Msg>, total: u64, unit: &str, secs: f64) {
    for i in 1..=20u64 {
        pause(secs / 20.0);
        ev(tx, json!({"event": "progress", "done": total * i / 20, "total": total, "unit": unit}));
    }
}

pub fn disks_json() -> Vec<Value> {
    let d = |id: &str, model: &str, size: u64, bus: &str, removable: bool, system: bool, parts: &[(&str, u64)], vols: &[&str]| {
        json!({"event": "disk", "id": id, "model": model, "size": size, "bus": bus, "removable": removable, "system": system,
               "partitions": parts.iter().map(|(i, s)| json!({"id": i, "size": s})).collect::<Vec<_>>(), "volumes": vols})
    };
    vec![
        d("sda", "Samsung SSD 870 EVO", 500_107_862_016, "sata", false, true, &[("sda1", 209_715_200), ("sda2", 499_896_000_000)], &["/"]),
        d("sdb", "WDC WD10EZEX", 1_000_204_886_016, "sata", false, false, &[("sdb1", 1_000_000_000_000)], &["/mnt/data"]),
        d("sdc", "SanDisk Ultra", 61_530_439_680, "usb", true, false, &[("sdc1", 61_529_000_000)], &["/media/PHOTOS"]),
        d("sdd", "Kingston DataTraveler", 31_004_295_168, "usb", true, false, &[], &[]),
        d("sde", "Generic Flash Disk", 8_004_304_896, "usb", true, false, &[("sde1", 8_000_000_000)], &["/media/OLD"]),
    ]
}

pub fn check_json() -> Vec<Value> {
    let c = |item: &str, name: &str, status: &str, detail: &str| json!({"event": "check", "item": item, "name": name, "status": status, "detail": detail});
    vec![
        c("cpu", "Intel(R) Core(TM) i5-4570 CPU @ 3.20GHz", "supported", "Haswell to Cascade Lake boot to the desktop in QEMU"),
        c("ram", "15.9 GB", "supported", ""),
        c("firmware", "UEFI", "supported", ""),
        c("secure-boot", "Secure Boot off", "supported", ""),
        c("usb", "Intel xHCI [8086:8c31]", "partial", "xHCI works; at most 15 ports"),
        c("network", "Intel I217-LM [8086:153a]", "unsupported", "no driver for this Ethernet controller yet"),
        c("gpu", "Intel HD Graphics 4600 [8086:0412]", "partial", "framebuffer only, the desktop is drawn in software"),
        c("storage", "Intel SATA RAID [8086:2822]", "supported", "Intel RAID mode, driven as AHCI"),
        c("audio", "Intel HD Audio [8086:8c20]", "unsupported", "no HD Audio codec driver yet: no sound"),
    ]
}

pub fn limitations() -> Vec<String> {
    serde_json::from_str(LIMITATIONS).unwrap_or_default()
}

pub fn next_steps() -> Vec<String> {
    vec![
        "Restart the PC and open its firmware setup (Del or F2). Set UEFI boot, Secure Boot off, CSM off.".into(),
        "SATA mode: AHCI, except Intel RAID mode, which works as it is.".into(),
        "Open the boot menu (F12 Dell/Lenovo, F11 MSI/ASRock, F8 ASUS, F9 HP) and pick the stick.".into(),
        "If it fails, plug the stick back into this computer, make the report, and post the zip in #hardware-reports on the Discord.".into(),
    ]
}

pub fn run(job: &Job, dirs: &Dirs, tx: &Sender<Msg>) -> Outcome {
    let ok = Outcome { code: 0, detail: String::new() };
    match job {
        Job::Check => {
            for v in check_json() {
                pause(0.08);
                ev(tx, v);
            }
            for t in limitations() {
                ev(tx, json!({"event": "limitation", "text": t}));
            }
            ok
        }
        Job::Disks => {
            pause(0.2);
            for v in disks_json() {
                ev(tx, v);
            }
            ok
        }
        Job::Fetch { accept } => {
            ev(tx, json!({"event": "step", "id": "catalog", "title": "Finding macOS 27.3 in Apple's catalog"}));
            pause(0.3);
            ev(tx, json!({"event": "step", "id": "license", "title": "Apple's software license"}));
            ev(tx, json!({"event": "license", "sha256": "0".repeat(64), "text": LICENSE}));
            if !accept {
                ev(tx, json!({"event": "error", "code": "license", "text": "Apple's license has not been accepted", "hint": "show it to the user, then run again with --accept-license"}));
                return Outcome { code: 3, detail: String::new() };
            }
            ev(tx, json!({"event": "step", "id": "download", "title": "Downloading macOS 27.3 from Apple"}));
            progress(tx, 18_750_000_000, "bytes", 3.0);
            ev(tx, json!({"event": "step", "id": "checksum", "title": "Checking the download"}));
            pause(0.5);
            ev(tx, json!({"event": "fetched", "path": dirs.cache.join("InstallAssistant.pkg").display().to_string(), "build": "26C5056a"}));
            ok
        }
        Job::Build { user, password } => {
            if password.chars().count() < 4 {
                ev(tx, json!({"event": "error", "code": "args", "text": "the password must be at least 4 characters", "hint": ""}));
                return Outcome { code: 1, detail: String::new() };
            }
            let steps: [(&str, &str, u64, &str); 6] = [
                ("extract", "Extracting macOS from Apple's installer", 17_500_000_000, "bytes"),
                ("aot", "Recompiling Apple's arm64 programs for this PC", 214, "binaries"),
                ("root", "Assembling and patching the system", 412_000, "files"),
                ("apfs", "Writing the macOS volume", 0, ""),
                ("kernel", "Preparing the kernel", 1_100_000_000, "bytes"),
                ("esp", "Laying out the boot partition", 0, ""),
            ];
            for (id, title, total, unit) in steps {
                ev(tx, json!({"event": "step", "id": id, "title": title}));
                if total > 0 {
                    progress(tx, total, unit, 1.5);
                } else {
                    pause(0.8);
                }
                if id == "aot" {
                    ev(tx, json!({"event": "warn", "text": "m27aot: usr/libexec/examplehelperd: unsupported instruction"}));
                }
            }
            ev(tx, json!({"event": "built", "out": dirs.out.display().to_string(), "user": user}));
            ok
        }
        Job::WriteStick { disk, .. } => {
            ev(tx, json!({"event": "step", "id": "write", "title": "Writing the stick"}));
            progress(tx, 30_279_000_000, "bytes", 2.5);
            ev(tx, json!({"event": "step", "id": "verify", "title": "Reading the stick back"}));
            progress(tx, 30_279_000_000, "bytes", 2.0);
            ev(tx, json!({"event": "log", "level": "info", "text": format!("stick {disk} written and verified")}));
            ev(tx, json!({"event": "next", "steps": next_steps()}));
            ok
        }
        Job::Report { zip } => {
            ev(tx, json!({"event": "report", "path": zip.display().to_string(), "files": ["check.jsonl"]}));
            ok
        }
    }
}
