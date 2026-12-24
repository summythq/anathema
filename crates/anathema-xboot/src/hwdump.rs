//! `\anathema\hwdump.txt`: a hardware inventory the loader writes when `\anathema\xhwdump` exists, so a tester
//! needs no Linux live stick to find out which devices our kexts would match. The text format is the one
//! `tools/hwprobe/hwprobe.sh` writes on Linux (see docs/driver-coverage.md), and `anathema-drvcov` reads both.
//!
//! Nothing here identifies the PC: no serial numbers, asset tags, UUIDs or network addresses, only what the
//! hardware is (ids, classes, model names, firmware version).

use crate::usbmap::ProtoRange;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt::Write;

/// Format version on the first line; bump when a reader would misread the new output.
pub const HEADER: &str = "# anathema hwprobe 1";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PciFunction {
    pub bus: u8,
    pub dev: u8,
    pub func: u8,
    pub vendor: u16,
    pub device: u16,
    pub sub_vendor: u16,
    pub sub_device: u16,
    /// class, subclass and programming interface
    pub class: u32,
    pub revision: u8,
    pub header_type: u8,
}

impl PciFunction {
    /// From the first 256 bytes of a function's config space (64 are enough without a capability list)
    pub fn from_config(bus: u8, dev: u8, func: u8, cfg: &[u8]) -> Option<Self> {
        let r16 = |o: usize| cfg.get(o..o + 2).map(|b| u16::from_le_bytes([b[0], b[1]]));
        let vendor = r16(0)?;
        if vendor == 0xffff || vendor == 0 {
            return None;
        }
        let header_type = *cfg.get(0x0e)?;
        let (sub_vendor, sub_device) = subsystem(cfg).unwrap_or((0, 0));
        Some(Self {
            bus,
            dev,
            func,
            vendor,
            device: r16(2)?,
            sub_vendor,
            sub_device,
            class: u32::from_le_bytes([cfg[9], cfg[10], cfg[11], 0]),
            revision: cfg[8],
            header_type,
        })
    }

    pub fn bdf(&self) -> String {
        format!("0000:{:02x}:{:02x}.{}", self.bus, self.dev, self.func)
    }
}

