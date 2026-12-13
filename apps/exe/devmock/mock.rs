use std::collections::HashMap;
use std::io::{BufRead, Write};
use std::thread::sleep;
use std::time::Duration;

fn esc(s: &str) -> String {
    let mut o = String::with_capacity(s.len() + 2);
    o.push('"');
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            '\n' => o.push_str("\\n"),
            '\r' => {}
            '\t' => o.push_str("\\t"),
            _ => o.push(c),
        }
    }
    o.push('"');
    o
}

fn emit(fields: &[(&str, String)]) {
    let body: Vec<String> = fields.iter().map(|(k, v)| format!("{}:{}", esc(k), v)).collect();
    println!("{{{}}}", body.join(","));
    let _ = std::io::stdout().flush();
}

fn ev(event: &str, fields: &[(&str, String)]) {
    let mut all = vec![("event", esc(event))];
    all.extend(fields.iter().map(|(k, v)| (*k, v.clone())));
    emit(&all);
}

fn speed() -> f64 {
    std::env::var("ANATHEMA_MOCK_SPEED").ok().and_then(|s| s.parse().ok()).unwrap_or(1.0)
}

fn pause(secs: f64) {
    let s = secs * speed();
    if s > 0.0 {
        sleep(Duration::from_secs_f64(s));
    }
}

fn step(id: &str, title: &str) {
    ev("step", &[("id", esc(id)), ("title", esc(title))]);
    pause(0.2);
}

fn progress(total: u64, unit: &str, secs: f64) {
    let ticks = 20u64;
    for i in 1..=ticks {
        pause(secs / ticks as f64);
        ev("progress", &[("done", (total * i / ticks).to_string()), ("total", total.to_string()), ("unit", esc(unit))]);
    }
}

fn fail(code: &str, text: &str, hint: &str) -> ! {
    ev("error", &[("code", esc(code)), ("text", esc(text)), ("hint", esc(hint))]);
    std::process::exit(if code == "license" { 3 } else { 1 });
}

fn b(v: bool) -> String {
    v.to_string()
}

fn check() {
    let bad = std::env::var("ANATHEMA_MOCK_SCENARIO").ok().as_deref() == Some("bad-hardware");
    let mut items: Vec<(&str, &str, &str, &str)> = vec![
        ("cpu", "Intel(R) Core(TM) i5-4570 CPU @ 3.20GHz", "supported", "Haswell to Cascade Lake boot to the desktop in QEMU"),
        ("ram", "15.9 GB", "supported", ""),
        ("firmware", "UEFI", "supported", ""),
        ("secure-boot", "Secure Boot off", "supported", ""),
        ("usb", "Intel xHCI [8086:8c31]", "partial", "xHCI works; at most 15 ports"),
        ("network", "Intel I217-LM [8086:153a]", "unsupported", "no driver for this Ethernet controller yet"),
        ("gpu", "Intel HD Graphics 4600 [8086:0412]", "partial", "framebuffer only, the desktop is drawn in software"),
        ("storage", "Intel SATA RAID [8086:2822]", "supported", "Intel RAID mode, driven as AHCI"),
        ("audio", "Intel HD Audio [8086:8c20]", "unsupported", "no HD Audio codec driver yet: no sound"),
    ];
    if bad {
        items[0] = ("cpu", "Intel(R) Pentium(R) 4", "unsupported", "too old for macOS 27");
        items[2] = ("firmware", "legacy BIOS", "unsupported", "boot in UEFI mode and turn CSM off");
    }
    for (item, name, status, detail) in items {
        pause(0.05);
        ev("check", &[("item", esc(item)), ("name", esc(name)), ("status", esc(status)), ("detail", esc(detail))]);
    }
    for l in [
        "No GPU acceleration",
        "No Wi-Fi or Bluetooth",
        "No driver for most Ethernet controllers",
        "No sound on real hardware",
        "Apple Account services do not work",
    ] {
        ev("limitation", &[("text", esc(l))]);
    }
}

