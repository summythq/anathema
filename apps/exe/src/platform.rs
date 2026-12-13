use crate::hwdetect::PciDev;

#[cfg(target_os = "linux")]
pub fn total_ram() -> u64 {
    if let Ok(s) = std::fs::read_to_string("/proc/meminfo") {
        for line in s.lines() {
            if let Some(rest) = line.strip_prefix("MemTotal:") {
                let kb: u64 = rest.trim().trim_end_matches(" kB").trim().parse().unwrap_or(0);
                return kb * 1024;
            }
        }
    }
    0
}

#[cfg(target_os = "linux")]
pub fn enumerate_pci() -> Vec<PciDev> {
    let mut out = Vec::new();
    let base = "/sys/bus/pci/devices";
    let entries = match std::fs::read_dir(base) {
        Ok(e) => e,
        Err(_) => return out,
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let rd = |name: &str| std::fs::read_to_string(path.join(name)).unwrap_or_default();
        let vendor_id = parse_hex16(&rd("vendor"));
        let device_id = parse_hex16(&rd("device"));
        let class = parse_hex32(&rd("class"));
        if vendor_id == 0 {
            continue;
        }
        out.push(PciDev {
            vendor_id,
            device_id,
            class,
            name: pci_name(vendor_id, device_id),
            vendor: String::new(),
        });
    }
    out
}

#[cfg(target_os = "linux")]
pub fn board_info() -> (String, String) {
    let rd = |p: &str| std::fs::read_to_string(p).unwrap_or_default().trim().to_string();
    (
        rd("/sys/class/dmi/id/board_vendor"),
        rd("/sys/class/dmi/id/board_name"),
    )
}

#[cfg(target_os = "linux")]
fn pci_name(vendor: u16, device: u16) -> String {
    let out = std::process::Command::new("lspci")
        .arg("-d")
        .arg(format!("{vendor:04x}:{device:04x}"))
        .output();
    if let Ok(o) = out {
        if let Ok(s) = String::from_utf8(o.stdout) {
            if let Some(line) = s.lines().next() {
                if let Some(idx) = line.find(": ") {
                    return line[idx + 2..].trim().to_string();
                }
            }
        }
    }
    format!("{vendor:04x}:{device:04x}")
}

#[cfg(target_os = "windows")]
pub fn total_ram() -> u64 {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    unsafe {
        let mut st: MEMORYSTATUSEX = std::mem::zeroed();
        st.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
        if GlobalMemoryStatusEx(&mut st) != 0 {
            st.ullTotalPhys
        } else {
            0
        }
    }
}

#[cfg(target_os = "windows")]
pub fn powershell(cmd: &str) -> String {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let out = std::process::Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", cmd])
        .creation_flags(CREATE_NO_WINDOW)
        .output();
    match out {
        Ok(o) => String::from_utf8_lossy(&o.stdout).to_string(),
        Err(_) => String::new(),
    }
}

#[cfg(target_os = "windows")]
pub fn enumerate_pci() -> Vec<PciDev> {
    let raw = powershell(
        "Get-CimInstance Win32_PnPEntity | Where-Object { $_.PNPDeviceID -like 'PCI\\*' } | ForEach-Object { \"$($_.PNPClass)|$($_.Name)|$($_.PNPDeviceID)\" }",
    );
    let mut out = Vec::new();
    for line in raw.lines() {
        let parts: Vec<&str> = line.splitn(3, '|').collect();
        if parts.len() < 3 {
            continue;
        }
        let pnp_class = parts[0].trim();
        let name = parts[1].trim().to_string();
        let id = parts[2];
        let vendor_id = extract_id(id, "VEN_");
        let device_id = extract_id(id, "DEV_");
        if vendor_id == 0 {
            continue;
        }
        let class = synth_class(pnp_class, &name);
        out.push(PciDev {
            vendor_id,
            device_id,
            class,
            name,
            vendor: String::new(),
        });
    }
    out
}

#[cfg(target_os = "windows")]
fn synth_class(pnp_class: &str, name: &str) -> u32 {
    let n = name.to_lowercase();
    match pnp_class {
        "Display" => 0x03_00_00,
        "Net" => 0x02_00_00,
        "MEDIA" | "AudioEndpoint" => 0x04_03_00,
        _ => {
            if n.contains("nvm express") || n.contains("nvme") {
                0x01_08_02
            } else if n.contains("audio") {
                0x04_03_00
            } else if n.contains("ethernet") || n.contains("wi-fi") || n.contains("wireless") {
                0x02_00_00
            } else {
                0
            }
        }
    }
}

#[cfg(target_os = "windows")]
fn extract_id(id: &str, key: &str) -> u16 {
    let up = id.to_uppercase();
    if let Some(pos) = up.find(key) {
        let hex: String = up[pos + key.len()..].chars().take(4).collect();
        u16::from_str_radix(&hex, 16).unwrap_or(0)
    } else {
        0
    }
}

#[cfg(target_os = "windows")]
pub fn board_info() -> (String, String) {
    let raw = powershell(
        "$b = Get-CimInstance Win32_BaseBoard; \"$($b.Manufacturer)|$($b.Product)\"",
    );
    let parts: Vec<&str> = raw.trim().splitn(2, '|').collect();
    if parts.len() == 2 {
        (parts[0].trim().to_string(), parts[1].trim().to_string())
    } else {
        (String::new(), String::new())
    }
}

#[cfg(any(target_os = "linux", target_os = "windows"))]
fn parse_hex16(s: &str) -> u16 {
    let t = s.trim().trim_start_matches("0x");
    u16::from_str_radix(t, 16).unwrap_or(0)
}

#[cfg(target_os = "linux")]
fn parse_hex32(s: &str) -> u32 {
    let t = s.trim().trim_start_matches("0x");
    u32::from_str_radix(t, 16).unwrap_or(0)
}
