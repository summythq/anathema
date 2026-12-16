use anathema_xboot::dt::usb_map_node;
use anathema_xboot::usbmap::*;

// ---- aml assembly ----

fn pkg(content: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    if content.len() + 1 <= 0x3f {
        out.push((content.len() + 1) as u8);
    } else {
        let l = content.len() + 2;
        assert!(l <= 0xfff);
        out.push(0x40 | (l & 0xf) as u8);
        out.push((l >> 4) as u8);
    }
    out.extend_from_slice(content);
    out
}

fn nm(path: &str) -> Vec<u8> {
    let mut out = Vec::new();
    let mut rest = path;
    if let Some(r) = rest.strip_prefix('\\') {
        out.push(0x5c);
        rest = r;
    }
    while let Some(r) = rest.strip_prefix('^') {
        out.push(0x5e);
        rest = r;
    }
    let segs: Vec<&str> = if rest.is_empty() { vec![] } else { rest.split('.').collect() };
    match segs.len() {
        0 => out.push(0),
        1 => {}
        2 => out.push(0x2e),
        n => out.extend_from_slice(&[0x2f, n as u8]),
    }
    for s in segs {
        assert_eq!(s.len(), 4);
        out.extend_from_slice(s.as_bytes());
    }
    out
}

fn int(v: u32) -> Vec<u8> {
    match v {
        0 => vec![0],
        1 => vec![1],
        v if v < 0x100 => vec![0x0a, v as u8],
        v => [vec![0x0c], v.to_le_bytes().to_vec()].concat(),
    }
}

fn op(code: &[u8], name: &str, body: &[u8]) -> Vec<u8> {
    let mut c = nm(name);
    c.extend_from_slice(body);
    [code.to_vec(), pkg(&c)].concat()
}
fn scope(name: &str, body: &[u8]) -> Vec<u8> {
    op(&[0x10], name, body)
}
fn device(name: &str, body: &[u8]) -> Vec<u8> {
    op(&[0x5b, 0x82], name, body)
}
fn method(name: &str, body: &[u8]) -> Vec<u8> {
    let mut b = vec![0u8];
    b.extend_from_slice(body);
    op(&[0x14], name, &b)
}
fn name_obj(name: &str, data: &[u8]) -> Vec<u8> {
    [vec![0x08], nm(name), data.to_vec()].concat()
}
fn package(elems: &[Vec<u8>]) -> Vec<u8> {
    let mut c = vec![elems.len() as u8];
    for e in elems {
        c.extend_from_slice(e);
    }
    [vec![0x12], pkg(&c)].concat()
}
fn buffer(bytes: &[u8]) -> Vec<u8> {
    let mut c = int(bytes.len() as u32);
    c.extend_from_slice(bytes);
    [vec![0x11], pkg(&c)].concat()
}
fn sdt(sig: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let mut t = vec![0u8; 36];
    t[..4].copy_from_slice(sig);
    t.extend_from_slice(body);
    let len = t.len() as u32;
    t[4..8].copy_from_slice(&len.to_le_bytes());
    t
}
fn upc_pkg(a: u32, b: u32) -> Vec<u8> {
    package(&[int(a), int(b), int(0), int(0)])
}

const XHC_ADR: u32 = 0x0014_0000;

fn dsdt() -> Vec<u8> {
    let mut pld = vec![0u8; 16];
    pld[8] = 1;
    let mut hidden = vec![0u8; 16];
    hidden[8] = 0;
    let hs01 = device(
        "HS01",
        &[
            name_obj("_ADR", &int(1)),
            name_obj("_UPC", &upc_pkg(0xff, 3)),
            name_obj("_PLD", &package(&[buffer(&pld)])),
        ]
        .concat(),
    );
    let upcp = [name_obj("UPCP", &upc_pkg(0, 0xff)), vec![0xa4], nm("UPCP")].concat();
    let hs02 = device(
        "HS02",
        &[name_obj("_ADR", &int(2)), method("_UPC", &upcp), name_obj("_PLD", &buffer(&hidden))].concat(),
    );
    let ss01 = device(
        "SS01",
        &[name_obj("_ADR", &int(0x10)), method("_UPC", &[vec![0xa4], nm("GUPC"), int(1)].concat())].concat(),
    );
    let hs03 = device("HS03", &name_obj("_ADR", &int(3)));
    let rhub = device("RHUB", &[name_obj("_ADR", &int(0)), hs01, hs02, ss01, hs03].concat());
    let xhc = device("XHC_", &[name_obj("_ADR", &int(XHC_ADR)), rhub].concat());
    // a method body that looks like devices to a byte grep
    let fake = device("FAKE", &name_obj("_ADR", &int(XHC_ADR)));
    let junk = method("JUNK", &[fake, vec![0xa0, 0xff, 0xff, 0x5b, 0x82]].concat());
    let pci0 = device("PCI0", &[name_obj("_ADR", &int(0)), junk, xhc].concat());
    let region = [vec![0x5b, 0x80], nm("GNVS"), vec![0], int(0xdead_0000), int(0x100)].concat();
    sdt(b"DSDT", &[region, scope("\\_SB_", &pci0)].concat())
}

fn ssdt() -> Vec<u8> {
    let body = name_obj("_UPC", &upc_pkg(0, 3));
    sdt(b"SSDT", &scope("\\_SB_.PCI0.XHC_.RHUB.HS03", &body))
}