fn real_disks() -> bool {
    let ps = r#"Get-Disk | ForEach-Object { $n=$_.Number; $vols=(Get-Partition -DiskNumber $n -ErrorAction SilentlyContinue | Where-Object DriveLetter | ForEach-Object { "$($_.DriveLetter):" }) -join ','; "$n|$($_.FriendlyName)|$($_.Size)|$($_.BusType)|$($_.IsSystem -or $_.IsBoot)|$vols" }"#;
    let out = match std::process::Command::new("powershell.exe").args(["-NoProfile", "-Command", ps]).output() {
        Ok(o) if o.status.success() => o,
        _ => return false,
    };
    let text = String::from_utf8_lossy(&out.stdout);
    let mut emitted = false;
    for line in text.lines() {
        let f: Vec<&str> = line.trim().split('|').collect();
        if f.len() < 5 || f[0].trim().is_empty() {
            continue;
        }
        let n = f[0].trim();
        let size: u64 = f[2].trim().parse().unwrap_or(0);
        let bus = f[3].trim();
        let system = f[4].trim().eq_ignore_ascii_case("true");
        let removable = bus.eq_ignore_ascii_case("usb");
        let vols = f.get(5).copied().unwrap_or("").trim();
        let volumes = if vols.is_empty() {
            "[]".to_string()
        } else {
            format!("[{}]", vols.split(',').filter(|v| !v.trim().is_empty()).map(|v| esc(v.trim())).collect::<Vec<_>>().join(","))
        };
        ev("disk", &[
            ("id", esc(&format!("disk{n}"))), ("model", esc(f[1].trim())), ("size", size.to_string()),
            ("bus", esc(bus)), ("removable", b(removable)), ("system", b(system)),
            ("partitions", "[]".into()), ("volumes", volumes),
        ]);
        emitted = true;
    }
    emitted
}

fn disks() {
    if std::env::var("ANATHEMA_MOCK_SCENARIO").ok().as_deref() == Some("no-disks") {
        return;
    }
    if cfg!(windows) && real_disks() {
        return;
    }
    let list: Vec<(&str, &str, u64, &str, bool, bool, Vec<&str>)> = vec![
        ("disk0", "Samsung SSD 870 EVO", 500107862016, "sata", false, true, vec!["/"]),
        ("disk1", "WDC WD10EZEX", 1000204886016, "sata", false, false, vec!["/Volumes/Data"]),
        ("disk4", "SanDisk Ultra", 61530439680, "usb", true, false, vec!["/Volumes/PHOTOS"]),
        ("disk5", "Kingston DataTraveler", 31004295168, "usb", true, false, vec![]),
        ("disk6", "Generic Flash Disk", 8004304896, "usb", true, false, vec!["/Volumes/OLD"]),
    ];
    for (id, model, size, bus, removable, system, vols) in list {
        let volumes = format!("[{}]", vols.iter().map(|v| esc(v)).collect::<Vec<_>>().join(","));
        ev("disk", &[
            ("id", esc(id)), ("model", esc(model)), ("size", size.to_string()), ("bus", esc(bus)),
            ("removable", b(removable)), ("system", b(system)), ("partitions", "[]".into()), ("volumes", volumes),
        ]);
    }
}

fn fetch(opts: &HashMap<String, String>) {
    step("catalog", "Finding macOS 27.3 in Apple's catalog");
    ev("log", &[("level", esc("info")), ("text", esc("Apple product 142-68308: 18750000000 bytes"))]);
    step("license", "Apple's software license");
    let license = "APPLE INC. SOFTWARE LICENSE AGREEMENT\n\nThis is mock license text for the Anathema installer demo. By clicking Agree you accept Apple's macOS software license. The real core shows Apple's actual license here, fetched from Apple.";
    ev("license", &[("sha256", esc(&"0".repeat(64))), ("text", esc(license))]);
    if !opts.contains_key("accept-license") {
        fail("license", "Apple's license has not been accepted", "show it to the user, then run again with --accept-license");
    }
    step("download", "Downloading macOS 27.3 from Apple");
    progress(18750000000, "bytes", 3.0);
    step("checksum", "Checking the download");
    pause(0.5);
    ev("fetched", &[("path", esc("cache/InstallAssistant.pkg")), ("build", esc("26C5056a"))]);
}

