//! Reads a hardware inventory: the `# anathema hwprobe 1` text that `tools/hwprobe/hwprobe.sh`, `hwprobe.ps1` and
//! the loader (`\anathema\hwdump.txt`) write, or plain `lspci -nn` / `lspci -nnvk` output.

use anyhow::{bail, Result};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PciDev {
    /// "0000:00:14.0"
    pub bdf: String,
    pub vendor: u16,
    pub device: u16,
    /// None when the input does not say (plain `lspci -nn`)
    pub subsystem: Option<(u16, u16)>,
    /// class, subclass, programming interface
    pub class: u32,
    /// false when the programming interface was not in the input (plain `lspci -nn`); `class` then has 00 there
    pub prog_if_known: bool,
    pub revision: u8,
    /// ACPI path of the device, e.g. `\_SB_.PCI0.GFX0` (Linux probe only)
    pub acpi_path: Option<String>,
    /// the Linux driver bound to it, for the reader
    pub linux_driver: Option<String>,
    /// the name lspci printed, if the input came from lspci
    pub lspci_name: Option<String>,
}

impl PciDev {
    /// Config dword 0x00 as IOPCIFamily compares it: device id in the high half, vendor in the low half
    pub fn reg00(&self) -> u32 {
        (self.device as u32) << 16 | self.vendor as u32
    }
    /// Config dword 0x2c: subsystem device and vendor
    pub fn reg2c(&self) -> Option<u32> {
        self.subsystem.map(|(v, d)| (d as u32) << 16 | v as u32)
    }
    /// Config dword 0x08: class code over the revision
    pub fn reg08(&self) -> u32 {
        self.class << 8 | self.revision as u32
    }
    /// The ACPI node's own name (`GFX0`, `XHC`), which IOPCIFamily uses as the nub name. Trailing `_` padding goes,
    /// as in the I/O Registry.
    pub fn acpi_name(&self) -> Option<String> {
        let p = self.acpi_path.as_deref()?;
        let last = p.rsplit('.').next()?.trim_start_matches('\\');
        let n = last.trim_end_matches('_');
        (!n.is_empty()).then(|| n.to_string())
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UsbInterface {
    pub number: u8,
    pub class: u8,
    pub subclass: u8,
    pub protocol: u8,
    pub linux_driver: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UsbDev {
    /// "1-4.2" (Linux) or "00:14.0-4.2" (loader)
    pub id: String,
    pub controller: Option<String>,
    pub vendor: u16,
    pub product: u16,
    pub bcd_device: Option<u16>,
    pub class: u8,
    pub subclass: u8,
    pub protocol: u8,
    /// Mb/s as Linux reports it ("480", "5000")
    pub speed: Option<String>,
    pub manufacturer: Option<String>,
    pub product_name: Option<String>,
    pub interfaces: Vec<UsbInterface>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UsbController {
    pub bdf: String,
    pub kind: String,
    pub ports: Option<u32>,
    /// "usb2 1+16, usb3 17+10" (loader) or "usb1:usb2:16 usb2:usb3:10" (Linux root hubs)
    pub layout: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HdaCodec {
    pub id: String,
    pub controller: Option<String>,
    /// vendor in the high half, device in the low half (`10ec0899`)
    pub vendor_id: u32,
    pub subsystem_id: Option<u32>,
    pub revision_id: Option<u32>,
    pub name: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AcpiTable {
    pub name: String,
    pub signature: String,
    pub oem_id: String,
    pub oem_table_id: String,
    pub oem_revision: Option<String>,
    pub creator_id: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AcpiDev {
    pub id: String,
    pub hid: String,
    pub cids: Vec<String>,
    pub path: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct Inventory {
    /// "linux", "xboot", "windows", "lspci" or "fixture"
    pub source: String,
    pub system: Vec<(String, String)>,
    pub notes: Vec<String>,
    pub pci: Vec<PciDev>,
    pub usb_controllers: Vec<UsbController>,
    pub usb: Vec<UsbDev>,
    pub hda: Vec<HdaCodec>,
    pub acpi_tables: Vec<AcpiTable>,
    pub acpi_devices: Vec<AcpiDev>,
}

impl Inventory {
    pub fn system(&self, key: &str) -> Option<&str> {
        self.system.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
    }
}

fn hex(s: &str) -> Option<u32> {
    let t = s.trim();
    let t = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")).unwrap_or(t);
    u32::from_str_radix(t, 16).ok()
}

/// Any of the accepted formats, told apart by their first lines
pub fn parse(text: &str) -> Result<Inventory> {
    let head = text.lines().find(|l| !l.trim().is_empty()).unwrap_or("");
    if head.starts_with("# anathema hwprobe") || text.lines().any(|l| l.starts_with("[pci ")) {
        return parse_probe(text);
    }
    let inv = parse_lspci(text);
    if inv.pci.is_empty() {
        bail!("neither an anathema hwprobe file nor lspci -nn output (no line like `00:02.0 VGA compatible controller [0300]: ... [8086:1912]`)");
    }
    Ok(inv)
}

/// The probe format: `[kind id]` sections of `key=value` lines, `# note:` lines, `| ` raw tool output.
pub fn parse_probe(text: &str) -> Result<Inventory> {
    let mut inv = Inventory::default();
    let mut sections: Vec<(String, String, Vec<(String, String)>)> = Vec::new();
    let mut raw_lspci = String::new();
    let mut in_raw_lspci = false;
    for line in text.lines() {
        let l = line.trim_end_matches('\r');
        if let Some(n) = l.strip_prefix("# note:") {
            inv.notes.push(n.trim().to_string());
            continue;
        }
        if l.starts_with('#') || l.trim().is_empty() {
            continue;
        }
        if let Some(r) = l.strip_prefix("| ").or_else(|| (l == "|").then_some("")) {
            if in_raw_lspci {
                raw_lspci.push_str(r);
                raw_lspci.push('\n');
            }
            continue;
        }
        if let Some(h) = l.strip_prefix('[').and_then(|h| h.strip_suffix(']')) {
            let (kind, id) = h.split_once(' ').unwrap_or((h, ""));
            in_raw_lspci = kind == "raw" && id.starts_with("lspci");
            sections.push((kind.to_string(), id.trim().to_string(), Vec::new()));
            continue;
        }
        if let (Some((k, v)), Some(s)) = (l.split_once('='), sections.last_mut()) {
            s.2.push((k.trim().to_string(), v.trim().to_string()));
        }
    }
    for (kind, id, kv) in sections {
        let get = |k: &str| kv.iter().find(|(kk, _)| kk == k).map(|(_, v)| v.as_str()).filter(|v| !v.is_empty());
        let s = |k: &str| get(k).map(str::to_string);
        match kind.as_str() {
            "system" => {
                inv.source = get("source").unwrap_or("").to_string();
                inv.system = kv.iter().filter(|(k, _)| k != "source").cloned().collect();
            }
            "pci" => {
                let (Some(vendor), Some(device)) = (get("vendor").and_then(hex), get("device").and_then(hex)) else { continue };
                let class = get("class").and_then(hex).unwrap_or(0);
                let subsystem = match (get("subsystem_vendor").and_then(hex), get("subsystem_device").and_then(hex)) {
                    (Some(v), Some(d)) => Some((v as u16, d as u16)),
                    _ => None,
                };
                inv.pci.push(PciDev {
                    bdf: id,
                    vendor: vendor as u16,
                    device: device as u16,
                    subsystem,
                    class,
                    prog_if_known: get("class").is_some_and(|c| c.trim_start_matches("0x").len() >= 6),
                    revision: get("revision").and_then(hex).unwrap_or(0) as u8,
                    acpi_path: s("acpi_path"),
                    linux_driver: s("driver"),
                    lspci_name: s("name"),
                });
            }
            "usbhc" => inv.usb_controllers.push(UsbController {
                bdf: id,
                kind: get("kind").unwrap_or("?").to_string(),
                ports: get("ports").and_then(|p| p.parse().ok()),
                layout: s("protocols").or_else(|| s("roothubs")),
            }),
            "usb" => {
                let (Some(vendor), Some(product)) = (get("vendor").and_then(hex), get("product").and_then(hex)) else { continue };
                let drivers: Vec<(u8, String)> = get("drivers")
                    .unwrap_or("")
                    .split_whitespace()
                    .filter_map(|t| t.split_once(':'))
                    .filter_map(|(n, d)| Some((n.parse().ok()?, d.to_string())))
                    .collect();
                let interfaces = get("interfaces")
                    .unwrap_or("")
                    .split_whitespace()
                    .filter_map(|t| {
                        let (n, c) = t.split_once(':')?;
                        let mut p = c.split('/').map(hex);
                        let number: u8 = n.parse().ok()?;
                        Some(UsbInterface {
                            number,
                            class: p.next()??.try_into().ok()?,
                            subclass: p.next()??.try_into().ok()?,
                            protocol: p.next()??.try_into().ok()?,
                            linux_driver: drivers.iter().find(|d| d.0 == number).map(|d| d.1.clone()),
                        })
                    })
                    .collect();
                inv.usb.push(UsbDev {
                    id,
                    controller: s("controller"),
                    vendor: vendor as u16,
                    product: product as u16,
                    bcd_device: get("bcd_device").and_then(hex).map(|v| v as u16),
                    class: get("class").and_then(hex).unwrap_or(0) as u8,
                    subclass: get("subclass").and_then(hex).unwrap_or(0) as u8,
                    protocol: get("protocol").and_then(hex).unwrap_or(0) as u8,
                    speed: s("speed"),
                    manufacturer: s("manufacturer"),
                    product_name: s("product_name"),
                    interfaces,
                });
            }
            "hda" => {
                let Some(vendor_id) = get("vendor_id").and_then(hex) else { continue };
                inv.hda.push(HdaCodec {
                    id,
                    controller: s("controller"),
                    vendor_id,
                    subsystem_id: get("subsystem_id").and_then(hex),
                    revision_id: get("revision_id").and_then(hex),
                    name: s("name"),
                });
            }
            "acpi" => inv.acpi_tables.push(AcpiTable {
                signature: get("signature").unwrap_or(&id).to_string(),
                name: id,
                oem_id: get("oem_id").unwrap_or("").to_string(),
                oem_table_id: get("oem_table_id").unwrap_or("").to_string(),
                oem_revision: s("oem_revision"),
                creator_id: s("creator_id"),
            }),
            "acpidev" => {
                let Some(hid) = s("hid") else { continue };
                inv.acpi_devices.push(AcpiDev {
                    id,
                    hid,
                    cids: get("cids").unwrap_or("").split_whitespace().map(str::to_string).collect(),
                    path: s("path"),
                });
            }
            _ => {}
        }
    }
    // a probe that wrote only the raw lspci text (or a fixture made from one)
    if inv.pci.is_empty() && !raw_lspci.is_empty() {
        inv.pci = parse_lspci(&raw_lspci).pci;
    } else if !raw_lspci.is_empty() {
        // the lspci names, for the report
        for p in parse_lspci(&raw_lspci).pci {
            if let Some(d) = inv.pci.iter_mut().find(|d| short_bdf(&d.bdf) == short_bdf(&p.bdf)) {
                d.lspci_name = d.lspci_name.take().or(p.lspci_name);
            }
        }
    }
    if inv.source.is_empty() {
        inv.source = "unknown".into();
    }
    Ok(inv)
}

/// "0000:00:14.0" and "00:14.0" compare equal
pub fn short_bdf(b: &str) -> &str {
    if b.len() == 12 && b.as_bytes()[4] == b':' {
        &b[5..]
    } else {
        b
    }
}

/// The text of the last `[xxxx:yyyy]` in `s`, and where it starts
fn last_id_pair(s: &str) -> Option<(u16, u16, usize)> {
    let b = s.as_bytes();
    let mut i = s.len();
    while let Some(start) = s[..i].rfind('[') {
        if let Some(t) = s.get(start + 1..start + 10) {
            if b.get(start + 10) == Some(&b']') && t.as_bytes()[4] == b':' {
                if let (Ok(v), Ok(d)) = (u16::from_str_radix(&t[..4], 16), u16::from_str_radix(&t[5..], 16)) {
                    return Some((v, d, start));
                }
            }
        }
        i = start;
    }
    None
}

/// `lspci -nn` (one line per function) or `lspci -nnvk` / `-nnk` (with indented detail lines)
pub fn parse_lspci(text: &str) -> Inventory {
    let mut inv = Inventory { source: "lspci".into(), ..Default::default() };
    for line in text.lines() {
        let l = line.trim_end();
        if l.starts_with(char::is_whitespace) {
            let Some(cur) = inv.pci.last_mut() else { continue };
            let t = l.trim();
            if let Some(sub) = t.strip_prefix("Subsystem:") {
                if let Some((v, d, _)) = last_id_pair(sub) {
                    cur.subsystem = Some((v, d));
                }
            } else if let Some(drv) = t.strip_prefix("Kernel driver in use:") {
                cur.linux_driver = Some(drv.trim().to_string());
            }
            continue;
        }
        let Some((bdf, rest)) = l.split_once(' ') else { continue };
        let is_bdf = {
            let s = short_bdf(bdf).as_bytes();
            s.len() == 7 && s[2] == b':' && s[5] == b'.' && s.iter().all(|c| c.is_ascii_hexdigit() || b":.".contains(c))
        };
        if !is_bdf {
            continue;
        }
        // "VGA compatible controller [0300]: Intel Corporation HD Graphics 530 [8086:1912] (rev 06) (prog-if 00 [VGA controller])"
        let Some(cpos) = rest.find("]: ") else { continue };
        let Some(copen) = rest[..cpos].rfind('[') else { continue };
        let Ok(cls) = u32::from_str_radix(&rest[copen + 1..cpos], 16) else { continue };
        let after = &rest[cpos + 3..];
        // the ids are the last [xxxx:yyyy] before "(rev" / "(prog-if"
        let tail_start = after.find(" (rev ").or_else(|| after.find(" (prog-if ")).unwrap_or(after.len());
        let Some((vendor, device, at)) = last_id_pair(&after[..tail_start]) else { continue };
        let tail = &after[tail_start..];
        let num_after = |key: &str| {
            tail.find(key).and_then(|i| tail.get(i + key.len()..i + key.len() + 2)).and_then(|h| u8::from_str_radix(h, 16).ok())
        };
        let revision = num_after("(rev ").unwrap_or(0);
        let prog_if = num_after("(prog-if ");
        let name = after[..at].trim().to_string();
        let class_name = rest[..copen].trim();
        // plain -nn leaves the programming interface out; the usual ones show in the device name
        let guessed = prog_if.or_else(|| guess_prog_if(cls, &name));
        inv.pci.push(PciDev {
            bdf: if bdf.len() == 7 { format!("0000:{bdf}") } else { bdf.to_string() },
            vendor,
            device,
            subsystem: None,
            class: cls << 8 | guessed.unwrap_or(0) as u32,
            prog_if_known: prog_if.is_some() || guessed.is_some(),
            revision,
            acpi_path: None,
            linux_driver: None,
            lspci_name: Some(if name.is_empty() { class_name.to_string() } else { name }),
        });
    }
    inv
}

fn guess_prog_if(class: u32, name: &str) -> Option<u8> {
    let has = |w: &str| name.split(|c: char| !c.is_ascii_alphanumeric()).any(|t| t.eq_ignore_ascii_case(w));
    match class {
        0x0c03 if has("xHCI") => Some(0x30),
        0x0c03 if has("EHCI") => Some(0x20),
        0x0c03 if has("OHCI") => Some(0x10),
        0x0c03 if has("UHCI") => Some(0x00),
        0x0106 if has("AHCI") => Some(0x01),
        0x0108 if has("NVMe") => Some(0x02),
        // most VGA functions are 00, and other display classes have nothing else
        0x0300 | 0x0302 | 0x0380 | 0x0200 | 0x0280 | 0x0403 | 0x0604 | 0x0c05 | 0x0601 | 0x0600 => Some(0x00),
        _ => None,
    }
}