#[test]
fn finds_ports_from_dsdt_and_ssdt() {
    let (d, s) = (dsdt(), ssdt());
    let ports = acpi_ports(&[&d, &s], XHC_ADR);
    let got: Vec<_> = ports.iter().map(|p| (p.adr, p.name, p.connectable, p.conn_type, p.visible)).collect();
    assert_eq!(
        got,
        vec![
            (1, *b"HS01", Some(true), Some(3), Some(true)),
            (2, *b"HS02", Some(false), Some(0xff), Some(false)),
            (3, *b"HS03", Some(false), Some(3), None),
            (0x10, *b"SS01", Some(true), None, None),
        ]
    );
}

#[test]
fn dsdt_alone_leaves_hs03_without_upc() {
    let d = dsdt();
    let ports = acpi_ports(&[&d], XHC_ADR);
    assert_eq!(ports.len(), 4);
    assert_eq!(ports[2].connectable, None);
}

#[test]
fn other_controller_and_garbage_give_nothing() {
    let d = dsdt();
    assert!(acpi_ports(&[&d], 0x001d_0000).is_empty());
    assert!(acpi_ports(&[&[1, 2, 3][..], &[]], XHC_ADR).is_empty());
    assert!(acpi_ports(&[&vec![0xffu8; 200]], XHC_ADR).is_empty());
}

#[test]
fn truncated_tables_never_panic() {
    let d = dsdt();
    for n in 0..d.len() {
        let _ = acpi_ports(&[&d[..n]], XHC_ADR);
    }
    // header claims more than the slice holds
    let mut long = d.clone();
    let l = (d.len() as u32 + 1000).to_le_bytes();
    long[4..8].copy_from_slice(&l);
    assert_eq!(acpi_ports(&[&long], XHC_ADR).len(), 4);
    // flipped bytes
    for i in 36..d.len() {
        let mut c = d.clone();
        c[i] ^= 0xff;
        let _ = acpi_ports(&[&c], XHC_ADR);
    }
}

// ---- protocol caps ----

#[test]
fn walks_supported_protocol_caps() {
    // xecp = 0x10 dwords: legacy cap, usb2 at 0x50, usb3 at 0x70
    let mut mem = vec![0u32; 0x40];
    mem[0x10] = 1 | 4 << 8; // legacy support, next 4 dwords
    mem[0x14] = 2 | 5 << 8 | 0x02 << 24; // usb 2.0, next 5 dwords
    mem[0x14 + 2] = 1 | 15 << 8;
    mem[0x19] = 2 | 0x03 << 24; // usb 3.0, last
    mem[0x19 + 2] = 16 | 6 << 8;
    let mut read = |o: u32| mem[(o / 4) as usize];
    let p = xhci_protocols(0x10, &mut read);
    assert_eq!(p, vec![ProtoRange { major: 2, first: 1, count: 15 }, ProtoRange { major: 3, first: 16, count: 6 }]);
    let mut read = |_| 0u32;
    assert!(xhci_protocols(0, &mut read).is_empty());
    // a loop of caps ends after 64 steps
    let mut read = |_| 2u32 | 1 << 8 | 3 << 24;
    assert_eq!(xhci_protocols(1, &mut read).len(), 64);
}

// ---- selection ----

fn ap(adr: u32, connectable: Option<bool>, conn_type: Option<u8>, visible: Option<bool>) -> AcpiPort {
    AcpiPort { adr, name: *b"PRT0", connectable, conn_type, visible, group: None, partial: false }
}

fn run(protos: &[ProtoRange], acpi: &[AcpiPort], keep: Option<&[u8]>) -> (Option<Vec<MapPort>>, Vec<String>) {
    run_in_use(protos, acpi, keep, &[])
}

fn run_in_use(
    protos: &[ProtoRange],
    acpi: &[AcpiPort],
    keep: Option<&[u8]>,
    in_use: &[u8],
) -> (Option<Vec<MapPort>>, Vec<String>) {
    let mut log = Vec::new();
    let keep: Option<Vec<KeepPort>> = keep.map(|k| k.iter().map(|&port| KeepPort { port, connector: None }).collect());
    let r = select_ports(protos, acpi, keep.as_deref(), in_use, &mut |s| log.push(s.to_string()));
    (r, log)
}

fn nums(r: &Option<Vec<MapPort>>) -> Vec<u8> {
    r.as_ref().unwrap().iter().map(|p| p.port).collect()
}

const LYNX: [ProtoRange; 2] = [ProtoRange { major: 2, first: 1, count: 15 }, ProtoRange { major: 3, first: 16, count: 6 }];

#[test]
fn lynx_point_keeps_every_superspeed_port() {
    let acpi: Vec<AcpiPort> = (1..=21u32)
        .map(|p| {
            let c = if p == 15 { Some(false) } else { Some(true) };
            ap(p, c, Some(if p >= 16 { 3 } else if p == 9 { 9 } else { 0 }), None)
        })
        .collect();
    let (r, log) = run(&LYNX, &acpi, None);
    let mut want: Vec<u8> = (1..=9).collect();
    want.extend(16..=21);
    assert_eq!(nums(&r), want);
    let ports = r.unwrap();
    assert!(!ports[0].usb3 && ports[9].usb3);
    assert_eq!(ports[0].connector, Some(0));
    assert_eq!(ports[8].connector, None, "type-c style connector is not passed on");
    assert_eq!(ports[9].connector, Some(3));
    assert_eq!(ports[0].acpi_name, Some(*b"PRT0"));
    assert!(log.iter().any(|l| l.contains("port 15") && l.contains("not connectable")));
    assert_eq!(log.iter().filter(|l| l.contains("dropped")).count(), 6);
    assert!(log.iter().any(|l| l.contains("keeping 15 of 21")));
    assert!(log.last().unwrap().starts_with("map: 1 usb2 PRT0 type 0, "));
    assert!(log.last().unwrap().ends_with(", 21 usb3 PRT0 type 3"));
}

