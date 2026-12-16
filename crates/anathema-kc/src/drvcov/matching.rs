//! IOKit's passive matching, as far as an inventory can show it. Only the matching dictionary is checked: a
//! driver's probe() can still turn a device down (AnathemaFB, for one, drives only the GPU generations it knows).
//!
//! PCI follows IOPCIFamily (open source, IOPCIBridge.cpp `matchKeys` / `pciMatchNub`): each IOPCI*Match key is a
//! list of `value[&mask]` hex words; a key matches when one word matches, all keys present must match.
//!   IOPCIMatch          config dword 0x00 (device << 16 | vendor), then 0x2c (subsystem), default mask ffffffff
//!   IOPCIPrimaryMatch   0x00 only
//!   IOPCISecondaryMatch 0x2c only
//!   IOPCIClassMatch     0x08 (class << 8 | revision), default mask ffffff00
//! IONameMatch compares against the nub's name and its `compatible` strings; a trailing `*` matches a prefix.

use super::catalog::Personality;
use super::inventory::{AcpiDev, PciDev, UsbDev, UsbInterface};
use anathema_media::plist::Value;

/// How sure a match is
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Certainty {
    /// it depends on something the inventory does not have (a property, a missing id)
    Maybe,
    Yes,
}

#[derive(Debug, Clone)]
pub struct Hit {
    /// index into Catalog::personalities
    pub index: usize,
    pub certainty: Certainty,
    /// which key matched, for the report
    pub via: String,
    /// keys the tool cannot check (IOPropertyMatch and friends)
    pub needs: Vec<String>,
    /// how specific the match is; only USB ranks by this before the probe score
    pub specificity: u32,
}

/// C's strtoul(s, &end, 16) from `at`: leading white space, an optional 0x, hex digits. None when no digit was read
/// (end stays at `at` then, which is what ends matchKeys' loop).
pub fn strtoul16(s: &[u8], at: usize) -> (Option<u64>, usize) {
    let mut i = at;
    while i < s.len() && s[i].is_ascii_whitespace() {
        i += 1;
    }
    let mut j = i;
    if s.len() > j + 2 && s[j] == b'0' && (s[j + 1] | 0x20) == b'x' && s[j + 2].is_ascii_hexdigit() {
        j += 2;
    }
    let start = j;
    let mut v: u64 = 0;
    while j < s.len() && s[j].is_ascii_hexdigit() {
        // strtoul saturates at ULONG_MAX; the caller truncates to 32 bits like IOPCIFamily's UInt32 variables
        v = v.saturating_mul(16).saturating_add((s[j] as char).to_digit(16).unwrap() as u64);
        j += 1;
    }
    if j == start {
        (None, at)
    } else {
        (Some(v), j)
    }
}

/// IOPCIBridge::matchKeys: true if any `value[&mask]` word in `keys` matches `reg`. Bits in `ignore` are left out of
/// the comparison (used when the inventory lacks them).
pub fn match_keys(keys: &str, reg: u32, default_mask: u32, ignore: u32) -> bool {
    match_keys_mask(keys, reg, default_mask, ignore).is_some()
}

/// match_keys, returning the mask of the word that matched
pub fn match_keys_mask(keys: &str, reg: u32, default_mask: u32, ignore: u32) -> Option<u32> {
    let b = keys.as_bytes();
    let mut at = 0;
    loop {
        let (Some(value), mut next) = strtoul16(b, at) else { return None };
        while next < b.len() && b[next] == b' ' {
            next += 1;
        }
        let mask = if b.get(next) == Some(&b'&') {
            let (m, n) = strtoul16(b, next + 1);
            next = n.max(next + 1);
            m.unwrap_or(0) as u32
        } else {
            default_mask
        };
        let mask = mask & !ignore;
        if (value as u32) & mask == reg & mask {
            return Some(mask);
        }
        at = next;
    }
}

