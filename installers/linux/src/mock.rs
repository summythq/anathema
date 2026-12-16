//! `--mock`: replays canned events with the same shape and exit codes as the core (apps/shared/mock/anathema-core).
//! Nothing is downloaded, built or written. ANATHEMA_MOCK_SPEED scales the delays (default 1, 0 = instant).

use crate::backend::{Dirs, Job, Msg, Outcome};
use async_channel::Sender;
use serde_json::{json, Value};
use std::time::Duration;

const LICENSE: &str = include_str!("../../../apps/shared/mock/license.txt");
const LIMITATIONS: &str = include_str!("../../../apps/shared/mock/limitations.json");

/// ANATHEMA_MOCK_SCENARIO, as in apps/shared/mock/anathema-core: ok, no-disks, bad-hardware, fetch-network, space,
/// build-error, write-error, admin, no-drives (only the system disk), core-missing.
pub fn scenario() -> String {
    std::env::var("ANATHEMA_MOCK_SCENARIO").unwrap_or_else(|_| "ok".into())
}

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

fn error(tx: &Sender<Msg>, code: &str, text: &str, hint: &str) {
    ev(tx, json!({"event": "error", "code": code, "text": text, "hint": hint}));
}

fn progress_to(tx: &Sender<Msg>, total: u64, unit: &str, secs: f64, stop_at: f64) {
    for i in 1..=20u64 {
        if i as f64 / 20.0 > stop_at {
            return;
        }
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
    let bad = scenario() == "bad-hardware";
    let c = |item: &str, name: &str, status: &str, detail: &str| json!({"event": "check", "item": item, "name": name, "status": status, "detail": detail});
    let cpu = if bad { c("cpu", "Intel(R) Pentium(R) 4", "unsupported", "too old for macOS 27") } else { c("cpu", "Intel(R) Core(TM) i5-4570 CPU @ 3.20GHz", "supported", "Haswell to Cascade Lake boot to the desktop in QEMU") };
    let fw = if bad { c("firmware", "legacy BIOS", "unsupported", "boot in UEFI mode and turn CSM off") } else { c("firmware", "UEFI", "supported", "") };
    vec![
        cpu,
        c("ram", "15.9 GB", "supported", ""),
        fw,
        c("secure-boot", "Secure Boot off", "supported", ""),
        c("storage", "Intel SATA RAID [8086:2822]", "supported", "Intel RAID mode, driven as AHCI"),
        c("network", "Intel I217-LM [8086:153a]", "unsupported", "Ethernet will not work in beta1"),
        c("gpu", "Intel HD Graphics 4600 [8086:0412]", "partial", "framebuffer only, the desktop is drawn in software"),
        c("audio", "Intel HD Audio [8086:8c20]", "unsupported", "no HD Audio codec driver yet: no sound"),
        c("usb", "Intel xHCI [8086:8c31]", "partial", "xHCI works; at most 15 ports"),
    ]
}

pub fn limitations() -> Vec<String> {
    serde_json::from_str(LIMITATIONS).unwrap_or_default()
}

pub fn next_steps() -> Vec<String> {
    vec![
        "Restart the PC and open the firmware setup (Del or F2). Set UEFI boot, Secure Boot off and CSM off.".into(),
        "SATA mode: AHCI. Intel RAID mode works as it is.".into(),
        "Open the boot menu (F12 on Dell and Lenovo, F11 on MSI and ASRock, F8 on ASUS, F9 on HP) and pick the USB drive.".into(),
        "If it fails: plug the USB drive back into this computer, make the report here, and post the zip in #hardware-reports on the Discord.".into(),
        "The install onto the internal drive happens from the booted USB drive, not in this app.".into(),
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
            for (i, v) in disks_json().into_iter().enumerate() {
                // no-disks: only the system disk and a fixed one, nothing a stick could be
                if (scenario() == "no-disks" && i >= 2) || (scenario() == "no-drives" && i >= 1) {
                    break;
                }
                ev(tx, v);
            }
            ok
        }
        Job::Fetch { accept, .. } => {
            ev(tx, json!({"event": "step", "id": "catalog", "title": "Finding macOS 27.3 in Apple's catalog"}));
            pause(0.3);
            if scenario() == "fetch-network" {
                error(tx, "failed", "error sending request for url (https://swscan.apple.com/...)", "check the internet connection and try again");
                return Outcome { code: 1, detail: String::new() };
            }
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
            ev(tx, json!({"event": "fetched", "path": dirs.cache.join("InstallAssistant.pkg").display().to_string(), "build": anathema_media::kdk::pin::M27_BUILD}));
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
                if id == "root" && matches!(scenario().as_str(), "build-error" | "space") {
                    progress_to(tx, total, unit, 1.5, 0.4);
                    let space = scenario() == "space";
                    error(tx, "failed", if space { "step root: No space left on device (os error 28)" } else { "step root: the dyld cache has an unexpected layout" }, if space { "free some space and run it again" } else { "" });
                    return Outcome { code: 1, detail: String::new() };
                }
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
            if scenario() == "admin" {
                error(tx, "admin", &format!("cannot open /dev/{disk}: Permission denied"), "writing a disk needs administrator rights");
                return Outcome { code: 1, detail: String::new() };
            }
            ev(tx, json!({"event": "step", "id": "write", "title": "Writing the USB drive"}));
            if scenario() == "write-error" {
                progress_to(tx, 30_279_000_000, "bytes", 2.5, 0.6);
                error(tx, "failed", "writing at byte 18253611008: Input/output error", "");
                return Outcome { code: 1, detail: String::new() };
            }
            progress(tx, 30_279_000_000, "bytes", 2.5);
            ev(tx, json!({"event": "step", "id": "verify", "title": "Reading the USB drive back"}));
            progress(tx, 30_279_000_000, "bytes", 2.0);
            ev(tx, json!({"event": "log", "level": "info", "text": format!("USB drive {disk} written and verified")}));
            ev(tx, json!({"event": "next", "steps": next_steps()}));
            ok
        }
        Job::Report { zip } => {
            ev(tx, json!({"event": "report", "path": zip.display().to_string(), "files": ["check.jsonl"]}));
            ok
        }
    }
}
