use crate::{emit, powershell};
use anathema_hwdb::{compat, issue_url, Db, Detected, MachineInfo, PartVerdict, Verdict, REPO_URL};
use anyhow::Result;
use serde::Deserialize;
use serde_json::json;
use std::arch::x86_64::__cpuid;
use windows_sys::Win32::System::SystemInformation::{
    FirmwareTypeBios, FirmwareTypeUefi, GetFirmwareType, GlobalMemoryStatusEx, MEMORYSTATUSEX,
};

#[derive(Deserialize)]
struct Inventory {
    board: String,
    secure: Option<u32>,
    pci: Vec<Adapter>,
}

#[derive(Deserialize)]
struct Adapter {
    name: String,
    id: String,
    class: String,
}

// WSL sees virtual hardware. Use the host's PCI class and subsystem rather than inferring
// them from a localized device name. The instance-specific tail never leaves PowerShell.
const INVENTORY: &str = r#"
$board = Get-CimInstance Win32_BaseBoard | Select-Object -First 1
$secure = Get-ItemPropertyValue 'HKLM:\SYSTEM\CurrentControlSet\Control\SecureBoot\State' UEFISecureBootEnabled -ErrorAction SilentlyContinue
$pci = @(Get-CimInstance Win32_PnPEntity -Filter "Present=True" | ForEach-Object {
    if ($_.PNPDeviceID -match '^PCI\\(VEN_[^\\]+)') {
        $id = $Matches[1]
        $cc = $_.CompatibleID | Where-Object { $_ -match 'CC_[\da-f]{6}$' } | Select-Object -First 1
        if ($cc -match 'CC_([\da-f]{6})$') {
            [pscustomobject]@{ name=[string]$_.Name; id=$id; class=$Matches[1].ToLowerInvariant() }
        }
    }
})
[pscustomobject]@{board=("$($board.Manufacturer) $($board.Product)").Trim();secure=$secure;pci=$pci} | ConvertTo-Json -Compress -Depth 4
"#;

fn cpu() -> Detected {
    let v = __cpuid(0);
    let vendor: Vec<u8> = [v.ebx, v.edx, v.ecx]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect();
    let sig = __cpuid(1).eax;
    let base = sig >> 8 & 15;
    let family = if base == 15 {
        base + (sig >> 20 & 255)
    } else {
        base
    };
    let mut model = sig >> 4 & 15;
    if matches!(base, 6 | 15) {
        model += (sig >> 16 & 15) << 4;
    }
    let name = if __cpuid(0x8000_0000).eax >= 0x8000_0004 {
        let bytes: Vec<u8> = (0x8000_0002..=0x8000_0004)
            .flat_map(|leaf| {
                let r = __cpuid(leaf);
                [r.eax, r.ebx, r.ecx, r.edx]
                    .into_iter()
                    .flat_map(u32::to_le_bytes)
            })
            .collect();
        Some(
            String::from_utf8_lossy(&bytes)
                .trim_matches(char::from(0))
                .trim()
                .into(),
        )
    } else {
        None
    };
    Detected::Cpu {
        vendor: String::from_utf8_lossy(&vendor).into(),
        family,
        model,
        name,
    }
}

fn pci(a: Adapter) -> Option<(&'static str, Detected)> {
    let kind = match a.class.get(..4)? {
        "0108" | "0106" | "0104" => "storage",
        "0403" | "0401" => "audio",
        "0c03" => "usb",
        s if s.starts_with("02") => "network",
        s if s.starts_with("03") => "gpu",
        _ => return None,
    };
    let id = a.id.to_ascii_uppercase();
    let field = |key: &str| id.split('&').find_map(|s| s.strip_prefix(key));
    Some((
        kind,
        Detected::Pci {
            vendor: u16::from_str_radix(field("VEN_")?, 16).ok()?,
            device: u16::from_str_radix(field("DEV_")?, 16).ok()?,
            subsys: field("SUBSYS_").and_then(|s| u32::from_str_radix(s, 16).ok()),
            class: Some(a.class),
            name: Some(a.name),
        },
    ))
}