pub fn strings(v: Option<&Value>) -> Vec<String> {
    match v {
        Some(Value::Str(s)) => vec![s.clone()],
        Some(Value::Array(a)) => a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect(),
        _ => Vec::new(),
    }
}

/// IORegistryEntry::compareName / CompareKey: exact, or a prefix when the key ends in `*`
pub fn name_matches(key: &str, name: &str) -> bool {
    match key.strip_suffix('*') {
        Some(prefix) => name.starts_with(prefix),
        None => key == name,
    }
}

/// The Open Firmware generic name IOPCIFamily gives a PCI device without an ACPI node, for the classes some
/// personality matches by name (IONDRVSupport's `display`, IOPCI2PCIBridge's `pci-bridge`).
pub fn pci_generic_name(class: u32) -> Option<&'static str> {
    Some(match class >> 8 {
        0x0300 | 0x0001 => "display",
        0x0604 => "pci-bridge",
        0x0200 => "ethernet",
        0x0c03 => "usb",
        _ => return None,
    })
}

/// The names IONameMatch is compared with for a PCI nub: its name, then its `compatible` strings
pub fn pci_names(d: &PciDev) -> Vec<(String, &'static str)> {
    let mut out = Vec::new();
    match d.acpi_name() {
        Some(n) => out.push((n, "ACPI name")),
        None => match pci_generic_name(d.class) {
            Some(g) => out.push((g.to_string(), "class name, if no ACPI node")),
            None => out.push((format!("pci{:x},{:x}", d.vendor, d.device), "name")),
        },
    }
    if let Some((sv, sd)) = d.subsystem.filter(|s| s.0 != 0) {
        out.push((format!("pci{:x},{:x}", sv, sd), "subsystem"));
    }
    out.push((format!("pci{:x},{:x}", d.vendor, d.device), "compatible"));
    out.push((format!("pciclass,{:06x}", d.class), "class"));
    out
}

/// Keys the tool cannot evaluate from an inventory; their presence makes a match "maybe"
const UNCHECKED: &[&str] = &["IOPropertyMatch", "IOPropertyExistsMatch", "IOParentMatch", "IOPathMatch", "IOLocationMatch"];
/// Resources the system publishes during every boot
const ALWAYS_RESOURCES: &[&str] = &["IOKit", "IOBSD", "ACPI", "IOConsoleUsers", "IOTimeSyncDomain"];

fn generic_needs(p: &Personality) -> Vec<String> {
    let mut needs = Vec::new();
    for k in UNCHECKED {
        if p.get(k).is_some() {
            needs.push(format!("{k} {}", short(p.get(k).unwrap())));
        }
    }
    for r in strings(p.get("IOResourceMatch")) {
        if !ALWAYS_RESOURCES.contains(&r.as_str()) {
            needs.push(format!("resource {r}"));
        }
    }
    needs
}

/// A plist value in a few words
pub fn short(v: &Value) -> String {
    let s = match v {
        Value::Str(s) => s.clone(),
        Value::Int(i) => i.to_string(),
        Value::Bool(b) => b.to_string(),
        Value::Array(a) => format!("[{}]", a.iter().map(short).collect::<Vec<_>>().join(", ")),
        Value::Dict(d) => format!("{{{}}}", d.iter().map(|(k, v)| format!("{k}={}", short(v))).collect::<Vec<_>>().join(", ")),
        _ => "…".into(),
    };
    if s.chars().count() > 60 {
        format!("{}…", s.chars().take(59).collect::<String>())
    } else {
        s
    }
}

