use alloc::format;
use alloc::vec::Vec;

use crate::usbmap::MapPort;

/// Serializes one Apple DeviceTree node (properties + child nodes).
pub fn node(props: &[(&str, &[u8])], children: &[Vec<u8>]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&(props.len() as u32).to_le_bytes());
    out.extend_from_slice(&(children.len() as u32).to_le_bytes());
    for (name, value) in props {
        let mut n = [0u8; 32];
        let nb = name.as_bytes();
        let copy = nb.len().min(32);
        n[..copy].copy_from_slice(&nb[..copy]);
        out.extend_from_slice(&n);
        out.extend_from_slice(&(value.len() as u32).to_le_bytes());
        out.extend_from_slice(value);
        while out.len() % 4 != 0 {
            out.push(0);
        }
    }
    for c in children {
        out.extend_from_slice(c);
    }
    out
}

/// Formats a 16-byte UEFI GUID into its canonical null-terminated ASCII string.
pub fn format_guid(g: &[u8; 16]) -> Vec<u8> {
    let d1 = u32::from_le_bytes([g[0], g[1], g[2], g[3]]);
    let d2 = u16::from_le_bytes([g[4], g[5]]);
    let d3 = u16::from_le_bytes([g[6], g[7]]);
    let mut name = format!(
        "{:08X}-{:04X}-{:04X}-{:02X}{:02X}-{:02X}{:02X}{:02X}{:02X}{:02X}{:02X}",
        d1, d2, d3, g[8], g[9], g[10], g[11], g[12], g[13], g[14], g[15]
    )
    .into_bytes();
    name.push(0);
    name
}

/// EFI device-properties blob (the format Apple firmware and OpenCore pass in /efi/device-properties) that marks
/// the PCI display at PciRoot(0x0)/Pci(0x1,0x0), QEMU's -vga std slot, as the boot display. Without
/// AAPL,boot-display IONDRVFramebuffer does not treat the device as the console and no framebuffer comes up.
pub fn boot_display_device_properties() -> Vec<u8> {
    let mut dp = Vec::new();
    dp.extend_from_slice(&[0x02, 0x01, 12, 0]);
    dp.extend_from_slice(&0x0a03_41d0u32.to_le_bytes());
    dp.extend_from_slice(&0u32.to_le_bytes());
    dp.extend_from_slice(&[0x01, 0x01, 6, 0, 0x00, 0x01]);
    dp.extend_from_slice(&[0x7f, 0xff, 4, 0]);
    boot_display_device_properties_for(&dp)
}

/// The PCI part of a display's UEFI device path, ready for `boot_display_device_properties_for`: the ACPI
/// PCI root node, every PCI node after it, then an end node. The GOP of real firmware usually sits on a child
/// of the PCI display (PciRoot(0x0)/Pci(0x2,0x0)/AcpiAdr(...) for an Intel iGPU); Apple's device-properties
/// want the PCI device itself. None when the path has no PCI root and PCI node, or is malformed.
pub fn display_pci_path(raw: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let mut off = 0usize;
    let mut have_root = false;
    let mut pci_nodes = 0;
    while off + 4 <= raw.len() {
        let (t, st) = (raw[off], raw[off + 1]);
        let len = u16::from_le_bytes([raw[off + 2], raw[off + 3]]) as usize;
        if len < 4 || off + len > raw.len() {
            return None;
        }
        let n = &raw[off..off + len];
        match (t, st) {
            // ACPI device path, _HID PNP0A03 (PCI) or PNP0A08 (PCIe) root
            (0x02, 0x01) if !have_root && len == 12 => {
                let hid = u32::from_le_bytes([n[4], n[5], n[6], n[7]]);
                if hid != 0x0a03_41d0 && hid != 0x0a08_41d0 {
                    return None;
                }
                out.extend_from_slice(n);
                have_root = true;
            }
            (0x01, 0x01) if have_root && len == 6 => {
                out.extend_from_slice(n);
                pci_nodes += 1;
            }
            _ => break,
        }
        off += len;
    }
    if !have_root || pci_nodes == 0 {
        return None;
    }
    out.extend_from_slice(&[0x7f, 0xff, 4, 0]);
    Some(out)
}

