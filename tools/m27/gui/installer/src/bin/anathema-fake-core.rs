//! A stand-in for `anathema-core` that replays recorded event streams (../fakecore/*.rec), so the installer's
//! UI and orchestration can be developed, photographed and tested without Apple's servers or a disk.
//!
//! It takes the same commands and options as the real core and behaves like it at the edges: `fetch` without
//! `--accept-license` prints the licence and exits 3, `fetch --license-sha256` refuses another digest, `build`
//! reads the password from stdin and leaves an `out` folder with the files the installer looks at.
//!
//!   FAKE_CORE_SPEED=60   replay sixty times faster than recorded (default 1)
//!   FAKE_CORE_FAIL=aot   stop with an error when this step starts (catalog, download, extract, aot, ...)
//!   FAKE_CORE_PC=weak    the hardware check of a PC that cannot run macOS 27
//!   FAKE_CORE_PC=newcpu  the sample PC with an Intel processor the macOS kernel does not know
//!   FAKE_CORE_LEAK=1     print the account password in the log, as a misbehaving core might

use std::io::{Read, Write};
use std::time::{Duration, Instant};

const FETCH_PREVIEW: &str = include_str!("../../../fakecore/fetch-preview.rec");
const FETCH: &str = include_str!("../../../fakecore/fetch.rec");
const BUILD: &str = include_str!("../../../fakecore/build.rec");
// the stand-in licence, the limitation list and the sample PC are the shared mock's (apps/shared/mock), so every
// front end's mock run shows the same things
const LICENSE: &str = include_str!("../../../../../../apps/shared/mock/license.txt");
const LIMITATIONS: &str = include_str!("../../../../../../apps/shared/mock/limitations.json");

fn license_sha256() -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(LICENSE.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

fn emit(line: &str) {
    let mut o = std::io::stdout().lock();
    let _ = writeln!(o, "{line}");
    let _ = o.flush();
}

fn fail(code: &str, text: &str, hint: &str) -> ! {
    emit(&serde_json::json!({"event": "error", "code": code, "text": text, "hint": hint}).to_string());
    std::process::exit(1);
}

fn replay(rec: &str, speed: f64, fail_at: Option<&str>) {
    let start = Instant::now();
    // FAKE_CORE_SIDE_BY_SIDE: the events of a newer core. Every step says when it began and ends with a `step_end`,
    // the kernel is made while the extraction runs (begun before any step has ended), and the translation is
    // still running when the next step begins (it ends forty events into it), as steps that run side by side do.
    let side_by_side = std::env::var_os("FAKE_CORE_SIDE_BY_SIDE").is_some();
    let mut running: Option<String> = None;
    let mut late: Option<(String, u32)> = None;
    let step_end = |id: &str| emit(&serde_json::json!({"event": "step_end", "id": id, "secs": 1.0, "skipped": false}).to_string());
    let mut downloading = false;
    let mut held = false;
    for row in rec.lines() {
        let Some((t, line)) = row.split_once('\t') else { continue };
        // while this file exists nothing on the internet answers
        downloading = if line.contains("\"event\":\"step\"") { line.contains("\"id\":\"download\"") } else { downloading };
        // FAKE_CORE_HOLD: the download stands still after its first progress until this file is gone, so a test that cuts the
        // connection does not race a download that, at speed 100, is over in under a second
        if downloading && held {
            while std::env::var_os("FAKE_CORE_HOLD").is_some_and(|f| std::path::Path::new(&f).exists()) {
                std::thread::sleep(Duration::from_millis(10));
            }
        }
        if downloading && line.contains("\"event\":\"progress\"") {
            held = true;
        }
        if downloading && std::env::var_os("FAKE_CORE_NO_INTERNET").is_some_and(|f| std::path::Path::new(&f).exists()) {
            fail("fetch", "range 10485760-20971519 of https://swcdn.apple.com/x: error sending request", "check the network connection and try again; what was downloaded is kept");
        }
        let due = Duration::from_secs_f64(t.parse::<f64>().unwrap_or(0.0) / speed);
        if let Some(wait) = due.checked_sub(start.elapsed()) {
            std::thread::sleep(wait);
        }
        if let (Some(f), Ok(v)) = (fail_at, serde_json::from_str::<serde_json::Value>(line)) {
            if v["event"] == "step" && v["id"] == f {
                emit(line);
                std::thread::sleep(Duration::from_secs_f64(2.0 / speed.min(20.0)));
                match f {
                    "download" => fail("network", "the download from Apple stopped: connection reset (after 5 tries)", "check the network connection and try again; what was downloaded is kept"),
                    "aot" => fail("aot", "recompiling 3 programs failed: usr/libexec/exampled: exit Some(1): unresolved jump table", "this is a bug in Anathema, not in your PC: send the report"),
                    _ => fail(f, &format!("the {f} step failed (simulated)"), "this failure was asked for with FAKE_CORE_FAIL"),
                }
            }
        }
        // the recording's own licence text is not kept: the shared stand-in is sent, with its real digest
        if line.starts_with("{\"event\":\"license\"") {
            emit(&serde_json::json!({"event": "license", "sha256": license_sha256(), "text": LICENSE}).to_string());
            continue;
        }
        if side_by_side {
            if let Some((id, left)) = late.as_mut() {
                *left -= 1;
                if *left == 0 {
                    step_end(id);
                    late = None;
                }
            }
            if let Ok(mut v) = serde_json::from_str::<serde_json::Value>(line) {
                if v["event"] == "step" {
                    if v["id"] == "kernel" {
                        continue; // made beside the extraction already
                    }
                    match running.take() {
                        Some(prev) if prev == "aot" => late = Some((prev, 40)),
                        Some(prev) => {
                            if prev == "extract" {
                                step_end("kernel");
                            }
                            step_end(&prev);
                        }
                        None => {}
                    }
                    running = v["id"].as_str().map(str::to_string);
                    v["t"] = start.elapsed().as_secs_f64().into();
                    emit(&v.to_string());
                    if v["id"] == "extract" {
                        emit(&serde_json::json!({"event": "step", "id": "kernel", "title": "Preparing the kernel", "t": start.elapsed().as_secs_f64()}).to_string());
                        emit(r#"{"event":"progress","step":"kernel","done":1,"total":2,"unit":"bytes"}"#);
                    }
                    continue;
                }
            }
        }
        emit(line);
    }
    if side_by_side {
        if let Some((id, _)) = late {
            step_end(&id);
        }
        if let Some(id) = running {
            step_end(&id);
        }
    }
}

fn opt<'a>(args: &'a [String], name: &str) -> Option<&'a str> {
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).map(String::as_str)
}