#[test]
fn ports_without_acpi_node_go_first() {
    // 20 ports, ACPI knows ports 1-10 and 16-20 only
    let protos = [ProtoRange { major: 2, first: 1, count: 15 }, ProtoRange { major: 3, first: 16, count: 5 }];
    let acpi: Vec<AcpiPort> = (1..=20u32).filter(|p| !(11..=15).contains(p)).map(|p| ap(p, None, None, None)).collect();
    let (r, _) = run(&protos, &acpi, None);
    let mut want: Vec<u8> = (1..=10).collect();
    want.extend(16..=20);
    assert_eq!(nums(&r), want);
}


#[test]
fn internal_usb2_goes_first() {
    // 17 ports: usb2 1-12, usb3 13-17. Port 5 is hidden, port 6 internal (0xff): both go, the USB 3 ports stay
    let protos = [ProtoRange { major: 2, first: 1, count: 12 }, ProtoRange { major: 3, first: 13, count: 5 }];
    let acpi: Vec<AcpiPort> = (1..=17u32)
        .map(|p| match p {
            5 => ap(p, Some(true), Some(0), Some(false)),
            6 => ap(p, Some(true), Some(0xff), Some(true)),
            _ => ap(p, Some(true), None, None),
        })
        .collect();
    let (r, log) = run(&protos, &acpi, None);
    let want: Vec<u8> = (1..=17u8).filter(|p| *p != 5 && *p != 6).collect();
    assert_eq!(nums(&r), want);
    assert!(log.iter().any(|l| l.contains("port 5 dropped") && l.contains("internal")));
}

#[test]
fn no_acpi_keeps_usb3_first() {
    // QEMU's own shape without ACPI info: usb3 ports 1-15, usb2 ports 16-30
    let protos = [ProtoRange { major: 3, first: 1, count: 15 }, ProtoRange { major: 2, first: 16, count: 15 }];
    let (r, log) = run(&protos, &[], None);
    assert_eq!(nums(&r), (1..=15).collect::<Vec<u8>>());
    assert_eq!(log.iter().filter(|l| l.contains("dropped")).count(), 15);
    assert!(r.unwrap().iter().all(|p| p.connector.is_none() && p.acpi_name.is_none()));
    // qemu-xhci p2=15,p3=6,usb2-first=on, Lynx Point's shape: the 6 USB 3 ports and USB 2 1-9
    let (r, _) = run(&LYNX, &[], None);
    assert_eq!(nums(&r), (1..=9).chain(16..=21).collect::<Vec<u8>>());
}

#[test]
fn usb2_goes_last_when_only_usb2_remains() {
    let protos = [ProtoRange { major: 2, first: 1, count: 18 }];
    let (r, _) = run(&protos, &[], None);
    assert_eq!(nums(&r), (1..=15).collect::<Vec<u8>>());
}

#[test]
fn keep_list_overrides_acpi() {
    let acpi = vec![ap(2, Some(false), None, None)];
    let (r, log) = run(&LYNX, &acpi, Some(&[2, 3, 16, 99]));
    assert_eq!(nums(&r), vec![2, 3, 16]);
    assert!(log.iter().any(|l| l.contains("port 1 dropped")));
    let (r, _) = run(&LYNX, &[], Some(&[99]));
    assert!(r.is_none());
}

#[test]
fn nothing_to_change_is_none() {
    let protos = [ProtoRange { major: 2, first: 1, count: 8 }, ProtoRange { major: 3, first: 9, count: 4 }];
    let acpi: Vec<AcpiPort> = (1..=12u32).map(|p| ap(p, Some(true), None, None)).collect();
    assert!(run(&protos, &acpi, None).0.is_none());
    assert!(run(&[], &acpi, None).0.is_none());
    // 15 ports exactly
    assert!(run(&[ProtoRange { major: 3, first: 1, count: 15 }], &[], None).0.is_none());
    // up to 15 ports nothing changes, not even for a port _UPC calls not connectable
    let acpi = vec![ap(1, Some(false), None, None)];
    assert!(run(&protos, &acpi, None).0.is_none());
    // an override is a change under the limit too
    assert_eq!(nums(&run(&protos, &acpi, Some(&[1, 2])).0), vec![1, 2]);
}

#[test]
fn keep_list_parsing() {
    let text = "# my board\n00:14.0 1-6,9,16-21  # xhci\n 00:1d.0 3\nbogus line\n01:00.0 x-y\n";
    let ports = |t: &str, b, d, f| parse_keep_list(t, b, d, f, 0x8086, 0x8c31).map(|k| k.iter().map(|p| p.port).collect::<Vec<u8>>());
    assert_eq!(ports(text, 0, 0x14, 0), Some(vec![1, 2, 3, 4, 5, 6, 9, 16, 17, 18, 19, 20, 21]));
    assert_eq!(ports(text, 0, 0x1d, 0), Some(vec![3]));
    assert_eq!(ports(text, 0, 0x14, 1), None);
    assert_eq!(ports(text, 1, 0, 0), None);
    assert_eq!(ports("0a:1F.7 5,5,2", 0xa, 0x1f, 7), Some(vec![2, 5]));
    assert_eq!(fmt_ports(&[1, 2, 3, 5, 7, 8]), "1-3,5,7-8");
    // by vendor and device id, with connector types
    let typed = "8086:8C31 1-2=usb2,9=internal,16-17=usb3,18=0x9,19=10,20=bogus,4\n";
    let k = parse_keep_list(typed, 0, 0x14, 0, 0x8086, 0x8c31).unwrap();
    let got: Vec<(u8, Option<u8>)> = k.iter().map(|p| (p.port, p.connector)).collect();
    assert_eq!(got, vec![(1, Some(0)), (2, Some(0)), (4, None), (9, Some(0xff)), (16, Some(3)), (17, Some(3)), (18, Some(9)), (19, Some(10))]);
    assert_eq!(parse_keep_list(typed, 0, 0x14, 0, 0x8086, 0xa12f), None);
    // a port listed twice takes the last type
    let k = parse_keep_list("00:14.0 1-3,2=internal", 0, 0x14, 0, 0, 0).unwrap();
    assert_eq!(k[1], KeepPort { port: 2, connector: Some(0xff) });
}