/// The device-properties blob that marks the display at device path `dp` (ending in an end node) as the boot
/// display (AAPL,boot-display = 1).
pub fn boot_display_device_properties_for(dp: &[u8]) -> Vec<u8> {
    display_device_properties(dp, &[])
}

/// The device-properties blob for the display at device path `dp`: AAPL,boot-display = 1 and then `extra`
/// (name, value) pairs, for example AAPL,ig-platform-id for an Intel iGPU's framebuffer driver.
pub fn display_device_properties(dp: &[u8], extra: &[(&str, &[u8])]) -> Vec<u8> {
    let mut prop = Vec::new();
    let one = 1u32.to_le_bytes();
    let all = core::iter::once(("AAPL,boot-display", &one[..])).chain(extra.iter().copied());
    let mut count = 0u32;
    for (key, value) in all {
        let name: Vec<u8> = key.encode_utf16().chain(core::iter::once(0)).flat_map(|c| c.to_le_bytes()).collect();
        prop.extend_from_slice(&((name.len() + 4) as u32).to_le_bytes());
        prop.extend_from_slice(&name);
        prop.extend_from_slice(&((value.len() + 4) as u32).to_le_bytes());
        prop.extend_from_slice(value);
        count += 1;
    }
    let mut nodeb = Vec::new();
    nodeb.extend_from_slice(&((8 + dp.len() + prop.len()) as u32).to_le_bytes());
    nodeb.extend_from_slice(&count.to_le_bytes());
    nodeb.extend_from_slice(&dp);
    nodeb.extend_from_slice(&prop);
    let mut out = Vec::new();
    out.extend_from_slice(&((12 + nodeb.len()) as u32).to_le_bytes());
    out.extend_from_slice(&1u32.to_le_bytes());
    out.extend_from_slice(&1u32.to_le_bytes());
    out.extend_from_slice(&nodeb);
    out
}

/// Returns the `boot-uuid=` boot argument if it holds a well formed UUID.
pub fn boot_uuid_arg(args: &str) -> Option<&str> {
    args.split_whitespace()
        .find_map(|a| a.strip_prefix("boot-uuid="))
        .filter(|u| {
            u.len() == 36
                && u.bytes().enumerate().all(|(i, c)| match i {
                    8 | 13 | 18 | 23 => c == b'-',
                    _ => c.is_ascii_hexdigit(),
                })
        })
}

/// Builds the minimal x86-64 macOS DeviceTree from seed, system ID, and EFI configuration tables.
/// `boot_uuid` becomes `/chosen/boot-uuid`, which the kernel serves as `kern.bootuuid`.
pub fn build_device_tree(
    random_seed: &[u8; 64],
    sysid: &[u8; 16],
    cfg_tables: &[([u8; 16], u64)],
    boot_uuid: Option<&str>,
    fsb_hz: u64,
    extra: &[Vec<u8>],
) -> Vec<u8> {
    build_device_tree_with_display_props(random_seed, sysid, cfg_tables, boot_uuid, fsb_hz, None, &[], extra)
}

/// `build_device_tree` with the boot display's PCI device path (`display_pci_path`); None keeps QEMU's
/// -vga std slot, PciRoot(0x0)/Pci(0x1,0x0).
pub fn build_device_tree_with_display(
    random_seed: &[u8; 64],
    sysid: &[u8; 16],
    cfg_tables: &[([u8; 16], u64)],
    boot_uuid: Option<&str>,
    fsb_hz: u64,
    display_dp: Option<&[u8]>,
) -> Vec<u8> {
    build_device_tree_with_display_props(random_seed, sysid, cfg_tables, boot_uuid, fsb_hz, display_dp, &[], &[])
}

