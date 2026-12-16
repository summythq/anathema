//! Puts inventory and catalog together: per device the personalities IOKit would start, or MISSING.

use super::catalog::{Catalog, Personality};
use super::ids::IdNames;
use super::inventory::{short_bdf, Inventory, PciDev, UsbDev};
use super::matching::{self, helper_reason, winners, Certainty, Hit};
use std::fmt::Write as _;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Status {
    /// a driver matches
    Driver,
    /// a driver matches only if something the inventory cannot show holds
    Maybe,
    /// no driver, and the device matters (storage, network, graphics, audio, USB, wireless, input)
    Missing,
    /// no driver, and macOS has none for it on any Mac either (chipset functions, sensors)
    NotNeeded,
}

impl Status {
    pub fn label(self) -> &'static str {
        match self {
            Status::Driver => "ok",
            Status::Maybe => "maybe",
            Status::Missing => "**MISSING**",
            Status::NotNeeded => "none (not needed)",
        }
    }
}

#[derive(Debug, Clone)]
pub struct Row {
    pub device: String,
    pub ids: String,
    pub class: String,
    pub name: String,
    pub driver: String,
    pub ours: bool,
    pub status: Status,
    pub notes: Vec<String>,
}

pub struct Options<'a> {
    pub image: &'a Catalog,
    /// kexts that are not in the boot image but could be (KDK, our sources): named for devices that are missing
    pub extra: Option<&'a Catalog>,
    pub pci_ids: Option<&'a IdNames>,
    pub usb_ids: Option<&'a IdNames>,
}

#[derive(Debug, Default)]
pub struct Analysis {
    pub pci: Vec<Row>,
    pub usb: Vec<Row>,
    pub acpi: Vec<Row>,
    /// personalities that start without a device (IOResources, the platform expert)
    pub always: Vec<String>,
    /// lines for the notable classes section
    pub notable: Vec<String>,
}

fn kext_short(id: &str) -> &str {
    id.rsplit('.').next().unwrap_or(id)
}

fn describe(h: &Hit, ps: &[Personality]) -> String {
    let p = &ps[h.index];
    let mut s = format!("`{}` ({}", p.class, kext_short(&p.kext));
    if p.category != "IODefaultMatchCategory" {
        let _ = write!(s, ", {}", p.category);
    }
    let _ = write!(s, ", score {})", p.score);
    if p.anathema {
        s.push_str(" [ours]");
    }
    if h.certainty == Certainty::Maybe {
        s.push_str(" (maybe)");
    }
    s
}

fn hit_notes(hits: &[Hit], win: &[&Hit], ps: &[Personality], notes: &mut Vec<String>) {
    for w in win {
        let p = &ps[w.index];
        notes.push(format!("{} matched by {}", p.class, w.via));
        if !w.needs.is_empty() {
            notes.push(format!("{} also needs: {}", p.class, w.needs.join("; ")));
        }
    }
    for h in hits {
        if let Some(why) = helper_reason(&ps[h.index]) {
            notes.push(format!("also: {} ({}, {})", ps[h.index].class, kext_short(&ps[h.index].kext), why));
        }
    }
    let others: Vec<String> = hits
        .iter()
        .filter(|h| helper_reason(&ps[h.index]).is_none() && !win.iter().any(|w| w.index == h.index))
        .map(|h| format!("{} (score {})", ps[h.index].class, ps[h.index].score))
        .collect();
    if !others.is_empty() {
        let more = if others.len() > 4 { format!(" and {} more", others.len() - 4) } else { String::new() };
        notes.push(format!("lower in line: {}{}", others[..others.len().min(4)].join(", "), more));
    }
}

/// Drivers outside the boot image that would match: ours first, then by score, one per IOClass, at most four
fn candidates(hits: &[Hit], extra: &Catalog, image: &Catalog) -> Vec<String> {
    let ep = &extra.personalities;
    let mut hs: Vec<&Hit> =
        hits.iter().filter(|h| !image.has_kext(&ep[h.index].kext) && helper_reason(&ep[h.index]).is_none()).collect();
    hs.sort_by_key(|h| (!ep[h.index].anathema, std::cmp::Reverse(h.specificity), std::cmp::Reverse(ep[h.index].score)));
    let mut seen: Vec<&str> = Vec::new();
    let mut out = Vec::new();
    for h in hs {
        if !seen.contains(&ep[h.index].class.as_str()) && out.len() < 4 {
            seen.push(&ep[h.index].class);
            out.push(describe(h, ep));
        }
    }
    out
}