#[test]
fn keep_list_types_reach_the_map() {
    let keep = [KeepPort { port: 1, connector: Some(0xff) }, KeepPort { port: 16, connector: None }];
    let acpi = vec![ap(16, Some(true), Some(3), None)];
    let mut log = Vec::new();
    let r = select_ports(&LYNX, &acpi, Some(&keep), &[], &mut |s| log.push(s.to_string())).unwrap();
    assert_eq!(r.iter().map(|p| (p.port, p.connector)).collect::<Vec<_>>(), vec![(1, Some(0xff)), (16, Some(3))]);
}

// ---- device tree node ----

struct Dt {
    props: Vec<(String, Vec<u8>)>,
    kids: Vec<Dt>,
}

impl Dt {
    fn prop(&self, n: &str) -> Option<&[u8]> {
        self.props.iter().find(|p| p.0 == n).map(|p| p.1.as_slice())
    }
}

fn parse(b: &[u8], p: &mut usize) -> Dt {
    let rd = |o: usize| u32::from_le_bytes(b[o..o + 4].try_into().unwrap()) as usize;
    let (np, nc) = (rd(*p), rd(*p + 4));
    *p += 8;
    let mut props = Vec::new();
    for _ in 0..np {
        let name = String::from_utf8(b[*p..*p + 32].iter().copied().take_while(|c| *c != 0).collect()).unwrap();
        let len = rd(*p + 32);
        props.push((name, b[*p + 36..*p + 36 + len].to_vec()));
        *p += 36 + (len + 3) / 4 * 4;
    }
    let kids = (0..nc).map(|_| parse(b, p)).collect();
    Dt { props, kids }
}

#[test]
fn usb_map_node_layout() {
    let ports = vec![
        MapPort { port: 1, usb3: false, connector: Some(0), acpi_name: Some(*b"HS01") },
        MapPort { port: 16, usb3: true, connector: None, acpi_name: None },
    ];
    let b = usb_map_node(&[(0x0001_1400, ports)]);
    let mut p = 0;
    let root = parse(&b, &mut p);
    assert_eq!(p, b.len());
    assert_eq!(root.prop("name").unwrap(), b"anathema-usb\0");
    let x = &root.kids[0];
    assert_eq!(x.prop("name").unwrap(), b"xhci@1,14,0\0");
    assert_eq!(x.prop("pci-location").unwrap(), 0x0001_1400u32.to_le_bytes());
    let (a, c) = (&x.kids[0], &x.kids[1]);
    assert_eq!(a.prop("name").unwrap(), b"port@1\0");
    assert_eq!(a.prop("usb-port-number").unwrap(), 1u32.to_le_bytes());
    assert_eq!(a.prop("UsbConnector").unwrap(), 0u32.to_le_bytes());
    assert_eq!(a.prop("acpi-name").unwrap(), b"HS01\0");
    assert_eq!(c.prop("name").unwrap(), b"port@16\0");
    assert_eq!(c.prop("usb-port-number").unwrap(), 16u32.to_le_bytes());
    assert!(c.prop("UsbConnector").is_none() && c.prop("acpi-name").is_none());
}

#[test]
fn ports_above_15_get_a_free_location() {
    let port = |n| MapPort { port: n, usb3: n > 16, connector: None, acpi_name: None };
    let locations = |ports: Vec<u8>| -> Vec<Option<u32>> {
        let b = usb_map_node(&[(0x1400, ports.into_iter().map(port).collect())]);
        let x = &parse(&b, &mut 0).kids[0];
        x.kids.iter().map(|k| k.prop("usb-port-location").map(|v| u32::from_le_bytes(v.try_into().unwrap()))).collect()
    };
    assert_eq!(locations(vec![1, 2, 4, 15, 17, 24]), vec![None, None, None, None, Some(3), Some(5)]);
    // a keep list with more than 15 ports: the first ones get what there is
    let many = locations((1..=14).chain(17..=19).collect());
    assert_eq!(many[14..], [Some(15), None, None]);
}