/// Subsystem vendor and device: at 0x2c in a normal function, at 0x40 in a CardBus bridge, and in the Subsystem ID
/// capability (id 0x0d) of a PCI-to-PCI bridge, which has no fixed place for them.
pub fn subsystem(cfg: &[u8]) -> Option<(u16, u16)> {
    let r16 = |o: usize| cfg.get(o..o + 2).map(|b| u16::from_le_bytes([b[0], b[1]]));
    match cfg.get(0x0e)? & 0x7f {
        0 => Some((r16(0x2c)?, r16(0x2e)?)),
        2 => Some((r16(0x40)?, r16(0x42)?)),
        1 => {
            if r16(6)? & 0x10 == 0 {
                return None;
            }
            let mut p = *cfg.get(0x34)? as usize & 0xfc;
            for _ in 0..48 {
                if p < 0x40 || p + 8 > cfg.len() {
                    return None;
                }
                if cfg[p] == 0x0d {
                    return Some((r16(p + 4)?, r16(p + 6)?));
                }
                p = cfg[p + 1] as usize & 0xfc;
            }
            None
        }
        _ => None,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsbController {
    pub pci: (u8, u8, u8),
    /// "xhci", "ehci", "ohci" or "uhci", from the programming interface
    pub kind: &'static str,
    /// root ports the controller reports, if it could be read
    pub ports: Option<u32>,
    /// xHCI Supported Protocol ranges
    pub protocols: Vec<ProtoRange>,
}

pub fn usb_kind(prog_if: u8) -> &'static str {
    match prog_if {
        0x00 => "uhci",
        0x10 => "ohci",
        0x20 => "ehci",
        0x30 => "xhci",
        0x40 => "usb4",
        _ => "other",
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct UsbInterface {
    pub number: u8,
    pub class: u8,
    pub subclass: u8,
    pub protocol: u8,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct UsbDevice {
    /// the controller's bus, device and function
    pub controller: (u8, u8, u8),
    /// root port first, then the port on each hub below it
    pub ports: Vec<u8>,
    pub vendor: u16,
    pub product: u16,
    pub bcd_device: u16,
    pub bcd_usb: u16,
    pub class: u8,
    pub subclass: u8,
    pub protocol: u8,
    pub manufacturer: Option<String>,
    pub product_name: Option<String>,
    pub interfaces: Vec<UsbInterface>,
}

impl UsbDevice {
    /// "00:14.0-4.2": controller, then the port chain, like Linux's "1-4.2" with the bus replaced by the controller
    pub fn location(&self) -> String {
        let (b, d, f) = self.controller;
        let chain: Vec<String> = self.ports.iter().map(|p| format!("{}", p)).collect();
        format!("{:02x}:{:02x}.{}-{}", b, d, f, chain.join("."))
    }
}

/// Where a USB IO handle sits, from its device path: the USB nodes' parent port numbers (0-based in the device
/// path, so +1 here to match xHCI and Linux numbering) and the interface number of the last node.
pub fn usb_ports_from_device_path(dp: &[u8]) -> Option<(Vec<u8>, u8)> {
    let mut ports = Vec::new();
    let mut interface = 0;
    let mut at = 0usize;
    while at + 4 <= dp.len() {
        let (t, s) = (dp[at], dp[at + 1]);
        let len = u16::from_le_bytes([dp[at + 2], dp[at + 3]]) as usize;
        if t == 0x7f || len < 4 || at + len > dp.len() {
            break;
        }
        // messaging (3), usb (5): parent port number, interface number
        if t == 3 && s == 5 && len >= 6 {
            ports.push(dp[at + 4].wrapping_add(1));
            interface = dp[at + 5];
        }
        at += len;
    }
    (!ports.is_empty()).then_some((ports, interface))
}

/// Adds one USB IO handle (one interface of one device) to `devices`, merging the interfaces of the same device.
pub fn add_usb_interface(devices: &mut Vec<UsbDevice>, dev: UsbDevice, iface: UsbInterface) {
    let same = devices.iter_mut().find(|d| d.controller == dev.controller && d.ports == dev.ports);
    let d = match same {
        Some(d) => d,
        None => {
            devices.push(dev);
            devices.last_mut().unwrap()
        }
    };
    if !d.interfaces.iter().any(|i| i.number == iface.number) {
        d.interfaces.push(iface);
        d.interfaces.sort_by_key(|i| i.number);
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AcpiHeader {
    /// the name Linux gives the table in /sys/firmware/acpi/tables: the signature, numbered from 1 when several
    pub name: String,
    pub signature: String,
    pub length: u32,
    pub revision: u8,
    pub oem_id: String,
    pub oem_table_id: String,
    pub oem_revision: u32,
    pub creator_id: String,
    pub creator_revision: u32,
}

fn ascii_field(b: &[u8]) -> String {
    b.iter()
        .take_while(|&&c| c != 0)
        .map(|&c| if (0x20..0x7f).contains(&c) { c as char } else { '?' })
        .collect::<String>()
        .trim_end()
        .into()
}

/// The 36-byte headers of `tables`, named like Linux names them
pub fn acpi_headers(tables: &[&[u8]]) -> Vec<AcpiHeader> {
    let mut out = Vec::new();
    for (i, t) in tables.iter().enumerate() {
        if t.len() < 36 {
            continue;
        }
        let r32 = |o: usize| u32::from_le_bytes([t[o], t[o + 1], t[o + 2], t[o + 3]]);
        let signature = ascii_field(&t[..4]);
        let same = tables.iter().filter(|o| o.len() >= 36 && o[..4] == t[..4]).count();
        let name = if same > 1 {
            let n = tables[..i].iter().filter(|o| o.len() >= 36 && o[..4] == t[..4]).count() + 1;
            format!("{}{}", signature, n)
        } else {
            signature.clone()
        };
        out.push(AcpiHeader {
            name,
            signature,
            length: r32(4),
            revision: t[8],
            oem_id: ascii_field(&t[10..16]),
            oem_table_id: ascii_field(&t[16..24]),
            oem_revision: r32(24),
            creator_id: ascii_field(&t[28..32]),
            creator_revision: r32(32),
        });
    }
    out
}

/// The SMBIOS strings that say what the machine is, under the names Linux uses in /sys/class/dmi/id (the
/// structures, without the entry point). Serial numbers, asset tags and the UUID are never read.
pub fn smbios_system(table: &[u8]) -> Vec<(&'static str, String)> {
    let mut out: Vec<(&'static str, String)> = Vec::new();
    let mut at = 0;
    while let (Some(&kind), Some(&len)) = (table.get(at), table.get(at + 1)) {
        let len = len as usize;
        let Some(end) =
            (len >= 4).then(|| table.get(at + len..)).flatten().and_then(|s| s.windows(2).position(|w| w == [0, 0]))
        else {
            break;
        };
        let strings = &table[at + len..at + len + end];
        let fields: &[(usize, &'static str)] = match kind {
            0 => &[(4, "bios_vendor"), (5, "bios_version"), (8, "bios_date")],
            1 => &[(4, "sys_vendor"), (5, "product_name"), (6, "product_version"), (0x19, "product_sku"), (0x1a, "product_family")],
            2 => &[(4, "board_vendor"), (5, "board_name"), (6, "board_version")],
            _ => &[],
        };
        for &(o, key) in fields.iter().filter(|&&(o, _)| o < len) {
            let n = table[at + o] as usize;
            if let Some(s) = n.checked_sub(1).and_then(|n| strings.split(|&b| b == 0).nth(n)) {
                let s = clean(&String::from_utf8_lossy(s));
                if !s.is_empty() && !out.iter().any(|(k, _)| *k == key) {
                    out.push((key, s));
                }
            }
        }
        if kind == 127 {
            break;
        }
        at += len + end + 2;
    }
    out
}

/// One line of printable text, at most 80 characters, without part codes: what a value in the dump may hold
pub fn clean(s: &str) -> String {
    without_part_codes(&one_line(s)).chars().take(80).collect()
}

/// Lenovo's cameras carry their "8S" part code (8S, part number, serial number) as the USB manufacturer
fn without_part_codes(s: &str) -> String {
    let (mut out, mut rest) = (String::new(), s);
    while let Some(at) = rest.find("8S") {
        let len = rest[at..].bytes().take_while(|b| b.is_ascii_digit() || b.is_ascii_uppercase()).count();
        out.push_str(&rest[..at]);
        out.push_str(if len >= 20 { "(part code)" } else { &rest[at..at + len] });
        rest = &rest[at + len..];
    }
    out + rest
}

fn one_line(s: &str) -> String {
    let t: String = s.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    t.trim().into()
}

#[derive(Debug, Clone, Default)]
pub struct Dump {
    /// "xboot" here; "linux" or "windows" from the probe scripts
    pub source: &'static str,
    pub cpu: Option<String>,
    pub system: Vec<(&'static str, String)>,
    pub pci: Vec<PciFunction>,
    pub usb_controllers: Vec<UsbController>,
    pub usb: Vec<UsbDevice>,
    pub acpi: Vec<AcpiHeader>,
    /// lines for the head of the file, about what could not be read
    pub notes: Vec<String>,
}

/// The dump as text: `[kind id]` sections of `key=value` lines, in the order the Linux probe writes them
pub fn render(d: &Dump) -> String {
    let mut o = String::new();
    let _ = writeln!(o, "{}", HEADER);
    let _ = writeln!(o, "# source: {}", d.source);
    let _ = writeln!(o, "# no serial numbers, UUIDs or network addresses are collected");
    for n in &d.notes {
        let _ = writeln!(o, "# note: {}", one_line(n));
    }
    let _ = writeln!(o, "\n[system]\nsource={}", d.source);
    if let Some(c) = &d.cpu {
        let _ = writeln!(o, "cpu={}", clean(c));
    }
    for (k, v) in &d.system {
        let _ = writeln!(o, "{}={}", k, clean(v));
    }
    for p in &d.pci {
        let _ = writeln!(
            o,
            "\n[pci {}]\nvendor={:04x}\ndevice={:04x}\nsubsystem_vendor={:04x}\nsubsystem_device={:04x}\nclass={:06x}\nrevision={:02x}\nheader_type={:02x}",
            p.bdf(),
            p.vendor,
            p.device,
            p.sub_vendor,
            p.sub_device,
            p.class,
            p.revision,
            p.header_type
        );
    }
    for c in &d.usb_controllers {
        let (b, dv, f) = c.pci;
        let _ = writeln!(o, "\n[usbhc 0000:{:02x}:{:02x}.{}]\nkind={}", b, dv, f, c.kind);
        if let Some(n) = c.ports {
            let _ = writeln!(o, "ports={}", n);
        }
        if !c.protocols.is_empty() {
            let r: Vec<String> = c.protocols.iter().map(|r| format!("usb{} {}+{}", r.major, r.first, r.count)).collect();
            let _ = writeln!(o, "protocols={}", r.join(", "));
        }
    }
    for u in &d.usb {
        let (b, dv, f) = u.controller;
        let _ = writeln!(
            o,
            "\n[usb {}]\ncontroller=0000:{:02x}:{:02x}.{}\nport={}\nvendor={:04x}\nproduct={:04x}\nbcd_device={:04x}\nbcd_usb={:04x}\nclass={:02x}\nsubclass={:02x}\nprotocol={:02x}",
            u.location(),
            b,
            dv,
            f,
            u.ports.iter().map(|p| format!("{}", p)).collect::<Vec<_>>().join("."),
            u.vendor,
            u.product,
            u.bcd_device,
            u.bcd_usb,
            u.class,
            u.subclass,
            u.protocol
        );
        if let Some(m) = u.manufacturer.as_deref().map(clean).filter(|s| !s.is_empty()) {
            let _ = writeln!(o, "manufacturer={}", m);
        }
        if let Some(p) = u.product_name.as_deref().map(clean).filter(|s| !s.is_empty()) {
            let _ = writeln!(o, "product_name={}", p);
        }
        let ifs: Vec<String> =
            u.interfaces.iter().map(|i| format!("{}:{:02x}/{:02x}/{:02x}", i.number, i.class, i.subclass, i.protocol)).collect();
        let _ = writeln!(o, "interfaces={}", ifs.join(" "));
    }
    for a in &d.acpi {
        let _ = writeln!(
            o,
            "\n[acpi {}]\nsignature={}\nlength={}\nrevision={}\noem_id={}\noem_table_id={}\noem_revision={:08x}\ncreator_id={}\ncreator_revision={:08x}",
            a.name, a.signature, a.length, a.revision, a.oem_id, a.oem_table_id, a.oem_revision, a.creator_id, a.creator_revision
        );
    }
    o
}
