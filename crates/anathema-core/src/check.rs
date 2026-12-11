//! `check`: what this PC has, judged by data/compat.json (docs/hardware.md as data). Nothing here identifies the
//! machine's owner: no serial numbers, MAC addresses or user names are read.

use crate::ev;
use anyhow::{Context, Result};
use serde_json::{json, Value};

const COMPAT: &str = include_str!("../data/compat.json");

#[derive(Debug, Default)]
pub struct Pci {
    pub class: u32,
    pub vendor: u16,
    pub device: u16,
    pub name: String,
}

#[derive(Debug, Default)]
pub struct Hardware {
    pub cpu_vendor: String,
    pub cpu_family: u32,
    pub cpu_model: u32,
    pub cpu_name: String,
    pub ram: u64,
    /// None = not known (not asked of this OS)
    pub uefi: Option<bool>,
    pub secure_boot: Option<bool>,
    pub pci: Vec<Pci>,
}

fn item(id: &str, name: &str, status: &str, detail: &str) {
    ev::emit(json!({"event": "check", "item": id, "name": name, "status": status, "detail": detail}));
}

/// The first rule of `kind` whose fields all match; unknown otherwise.
fn judge(rules: &Value, kind: &str, facts: &Value) -> (String, String) {
    for r in rules[kind].as_array().into_iter().flatten() {
        let matches = r["match"].as_object().is_some_and(|m| {
            m.iter().all(|(k, want)| match want.as_array() {
                Some(any) => any.contains(&facts[k]),
                None => &facts[k] == want,
            })
        });
        if matches {
            return (r["status"].as_str().unwrap_or("unknown").into(), r["detail"].as_str().unwrap_or_default().into());
        }
    }
    ("unknown".into(), "not tried yet".into())
}

