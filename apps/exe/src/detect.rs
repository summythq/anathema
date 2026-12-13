use crate::hwdetect::{scan, PciDev, Profile};
use crate::session::CheckItem;

fn item(it: &str, name: &str, status: &str, detail: &str) -> CheckItem {
    CheckItem { item: it.into(), name: name.into(), status: status.into(), detail: detail.into() }
}

fn cpu_status(p: &Profile) -> (&'static str, String) {
    if p.is_amd() {
        if p.oc_platform == "Ryzen" {
            return ("supported", format!("{} — AMD Ryzen", p.cpu_codename));
        }
        return ("partial", "AMD, not Ryzen — less tested".into());
    }
    if p.is_intel() {
        let g = p.cpu_generation;
        if (4..=10).contains(&g) {
            return ("supported", format!("{} (gen {g}) — Haswell to Comet Lake reach the desktop", p.cpu_codename));
        }
        if g >= 11 {
            return ("partial", format!("{} (gen {g}) — newer, less tested", p.cpu_codename));
        }
        if g >= 1 {
            return ("unsupported", format!("{} (gen {g}) — too old for macOS 27", p.cpu_codename));
        }
        return ("unknown", "could not identify the generation".into());
    }
    ("unknown", format!("unrecognized CPU vendor \"{}\"", p.cpu_vendor))
}

fn gpu_status(g: &PciDev) -> (&'static str, &'static str) {
    match g.vendor.as_str() {
        "nvidia" => ("partial", "framebuffer only unless NVIDIA acceleration is set up; otherwise software"),
        "amd" => ("partial", "framebuffer only; the desktop is drawn in software"),
        "intel" => ("partial", "framebuffer only; the desktop is drawn in software"),
        _ => ("unknown", "unrecognized GPU"),
    }
}

fn dev_name(d: &PciDev) -> String {
    let n = d.name.trim();
    let n = if n.is_empty() { "device" } else { n };
    format!("{n} [{:04x}:{:04x}]", d.vendor_id, d.device_id)
}

#[cfg(target_os = "windows")]
fn secure_boot() -> (String, &'static str, &'static str) {
    let out = crate::platform::powershell(
        "try { if (Confirm-SecureBootUEFI) { 'on' } else { 'off' } } catch { 'unknown' }",
    );
    match out.trim() {
        "on" => ("Secure Boot on".into(), "partial", "turn Secure Boot off in firmware before booting the stick"),
        "off" => ("Secure Boot off".into(), "supported", ""),
        _ => ("Secure Boot".into(), "unknown", "could not read the Secure Boot state"),
    }
}

#[cfg(not(target_os = "windows"))]
fn secure_boot() -> (String, &'static str, &'static str) {
    ("Secure Boot".into(), "unknown", "")
}

pub fn checks() -> Vec<CheckItem> {
    let p = scan();
    let mut v = Vec::new();

    let cpu_name = if p.cpu_name.trim().is_empty() {
        format!("{} CPU", p.cpu_vendor)
    } else {
        p.cpu_name.trim().to_string()
    };
    let (st, detail) = cpu_status(&p);
    v.push(item("cpu", &cpu_name, st, &detail));

    let gb = p.ram_bytes as f64 / 1e9;
    let (rst, rdetail): (&str, &str) = if p.ram_bytes >= 8_000_000_000 {
        ("supported", "")
    } else if p.ram_bytes >= 4_000_000_000 {
        ("partial", "4 GB is tight; 8 GB or more is recommended")
    } else {
        ("unsupported", "at least 4 GB of RAM is required")
    };
    v.push(item("ram", &format!("{gb:.1} GB"), rst, rdetail));

    v.push(item("firmware", "UEFI", "supported", ""));

    let (sbname, sbst, sbdetail) = secure_boot();
    v.push(item("secure-boot", &sbname, sbst, sbdetail));

    if p.gpus.is_empty() {
        v.push(item("gpu", "no GPU detected", "unknown", ""));
    }
    for g in &p.gpus {
        let (st, detail) = gpu_status(g);
        v.push(item("gpu", &dev_name(g), st, detail));
    }

    for n in &p.nvme {
        v.push(item("storage", &dev_name(n), "supported", "NVMe"));
    }
    for n in &p.net {
        v.push(item("network", &dev_name(n), "unsupported", "no driver for this controller yet"));
    }
    for a in &p.audio {
        v.push(item("audio", &dev_name(a), "unsupported", "no audio codec driver yet: no sound"));
    }

    let (bv, bn) = (p.board_vendor.trim(), p.board_name.trim());
    if !bn.is_empty() {
        v.push(item("usb", &format!("{bv} {bn}").trim().to_string(), "partial", "USB support varies by board"));
    }
    v
}

pub fn blocks(checks: &[CheckItem]) -> bool {
    checks.iter().any(|c| (c.item == "cpu" || c.item == "firmware") && c.status == "unsupported")
}

#[cfg(target_os = "windows")]
pub fn disks() -> Vec<crate::session::DiskInfo> {
    use crate::session::DiskInfo;
    let ps = r#"Get-Disk | ForEach-Object { $n=$_.Number; $vols=(Get-Partition -DiskNumber $n -ErrorAction SilentlyContinue | Where-Object DriveLetter | ForEach-Object { "$($_.DriveLetter):" }) -join ','; "$n|$($_.FriendlyName)|$($_.Size)|$($_.BusType)|$($_.IsSystem -or $_.IsBoot)|$vols" }"#;
    let out = crate::platform::powershell(ps);
    let mut v = Vec::new();
    for line in out.lines() {
        let f: Vec<&str> = line.trim().split('|').collect();
        if f.len() < 5 || f[0].trim().is_empty() {
            continue;
        }
        let bus = f[3].trim();
        let volumes: Vec<String> = f
            .get(5)
            .copied()
            .unwrap_or("")
            .split(',')
            .filter(|s| !s.trim().is_empty())
            .map(|s| s.trim().to_string())
            .collect();
        v.push(DiskInfo {
            id: format!("disk{}", f[0].trim()),
            model: f[1].trim().to_string(),
            size: f[2].trim().parse().unwrap_or(0),
            bus: bus.to_string(),
            removable: bus.eq_ignore_ascii_case("usb"),
            system: f[4].trim().eq_ignore_ascii_case("true"),
            volumes,
        });
    }
    v
}

#[cfg(not(target_os = "windows"))]
pub fn disks() -> Vec<crate::session::DiskInfo> {
    Vec::new()
}