/// A PCI personality against one PCI function
pub fn match_pci(index: usize, p: &Personality, d: &PciDev) -> Option<Hit> {
    if p.provider != "IOPCIDevice" {
        return None;
    }
    let mut via = Vec::new();
    let mut certainty = Certainty::Yes;
    let mut any_key = false;
    // (key, registers to try, default mask)
    let keys: [(&str, &[Option<u32>], u32); 4] = [
        ("IOPCIMatch", &[Some(d.reg00()), d.reg2c()], 0xffff_ffff),
        ("IOPCIPrimaryMatch", &[Some(d.reg00())], 0xffff_ffff),
        ("IOPCISecondaryMatch", &[d.reg2c()], 0xffff_ffff),
        ("IOPCIClassMatch", &[Some(d.reg08())], 0xffff_ff00),
    ];
    for (key, regs, mask) in keys {
        let Some(v) = p.get(key) else { continue };
        let Some(text) = v.as_str() else { return None };
        any_key = true;
        let found = regs.iter().flatten().find_map(|&r| match_keys_mask(text, r, mask, 0));
        // a device-id mask this wide (AppleIntelLpssGspi's 0xc230ffff takes 1 in 32 Intel ids, xHCIs among them)
        // leaves the choice to probe(): without a class key as well, call it a maybe. A mask of 0 is a deliberate
        // match on the whole vendor (AppleVirtIOPCITransport) and stays a match.
        if key != "IOPCIClassMatch" && p.get("IOPCIClassMatch").is_none() && found.is_some_and(|m| (1..12).contains(&(m >> 16).count_ones())) {
            certainty = Certainty::Maybe;
            via.push(format!("{key} (wide device-id mask {:#010x}: probe() decides)", found.unwrap()));
            continue;
        }
        let mut ok = found.is_some();
        if !ok && key == "IOPCIClassMatch" && !d.prog_if_known && match_keys(text, d.reg08(), mask, 0xff00) {
            ok = true;
            certainty = Certainty::Maybe;
            via.push(format!("{key} (programming interface not in the input)"));
            continue;
        }
        if !ok {
            return None;
        }
        via.push(key.to_string());
    }
    let names = strings(p.get("IONameMatch"));
    if !names.is_empty() {
        any_key = true;
        let found = pci_names(d).into_iter().find(|(n, _)| names.iter().any(|k| name_matches(k, n)));
        match found {
            Some((n, what)) => via.push(format!("IONameMatch {n} ({what})")),
            None => return None,
        }
    }
    if !any_key {
        // a personality with no device keys matches every PCI function; those are filters/helpers, not drivers
        return None;
    }
    let needs = generic_needs(p);
    if !needs.is_empty() {
        certainty = Certainty::Maybe;
    }
    Some(Hit { index, certainty, via: via.join(", "), needs, specificity: 0 })
}

/// IOVirtIOPrimaryMatch of a virtio PCI function: the virtio device type over vendor 1af4, or the PCI ids for Apple's
/// own paravirtual devices (vendor 106b)
pub fn virtio_primary(d: &PciDev) -> Option<u32> {
    match d.vendor {
        0x1af4 => {
            let kind = match d.device {
                0x1040..=0x107f => (d.device - 0x1040) as u32,
                0x1000..=0x103f => match d.subsystem {
                    Some((_, sd)) if sd != 0 => sd as u32,
                    // the transitional ids, as the virtio spec lists them
                    _ => match d.device {
                        0x1000 => 1,
                        0x1001 => 2,
                        0x1002 => 5,
                        0x1003 => 3,
                        0x1004 => 8,
                        0x1005 => 4,
                        0x1009 => 9,
                        _ => return None,
                    },
                },
                _ => return None,
            };
            Some(kind << 16 | 0x1af4)
        }
        0x106b => Some(d.reg00()),
        _ => None,
    }
}

/// A personality on the AppleVirtIOTransport nub that AppleVirtIOPCITransport publishes for `primary`
pub fn match_virtio(index: usize, p: &Personality, primary: u32) -> Option<Hit> {
    if p.provider != "AppleVirtIOTransport" {
        return None;
    }
    let keys = p.get("IOVirtIOPrimaryMatch")?.as_str()?;
    if !match_keys(keys, primary, 0xffff_ffff, 0) {
        return None;
    }
    let needs = generic_needs(p);
    let certainty = if needs.is_empty() { Certainty::Yes } else { Certainty::Maybe };
    Some(Hit { index, certainty, via: format!("IOVirtIOPrimaryMatch {primary:#010x}"), needs, specificity: 0 })
}