/// The way Intel's reference code for 400 series chipsets describes the ports: values in Names, code between them, and a second branch for
/// USB-C connectors
#[test]
fn upc_through_names_and_past_module_level_code() {
    let port = |cn: &str, tc: &str| {
        let is_zero = [vec![0x93], nm(tc), int(0)].concat();
        let yes = [vec![0xa4], nm("GUPC"), nm(cn)].concat();
        let no = [vec![0xa1], pkg(&[vec![0xa4], nm("\\_SB_.UBTC.RUCC"), int(1), int(1)].concat())].concat();
        method("_UPC", &[vec![0xa0], pkg(&[is_zero, yes].concat()), no].concat())
    };
    let ports = [
        scope("\\_SB_.PCI0.XHC_.RHUB.HS01", &port("H1CN", "H1TC")),
        scope("\\_SB_.PCI0.XHC_.RHUB.HS03", &port("H3CN", "H3TC")),
    ]
    .concat();
    let names = [name_obj("H1CN", &int(1)), name_obj("H1TC", &int(0)), name_obj("H3CN", &int(0)), name_obj("H3TC", &int(0))].concat();
    // H1TC = DerefOf (UHSM [0]), and If (DerefOf (UHSM [0]) != 0) { .. }
    let element = [vec![0x83, 0x88], nm("UHSM"), int(0), vec![0]].concat();
    let store = [vec![0x70], element.clone(), nm("H1TC")].concat();
    let cond = [vec![0xa0], pkg(&[vec![0x92, 0x93], element, int(0)].concat())].concat();
    let s = sdt(b"SSDT", &[names, cond, store, ports].concat());
    // the DSDT's own ports without what it says about HS01
    let bare = |n: &str, a: u32| device(n, &name_obj("_ADR", &int(a)));
    let rhub = device("RHUB", &[name_obj("_ADR", &int(0)), bare("HS01", 1), bare("HS03", 3)].concat());
    let xhc = device("XHC_", &[name_obj("_ADR", &int(XHC_ADR)), rhub].concat());
    let d = sdt(b"DSDT", &scope("\\_SB_", &device("PCI0", &[name_obj("_ADR", &int(0)), xhc].concat())));
    let got: Vec<_> = acpi_ports(&[&d, &s], XHC_ADR).iter().map(|p| (p.adr, p.connectable)).collect();
    assert_eq!(got, vec![(1, Some(true)), (3, None)]);
}

#[test]
fn ports_in_use_stay() {
    // Comet Lake's PCH-H: 16 USB 2 ports, then 10 USB 3 ports. The stick is on USB 3 port 24, a hub on port 6, which
    // _UPC calls not connectable
    let protos = [ProtoRange { major: 2, first: 1, count: 16 }, ProtoRange { major: 3, first: 17, count: 10 }];
    let acpi: Vec<AcpiPort> = (1..=26u32).map(|p| ap(p, (p == 6 || p == 11).then_some(false), None, None)).collect();
    let (r, log) = run_in_use(&protos, &acpi, None, &[6, 24]);
    let ports = nums(&r);
    assert_eq!(ports.len(), 15);
    assert!(ports.contains(&6) && ports.contains(&24) && !ports.contains(&11));
    assert!(log.iter().any(|l| l.contains("port 11 dropped")));
    // without it the hub's port is not among them
    assert!(!nums(&run(&protos, &acpi, None).0).contains(&6));
    // more in use than there is room for: still 15
    let all: Vec<u8> = (1..=26).collect();
    assert_eq!(nums(&run_in_use(&protos, &acpi, None, &all).0).len(), 15);
}

#[test]
fn ports_declared_inside_an_if() {
    // If (PCHS == 1) { Scope (\\_SB.PCI0.XHC.RHUB) { Device (SS01) {..} } } Else { Device (NOPE) {..} }
    let rhub = device("RHUB", &name_obj("_ADR", &int(0)));
    let xhc = device("XHC_", &[name_obj("_ADR", &int(XHC_ADR)), rhub].concat());
    let tree = scope("\\_SB_", &device("PCI0", &[name_obj("_ADR", &int(0)), xhc].concat()));
    let ss01 = scope("\\_SB_.PCI0.XHC_.RHUB", &device("SS01", &name_obj("_ADR", &int(0x11))));
    let cond = [vec![0xa0], pkg(&[vec![0x93], nm("PCHS"), int(1), ss01].concat())].concat();
    let other = [vec![0xa1], pkg(&device("NOPE", &name_obj("_ADR", &int(9))))].concat();
    let t = sdt(b"DSDT", &[tree, cond, other].concat());
    let got: Vec<_> = acpi_ports(&[&t], XHC_ADR).iter().map(|p| (p.adr, p.name)).collect();
    assert_eq!(got, vec![(0x11, *b"SS01")]);
}

#[test]
fn usb3_ports_with_a_computed_address() {
    // Device (SS03) { Method (_ADR) { Return (SSPA () + 2) } }
    let ss03 = device("SS03", &method("_ADR", &[vec![0xa4, 0x72], nm("SSPA"), int(2), vec![0]].concat()));
    let rhub = device("RHUB", &[name_obj("_ADR", &int(0)), ss03].concat());
    let xhc = device("XHC_", &[name_obj("_ADR", &int(XHC_ADR)), rhub].concat());
    let t = sdt(b"DSDT", &scope("\\_SB_", &device("PCI0", &[name_obj("_ADR", &int(0)), xhc].concat())));
    let acpi = acpi_ports(&[&t], XHC_ADR);
    assert_eq!(acpi.iter().map(|p| (p.adr, p.name)).collect::<Vec<_>>(), vec![(0, *b"SS03")]);
    // it is the third USB 3 port of this controller, the only one with a node: the last to go
    let protos = [ProtoRange { major: 2, first: 1, count: 16 }, ProtoRange { major: 3, first: 17, count: 10 }];
    let (r, _) = run(&protos, &acpi, None);
    let r = r.unwrap();
    assert!(r.iter().any(|p| p.port == 19 && p.acpi_name == Some(*b"SS03")));
}

fn names_of_dead(ports: &[AcpiPort]) -> Vec<[u8; 4]> {
    ports.iter().filter(|p| p.connectable == Some(false)).map(|p| p.name).collect()
}

/// The controller with one port, HS01 at 1, and `more` in the port's scope; `around` comes before it in the table
fn one_port(around: &[u8], more: &[u8]) -> Vec<u8> {
    let hs01 = device("HS01", &[name_obj("_ADR", &int(1)), more.to_vec()].concat());
    let rhub = device("RHUB", &[name_obj("_ADR", &int(0)), hs01].concat());
    let xhc = device("XHC_", &[name_obj("_ADR", &int(XHC_ADR)), rhub].concat());
    let tree = scope("\\_SB_", &device("PCI0", &[name_obj("_ADR", &int(0)), xhc].concat()));
    sdt(b"DSDT", &[around.to_vec(), tree].concat())
}