/// PCI classes whose functions need a driver for the PC to be usable. "Other serial bus" (0c80) covers both the
/// I2C controllers a touchpad sits on and the SPI flash controller, so it counts only when ACPI lists an I2C HID device.
fn pci_class_matters(class: u32, inv: &Inventory) -> bool {
    let i2c_hid = inv.acpi_devices.iter().any(|a| ["PNP0C50", "ACPI0C50"].iter().any(|h| a.hid == *h || a.cids.iter().any(|c| c == h)));
    matches!(class >> 16, 0x01 | 0x02 | 0x03 | 0x0d) || matches!(class >> 8, 0x0403 | 0x0c03 | 0x0805) || (class >> 8 == 0x0c80 && i2c_hid)
}

pub fn pci_class_name(class: u32) -> &'static str {
    match class >> 8 {
        0x0100 => "SCSI",
        0x0101 => "IDE",
        0x0104 => "RAID",
        0x0106 => "SATA",
        0x0107 => "SAS",
        0x0108 => "NVMe",
        0x0180 => "storage",
        0x0200 => "Ethernet",
        0x0280 => "network",
        0x0300 => "VGA",
        0x0302 => "3D",
        0x0380 => "display",
        0x0401 => "audio",
        0x0403 => "HD Audio",
        0x0480 => "multimedia",
        0x0500 => "RAM controller",
        0x0580 => "memory",
        0x0600 => "host bridge",
        0x0601 => "ISA bridge",
        0x0604 => "PCI bridge",
        0x0700 => "serial",
        0x0780 => "communication",
        0x0805 => "SD host",
        0x0880 => "system peripheral",
        0x0c03 => match class & 0xff {
            0x30 => "USB xHCI",
            0x20 => "USB EHCI",
            0x10 => "USB OHCI",
            0x00 => "USB UHCI",
            0x40 => "USB4",
            _ => "USB",
        },
        0x0c05 => "SMBus",
        0x0c80 => "serial bus",
        0x0d80 => "wireless",
        0x0d11 => "Bluetooth",
        0x1180 => "signal processing",
        0x1101 => "performance counters",
        _ => match class >> 16 {
            0x01 => "storage",
            0x02 => "network",
            0x03 => "display",
            0x04 => "multimedia",
            0x06 => "bridge",
            0x0c => "serial bus",
            0x0d => "wireless",
            _ => "other",
        },
    }
}