/// `build_device_tree_with_display` with extra device-properties for the boot display (ignored when no display
/// path is known: QEMU's default slot keeps only AAPL,boot-display).
pub fn build_device_tree_with_display_props(
    random_seed: &[u8; 64],
    sysid: &[u8; 16],
    cfg_tables: &[([u8; 16], u64)],
    boot_uuid: Option<&str>,
    fsb_hz: u64,
    display_dp: Option<&[u8]>,
    display_extra: &[(&str, &[u8])],
    extra: &[Vec<u8>],
) -> Vec<u8> {
    let off = crate::identity::State::Off;
    build_device_tree_with_identity(random_seed, sysid, cfg_tables, boot_uuid, fsb_hz, display_dp, display_extra, extra, &off)
}

/// `build_device_tree_with_display_props` with the optional Mac identity (identity.rs). When it is on, its UUID takes
/// the place of `sysid`; off or damaged changes no value.
#[allow(clippy::too_many_arguments)]
pub fn build_device_tree_with_identity(
    random_seed: &[u8; 64],
    sysid: &[u8; 16],
    cfg_tables: &[([u8; 16], u64)],
    boot_uuid: Option<&str>,
    fsb_hz: u64,
    display_dp: Option<&[u8]>,
    display_extra: &[(&str, &[u8])],
    extra: &[Vec<u8>],
    identity: &crate::identity::State,
) -> Vec<u8> {
    let sysid = &identity.identity().map_or(*sysid, |i| i.uuid());
    let id_root = identity.identity().map(|i| i.root_props()).unwrap_or_default();
    let id_chosen = identity.chosen_props();
    let memory_map = node(&[("name", b"memory-map\0")], &[]);
    let uuid_z = boot_uuid.map(|u| format!("{u}\0"));
    let mut chosen_props: Vec<(&str, &[u8])> =
        alloc::vec![("name", b"chosen\0"), ("random-seed", random_seed)];
    if let Some(u) = &uuid_z {
        chosen_props.push(("boot-uuid", u.as_bytes()));
    }
    chosen_props.extend(id_chosen.iter().map(|(k, v)| (*k, &v[..])));
    // /product, /defaults and /chosen/manifest-properties: Image4 (which 27's apfs links) panics without them
    let manifest = node(&[("name", b"manifest-properties\0")], &[]);
    let chosen = node(&chosen_props, &[memory_map, manifest]);
    let product = node(&[("name", b"product\0")], &[]);
    let defaults = node(&[("name", b"defaults\0")], &[]);
    let fsb = fsb_hz.to_le_bytes();
    let platform = node(
        &[
            ("name", b"platform\0"),
            ("FSBFrequency", &fsb),
            ("system-id", sysid),
        ],
        &[],
    );
    let mut cfg_nodes: Vec<Vec<u8>> = Vec::with_capacity(cfg_tables.len());
    for (g, addr) in cfg_tables {
        let name = format_guid(g);
        let tb = addr.to_le_bytes();
        cfg_nodes.push(node(&[("name", &name), ("guid", g), ("table", &tb)], &[]));
    }
    let cfg_table = node(&[("name", b"configuration-table\0")], &cfg_nodes);
    let devprops = match display_dp {
        Some(dp) => display_device_properties(dp, display_extra),
        None => boot_display_device_properties(),
    };
    let efi = node(&[("name", b"efi\0"), ("device-properties", &devprops)], &[platform, cfg_table]);
    let options = node(&[("name", b"options\0"), ("platform-uuid", sysid)], &[]);
    let mut children = alloc::vec![chosen, efi, options, product, defaults];
    children.extend_from_slice(extra);
    let mut root: Vec<(&str, &[u8])> = alloc::vec![("name", b"device-tree\0"), ("compatible", b"ACPI\0")];
    if id_root.is_empty() {
        root.push(("model", b"Anathema1,1\0"));
    }
    root.extend(id_root.iter().map(|(k, v)| (*k, &v[..])));
    node(&root, &children)
}