pub fn run() -> Result<()> {
    let hw = probe()?;
    let rules: Value = serde_json::from_str(COMPAT).context("compat.json")?;
    let (s, d) = judge(&rules, "cpu", &json!({"vendor": hw.cpu_vendor, "family": hw.cpu_family, "model": hw.cpu_model}));
    item("cpu", &hw.cpu_name, &s, &d);
    let gib = hw.ram as f64 / (1u64 << 30) as f64;
    let (s, d) = if gib < 7.0 { ("partial", "less than 8 GB: macOS 27 will be slow") } else { ("supported", "") };
    item("ram", &format!("{gib:.1} GB"), if hw.ram == 0 { "unknown" } else { s }, d);
    match hw.uefi {
        Some(true) => item("firmware", "UEFI", "supported", ""),
        Some(false) => item("firmware", "legacy BIOS", "unsupported", "boot in UEFI mode and turn CSM off"),
        None => item("firmware", "firmware", "unknown", "must be UEFI"),
    }
    match hw.secure_boot {
        Some(false) => item("secure-boot", "Secure Boot off", "supported", ""),
        Some(true) => item("secure-boot", "Secure Boot on", "partial", "turn Secure Boot off in the firmware setup"),
        None => item("secure-boot", "Secure Boot", "unknown", "must be off"),
    }
    for p in &hw.pci {
        let kind = match p.class >> 8 {
            0x0101 | 0x0104 | 0x0106 | 0x0108 => "storage",
            0x0200 | 0x0280 => "network",
            0x0300 | 0x0302 | 0x0380 => "gpu",
            0x0403 => "audio",
            0x0C03 => "usb",
            _ => continue,
        };
        let facts = json!({"class": p.class >> 8, "progif": p.class & 0xFF, "vendor": p.vendor, "device": p.device});
        let (s, d) = judge(&rules, kind, &facts);
        let name = if p.name.is_empty() { format!("{:04x}:{:04x}", p.vendor, p.device) } else { format!("{} [{:04x}:{:04x}]", p.name, p.vendor, p.device) };
        item(kind, &name, &s, &d);
    }
    for t in rules["not_working"].as_array().into_iter().flatten() {
        ev::emit(json!({"event": "limitation", "text": t}));
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn probe() -> Result<Hardware> {
    use std::fs;
    let mut hw = Hardware::default();
    let cpu = fs::read_to_string("/proc/cpuinfo").context("reading /proc/cpuinfo")?;
    let field = |k: &str| cpu.lines().find(|l| l.split(':').next().map(str::trim) == Some(k)).and_then(|l| l.split_once(':')).map(|(_, v)| v.trim().to_string()).unwrap_or_default();
    hw.cpu_vendor = field("vendor_id");
    hw.cpu_family = field("cpu family").parse().unwrap_or(0);
    hw.cpu_model = field("model").parse().unwrap_or(0);
    hw.cpu_name = field("model name");
    let mem = fs::read_to_string("/proc/meminfo").unwrap_or_default();
    hw.ram = mem.lines().find_map(|l| l.strip_prefix("MemTotal:")).and_then(|v| v.split_whitespace().next()?.parse::<u64>().ok()).unwrap_or(0) * 1024;
    let uefi = std::path::Path::new("/sys/firmware/efi").exists();
    hw.uefi = Some(uefi);
    // the variable is 4 attribute bytes and one value byte
    hw.secure_boot = if uefi {
        fs::read("/sys/firmware/efi/efivars/SecureBoot-8be4df61-93ca-11d2-aa0d-00e098032b8c").ok().and_then(|v| v.get(4).map(|&b| b == 1))
    } else {
        Some(false)
    };
    for e in fs::read_dir("/sys/bus/pci/devices").into_iter().flatten().flatten() {
        let hex = |f: &str| fs::read_to_string(e.path().join(f)).ok().and_then(|s| u32::from_str_radix(s.trim().trim_start_matches("0x"), 16).ok()).unwrap_or(0);
        hw.pci.push(Pci { class: hex("class"), vendor: hex("vendor") as u16, device: hex("device") as u16, name: String::new() });
    }
    hw.pci.sort_by_key(|p| (p.class, p.vendor, p.device));
    Ok(hw)
}

#[cfg(windows)]
fn probe() -> Result<Hardware> {
    const SCRIPT: &str = "$ErrorActionPreference='SilentlyContinue'; [Console]::OutputEncoding=[Text.Encoding]::UTF8; \
        $c=Get-CimInstance Win32_Processor | Select-Object -First 1; \
        $sb=$null; $v=Get-ItemProperty 'HKLM:\\SYSTEM\\CurrentControlSet\\Control\\SecureBoot\\State'; if($v){$sb=[bool]$v.UEFISecureBootEnabled}; \
        [pscustomobject]@{ vendor=$c.Manufacturer; desc=$c.Description; name=$c.Name; \
        ram=(Get-CimInstance Win32_ComputerSystem).TotalPhysicalMemory; uefi=($env:firmware_type -eq 'UEFI'); secure=$sb; \
        pci=@(Get-CimInstance Win32_PnPEntity | Where-Object { $_.PNPDeviceID -like 'PCI\\*' } | ForEach-Object { \
        [pscustomobject]@{ name=$_.Name; cc=[string]($_.CompatibleID | Where-Object { $_ -match 'CC_[0-9A-F]{6}' } | Select-Object -First 1); id=$_.PNPDeviceID } }) } | ConvertTo-Json -Depth 3 -Compress";
    let o = std::process::Command::new("powershell.exe").args(["-NoProfile", "-NonInteractive", "-Command", SCRIPT]).output().context("running PowerShell")?;
    let v: Value = serde_json::from_slice(&o.stdout).context("reading the hardware list from PowerShell")?;
    let mut hw = Hardware::default();
    let s = |v: &Value| v.as_str().unwrap_or_default().to_string();
    hw.cpu_vendor = s(&v["vendor"]);
    hw.cpu_name = s(&v["name"]).trim().to_string();
    // "Intel64 Family 6 Model 60 Stepping 3"
    let desc = s(&v["desc"]);
    let after = |k: &str| desc.split_whitespace().skip_while(|w| *w != k).nth(1).and_then(|n| n.parse().ok()).unwrap_or(0);
    hw.cpu_family = after("Family");
    hw.cpu_model = after("Model");
    hw.ram = v["ram"].as_u64().unwrap_or(0);
    hw.uefi = v["uefi"].as_bool();
    hw.secure_boot = v["secure"].as_bool();
    for p in v["pci"].as_array().into_iter().flatten() {
        let (id, cc) = (s(&p["id"]), s(&p["cc"]));
        // the instance id ends in a per-device serial: only the vendor and device numbers are kept
        let part = |text: &str, k: &str, n: usize| text.find(k).and_then(|i| text.get(i + k.len()..i + k.len() + n)).and_then(|h| u32::from_str_radix(h, 16).ok()).unwrap_or(0);
        hw.pci.push(Pci { class: part(&cc, "CC_", 6), vendor: part(&id, "VEN_", 4) as u16, device: part(&id, "DEV_", 4) as u16, name: s(&p["name"]) });
    }
    Ok(hw)
}

#[cfg(target_os = "macos")]
fn probe() -> Result<Hardware> {
    // a Mac is where the stick is built, not where it boots
    let sysctl = |k: &str| {
        std::process::Command::new("/usr/sbin/sysctl").args(["-n", k]).output().ok().filter(|o| o.status.success()).map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).unwrap_or_default()
    };
    let mut hw = Hardware { cpu_name: sysctl("machdep.cpu.brand_string"), cpu_vendor: sysctl("machdep.cpu.vendor"), ram: sysctl("hw.memsize").parse().context("hw.memsize")?, ..Default::default() };
    if hw.cpu_vendor.is_empty() {
        hw.cpu_vendor = "Apple".into();
    }
    ev::warn("this is a Mac: build the stick here, but run `check` on the PC that will boot it");
    Ok(hw)
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
fn probe() -> Result<Hardware> {
    anyhow::bail!("checking hardware is not supported on this system")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compat_judges_the_optiplex() {
        let rules: Value = serde_json::from_str(COMPAT).unwrap();
        let cpu = judge(&rules, "cpu", &json!({"vendor": "GenuineIntel", "family": 6, "model": 60}));
        assert_eq!(cpu.0, "supported");
        let nic = judge(&rules, "network", &json!({"class": 0x200, "vendor": 0x8086, "device": 0x153a}));
        assert_eq!(nic.0, "unsupported");
        let sata = judge(&rules, "storage", &json!({"class": 0x104, "vendor": 0x8086, "device": 0x2822}));
        assert_eq!(sata.0, "supported");
    }
}