fn pci_row(d: &PciDev, inv: &Inventory, o: &Options) -> Row {
    let ps = &o.image.personalities;
    let hits: Vec<Hit> = ps.iter().enumerate().filter_map(|(i, p)| matching::match_pci(i, p, d)).collect();
    let win = winners(&hits, ps);
    let mut notes = Vec::new();
    let mut driver: Vec<String> = win.iter().map(|h| describe(h, ps)).collect();
    let mut ours = win.iter().any(|h| ps[h.index].anathema);
    hit_notes(&hits, &win, ps, &mut notes);
    // a virtio function: AppleVirtIOPCITransport publishes a transport nub that the device driver matches
    if win.iter().any(|h| ps[h.index].class == "AppleVirtIOPCITransport") {
        match matching::virtio_primary(d) {
            Some(primary) => {
                let vh: Vec<Hit> = ps.iter().enumerate().filter_map(|(i, p)| matching::match_virtio(i, p, primary)).collect();
                let vw = winners(&vh, ps);
                if vw.is_empty() {
                    driver.push(format!("virtio device {primary:#010x}: **no driver**"));
                } else {
                    driver.extend(vw.iter().map(|h| format!("→ {}", describe(h, ps))));
                    ours |= vw.iter().any(|h| ps[h.index].anathema);
                }
            }
            None => notes.push("virtio device type unknown".into()),
        }
    }
    let status = match win.first() {
        Some(_) if driver.iter().any(|s| s.contains("**no driver**")) => Status::Missing,
        Some(w) if w.certainty == Certainty::Yes => Status::Driver,
        Some(_) => Status::Maybe,
        None if pci_class_matters(d.class, inv) => Status::Missing,
        None => Status::NotNeeded,
    };
    if win.is_empty() {
        if let Some(extra) = o.extra {
            let eh: Vec<Hit> = extra.personalities.iter().enumerate().filter_map(|(i, p)| matching::match_pci(i, p, d)).collect();
            let names = candidates(&eh, extra, o.image);
            if !names.is_empty() {
                notes.push(format!("not in this boot image, but would match: {}", names.join("; ")));
            }
        }
    }
    // usb controllers: Apple's xHCI driver makes at most 15 root ports
    if d.class >> 8 == 0x0c03 {
        if let Some(c) = inv.usb_controllers.iter().find(|c| short_bdf(&c.bdf) == short_bdf(&d.bdf)) {
            if let Some(n) = c.ports {
                let layout = c.layout.as_deref().map(|l| format!(" ({l})")).unwrap_or_default();
                notes.push(format!("{n} root ports{layout}"));
                if n > 15 && c.kind == "xhci" {
                    notes.push("over 15 ports: AppleUSBXHCI keeps 15, the loader's USB map (AnathemaUSBMap) picks which".into());
                }
            }
        }
    }
    if d.class >> 8 == 0x0403 {
        let codecs: Vec<_> = inv.hda.iter().filter(|c| c.controller.as_deref().map(short_bdf) == Some(short_bdf(&d.bdf))).collect();
        if codecs.is_empty() {
            notes.push("codec ids not in the input (only the Linux probe reads them, from /sys/class/sound/hwC*D*)".into());
        }
        for c in codecs {
            notes.push(format!(
                "codec {:04x}:{:04x}{}{}",
                c.vendor_id >> 16,
                c.vendor_id & 0xffff,
                c.name.as_deref().map(|n| format!(" {n}")).unwrap_or_default(),
                c.subsystem_id.map(|s| format!(", subsystem {:04x}:{:04x}", s >> 16, s & 0xffff)).unwrap_or_default()
            ));
        }
        if win.iter().any(|h| ps[h.index].class == "AnathemaHDADevice") {
            notes.push("AnathemaHDA drives the codec itself (OpenBSD azalia code, no per-codec matching); 27 has no AppleHDA".into());
        }
    }
    let name = d
        .lspci_name
        .clone()
        .or_else(|| o.pci_ids.and_then(|n| n.name(d.vendor, d.device)))
        .unwrap_or_default();
    let ids = match d.subsystem {
        Some((sv, sd)) => format!("{:04x}:{:04x} ({:04x}:{:04x})", d.vendor, d.device, sv, sd),
        None => format!("{:04x}:{:04x}", d.vendor, d.device),
    };
    let class = if d.prog_if_known { format!("{:06x} {}", d.class, pci_class_name(d.class)) } else { format!("{:04x}.. {}", d.class >> 8, pci_class_name(d.class)) };
    Row {
        device: short_bdf(&d.bdf).to_string(),
        ids,
        class,
        name,
        driver: if driver.is_empty() { "—".into() } else { driver.join("<br>") },
        ours,
        status,
        notes,
    }
}

/// Device drivers that set a configuration and leave the interfaces to interface drivers
const COMPOSITE: &[&str] = &["AppleUSBHostCompositeDevice", "AppleUSBCDCCompositeDevice"];