#[test]
fn not_connectable_needs_a_plain_statement() {
    let connectable = |around: &[u8], more: &[u8]| acpi_ports(&[&one_port(around, more)], XHC_ADR)[0].connectable;
    let ret = |v: Vec<u8>| [vec![0xa4], v].concat();
    let gupc = |v: Vec<u8>| ret([nm("GUPC"), v].concat());
    let cond = |body: Vec<u8>| [vec![0xa0], pkg(&[nm("COND"), body].concat())].concat();
    // plain: the package, or GUPC with a zero or with a name that is only ever zero
    let zero = name_obj("H1CN", &int(0));
    assert_eq!(connectable(&[], &name_obj("_UPC", &upc_pkg(0, 0))), Some(false));
    assert_eq!(connectable(&[], &method("_UPC", &ret(upc_pkg(0, 0)))), Some(false));
    assert_eq!(connectable(&[], &method("_UPC", &gupc(int(0)))), Some(false));
    assert_eq!(connectable(&zero, &method("_UPC", &gupc(nm("H1CN")))), Some(false));
    // the method fills the package in, or returns another one sometimes
    let fills = [name_obj("UPCP", &upc_pkg(0, 0)), vec![0x70], nm("PCON"), vec![0x88], nm("UPCP"), int(0), vec![0], ret(nm("UPCP"))];
    assert_eq!(connectable(&[], &method("_UPC", &fills.concat())), None);
    assert_eq!(connectable(&[], &method("_UPC", &[cond(ret(nm("MORE"))), ret(upc_pkg(0, 0))].concat())), None);
    assert_eq!(connectable(&[], &method("_UPC", &[cond(ret(upc_pkg(0, 0))), ret(upc_pkg(0xff, 3))].concat())), Some(true));
    assert_eq!(connectable(&zero, &method("_UPC", &[cond(gupc(nm("H1CN"))), ret(nm("MORE"))].concat())), None);
    // the name gets its value later: H1CN = PCON
    let later = [zero.clone(), vec![0x70], nm("PCON"), nm("H1CN")].concat();
    assert_eq!(connectable(&later, &method("_UPC", &gupc(nm("H1CN")))), None);
    // each branch of an If has its own _UPC
    let other = |u: Vec<u8>| [vec![0xa1], pkg(&name_obj("_UPC", &u))].concat();
    assert_eq!(connectable(&[], &[cond(name_obj("_UPC", &upc_pkg(0xff, 0))), other(upc_pkg(0, 0))].concat()), None);
}

#[test]
fn ports_behind_a_region_with_a_computed_address() {
    // OperationRegion (MBAR, SystemMemory, BASE () + 0x5000, 0x1000)
    let sum = [vec![0x72], nm("BASE"), int(0x5000), vec![0]].concat();
    let region = [vec![0x5b, 0x80], nm("MBAR"), vec![0], sum, int(0x1000)].concat();
    let t = one_port(&region, &[]);
    let ports = acpi_ports(&[&t], XHC_ADR);
    assert!(ports.len() == 1 && !ports[0].partial);
}

#[test]
fn unreadable_parts_cost_no_port() {
    // 16 USB 2 and 10 USB 3 ports; what comes after the one known port cannot be read. That the others have no node
    // says nothing then, and port 1 is no better than they are
    let protos = [ProtoRange { major: 2, first: 1, count: 16 }, ProtoRange { major: 3, first: 17, count: 10 }];
    let whole = one_port(&[], &[]);
    let mut cut = whole.clone();
    cut.extend_from_slice(&[0xfe, 0x01, 0x02]);
    let len = (cut.len() as u32).to_le_bytes();
    cut[4..8].copy_from_slice(&len);
    let (known, unknown) = (acpi_ports(&[&whole], XHC_ADR), acpi_ports(&[&cut], XHC_ADR));
    assert!(!known[0].partial && unknown[0].partial);
    assert!(run(&protos, &known, None).1.iter().any(|l| l.contains("no ACPI node")));
    assert!(!run(&protos, &unknown, None).1.iter().any(|l| l.contains("no ACPI node")));
    // damaged tables: no port is called not connectable that is none in the whole ones
    let (d, s) = (dsdt(), ssdt());
    let dead = names_of_dead(&acpi_ports(&[&d, &s], XHC_ADR));
    for t in [&d, &s] {
        for n in 0..t.len() {
            let tables = if t == &d { [&d[..n], &s[..]] } else { [&d[..], &s[..n]] };
            assert!(names_of_dead(&acpi_ports(&tables, XHC_ADR)).iter().all(|p| dead.contains(p)));
        }
    }
}

#[test]
fn a_port_known_by_name_only_is_not_dropped_for_good() {
    let node = |adr, name: &[u8; 4], connectable| AcpiPort { name: *name, ..ap(adr, connectable, None, None) };
    // two ranges of USB 3 ports: SS05 is the first of the second one, 16 ports in all
    let protos = [
        ProtoRange { major: 2, first: 1, count: 8 },
        ProtoRange { major: 3, first: 13, count: 4 },
        ProtoRange { major: 3, first: 9, count: 4 },
    ];
    let acpi = [node(0, b"SS05", Some(false)), node(2, b"HS02", Some(false)), node(3, b"HS03", Some(false)), node(3, b"USR1", None)];
    let ports = nums(&run(&protos, &acpi, None).0);
    assert!(ports.contains(&13), "its number is a guess");
    assert!(!ports.contains(&2));
    assert!(ports.contains(&3), "two nodes, and one does not say so");
    // but over the limit it goes before the others
    let protos = [ProtoRange { major: 2, first: 1, count: 10 }, ProtoRange { major: 3, first: 11, count: 6 }];
    let acpi: Vec<AcpiPort> = (1..=10).map(|n| ap(n, None, None, None)).chain((1..=6).map(|n| {
        node(0, &[b'S', b'S', b'0', b'0' + n], (n == 2).then_some(false))
    })).collect();
    assert_eq!(nums(&run(&protos, &acpi, None).0), (1..=16).filter(|&p| p != 12).collect::<Vec<u8>>());
}