fn part(item: &str, p: &PartVerdict) {
    // The beta1 bundle predates the optional GbE and Wi-Fi drivers in the database.
    let (status, note) = if item == "network" && p.verdict != Verdict::Unsupported {
        (
            Verdict::Untested,
            "This build does not include the optional network drivers.",
        )
    } else {
        (p.verdict, p.note.as_str())
    };
    emit(
        json!({"event":"check", "item":item, "name":p.name, "status":status, "detail":note,
        "id":p.id, "technical":p.detail}),
    );
}

fn item(kind: &str, name: &str, status: &str, detail: &str) {
    emit(json!({"event":"check","item":kind,"name":name,"status":status,"detail":detail}));
}

pub fn check() -> Result<()> {
    let inv: Inventory = powershell(INVENTORY)?;
    let db = compat::build(&Db::embedded());
    let mut parts = vec![db.verdict(&cpu())];
    part("cpu", &parts[0]);
    let mut mem: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
    mem.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
    if unsafe { GlobalMemoryStatusEx(&mut mem) } != 0 {
        let gb = mem.ullTotalPhys as f64 / 1e9;
        let (status, note) = if gb >= 8.0 {
            ("supported", "8 GB or more recommended.")
        } else if gb >= 4.0 {
            ("partial", "8 GB or more recommended.")
        } else {
            ("unsupported", "At least 4 GB required.")
        };
        item("ram", &format!("{gb:.1} GB"), status, note);
    }
    let mut fw = 0;
    unsafe { GetFirmwareType(&mut fw) };
    if fw == FirmwareTypeUefi {
        item(
            "firmware",
            "UEFI",
            "supported",
            "Windows started in UEFI mode.",
        );
    } else if fw == FirmwareTypeBios {
        item(
            "firmware",
            "Legacy BIOS",
            "unsupported",
            "This installer requires UEFI.",
        );
    } else {
        item(
            "firmware",
            "Firmware",
            "untested",
            "Could not determine the boot mode.",
        );
    }
    match inv.secure {
        Some(1) => item(
            "secure-boot",
            "Secure Boot is on",
            "partial",
            "The research loader is unsigned.",
        ),
        Some(0) => item(
            "secure-boot",
            "Secure Boot is off",
            "supported",
            "The loader is unsigned.",
        ),
        _ => item(
            "secure-boot",
            "Secure Boot",
            "untested",
            "Windows did not report its state.",
        ),
    }
    let mut adapters: Vec<_> = inv.pci.into_iter().filter_map(pci).collect();
    adapters.sort_by_key(|(k, _)| match *k {
        "gpu" => 0,
        "storage" => 1,
        "network" => 2,
        "audio" => 3,
        _ => 4,
    });
    if !adapters.iter().any(|(k, _)| *k == "gpu") {
        item(
            "gpu",
            "Graphics",
            "untested",
            "Windows did not report a PCI display adapter.",
        );
    }
    for (kind, d) in adapters {
        let p = db.verdict(&d);
        part(kind, &p);
        parts.push(p);
    }
    let info = MachineInfo {
        board: Some(inv.board.clone()),
        machine: None,
    };
    emit(json!({"event":"machine","board":inv.board,"issue":issue_url(REPO_URL, &info, &parts)}));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn device_id_and_class_survive_localization() {
        let card = Adapter {
            name: "Contrôleur".into(),
            id: "VEN_10de&DEV_2584&SUBSYS_12341458&REV_FF".into(),
            class: "030000".into(),
        };
        let (kind, d) = pci(card).unwrap();
        assert_eq!(kind, "gpu");
        assert!(matches!(
            d,
            Detected::Pci {
                vendor: 0x10de,
                device: 0x2584,
                subsys: Some(0x12341458),
                ..
            }
        ));
    }

    #[test]
    fn real_cpu_leaf_has_a_vendor() {
        assert!(matches!(cpu(), Detected::Cpu { vendor, .. } if vendor.len() == 12));
    }
}