fn usb_row(u: &UsbDev, o: &Options) -> Row {
    let ps = &o.image.personalities;
    let mut notes = Vec::new();
    let mut parts = Vec::new();
    let mut functional = false;
    let mut maybe = false;
    let mut ours = false;
    let dh: Vec<Hit> = ps.iter().enumerate().filter_map(|(i, p)| matching::match_usb(i, p, u, None)).collect();
    let dw = winners(&dh, ps);
    for w in &dw {
        let p = &ps[w.index];
        parts.push(format!("device: {}", describe(w, ps)));
        functional |= p.class != "AppleUSBHostCompositeDevice";
        maybe |= w.certainty == Certainty::Maybe;
        ours |= p.anathema;
    }
    hit_notes(&dh, &dw, ps, &mut notes);
    // a device driver that is not a composite driver takes the whole device (a hub): no interface nubs
    let whole = dw.iter().any(|w| ps[w.index].category == "IODefaultMatchCategory" && !COMPOSITE.contains(&ps[w.index].class.as_str()));
    for i in u.interfaces.iter().filter(|_| !whole) {
        let ih: Vec<Hit> = ps.iter().enumerate().filter_map(|(x, p)| matching::match_usb(x, p, u, Some(i))).collect();
        let iw = winners(&ih, ps);
        let tag = format!("if{} {:02x}/{:02x}/{:02x}", i.number, i.class, i.subclass, i.protocol);
        if iw.is_empty() {
            parts.push(format!("{tag}: —"));
        }
        for w in &iw {
            parts.push(format!("{tag}: {}", describe(w, ps)));
            functional = true;
            maybe |= w.certainty == Certainty::Maybe;
            ours |= ps[w.index].anathema;
        }
        if let Some(d) = &i.linux_driver {
            notes.push(format!("{tag} uses {d} on Linux"));
        }
    }
    let status = if functional && !maybe {
        Status::Driver
    } else if functional {
        Status::Maybe
    } else {
        Status::Missing
    };
    if status == Status::Missing {
        if let Some(extra) = o.extra {
            let mut names: Vec<String> = Vec::new();
            let ep = &extra.personalities;
            let mut all: Vec<Hit> = ep.iter().enumerate().filter_map(|(x, p)| matching::match_usb(x, p, u, None)).collect();
            for i in &u.interfaces {
                all.extend(ep.iter().enumerate().filter_map(|(x, p)| matching::match_usb(x, p, u, Some(i))));
            }
            all.retain(|h| ep[h.index].class != "AppleUSBHostCompositeDevice");
            names.extend(candidates(&all, extra, o.image));
            if !names.is_empty() {
                notes.push(format!("not in this boot image, but would match: {}", names.join("; ")));
            }
        }
    }
    let name = u
        .product_name
        .clone()
        .map(|p| match &u.manufacturer {
            Some(m) if !p.starts_with(m.as_str()) => format!("{m} {p}"),
            _ => p,
        })
        .or_else(|| o.usb_ids.and_then(|n| n.name(u.vendor, u.product)))
        .unwrap_or_default();
    Row {
        device: u.id.clone(),
        ids: format!("{:04x}:{:04x}", u.vendor, u.product),
        class: format!("{:02x}/{:02x}/{:02x}", u.class, u.subclass, u.protocol),
        name,
        driver: parts.join("<br>"),
        ours,
        status,
        notes,
    }
}

/// ACPI ids worth a line even without a driver: what a PC user would miss
const ACPI_NOTABLE: &[(&str, &str)] = &[
    ("PNP0C09", "embedded controller"),
    ("PNP0C0A", "battery"),
    ("ACPI0003", "AC adapter"),
    ("PNP0C0D", "lid"),
    ("PNP0C0C", "power button"),
    ("PNP0C0E", "sleep button"),
    ("PNP0303", "PS/2 keyboard"),
    ("PNP030B", "PS/2 keyboard"),
    ("PNP0F03", "PS/2 mouse"),
    ("PNP0F13", "PS/2 mouse"),
    ("PNP0C50", "I2C HID device"),
    ("ACPI0C50", "I2C HID device"),
    ("PNP0A08", "PCI Express root"),
    ("PNP0A03", "PCI root"),
    ("PNP0103", "HPET"),
    ("PNP0B00", "RTC"),
    ("PNP0C14", "WMI"),
    ("INT33C2", "Intel I2C controller"),
    ("INT33C3", "Intel I2C controller"),
    ("INT3432", "Intel I2C controller"),
    ("INT3433", "Intel I2C controller"),
    ("AMDI0010", "AMD I2C controller"),
    ("AMDI0030", "AMD GPIO controller"),
    ("APP0001", "Apple SMC"),
];

/// Devices covered by a personality that matches no device (IOResources) and looks for the hardware itself
const INDIRECT: &[(&str, &[&str])] = &[("AnathemaPS2", &["PNP0303", "PNP030B", "PNP0F03", "PNP0F13"])];

