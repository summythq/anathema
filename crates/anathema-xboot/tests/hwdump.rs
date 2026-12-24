use anathema_xboot::hwdump::*;
use anathema_xboot::usbmap::ProtoRange;

fn cfg0(vendor: u16, device: u16, class: u32, rev: u8, ss: (u16, u16)) -> Vec<u8> {
    let mut c = vec![0u8; 0x100];
    c[0..2].copy_from_slice(&vendor.to_le_bytes());
    c[2..4].copy_from_slice(&device.to_le_bytes());
    c[8] = rev;
    c[9..12].copy_from_slice(&class.to_le_bytes()[..3]);
    c[0x2c..0x2e].copy_from_slice(&ss.0.to_le_bytes());
    c[0x2e..0x30].copy_from_slice(&ss.1.to_le_bytes());
    c
}

#[test]
fn reads_a_function_from_config_space() {
    let c = cfg0(0x8086, 0xa12f, 0x0c0330, 0x31, (0x1028, 0x06b9));
    let p = PciFunction::from_config(0, 0x14, 0, &c).unwrap();
    assert_eq!((p.vendor, p.device, p.class, p.revision), (0x8086, 0xa12f, 0x0c0330, 0x31));
    assert_eq!((p.sub_vendor, p.sub_device), (0x1028, 0x06b9));
    assert_eq!(p.bdf(), "0000:00:14.0");
    // nothing there
    assert!(PciFunction::from_config(0, 1, 0, &[0xff; 0x100]).is_none());
}

#[test]
fn bridge_subsystem_comes_from_its_capability() {
    let mut c = cfg0(0x8086, 0xa110, 0x060400, 0xf1, (0, 0));
    c[0x0e] = 0x81; // type 1, multi-function
    c[6] = 0x10;
    c[0x34] = 0x40;
    c[0x40] = 0x10; // pci express, next 0x90
    c[0x41] = 0x90;
    c[0x90] = 0x0d; // subsystem id
    c[0x94..0x96].copy_from_slice(&0x1028u16.to_le_bytes());
    c[0x96..0x98].copy_from_slice(&0x06b9u16.to_le_bytes());
    assert_eq!(subsystem(&c), Some((0x1028, 0x06b9)));
    let p = PciFunction::from_config(0, 0x1c, 0, &c).unwrap();
    assert_eq!(p.header_type, 0x81);
    c[0x90] = 0x05;
    assert_eq!(subsystem(&c), None);
}

#[test]
fn usb_ports_from_a_device_path() {
    // PciRoot(0)/Pci(0x14,0)/USB(3,0)/USB(1,2)/End
    let mut dp = vec![2, 1, 12, 0, 0x41, 0xd0, 0x0a, 0x03, 0, 0, 0, 0];
    dp.extend([1, 1, 6, 0, 0, 0x14]);
    dp.extend([3, 5, 6, 0, 3, 0]);
    dp.extend([3, 5, 6, 0, 1, 2]);
    dp.extend([0x7f, 0xff, 4, 0]);
    assert_eq!(usb_ports_from_device_path(&dp), Some((vec![4, 2], 2)));
    assert_eq!(usb_ports_from_device_path(&[0x7f, 0xff, 4, 0]), None);
    // a truncated node ends the walk
    assert_eq!(usb_ports_from_device_path(&[3, 5, 6, 0, 3]), None);
}

#[test]
fn interfaces_of_one_device_merge() {
    let dev = UsbDevice { controller: (0, 0x14, 0), ports: vec![4], vendor: 0x046d, product: 0xc52b, ..Default::default() };
    let mut all = Vec::new();
    add_usb_interface(&mut all, dev.clone(), UsbInterface { number: 1, class: 3, subclass: 1, protocol: 2 });
    add_usb_interface(&mut all, dev.clone(), UsbInterface { number: 0, class: 3, subclass: 1, protocol: 1 });
    add_usb_interface(&mut all, dev.clone(), UsbInterface { number: 0, class: 3, subclass: 1, protocol: 1 });
    let other = UsbDevice { ports: vec![4, 1], ..dev };
    add_usb_interface(&mut all, other, UsbInterface { number: 0, class: 8, subclass: 6, protocol: 0x50 });
    assert_eq!(all.len(), 2);
    assert_eq!(all[0].interfaces.iter().map(|i| i.number).collect::<Vec<_>>(), [0, 1]);
    assert_eq!(all[1].location(), "00:14.0-4.1");
}

fn smbios_struct(kind: u8, formatted: &[u8], strings: &[&str]) -> Vec<u8> {
    let mut s = vec![kind, (formatted.len() + 4) as u8, 0, 0];
    s.extend_from_slice(formatted);
    for t in strings {
        s.extend_from_slice(t.as_bytes());
        s.push(0);
    }
    if strings.is_empty() {
        s.push(0);
    }
    s.push(0);
    s
}