fn build(opts: &HashMap<String, String>) {
    if !opts.contains_key("password-stdin") {
        fail("args", "--password-stdin is required", "write the password and a newline to standard input");
    }
    let mut pw = String::new();
    let _ = std::io::stdin().lock().read_line(&mut pw);
    if pw.trim_end_matches(['\r', '\n']).len() < 4 {
        fail("args", "the password must be at least 4 characters", "");
    }
    for (id, title, total, unit) in [
        ("extract", "Extracting macOS from Apple's installer", 17500000000u64, "bytes"),
        ("aot", "Recompiling Apple's arm64 programs for this PC", 214, "binaries"),
        ("root", "Assembling and patching the system", 412000, "files"),
        ("apfs", "Writing the macOS volume", 0, ""),
        ("kernel", "Preparing the kernel", 1100000000, "bytes"),
        ("esp", "Laying out the boot partition", 0, ""),
    ] {
        step(id, title);
        if total > 0 {
            progress(total, unit, 1.2);
        } else {
            pause(0.6);
        }
        if id == "aot" {
            ev("warn", &[("text", esc("m27aot: usr/libexec/examplehelperd: unsupported instruction"))]);
        }
    }
    ev("built", &[("out", esc(opts.get("out").map(String::as_str).unwrap_or("out"))), ("user", esc(opts.get("user").map(String::as_str).unwrap_or("anathema")))]);
}

fn write_stick(opts: &HashMap<String, String>) {
    let disk = opts.get("disk").cloned().unwrap_or_default();
    if disk.is_empty() || opts.get("confirm") != Some(&disk) {
        fail("confirm", "--confirm does not repeat the disk id", "pass the same id to --disk and --confirm");
    }
    step("write", "Writing the stick");
    progress(30279000000, "bytes", 3.0);
    step("verify", "Reading the stick back");
    progress(30279000000, "bytes", 2.0);
    ev("log", &[("level", esc("info")), ("text", esc("stick written and verified"))]);
    let steps = [
        "Leave the stick in and restart this PC.",
        "At startup press the boot-menu key (often F12, F8, Esc or F2) and choose the Anathema USB.",
        "The live macOS is slow because the CPU draws everything. Be patient.",
        "Open Install macOS and install to an internal disk.",
        "When it finishes, remove the stick and boot the internal disk.",
        "Wi-Fi may not work; use Ethernet if it is unsupported. Log in with the name and password you set.",
    ];
    let arr = format!("[{}]", steps.iter().map(|s| esc(s)).collect::<Vec<_>>().join(","));
    ev("next", &[("steps", arr)]);
}

fn report(opts: &HashMap<String, String>) {
    ev("report", &[("path", esc(opts.get("zip").map(String::as_str).unwrap_or("anathema-report.zip"))), ("files", "[\"check.jsonl\"]".into())]);
}

fn main() {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    if argv.is_empty() {
        fail("failed", "usage: anathema-core <command>", "");
    }
    let command = argv[0].clone();
    let mut opts: HashMap<String, String> = HashMap::new();
    let mut i = 1;
    while i < argv.len() {
        let key = argv[i].trim_start_matches("--").to_string();
        if matches!(key.as_str(), "accept-license" | "allow-fixed" | "password-stdin" | "test-autologin") {
            opts.insert(key, String::new());
            i += 1;
        } else if i + 1 < argv.len() {
            opts.insert(key, argv[i + 1].clone());
            i += 2;
        } else {
            fail("failed", "flag needs a value", "");
        }
    }
    match command.as_str() {
        "check" => check(),
        "disks" => disks(),
        "fetch" => fetch(&opts),
        "build" => build(&opts),
        "write-stick" => write_stick(&opts),
        "report" => report(&opts),
        _ => fail("failed", "usage: anathema-core <command>", ""),
    }
    ev("done", &[]);
}
