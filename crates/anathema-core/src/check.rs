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
    /// has a keyboard and a touchpad of its own
    pub laptop: bool,
}

/// The SMBIOS chassis types of computers with a built-in keyboard: portable, laptop, notebook, sub notebook, convertible,
/// detachable (DSP0134, 7.4.1).
fn is_laptop(chassis: u32) -> bool {
    matches!(chassis & 0x7f, 8 | 9 | 10 | 14 | 31 | 32)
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
        Some(true) => item("secure-boot", "Secure Boot on", "partial", "If Windows uses BitLocker, save its recovery key first. Then turn Secure Boot off in the firmware setup"),
        None => item("secure-boot", "Secure Boot", "unknown", "If Windows uses BitLocker, save its recovery key first. Secure Boot must be off"),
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
    if hw.laptop {
        let (s, d) = judge(&rules, "input", &json!({"laptop": true}));
        item("input", "This laptop's keyboard and touchpad", &s, &d);
    }
    for t in rules["not_working"].as_array().into_iter().flatten() {
        ev::emit(json!({"event": "limitation", "text": t}));
    }
    Ok(())
}

/// The hardware ids of this PC's parts, as the list of drivers writes them.
pub(crate) fn pci_ids() -> Result<Vec<String>> {
    let mut ids: Vec<String> = probe()?.pci.iter().map(|p| format!("pci:{:04x}:{:04x}", p.vendor, p.device)).collect();
    ids.dedup();
    Ok(ids)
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
    hw.laptop = fs::read_to_string("/sys/class/dmi/id/chassis_type").ok().and_then(|t| t.trim().parse().ok()).is_some_and(is_laptop);
    hw.pci.sort_by_key(|p| (p.class, p.vendor, p.device));
    Ok(hw)
}

#[cfg(not(target_os = "linux"))]
fn probe() -> Result<Hardware> {
    anyhow::bail!("checking hardware is not supported on this system")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cpu(vendor: &str, family: u32, model: u32) -> String {
        let rules: Value = serde_json::from_str(COMPAT).unwrap();
        judge(&rules, "cpu", &json!({"vendor": vendor, "family": family, "model": model})).0
    }

    /// The models the macOS kernel maps to a processor family (cpuid_set_cpufamily; thweep's list from the 26B131
    /// kernel, hub #355). Any other Intel model panics with "Unsupported CPU" before the console exists, so an install
    /// on it finishes and then starts nothing: the check has to say so before a drive is erased.
    const KERNEL_KNOWS: [u32; 27] = [
        0x17, 0x1a, 0x1e, 0x1f, 0x2e, 0x25, 0x2c, 0x2f, 0x2a, 0x2d, 0x3a, 0x3e, 0x3c, 0x3f, 0x45, 0x46, 0x3d, 0x47, 0x4e, 0x55, 0x5e, 0x7d, 0x7e, 0x9f, 0x8e,
        0x9e, 0xa5,
    ];

    #[test]
    fn an_intel_processor_the_kernel_knows_is_not_refused() {
        assert_eq!(cpu("GenuineIntel", 6, 0x3c), "supported"); // Haswell, the Dell
        assert_eq!(cpu("GenuineIntel", 6, 0xa5), "supported"); // Comet Lake: `-cpu host` on the test box
        assert_eq!(cpu("GenuineIntel", 6, 0x2a), "unknown"); // Sandy Bridge: known to the kernel, never tried
        for m in KERNEL_KNOWS {
            assert_ne!(cpu("GenuineIntel", 6, m), "unsupported", "model {m:#x}");
        }
    }

    #[test]
    fn an_intel_processor_the_kernel_does_not_know_is_refused() {
        // Alder Lake, Raptor Lake (0xba is the HP laptop of hub #1448), Tiger Lake, Rocket Lake, Comet Lake U, and
        // Broadwell-E and -DE, which used to be listed as supported without being in the kernel's list
        for m in [0x97u32, 0x9a, 0xb7, 0xba, 0xbf, 0x8c, 0x8d, 0xa7, 0xa6, 0x4f, 0x56] {
            assert_eq!(cpu("GenuineIntel", 6, m), "unsupported", "model {m:#x}");
        }
        // every model outside the list, whatever comes later
        for m in (0u32..=0xff).filter(|m| !KERNEL_KNOWS.contains(m)) {
            assert_eq!(cpu("GenuineIntel", 6, m), "unsupported", "model {m:#x}");
        }
        assert_eq!(cpu("GenuineIntel", 15, 6), "unsupported"); // not family 6 at all
    }

    #[test]
    fn amd_and_emulated_processors_are_judged_as_before() {
        assert_eq!(cpu("AuthenticAMD", 25, 0x50), "partial"); // Ryzen 5 5500
        assert_eq!(cpu("AuthenticAMD", 23, 0x31), "partial"); // EPYC-Rome, as QEMU shows it
        assert_eq!(cpu("AuthenticAMD", 15, 107), "unknown"); // QEMU's default qemu64
        assert_eq!(cpu("GenuineIntel", 6, 60), "supported"); // QEMU's Haswell-noTSX, the machine our macOS test VMs use
    }

    #[test]
    fn a_laptop_is_told_about_its_keyboard() {
        assert!(is_laptop(10) && is_laptop(9) && is_laptop(31) && is_laptop(0x80 | 10)); // the top bit is the lock
        assert!(!is_laptop(3) && !is_laptop(13) && !is_laptop(1) && !is_laptop(35)); // desktop, all in one, other (QEMU), mini PC
        let rules: Value = serde_json::from_str(COMPAT).unwrap();
        let (s, d) = judge(&rules, "input", &json!({"laptop": true}));
        assert_eq!(s, "partial");
        assert!(d.starts_with("should work, not tried on every laptop"));
    }

    #[test]
    fn compat_judges_the_optiplex() {
        let rules: Value = serde_json::from_str(COMPAT).unwrap();
        let cpu = judge(&rules, "cpu", &json!({"vendor": "GenuineIntel", "family": 6, "model": 60}));
        assert_eq!(cpu.0, "supported");
        let nic = judge(&rules, "network", &json!({"class": 0x200, "vendor": 0x8086, "device": 0x153a}));
        assert_eq!(nic.0, "partial");
        let re = judge(&rules, "network", &json!({"class": 0x200, "vendor": 0x10ec, "device": 0x8168}));
        assert_eq!(re.0, "partial");
        let other = judge(&rules, "network", &json!({"class": 0x200, "vendor": 0x14e4, "device": 0x1682}));
        assert_eq!(other.0, "unsupported");
        let sata = judge(&rules, "storage", &json!({"class": 0x104, "vendor": 0x8086, "device": 0x2822}));
        assert_eq!(sata.0, "supported");
    }
}