// ---- usb 3 first, and the two halves of a connector ----

fn named(adr: u32, name: &[u8; 4], conn_type: Option<u8>, visible: Option<bool>) -> AcpiPort {
    AcpiPort { name: *name, ..ap(adr, Some(true), conn_type, visible) }
}

fn port_name(prefix: &str, n: u32) -> [u8; 4] {
    format!("{}{:02}", prefix, n).as_bytes().try_into().unwrap()
}

/// A 16-byte _PLD buffer: UserVisible, group token, group position
fn pld_bytes(visible: bool, token: u8, position: u8) -> Vec<u8> {
    let bits: u128 = 2 | (visible as u128) << 64 | (token as u128) << 79 | (position as u128) << 87;
    bits.to_le_bytes().to_vec()
}

#[test]
fn pld_group_from_a_buffer_and_from_gpld() {
    let ports = |more: &[u8]| acpi_ports(&[&one_port(&[], more)], XHC_ADR);
    let p = &ports(&name_obj("_PLD", &package(&[buffer(&pld_bytes(true, 5, 0x87))])))[0];
    assert_eq!((p.visible, p.group), (Some(true), Some((5, 0x87))));
    // Method (_PLD) { Return (GPLD (Zero, 0x03)) }
    let p = &ports(&method("_PLD", &[vec![0xa4], nm("GPLD"), int(0), int(3)].concat()))[0];
    assert_eq!((p.visible, p.group), (Some(false), Some((0, 3))));
    let p = &ports(&method("_PLD", &[vec![0xa4], nm("GPLD"), nm("H1VS"), nm("H1CP")].concat()))[0];
    assert_eq!((p.visible, p.group), (None, None));
}

#[test]
fn usb2_halves_of_usb3_connectors_stay_before_other_usb2() {
    // usb2 1-12, usb3 13-18. _PLD groups pair 1-6 with 13-18; 7 is internal, 8 hidden, 9-12 are USB 2 connectors
    let protos = [ProtoRange { major: 2, first: 1, count: 12 }, ProtoRange { major: 3, first: 13, count: 6 }];
    let acpi: Vec<AcpiPort> = (1..=18u32)
        .map(|p| {
            let mut a = match p {
                7 => ap(p, Some(true), Some(0xff), Some(true)),
                8 => ap(p, Some(true), Some(0), Some(false)),
                _ => ap(p, Some(true), Some(if p > 12 { 3 } else { 0 }), Some(true)),
            };
            a.group = Some((1, if p <= 6 { p as u8 } else if p > 12 { p as u8 - 12 } else { 0x40 + p as u8 }));
            a
        })
        .collect();
    let (r, log) = run(&protos, &acpi, None);
    assert_eq!(nums(&r), [1, 2, 3, 4, 5, 6, 9, 10, 11, 13, 14, 15, 16, 17, 18]);
    let order: Vec<&String> = log.iter().filter(|l| l.contains("dropped")).collect();
    assert!(order[0].contains("port 8 dropped: internal") && order[1].contains("port 7 dropped: internal"));
    assert!(order[2].contains("port 12 dropped: USB2 only"));
    // the same with Intel's names and no _PLD: HSxx and SSxx with the same xx
    let acpi: Vec<AcpiPort> = (1..=12u32)
        .map(|p| named(p, &port_name("HS", p), None, None))
        .chain((1..=6u32).map(|n| named(12 + n, &port_name("SS", n), None, None)))
        .collect();
    let (r, _) = run(&protos, &acpi, None);
    assert_eq!(nums(&r), (1..=9).chain(13..=18).collect::<Vec<u8>>());
}

#[test]
fn the_other_half_of_a_port_in_use_stays() {
    // Lynx Point with the ports routed to xHCI late: the stick the firmware saw on HS06 comes back on SS06 (21), or
    // the reverse. HS06 is internal, the first to go, unless SS06 has something on it
    let acpi: Vec<AcpiPort> = (1..=15u32)
        .map(|p| named(p, &port_name("HS", p), Some(if p == 6 { 0xff } else { 0 }), None))
        .chain((1..=6u32).map(|n| named(15 + n, &port_name("SS", n), Some(3), None)))
        .collect();
    let (r, _) = run(&LYNX, &acpi, None);
    assert_eq!(nums(&r), (1..=5).chain(7..=10).chain(16..=21).collect::<Vec<u8>>());
    let (r, _) = run_in_use(&LYNX, &acpi, None, &[21]);
    assert_eq!(nums(&r), (1..=9).chain(16..=21).collect::<Vec<u8>>());
}