#[test]
fn smbios_keeps_model_names_and_drops_serials() {
    let mut t = smbios_struct(0, &[1, 2, 0, 0, 3, 0], &["Dell Inc.", "2.10.0", "04/18/2019"]);
    // type 1: manufacturer, product, version, serial, uuid (16 bytes), wake-up, sku, family
    // (no version: index 0)
    let mut f1 = vec![1, 2, 0, 3];
    f1.extend([0xab; 16]);
    f1.extend([6, 4, 5]);
    t.extend(smbios_struct(1, &f1, &["Dell Inc.", "XPS 8900", "SERIAL123", "06B9", "XPS"]));
    t.extend(smbios_struct(2, &[1, 2, 3, 4, 5], &["Dell Inc.", "0XJ8C4", "A00", "/BOARDSERIAL/", "ASSET"]));
    t.extend(smbios_struct(127, &[], &[]));
    let s = smbios_system(&t);
    let get = |k: &str| s.iter().find(|(kk, _)| *kk == k).map(|(_, v)| v.as_str());
    assert_eq!(get("bios_vendor"), Some("Dell Inc."));
    assert_eq!(get("bios_version"), Some("2.10.0"));
    assert_eq!(get("bios_date"), Some("04/18/2019"));
    assert_eq!(get("product_name"), Some("XPS 8900"));
    assert_eq!(get("product_sku"), Some("06B9"));
    assert_eq!(get("product_family"), Some("XPS"));
    assert_eq!(get("board_name"), Some("0XJ8C4"));
    assert_eq!(get("board_version"), Some("A00"));
    let all: String = s.iter().map(|(k, v)| format!("{k}={v}\n")).collect();
    assert!(!all.contains("SERIAL") && !all.contains("ASSET"), "{all}");
}

fn table(sig: &[u8; 4], oem: &[u8; 6], id: &[u8; 8]) -> Vec<u8> {
    let mut t = vec![0u8; 40];
    t[..4].copy_from_slice(sig);
    t[4..8].copy_from_slice(&40u32.to_le_bytes());
    t[8] = 2;
    t[10..16].copy_from_slice(oem);
    t[16..24].copy_from_slice(id);
    t[24..28].copy_from_slice(&0x0107_2009u32.to_le_bytes());
    t[28..32].copy_from_slice(b"INTL");
    t
}

#[test]
fn acpi_tables_are_named_like_linux() {
    let a = table(b"FACP", b"DELL  ", b"CBX3    ");
    let b = table(b"SSDT", b"DELL  ", b"CpuPm\0\0\0");
    let c = table(b"SSDT", b"INTEL ", b"sensrhub");
    let d = table(b"DSDT", b"DELL  ", b"CBX3    ");
    let h = acpi_headers(&[&a, &b, &c, &d]);
    let names: Vec<&str> = h.iter().map(|x| x.name.as_str()).collect();
    assert_eq!(names, ["FACP", "SSDT1", "SSDT2", "DSDT"]);
    assert_eq!(h[3].oem_id, "DELL");
    assert_eq!(h[3].oem_table_id, "CBX3");
    assert_eq!(h[1].oem_table_id, "CpuPm");
    assert_eq!(h[3].oem_revision, 0x0107_2009);
}

#[test]
fn renders_the_probe_format() {
    let d = Dump {
        source: "xboot",
        cpu: Some("Intel(R) Core(TM) i7-6700 CPU @ 3.40GHz".into()),
        system: vec![("board_vendor", "Dell Inc.".into()), ("board_name", "0XJ8C4\n[pci x]".into())],
        pci: vec![PciFunction::from_config(0, 0x14, 0, &cfg0(0x8086, 0xa12f, 0x0c0330, 0x31, (0x1028, 0x06b9))).unwrap()],
        usb_controllers: vec![UsbController {
            pci: (0, 0x14, 0),
            kind: "xhci",
            ports: Some(26),
            protocols: vec![ProtoRange { major: 2, first: 1, count: 16 }, ProtoRange { major: 3, first: 17, count: 10 }],
        }],
        usb: vec![UsbDevice {
            controller: (0, 0x14, 0),
            ports: vec![4],
            vendor: 0x046d,
            product: 0xc52b,
            bcd_device: 0x1201,
            bcd_usb: 0x0200,
            product_name: Some("USB Receiver".into()),
            interfaces: vec![UsbInterface { number: 0, class: 3, subclass: 1, protocol: 1 }],
            ..Default::default()
        }],
        acpi: acpi_headers(&[&table(b"DSDT", b"DELL  ", b"CBX3    ")]),
        notes: vec!["usb: firmware may skip devices".into()],
    };
    let text = render(&d);
    assert!(text.starts_with(HEADER));
    for want in [
        "[system]\nsource=xboot\ncpu=Intel(R) Core(TM) i7-6700 CPU @ 3.40GHz\nboard_vendor=Dell Inc.\nboard_name=0XJ8C4 [pci x]\n",
        "[pci 0000:00:14.0]\nvendor=8086\ndevice=a12f\nsubsystem_vendor=1028\nsubsystem_device=06b9\nclass=0c0330\nrevision=31\n",
        "[usbhc 0000:00:14.0]\nkind=xhci\nports=26\nprotocols=usb2 1+16, usb3 17+10\n",
        "[usb 00:14.0-4]\ncontroller=0000:00:14.0\nport=4\nvendor=046d\nproduct=c52b\nbcd_device=1201\n",
        "product_name=USB Receiver\ninterfaces=0:03/01/01\n",
        "[acpi DSDT]\nsignature=DSDT\nlength=40\nrevision=2\noem_id=DELL\noem_table_id=CBX3\noem_revision=01072009\n",
        "# note: usb: firmware may skip devices\n",
    ] {
        assert!(text.contains(want), "missing {want:?} in\n{text}");
    }
    // a value never starts a line of its own, so it cannot fake a section
    assert!(!text.lines().any(|l| l.starts_with("[pci x]")));
}

#[test]
fn lenovo_part_codes_are_left_out() {
    // 8S, a ten character part number, an eleven character serial number
    assert_eq!(clean("8SSC20X12345L1HF00000AB"), "(part code)");
    assert_eq!(clean("8SSC20X12345L1HF00000AB Integrated RGB Camera"), "(part code) Integrated RGB Camera");
    for same in ["USB Receiver", "8S", "Model 8S2000", "Kamera\u{fc} 8Sx", ""] {
        assert_eq!(clean(same), same);
    }
}
