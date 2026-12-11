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
    let mut prop = Vec::new();
    let name: Vec<u8> = "AAPL,boot-display\0".encode_utf16().flat_map(|c| c.to_le_bytes()).collect();
    prop.extend_from_slice(&((name.len() + 4) as u32).to_le_bytes());
    prop.extend_from_slice(&name);
    prop.extend_from_slice(&8u32.to_le_bytes());
    prop.extend_from_slice(&1u32.to_le_bytes());
    let mut nodeb = Vec::new();
    nodeb.extend_from_slice(&((8 + dp.len() + prop.len()) as u32).to_le_bytes());
    nodeb.extend_from_slice(&1u32.to_le_bytes());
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
    let memory_map = node(&[("name", b"memory-map\0")], &[]);
    let uuid_z = boot_uuid.map(|u| format!("{u}\0"));
    let mut chosen_props: Vec<(&str, &[u8])> =
        alloc::vec![("name", b"chosen\0"), ("random-seed", random_seed)];
    if let Some(u) = &uuid_z {
        chosen_props.push(("boot-uuid", u.as_bytes()));
    }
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
    let devprops = boot_display_device_properties();
    let efi = node(&[("name", b"efi\0"), ("device-properties", &devprops)], &[platform, cfg_table]);
    let options = node(&[("name", b"options\0"), ("platform-uuid", sysid)], &[]);
    let mut children = alloc::vec![chosen, efi, options, product, defaults];
    children.extend_from_slice(extra);
    node(
        &[
            ("name", b"device-tree\0"),
            ("compatible", b"ACPI\0"),
            ("model", b"Anathema1,1\0"),
        ],
        &children,
    )
}

/// The `anathema-usb` node: per xHCI (PCI location `bus << 16 | dev << 8 | func`) the ports the kernel should create.
/// Empty when `controllers` is.
pub fn usb_map_node(controllers: &[(u32, Vec<MapPort>)]) -> Vec<u8> {
    let kids: Vec<Vec<u8>> = controllers
        .iter()
        .map(|(loc, ports)| {
            let name = format!("xhci@{:x},{:x},{:x}\0", loc >> 16, loc >> 8 & 0xff, loc & 0xff);
            let ports: Vec<Vec<u8>> = ports
                .iter()
                .map(|p| {
                    let pname = format!("port@{}\0", p.port);
                    let num = (p.port as u32).to_le_bytes();
                    let conn = p.connector.map(|c| (c as u32).to_le_bytes());
                    let acpi = p.acpi_name.map(|n| {
                        let mut v = n.to_vec();
                        v.push(0);
                        v
                    });
                    let mut props: Vec<(&str, &[u8])> = alloc::vec![("name", pname.as_bytes()), ("usb-port-number", &num)];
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