pub fn analyze(inv: &Inventory, o: &Options) -> Analysis {
    let ps = &o.image.personalities;
    let mut a = Analysis::default();
    for d in &inv.pci {
        a.pci.push(pci_row(d, inv, o));
    }
    for u in &inv.usb {
        // Linux lists root hubs as devices; the loader does not
        if u.vendor == 0x1d6b && u.id.starts_with("usb") {
            continue;
        }
        a.usb.push(usb_row(u, o));
    }
    for p in ps.iter().filter(|p| matches!(p.provider.as_str(), "IOResources" | "IOPlatformExpertDevice")) {
        if p.anathema || p.class.starts_with("Anathema") {
            let what = strings_or(p, "IOResourceMatch").or_else(|| strings_or(p, "IONameMatch")).unwrap_or_default();
            a.always.push(format!("`{}` ({}, on {} {}) [ours]", p.class, kext_short(&p.kext), p.provider, what));
        }
    }
    for dev in &inv.acpi_devices {
        let hits: Vec<Hit> = ps.iter().enumerate().filter_map(|(i, p)| matching::match_acpi(i, p, dev)).collect();
        let win = winners(&hits, ps);
        let notable = ACPI_NOTABLE.iter().find(|(h, _)| *h == dev.hid || dev.cids.iter().any(|c| c == h));
        let indirect = INDIRECT.iter().find(|(class, ids)| {
            ids.iter().any(|i| *i == dev.hid || dev.cids.iter().any(|c| c == i))
                && ps.iter().any(|p| p.class == *class && p.provider == "IOResources")
        });
        if win.is_empty() && notable.is_none() {
            continue;
        }
        let mut notes = Vec::new();
        hit_notes(&hits, &win, ps, &mut notes);
        if let Some(extra) = o.extra.filter(|_| win.is_empty() && indirect.is_none()) {
            let eh: Vec<Hit> = extra.personalities.iter().enumerate().filter_map(|(i, p)| matching::match_acpi(i, p, dev)).collect();
            let names = candidates(&eh, extra, o.image);
            if !names.is_empty() {
                notes.push(format!("not in this boot image, but would match: {}", names.join("; ")));
            }
        }
        let (status, driver) = if !win.is_empty() {
            let st = if win[0].certainty == Certainty::Yes { Status::Driver } else { Status::Maybe };
            (st, win.iter().map(|h| describe(h, ps)).collect::<Vec<_>>().join("<br>"))
        } else if let Some((class, _)) = indirect {
            (Status::Driver, format!("`{class}` (started on IOResources, finds the controller itself) [ours]"))
        } else {
            let needed = !matches!(dev.hid.as_str(), "PNP0A08" | "PNP0A03" | "PNP0103" | "PNP0B00" | "PNP0C14" | "PNP0C0C" | "PNP0C0E");
            (if needed { Status::Missing } else { Status::NotNeeded }, "—".to_string())
        };
        a.acpi.push(Row {
            device: dev.path.clone().unwrap_or_else(|| dev.id.clone()),
            ids: std::iter::once(dev.hid.clone()).chain(dev.cids.iter().cloned()).collect::<Vec<_>>().join(" "),
            class: notable.map(|n| n.1.to_string()).unwrap_or_default(),
            name: String::new(),
            ours: win.iter().any(|h| ps[h.index].anathema) || indirect.is_some(),
            driver,
            status,
            notes,
        });
    }
    // the classes people ask about first
    for (row, d) in a.pci.iter().zip(&inv.pci) {
        let what = match d.class >> 16 {
            0x03 => "GPU",
            0x02 => "network",
            0x01 => "storage",
            0x0d => "wireless",
            _ if d.class >> 8 == 0x0403 => "audio",
            _ => continue,
        };
        let line = if d.class >> 16 == 0x03 {
            let ps = &o.image.personalities;
            let hits: Vec<Hit> = ps.iter().enumerate().filter_map(|(i, p)| matching::match_pci(i, p, d)).collect();
            let win = winners(&hits, ps);
            let pick = |cat: &str| {
                win.iter()
                    .find(|h| ps[h.index].category == cat)
                    .map(|h| format!("`{}`{}", ps[h.index].class, if ps[h.index].anathema { " [ours]" } else { "" }))
            };
            format!(
                "framebuffer: {}; accelerator: {}",
                pick("IOFramebuffer").unwrap_or_else(|| "none (UEFI boot framebuffer only)".into()),
                pick("IOAccelerator").unwrap_or_else(|| "none (software rendering)".into())
            )
        } else if row.status == Status::Missing {
            "no driver".to_string()
        } else {
            row.driver.replace("<br>", "; ")
        };
        a.notable.push(format!("{what}: {} {} ({}): {line}", row.device, row.ids, if row.name.is_empty() { "?" } else { &row.name }));
    }
    a
}

fn strings_or(p: &Personality, key: &str) -> Option<String> {
    let s = matching::strings(p.get(key));
    (!s.is_empty()).then(|| s.join(", "))
}

/// Notes that belong at the top: the ones saying the inventory is made up
fn is_banner(n: &str) -> bool {
    let l = n.to_ascii_lowercase();
    l.contains("guess") || l.contains("fixture")
}

fn md_escape(s: &str) -> String {
    s.replace('|', "\\|")
}