/// The `anathema-usb` node: per xHCI (PCI location `bus << 16 | dev << 8 | func`) the ports the kernel should create.
/// Empty when `controllers` is.
pub fn usb_map_node(controllers: &[(u32, Vec<MapPort>)]) -> Vec<u8> {
    let kids: Vec<Vec<u8>> = controllers
        .iter()
        .map(|(loc, ports)| {
            let name = format!("xhci@{:x},{:x},{:x}\0", loc >> 16, loc >> 8 & 0xff, loc & 0xff);
            // a port's place in the location ID of what is plugged in: four bits, and macOS takes the port number unless
            // usb-port-location names another. Without it AppleUSBXHCIPCI cannot start a port above 15.
            let mut spare = (1..=15u32).filter(|n| ports.iter().all(|p| p.port as u32 != *n));
            let ports: Vec<Vec<u8>> = ports
                .iter()
                .map(|p| {
                    let place = if p.port > 15 { spare.next().map(|n| n.to_le_bytes()) } else { None };
                    let pname = format!("port@{}\0", p.port);
                    let num = (p.port as u32).to_le_bytes();
                    let conn = p.connector.map(|c| (c as u32).to_le_bytes());
                    let acpi = p.acpi_name.map(|n| {
                        let mut v = n.to_vec();
                        v.push(0);
                        v
                    });
                    let mut props: Vec<(&str, &[u8])> = alloc::vec![("name", pname.as_bytes()), ("usb-port-number", &num)];
                    if let Some(l) = place.as_ref() {
                        props.push(("usb-port-location", l));
                    }
                    if let Some(c) = conn.as_ref() {
                        props.push(("UsbConnector", c));
                    }
                    if let Some(a) = acpi.as_ref() {
                        props.push(("acpi-name", a));
                    }
                    node(&props, &[])
                })
                .collect();
            node(&[("name", name.as_bytes()), ("pci-location", &loc.to_le_bytes())], &ports)
        })
        .collect();
    node(&[("name", b"anathema-usb\0")], &kids)
}

/// Sets `/defaults/sleep-disabled = 1` (u32) in a tree from `build_device_tree`, 40 bytes more. IOPMrootDomain reads it
/// with PE_get_default at boot complete and then refuses idle and demand sleep (kPMConfigPreventSystemSleep). The
/// kernel's `test_sleep_in_vm` boot argument undoes it. The property goes into the `defaults` node that is there: the
/// kernel looks only at the first one, so in a second node (as this did it at first) it had no effect.
pub fn add_sleep_disabled(dt: &mut Vec<u8>) {
    let mut at = end_of_props(dt, 0);
    for _ in 0..word(dt, 4) {
        let props = end_of_props(dt, at);
        if dt[at + 8..props].windows(9).any(|w| w == b"defaults\0") {
            let count = word(dt, at) as u32 + 1;
            let property = node(&[("sleep-disabled", &1u32.to_le_bytes())], &[]).split_off(8);
            dt[at..at + 4].copy_from_slice(&count.to_le_bytes());
            dt.splice(props..props, property);
            return;
        }
        at = end_of_node(dt, at);
    }
}

fn word(dt: &[u8], at: usize) -> usize {
    u32::from_le_bytes(dt[at..at + 4].try_into().unwrap()) as usize
}

// behind the properties of the node at `at`: each is a 32-byte name, a length and the value padded to 4 bytes
fn end_of_props(dt: &[u8], at: usize) -> usize {
    (0..word(dt, at)).fold(at + 8, |p, _| p + 36 + word(dt, p + 32).next_multiple_of(4))
}

fn end_of_node(dt: &[u8], at: usize) -> usize {
    (0..word(dt, at + 4)).fold(end_of_props(dt, at), |p, _| end_of_node(dt, p))
}

/// Takes the last child of the root off again; `at` is where it begins.
pub fn drop_last_child(dt: &mut Vec<u8>, at: usize) {
    let children = word(dt, 4) as u32 - 1;
    dt[4..8].copy_from_slice(&children.to_le_bytes());
    dt.truncate(at);
}

/// Appends a child to the root of a tree from `build_device_tree`.
pub fn add_child(dt: &mut Vec<u8>, child: Vec<u8>) {
    let children = u32::from_le_bytes(dt[4..8].try_into().unwrap()) + 1;
    dt[4..8].copy_from_slice(&children.to_le_bytes());
    dt.extend(child);
}