/// The XHC of the tables dumped from the owner's Dell (Intel's reference code for 100 series chipsets): HS01-HS10 with
/// constant _ADR, USR1/USR2 and SS01-SS06 with _ADR from a method, HS11-HS14 and SS07-SS10 only if PCHV () == SPTH, and
/// no _UPC or _PLD on any port
fn dell_spt_tables() -> Vec<u8> {
    let computed = |name: &str, base: &str, n: u32| {
        device(name, &method("_ADR", &[vec![0xa4, 0x72], nm(base), int(n), vec![0]].concat()))
    };
    let hs = |n: u32| device(&format!("HS{:02}", n), &name_obj("_ADR", &int(n)));
    let mut rhub = [name_obj("_ADR", &int(0))].concat();
    rhub.extend((1..=10).flat_map(hs));
    rhub.extend(computed("USR1", "USRA", 0));
    rhub.extend(computed("USR2", "USRA", 1));
    rhub.extend((1..=6).flat_map(|n| computed(&format!("SS{:02}", n), "SSPA", n - 1)));
    let usra = method("USRA", &[vec![0xa0], pkg(&[vec![0x93], nm("PCHV"), nm("SPTH"), vec![0xa4], int(15)].concat()), vec![0xa4], int(11)].concat());
    let xhc = device("XHC_", &[name_obj("_ADR", &int(XHC_ADR)), usra, device("RHUB", &rhub)].concat());
    let tree = scope("\\_SB_", &device("PCI0", &[name_obj("_ADR", &int(0)), xhc].concat()));
    let mut more: Vec<u8> = (11..=14).flat_map(hs).collect();
    more.extend((7..=10).flat_map(|n| computed(&format!("SS{:02}", n), "SSPA", n - 1)));
    let cond = [vec![0xa0], pkg(&[vec![0x93], nm("PCHV"), nm("SPTH"), scope("\\_SB_.PCI0.XHC_.RHUB", &more)].concat())].concat();
    sdt(b"DSDT", &[tree, cond].concat())
}

#[test]
fn dell_100_series_tables() {
    let acpi = acpi_ports(&[&dell_spt_tables()], XHC_ADR);
    assert_eq!(acpi.len(), 26, "HS01-HS14, USR1, USR2 and SS01-SS10");
    assert!(acpi.iter().filter(|a| a.adr == 0).all(|a| &a.name[..2] != b"HS"));
    assert!(acpi.iter().all(|a| a.connectable.is_none() && a.visible.is_none() && a.group.is_none()));
    // Sunrise Point-H: USB 2 1-14, USB-R 15-16, USB 3 17-26
    let spt = [ProtoRange { major: 2, first: 1, count: 16 }, ProtoRange { major: 3, first: 17, count: 10 }];
    let (r, log) = run(&spt, &acpi, None);
    assert_eq!(nums(&r), (1..=5).chain(17..=26).collect::<Vec<u8>>());
    assert!(log.iter().any(|l| l.contains("port 16 dropped: no ACPI node")));
    assert!(log.iter().any(|l| l.contains("port 14 dropped: USB2 only")));
    assert!(log.iter().any(|l| l.contains("port 6 dropped: USB2 half of a USB3 connector")));
    let r = r.unwrap();
    assert_eq!((r[5].port, r[5].acpi_name), (17, Some(*b"SS01")));
    // a keyboard on HS12 and the stick on SS03: both stay, and HS03 with the stick
    let (r, _) = run_in_use(&spt, &acpi, None, &[12, 19]);
    assert_eq!(nums(&r), (1..=4).chain([12]).chain(17..=26).collect::<Vec<u8>>());
    // the same tables on Lynx Point-H's 15 + 6: SS01-SS06 by name are 16-21
    let (r, _) = run(&LYNX, &acpi, None);
    assert_eq!(nums(&r), (1..=9).chain(16..=21).collect::<Vec<u8>>());
}

/// What the map picks with a real machine's tables (not in the repository):
/// `ANATHEMA_ACPI_DIR=<folder with DSDT.aml and SSDT*.aml> [ANATHEMA_XHCI_PROTOS=2:1+16,3:17+10] [ANATHEMA_IN_USE=3,19]
/// cargo test -p anathema-xboot --test usbmap -- --ignored --nocapture`
#[test]
#[ignore]
fn real_tables_from_a_folder() {
    let dir = std::env::var("ANATHEMA_ACPI_DIR").expect("ANATHEMA_ACPI_DIR");
    let mut files: Vec<_> = std::fs::read_dir(&dir).unwrap().filter_map(|e| e.ok().map(|e| e.path())).collect();
    files.retain(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("aml")));
    files.sort_by_key(|p| !p.file_name().unwrap().to_string_lossy().starts_with("DSDT"));
    let tables: Vec<Vec<u8>> = files.iter().map(|p| std::fs::read(p).unwrap()).collect();
    let refs: Vec<&[u8]> = tables.iter().map(|t| t.as_slice()).collect();
    let protos: Vec<ProtoRange> = std::env::var("ANATHEMA_XHCI_PROTOS")
        .unwrap_or_else(|_| "2:1+16,3:17+10".into())
        .split(',')
        .map(|r| {
            let (major, rest) = r.split_once(':').unwrap();
            let (first, count) = rest.split_once('+').unwrap();
            ProtoRange { major: major.parse().unwrap(), first: first.parse().unwrap(), count: count.parse().unwrap() }
        })
        .collect();
    let in_use: Vec<u8> =
        std::env::var("ANATHEMA_IN_USE").unwrap_or_default().split(',').filter_map(|n| n.parse().ok()).collect();
    let acpi = acpi_ports(&refs, XHC_ADR);
    println!("{} tables, {} port nodes under the device with _ADR {:#x}", tables.len(), acpi.len(), XHC_ADR);
    for a in &acpi {
        println!(
            "  {} port {:>2}: connectable {:?} type {:?} visible {:?} group {:?}",
            core::str::from_utf8(&a.name).unwrap(),
            a.adr,
            a.connectable,
            a.conn_type,
            a.visible,
            a.group
        );
    }
    let mut log = |s: &str| println!("{}", s);
    let r = select_ports(&protos, &acpi, None, &in_use, &mut log);
    println!("{}", if r.is_some() { "a map" } else { "no change" });
}