fn table(out: &mut String, rows: &[Row], first: &str) {
    let _ = writeln!(out, "| {first} | IDs | Class | Name | Driver | Ours | Status |");
    let _ = writeln!(out, "|---|---|---|---|---|---|---|");
    for r in rows {
        let _ = writeln!(
            out,
            "| {} | {} | {} | {} | {} | {} | {} |",
            md_escape(&r.device),
            r.ids,
            md_escape(&r.class),
            md_escape(&r.name),
            md_escape(&r.driver),
            if r.ours { "yes" } else { "" },
            r.status.label()
        );
    }
    let noted: Vec<&Row> = rows.iter().filter(|r| !r.notes.is_empty() && r.status != Status::NotNeeded).collect();
    if !noted.is_empty() {
        let _ = writeln!(out);
        for r in noted {
            let _ = writeln!(out, "- {} {}: {}", r.device, r.ids, r.notes.join("; "));
        }
    }
}

fn count(rows: &[Row], s: Status) -> usize {
    rows.iter().filter(|r| r.status == s).count()
}

pub fn render(inv: &Inventory, o: &Options, a: &Analysis) -> String {
    let mut out = String::new();
    let sys = |k: &str| inv.system(k).unwrap_or("?");
    let _ = writeln!(out, "# Driver coverage\n");
    for n in inv.notes.iter().filter(|n| is_banner(n)) {
        let _ = writeln!(out, "> {n}\n");
    }
    let join = |keys: &[&str]| keys.iter().filter_map(|k| inv.system(k)).collect::<Vec<_>>().join(" ");
    let _ = writeln!(
        out,
        "- Machine: {} (board {}), BIOS {}",
        join(&["sys_vendor", "product_name"]),
        join(&["board_vendor", "board_name", "board_version"]),
        join(&["bios_vendor", "bios_version", "bios_date"])
    );
    let _ = writeln!(out, "- CPU: {}", sys("cpu"));
    if let Some(t) = inv.acpi_tables.iter().find(|t| t.signature == "DSDT") {
        let _ = writeln!(out, "- DSDT: OEM `{}`, table id `{}`{}", t.oem_id, t.oem_table_id, t.oem_revision.as_deref().map(|r| format!(", revision {r}")).unwrap_or_default());
    }
    let _ = writeln!(out, "- Inventory from: {}", inv.source);
    let ours = o.image.kexts.iter().filter(|k| k.starts_with(super::catalog::ANATHEMA_PREFIX)).count();
    let _ = writeln!(out, "- Boot image: {} ({} kexts, {} of them ours, {} personalities)", o.image.label, o.image.kexts.len(), ours, o.image.personalities.len());
    if let Some(e) = o.extra {
        let _ = writeln!(out, "- Also searched for missing devices: {} ({} kexts)", e.label, e.kexts.len());
    }
    let _ = writeln!(
        out,
        "- PCI: {} functions: {} with a driver, {} maybe, {} missing, {} need none",
        a.pci.len(),
        count(&a.pci, Status::Driver),
        count(&a.pci, Status::Maybe),
        count(&a.pci, Status::Missing),
        count(&a.pci, Status::NotNeeded)
    );
    if !a.usb.is_empty() {
        let _ = writeln!(out, "- USB: {} devices: {} with a driver, {} maybe, {} missing", a.usb.len(), count(&a.usb, Status::Driver), count(&a.usb, Status::Maybe), count(&a.usb, Status::Missing));
    }
    let _ = writeln!(out, "\nMatching is passive: the personality's matching keys only. A driver's probe() can still turn the device down.");
    if !a.notable.is_empty() {
        let _ = writeln!(out, "\n## Notable devices\n");
        for n in &a.notable {
            let _ = writeln!(out, "- {n}");
        }
    }
    let _ = writeln!(out, "\n## PCI\n");
    table(&mut out, &a.pci, "BDF");
    if !a.usb.is_empty() {
        let _ = writeln!(out, "\n## USB\n");
        table(&mut out, &a.usb, "Port");
    } else {
        let _ = writeln!(out, "\n## USB\n\nNo USB devices in the input.");
    }
    if !a.acpi.is_empty() {
        let _ = writeln!(out, "\n## ACPI devices\n");
        table(&mut out, &a.acpi, "Path");
    } else if inv.acpi_devices.is_empty() {
        let _ = writeln!(out, "\n## ACPI devices\n\nNot in the input (only the Linux probe lists them).");
    }
    if !a.always.is_empty() {
        let _ = writeln!(out, "\n## Started without a device\n");
        for l in &a.always {
            let _ = writeln!(out, "- {l}");
        }
    }
    let rest: Vec<&str> = inv.notes.iter().map(String::as_str).filter(|n| !is_banner(n)).collect();
    if !rest.is_empty() {
        let _ = writeln!(out, "\n## Notes from the inventory\n");
        for n in rest {
            let _ = writeln!(out, "- {n}");
        }
    }
    out
}