/// An IOACPIPlatformDevice personality against an ACPI device: IONameMatch against its _HID and _CIDs
pub fn match_acpi(index: usize, p: &Personality, a: &AcpiDev) -> Option<Hit> {
    if p.provider != "IOACPIPlatformDevice" {
        return None;
    }
    let names = strings(p.get("IONameMatch"));
    let n = std::iter::once(&a.hid).chain(a.cids.iter()).find(|n| names.iter().any(|k| name_matches(k, n)))?;
    let needs = generic_needs(p);
    let certainty = if needs.is_empty() { Certainty::Yes } else { Certainty::Maybe };
    Some(Hit { index, certainty, via: format!("IONameMatch {n}"), needs, specificity: 0 })
}

/// Apple's USBSpeed numbers as the hub personalities use them (USB 3.0 hubs: 4): Linux's Mb/s mapped onto them
pub fn usb_speed(mbps: &str) -> Option<i64> {
    Some(match mbps.trim() {
        "1.5" => 1,
        "12" => 2,
        "480" => 3,
        "5000" => 4,
        "10000" => 5,
        "20000" => 6,
        _ => return None,
    })
}

fn int_of(v: &Value) -> Option<Option<i64>> {
    match v {
        Value::Int(i) => Some(Some(*i)),
        // "*" matches anything
        Value::Str(s) if s.trim() == "*" => Some(None),
        Value::Str(s) => s.trim().parse().ok().map(Some),
        _ => None,
    }
}

/// A USB personality against a device (iface None, provider IOUSBHostDevice) or one of its interfaces (provider
/// IOUSBHostInterface). Every USB key in the personality must equal the device's value; `*` matches anything,
/// idProductMask masks idProduct, idProductArray lists products. Interface matches on the vendor-specific class (ff)
/// need idVendor, as in the USB common class matching rules.
pub fn match_usb(index: usize, p: &Personality, dev: &UsbDev, iface: Option<&UsbInterface>) -> Option<Hit> {
    let want = if iface.is_some() { "IOUSBHostInterface" } else { "IOUSBHostDevice" };
    if p.provider != want {
        return None;
    }
    let mut via = Vec::new();
    let mut certainty = Certainty::Yes;
    let mut specificity = 0u32;
    let mask = p.get("idProductMask").and_then(int_of).flatten();
    let have = |key: &str| -> Option<Option<i64>> {
        let v = match key {
            "idVendor" => Some(dev.vendor as i64),
            "idProduct" => Some(dev.product as i64),
            "bcdDevice" => dev.bcd_device.map(|v| v as i64),
            "bDeviceClass" => Some(dev.class as i64),
            "bDeviceSubClass" => Some(dev.subclass as i64),
            "bDeviceProtocol" => Some(dev.protocol as i64),
            "USBSpeed" => dev.speed.as_deref().and_then(usb_speed),
            _ => {
                let i = iface?;
                match key {
                    "bInterfaceClass" => Some(i.class as i64),
                    "bInterfaceSubClass" => Some(i.subclass as i64),
                    "bInterfaceProtocol" => Some(i.protocol as i64),
                    "bInterfaceNumber" => Some(i.number as i64),
                    // the inventory has the active configuration's interfaces only; nearly always configuration 1
                    "bConfigurationValue" => Some(1),
                    _ => return None,
                }
            }
        };
        Some(v)
    };
    let keys = [
        ("idVendor", 4),
        ("idProduct", 4),
        ("bcdDevice", 4),
        ("bDeviceClass", 1),
        ("bDeviceSubClass", 1),
        ("bDeviceProtocol", 1),
        ("bInterfaceClass", 1),
        ("bInterfaceSubClass", 1),
        ("bInterfaceProtocol", 1),
        ("bConfigurationValue", 1),
        ("bInterfaceNumber", 1),
        ("USBSpeed", 1),
    ];
    let mut any = false;
    for (key, weight) in keys {
        let Some(v) = p.get(key) else { continue };
        any = true;
        let Some(want) = int_of(v) else { return None };
        let Some(have) = have(key) else { return None };
        let Some(want) = want else {
            via.push(format!("{key}=*"));
            continue;
        };
        match have {
            None => {
                certainty = Certainty::Maybe;
                via.push(format!("{key} (not in the input)"));
            }
            Some(h) => {
                let ok = if key == "idProduct" {
                    match mask {
                        Some(m) => h & m == want & m,
                        None => h == want,
                    }
                } else {
                    h == want
                };
                if !ok {
                    return None;
                }
                specificity += weight;
                via.push(format!("{key}={want:#x}"));
            }
        }
    }
    if let Some(list) = p.get("idProductArray").and_then(Value::as_array) {
        any = true;
        if !list.iter().filter_map(Value::as_int).any(|x| x == dev.product as i64) {
            return None;
        }
        specificity += 4;
        via.push("idProductArray".into());
    }
    if !any {
        return None;
    }
    if usb_probe_declines(p, dev) {
        return None;
    }
    if let Some(i) = iface {
        if i.class == 0xff && p.get("bInterfaceClass").is_some() && p.get("idVendor").is_none() {
            return None;
        }
    }
    let needs = generic_needs(p);
    if !needs.is_empty() {
        certainty = Certainty::Maybe;
    }
    Some(Hit { index, certainty, via: via.join(", "), needs, specificity })
}