fn check(weak: bool, new_cpu: bool) {
    let item = |id: &str, name: &str, status: &str, detail: &str, class: u32| {
        emit(&serde_json::json!({"event": "check", "item": id, "name": name, "status": status, "detail": detail, "class": class}).to_string());
    };
    if weak {
        item("cpu", "Intel(R) Core(TM) i3-2120 CPU @ 3.30GHz", "unknown", "only Haswell to Cascade Lake have been tried", 0);
        item("ram", "3.7 GB", "partial", "less than 8 GB: macOS 27 will be slow", 0);
        item("firmware", "UEFI", "supported", "", 0);
        item("secure-boot", "Secure Boot on", "partial", "If Windows uses BitLocker, save its recovery key first. Then turn Secure Boot off in the firmware setup", 0);
        item("storage", "8086:31e3", "supported", "AHCI", 0x0106);
        item("network", "10ec:c821", "unsupported", "no Wi-Fi", 0x0280);
        item("gpu", "8086:3185", "partial", "Works, but graphics will be slow.", 0x0300);
        item("audio", "8086:3198", "unsupported", "no HD Audio codec driver yet: no sound", 0x0403);
        item("usb", "8086:31a8", "partial", "xHCI works; at most 15 ports", 0x0c03);
    } else {
        // the shared mock's PC, plus a Wi-Fi adapter, which this installer has something to say about
        if new_cpu {
            // the wording of the shared table (crates/anathema-core/data/compat.json) for an Intel model outside the
            // kernel's list
            item("cpu", "13th Gen Intel(R) Core(TM) i5-13400", "unsupported", "the macOS 27 kernel does not know this processor; the loader presents it as Haswell. 12th to 14th generation and low-power Pentium, Celeron and Atom most likely stop while starting, others have not been reported", 0);
        } else {
            item("cpu", "Intel(R) Core(TM) i5-4570 CPU @ 3.20GHz", "supported", "Haswell to Cascade Lake boot to the desktop in QEMU", 0);
        }
        item("ram", "15.9 GB", "supported", "", 0);
        item("firmware", "UEFI", "supported", "", 0);
        item("secure-boot", "Secure Boot off", "supported", "", 0);
        item("usb", "Intel xHCI [8086:8c31]", "partial", "xHCI works; at most 15 ports", 0x0c03);
        item("network", "Intel I217-LM [8086:153a]", "partial", "Intel Gigabit (AnathemaEM): driver is in the build, not tried on every board", 0x0200);
        item("network", "Intel Wireless 7260 [8086:08b1]", "unsupported", "no Wi-Fi", 0x0280);
        item("gpu", "Intel HD Graphics 4600 [8086:0412]", "partial", "Works, but graphics will be slow.", 0x0300);
        item("storage", "Intel SATA RAID [8086:2822]", "supported", "Intel RAID mode, driven as AHCI", 0x0104);
        item("audio", "Intel HD Audio [8086:8c20]", "unsupported", "no HD Audio codec driver yet: no sound", 0x0403);
    }
    for t in serde_json::from_str::<Vec<String>>(LIMITATIONS).unwrap_or_default() {
        emit(&serde_json::json!({"event": "limitation", "text": t}).to_string());
    }
    emit(r#"{"event":"done"}"#);
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let speed: f64 = std::env::var("FAKE_CORE_SPEED").ok().and_then(|s| s.parse().ok()).filter(|s| *s > 0.0).unwrap_or(1.0);
    let fail_at = std::env::var("FAKE_CORE_FAIL").ok();
    let fail_at = fail_at.as_deref();
    match args.first().map(String::as_str) {
        Some("check") => check(std::env::var("FAKE_CORE_PC").as_deref() == Ok("weak"), std::env::var("FAKE_CORE_PC").as_deref() == Ok("newcpu")),
        Some("driver-list") => match std::env::var("FAKE_CORE_DRIVERS").as_deref() {
            Ok("match") => {
                for (hardware, name, level) in [("pci:8086:08b1", "OpenIntel Wireless", "approved"), ("pci:8086:8c31", "USB for Lynx Point", "approved"), ("pci:8086:8c20", "Lynx Point Sound", "test")] {
                    emit(&serde_json::json!({"event": "driver", "hardware": hardware, "name": name, "level": level}).to_string());
                }
                emit(r#"{"event":"done"}"#);
            }
            Ok("other") => {
                emit(&serde_json::json!({"event": "driver", "hardware": "pci:14e4:43a0", "name": "Broadcom Wi-Fi", "level": "test"}).to_string());
                emit(r#"{"event":"done"}"#);
            }
            Ok("broken") => {
                emit("this is not the list");
                std::process::exit(1);
            }
            Ok("slow") => std::thread::sleep(std::time::Duration::from_secs(40)),
            _ => emit(r#"{"event":"done"}"#),
        },
        Some("fetch") => {
            let accepted = args.iter().any(|a| a == "--accept-license");
            match opt(&args, "--media") {
                Some(m) => emit(&serde_json::json!({"event": "log", "level": "info", "text": format!("fake core: taking macOS from {m}")}).to_string()),
                None if std::env::var_os("FAKE_CORE_OFFLINE").is_some() => fail("network", "Apple's software catalog did not answer: no network", "check the network connection and try again"),
                None => {}
            }
            if fail_at == Some("catalog") {
                std::thread::sleep(Duration::from_secs_f64(1.0 / speed.min(10.0)));
                fail("network", "Apple's software catalog did not answer: swscan.apple.com: connection timed out", "check the network connection and try again");
            }
            if !accepted {
                // a preview is quick whatever the speed: at most what was recorded
                replay(FETCH_PREVIEW, speed.max(1.0), None);
                emit(r#"{"event":"error","code":"license","text":"the license has not been accepted","hint":"run fetch --accept-license after reading it"}"#);
                std::process::exit(3);
            }
            if let Some(want) = opt(&args, "--license-sha256") {
                let shown = license_sha256();
                if !want.eq_ignore_ascii_case(&shown) {
                    fail("license", "Apple's license changed since it was shown", "read the new license and accept it again");
                }
            }
            if let Some(cache) = opt(&args, "--cache") {
                let _ = std::fs::create_dir_all(cache);
            }
            replay(FETCH, speed, fail_at);
        }
        Some("build") => {
            let mut password = String::new();
            if args.iter().any(|a| a == "--password-stdin") {
                let _ = std::io::stdin().read_to_string(&mut password);
                if password.trim().is_empty() {
                    fail("usage", "no password on stdin", "build --password-stdin reads the account password from stdin");
                }
            }
            let Some(out) = opt(&args, "--out") else { fail("usage", "build needs --out DIR", "") };
            if std::env::var_os("FAKE_CORE_LEAK").is_some() {
                // a core that misbehaves: the installer must still keep the password out of everything it shows
                emit(&serde_json::json!({"event": "log", "level": "info", "text": format!("account password is {}", password.trim())}).to_string());
                println!("plain text with the password {} in it", password.trim());
                eprintln!("stderr with the password {} in it", password.trim());
            }
            // as the real core: Cranelift unless told otherwise, and it says which before any work
            let backend = opt(&args, "--aot-backend").unwrap_or("cranelift");
            emit(&serde_json::json!({"event": "translator", "backend": backend, "glue": "cranelift", "clang": ""}).to_string());
            replay(BUILD, speed, fail_at);
            // what the installer reads from a real `out`
            let out = std::path::Path::new(out);
            let esp = out.join("esp");
            let uuid = "5A1D2C3E-27C3-4B6F-9A10-26C62ANATHEM".replace("ANATHEM", "0DEC0DE");
            let _ = std::fs::create_dir_all(esp.join("EFI/BOOT"));
            let _ = std::fs::create_dir_all(esp.join("anathema"));
            let _ = std::fs::write(esp.join("EFI/BOOT/BOOTX64.EFI"), b"fake loader");
            let _ = std::fs::write(esp.join("anathema/xkernel"), b"fake kernel");
            let _ = std::fs::write(esp.join("anathema/xkc.bin"), b"fake kernel collection");
            let _ = std::fs::write(esp.join("anathema/xargs.txt"), format!("boot-uuid={uuid} -v\n"));
            let _ = std::fs::write(out.join("volume-uuid"), format!("{uuid}\n"));
            let _ = std::fs::write(out.join("apfs.used"), "26700000000\n");
            let _ = std::fs::write(out.join("apfs.img"), b"fake volume");
        }
        Some(c) => fail("usage", &format!("the fake core has no command {c}"), "check, fetch and build are replayed"),
        None => fail("usage", "usage: anathema-fake-core check|fetch|build ...", ""),
    }
}