/// IOClass values of personalities that only probe (and set something up) or merge properties: they never become a
/// device's driver, so they are listed but do not count.
pub fn helper_reason(p: &Personality) -> Option<&'static str> {
    match p.class.as_str() {
        "AnathemaUSBMap" => Some("sets the port map in probe(), never attaches"),
        "AppleUSBHostMergeProperties" | "AppleUSBHostPlatformProperties" => Some("merges properties only"),
        "IOService" if p.get("IOProviderMergeProperties").is_some() => Some("merges properties only"),
        _ => None,
    }
}

/// Known probe() conditions of drivers whose matching dictionary is wider than what they take, so the report does not
/// name them for devices they turn down.
pub fn usb_probe_declines(p: &Personality, dev: &UsbDev) -> bool {
    // a composite driver for devices with a CDC (class 02) interface; the others go to AppleUSBHostCompositeDevice
    p.class == "AppleUSBCDCCompositeDevice" && !dev.interfaces.iter().any(|i| i.class == 0x02)
}

/// The hits IOKit would start, one per match category: within a category the highest probe score is probed first
/// (USB: the more specific match first). Helpers are left out. Sure matches go before maybes: a maybe that IOKit would
/// probe first (a wide mask, a missing property) is shown "lower in line".
pub fn winners<'a>(hits: &'a [Hit], ps: &[Personality]) -> Vec<&'a Hit> {
    let mut cats: Vec<&str> = Vec::new();
    for h in hits {
        let c = ps[h.index].category.as_str();
        if helper_reason(&ps[h.index]).is_none() && !cats.contains(&c) {
            cats.push(c);
        }
    }
    let mut out: Vec<&Hit> = cats
        .iter()
        .filter_map(|c| {
            hits.iter()
                .filter(|h| ps[h.index].category == *c && helper_reason(&ps[h.index]).is_none())
                .max_by_key(|h| (h.certainty, h.specificity, ps[h.index].score, std::cmp::Reverse(h.index)))
        })
        .collect();
    out.sort_by_key(|h| (ps[h.index].category != "IODefaultMatchCategory", std::cmp::Reverse(ps[h.index].score)));
    out
}
