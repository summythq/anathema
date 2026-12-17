use anathema_xboot::dt::{boot_uuid_arg, build_device_tree, format_guid, node};
use anathema_xboot::macho::{
    fake_kc, parse_kernel, parse_xkc_header, patch_prelink_text_segment, rd32, rd64, sandbox_tables_va,
    CPU_TYPE_X86_64, KBASE, LC_FILESET_ENTRY, LC_SEGMENT_64, LC_UNIXTHREAD, MH_MAGIC_64, XKC_MAGIC,
};

fn build_test_macho(
    cputype: u32,
    segs: &[(&[u8], u64, u64, u64, u64)],
    entry_va: Option<u64>,
    payload_len: usize,
) -> Vec<u8> {
    let ncmds = segs.len() + usize::from(entry_va.is_some());
    let seg_sz = 72usize;
    let thread_sz = 184usize;
    let sizeofcmds = segs.len() * seg_sz + usize::from(entry_va.is_some()) * thread_sz;
    let hdr_end = 32 + sizeofcmds;
    let mut out = vec![0u8; hdr_end.max(payload_len)];
    out[0..4].copy_from_slice(&MH_MAGIC_64.to_le_bytes());
    out[4..8].copy_from_slice(&cputype.to_le_bytes());
    out[16..20].copy_from_slice(&(ncmds as u32).to_le_bytes());
    out[20..24].copy_from_slice(&(sizeofcmds as u32).to_le_bytes());

    let mut off = 32usize;
    for &(name, vmaddr, vmsize, fileoff, filesize) in segs {
        out[off..off + 4].copy_from_slice(&LC_SEGMENT_64.to_le_bytes());
        out[off + 4..off + 8].copy_from_slice(&(seg_sz as u32).to_le_bytes());
        let n = name.len().min(16);
        out[off + 8..off + 8 + n].copy_from_slice(&name[..n]);
        out[off + 24..off + 32].copy_from_slice(&vmaddr.to_le_bytes());
        out[off + 32..off + 40].copy_from_slice(&vmsize.to_le_bytes());
        out[off + 40..off + 48].copy_from_slice(&fileoff.to_le_bytes());
        out[off + 48..off + 56].copy_from_slice(&filesize.to_le_bytes());
        off += seg_sz;
    }
    if let Some(rip) = entry_va {
        out[off..off + 4].copy_from_slice(&LC_UNIXTHREAD.to_le_bytes());
        out[off + 4..off + 8].copy_from_slice(&(thread_sz as u32).to_le_bytes());
        out[off + 16 + 16 * 8..off + 16 + 16 * 8 + 8].copy_from_slice(&rip.to_le_bytes());
    }
    out
}

#[test]
fn parses_valid_x86_64_kernel_macho() {
    let macho = build_test_macho(
        CPU_TYPE_X86_64,
        &[
            (b"__TEXT", KBASE + 0x20_0000, 0x4000, 0, 0x1000),
            (b"__DATA", KBASE + 0x21_0000, 0x8000, 0x1000, 0x200),
            (b"__EMPTY", 0, 0, 0, 0),
        ],
        Some(KBASE + 0x20_1234),
        0x2000,
    );
    let kern = parse_kernel(&macho).unwrap();
    assert_eq!(kern.segs.len(), 2);
    assert_eq!(kern.segs[0].pa, 0x20_0000);
    assert_eq!(kern.segs[0].vmsize, 0x4000);
    assert_eq!(kern.segs[1].pa, 0x21_0000);
    assert_eq!(kern.segs[1].fsize, 0x200);
    assert_eq!(kern.entry_pa, 0x20_1234);
    assert_eq!(kern.end_pa, 0x21_8000);
}

#[test]
fn rejects_corrupt_and_invalid_kernels_without_panicking() {
    assert_eq!(parse_kernel(&[]).unwrap_err(), "not a 64-bit mach-o");
    assert_eq!(parse_kernel(&[0; 32]).unwrap_err(), "not a 64-bit mach-o");

    let wrong_cpu = build_test_macho(0x0100_000c, &[], Some(KBASE + 0x1000), 512);
    assert_eq!(parse_kernel(&wrong_cpu).unwrap_err(), "not an x86_64 kernel");

    let no_entry = build_test_macho(
        CPU_TYPE_X86_64,
        &[(b"__TEXT", KBASE + 0x20_0000, 0x1000, 0, 0x100)],
        None,
        512,
    );
    assert_eq!(parse_kernel(&no_entry).unwrap_err(), "no entry point");

    let below_kbase = build_test_macho(
        CPU_TYPE_X86_64,
        &[(b"__TEXT", 0x10_0000, 0x1000, 0, 0x100)],
        Some(KBASE + 0x20_0000),
        512,
    );
    assert_eq!(
        parse_kernel(&below_kbase).unwrap_err(),
        "segment below the kernel base"
    );

    let oob_seg = build_test_macho(
        CPU_TYPE_X86_64,
        &[(b"__TEXT", KBASE + 0x20_0000, 0x1000, 0x1000, 0x800)],
        Some(KBASE + 0x20_0000),
        512,
    );
    assert_eq!(
        parse_kernel(&oob_seg).unwrap_err(),
        "segment data out of bounds"
    );

    // Corrupt ncmds / cmdsize must return Err instead of panicking.
    let mut bad_ncmds = build_test_macho(CPU_TYPE_X86_64, &[], Some(KBASE + 0x20_0000), 512);
    bad_ncmds[16..20].copy_from_slice(&0xffff_ffffu32.to_le_bytes());
    assert!(parse_kernel(&bad_ncmds).is_err());

    let mut zero_cmdsz = build_test_macho(
        CPU_TYPE_X86_64,
        &[(b"__TEXT", KBASE + 0x20_0000, 0x1000, 0, 0)],
        Some(KBASE + 0x20_0000),
        512,
    );
    zero_cmdsz[36..40].copy_from_slice(&0u32.to_le_bytes());
    assert_eq!(
        parse_kernel(&zero_cmdsz).unwrap_err(),
        "invalid load command size"
    );
}

#[test]
fn parses_xkc_header_and_rejects_bad_headers() {
    let mut blob = vec![0u8; 64 + 0x4000];
    let fields = [
        XKC_MAGIC,
        KBASE + 0x200_0000,
        0x1000,
        0x1000,
        0x456,
        KBASE + 0x200_0100,
        KBASE + 0x200_0200,
        0x4000,
    ];
    for (i, val) in fields.iter().enumerate() {
        blob[i * 8..i * 8 + 8].copy_from_slice(&val.to_le_bytes());
    }
    let hdr = parse_xkc_header(&blob).unwrap();
    assert_eq!(hdr.base_va, KBASE + 0x200_0000);
    assert_eq!(hdr.kext_bytes, 0x1000);
    assert_eq!(hdr.plist_off, 0x1000);
    assert_eq!(hdr.plist_len, 0x456);
    assert_eq!(hdr.cc_start_va, KBASE + 0x200_0100);
    assert_eq!(hdr.cc_kmod_va, KBASE + 0x200_0200);
    assert_eq!(hdr.blob_len, 0x4000);

    assert!(parse_xkc_header(&blob[..63]).is_none());
    let mut bad_len = blob.clone();
    bad_len[56..64].copy_from_slice(&0x5000u64.to_le_bytes());
    assert!(parse_xkc_header(&bad_len).is_none());

    let mut bad_base = blob.clone();
    bad_base[8..16].copy_from_slice(&0x1000u64.to_le_bytes());
    assert!(parse_xkc_header(&bad_base).is_none());

    let mut bad_magic = blob;
    bad_magic[0..8].copy_from_slice(&0xdead_beefu64.to_le_bytes());
    assert!(parse_xkc_header(&bad_magic).is_none());
}

#[test]
fn builds_fake_kc_and_patches_prelink_text() {
    let kc = fake_kc(KBASE + 0x200_4000, 0x1234);
    assert_eq!(rd32(&kc, 0), MH_MAGIC_64);
    assert_eq!(rd32(&kc, 4), CPU_TYPE_X86_64);
    assert_eq!(rd32(&kc, 12), 0xc); // MH_FILESET
    assert_eq!(rd32(&kc, 16), 4);
    let sizeofcmds = rd32(&kc, 20) as usize;
    assert_eq!(sizeofcmds, 72 + 152 + 72 + 56);
    assert_eq!(kc.len(), 32 + sizeofcmds);

    // __PRELINK_INFO segment starts after __TEXT (32 + 72)
    let pi_off = 32 + 72;
    assert_eq!(&kc[pi_off + 8..pi_off + 22], b"__PRELINK_INFO");
    assert_eq!(rd64(&kc, pi_off + 24), KBASE + 0x200_4000);
    assert_eq!(rd64(&kc, pi_off + 32), 0x2000); // page-aligned 0x1234
    // __info section starts at pi_off + 72
    let sec_off = pi_off + 72;
    assert_eq!(&kc[sec_off..sec_off + 6], b"__info");
    assert_eq!(rd64(&kc, sec_off + 32), KBASE + 0x200_4000);
    assert_eq!(rd64(&kc, sec_off + 40), 0x1234);

    // LC_FILESET_ENTRY is the last command
    let fs_off = pi_off + 152 + 72;
    assert_eq!(rd32(&kc, fs_off), LC_FILESET_ENTRY);
    assert_eq!(&kc[fs_off + 32..fs_off + 48], b"com.apple.kernel");

    // Empty plist falls back to end of __TEXT
    let kc_empty = fake_kc(0, 0);
    assert_eq!(rd64(&kc_empty, pi_off + 24), KBASE + 0x20_0000 + 0x105_2000);
    assert_eq!(rd64(&kc_empty, pi_off + 32), 0);

    // Patching __PRELINK_TEXT updates vmaddr/vmsize in place
    let mut kernel_hdr = build_test_macho(
        CPU_TYPE_X86_64,
        &[
            (b"__TEXT", KBASE + 0x20_0000, 0x1000, 0, 0),
            (b"__PRELINK_TEXT", 0, 0, 0, 0),
        ],
        Some(KBASE + 0x20_0000),
        512,
    );
    assert!(patch_prelink_text_segment(
        &mut kernel_hdr,
        KBASE + 0x200_0000,
        0x12_0000
    ));
    let pt_off = 32 + 72;
    assert_eq!(rd64(&kernel_hdr, pt_off + 24), KBASE + 0x200_0000);
    assert_eq!(rd64(&kernel_hdr, pt_off + 32), 0x12_0000);
    assert!(!patch_prelink_text_segment(&mut kc.clone(), KBASE, 0x1000));
}

struct ParsedDtNode {
    props: Vec<(String, Vec<u8>)>,
    children: Vec<ParsedDtNode>,
}

fn parse_dt_node(buf: &[u8], off: &mut usize) -> ParsedDtNode {
    let n_props = u32::from_le_bytes(buf[*off..*off + 4].try_into().unwrap()) as usize;
    let n_children = u32::from_le_bytes(buf[*off + 4..*off + 8].try_into().unwrap()) as usize;
    *off += 8;
    let mut props = Vec::with_capacity(n_props);
    for _ in 0..n_props {
        let raw_name = &buf[*off..*off + 32];
        let end = raw_name.iter().position(|&b| b == 0).unwrap_or(32);
        let name = String::from_utf8(raw_name[..end].to_vec()).unwrap();
        let len = u32::from_le_bytes(buf[*off + 32..*off + 36].try_into().unwrap()) as usize;
        *off += 36;
        let val = buf[*off..*off + len].to_vec();
        *off += (len + 3) & !3;
        props.push((name, val));
    }
    let mut children = Vec::with_capacity(n_children);
    for _ in 0..n_children {
        children.push(parse_dt_node(buf, off));
    }
    ParsedDtNode { props, children }
}

#[test]
fn sleep_disabled_is_in_the_defaults_node_the_kernel_finds() {
    let extra = [node(&[("name", b"after\0")], &[])];
    let mut dt = build_device_tree(&[0u8; 64], &[0u8; 16], &[], None, 100_000_000, &extra);
    let before = parse_dt_node(&dt, &mut 0).children.len();
    anathema_xboot::dt::add_sleep_disabled(&mut dt);
    let mut off = 0;
    let root = parse_dt_node(&dt, &mut off);
    assert_eq!(off, dt.len());
    assert_eq!(root.children.len(), before);
    // SecureDTLookupEntry takes the first child of the name; PE_get_default copies only a value that fits
    // sizeof(gSleepDisabledFlag) = 4 bytes
    let d = root.children.iter().find(|c| c.props[0] == ("name".into(), b"defaults\0".to_vec())).unwrap();
    assert_eq!(d.props[1], ("sleep-disabled".into(), 1u32.to_le_bytes().to_vec()));
    assert_eq!(root.children.last().unwrap().props[0].1, b"after\0");
}

#[test]
fn serializes_device_tree_nodes_and_guids() {
    // Property padding and long-name safety
    let n = node(&[("a", b"1"), ("x".repeat(40).as_str(), b"12345")], &[]);
    assert_eq!(n.len() % 4, 0);
    let mut off = 0;
    let parsed = parse_dt_node(&n, &mut off);
    assert_eq!(off, n.len());
    assert_eq!(parsed.props.len(), 2);
    assert_eq!(parsed.props[0], ("a".into(), b"1".to_vec()));
    assert_eq!(parsed.props[1].0, "x".repeat(32));
    assert_eq!(parsed.props[1].1, b"12345");

    // ACPI 2.0 GUID formatting (mixed-endian first three fields)
    let acpi20: [u8; 16] = [
        0x71, 0xe8, 0x68, 0x88, 0xf1, 0xe4, 0xd3, 0x11, 0xbc, 0x22, 0x00, 0x80, 0xc7, 0x3c, 0x88,
        0x81,
    ];
    assert_eq!(
        format_guid(&acpi20).as_slice(),
        b"8868E871-E4F1-11D3-BC22-0080C73C8881\0"
    );

    let seed = [0x5au8; 64];
    let sysid = [0x11u8; 16];
    let dt = build_device_tree(&seed, &sysid, &[(acpi20, 0x7fff_1000)], None, 100_000_000, &[]);
    let mut dt_off = 0;
    let root = parse_dt_node(&dt, &mut dt_off);
    assert_eq!(dt_off, dt.len());
    assert_eq!(root.props[0], ("name".into(), b"device-tree\0".to_vec()));
    assert_eq!(root.children.len(), 5);
    // chosen -> memory-map
    assert_eq!(root.children[0].props[0], ("name".into(), b"chosen\0".to_vec()));
    assert_eq!(root.children[0].props[1], ("random-seed".into(), seed.to_vec()));
    assert_eq!(
        root.children[0].children[0].props[0],
        ("name".into(), b"memory-map\0".to_vec())
    );
    // efi -> platform & configuration-table/<GUID>
    let efi = &root.children[1];
    assert_eq!(efi.props[0], ("name".into(), b"efi\0".to_vec()));
    assert_eq!(
        efi.children[0].props[1],
        ("FSBFrequency".into(), 100_000_000u64.to_le_bytes().to_vec())
    );
    let cfg = &efi.children[1];
    assert_eq!(cfg.children.len(), 1);
    assert_eq!(
        cfg.children[0].props[0],
        ("name".into(), b"8868E871-E4F1-11D3-BC22-0080C73C8881\0".to_vec())
    );
    assert_eq!(
        cfg.children[0].props[2],
        ("table".into(), 0x7fff_1000u64.to_le_bytes().to_vec())
    );
    // options -> platform-uuid
    assert_eq!(
        root.children[2].props[1],
        ("platform-uuid".into(), sysid.to_vec())
    );
}

#[test]
fn chosen_carries_the_boot_uuid_from_the_boot_args() {
    let uuid = "EC448544-7214-4858-BDD5-5065010092B7";
    let args = "-v rd=uuid boot-uuid=EC448544-7214-4858-BDD5-5065010092B7 serial=3";
    assert_eq!(boot_uuid_arg(args), Some(uuid));
    assert_eq!(boot_uuid_arg("-v rd=disk1s1"), None);
    assert_eq!(boot_uuid_arg("boot-uuid=not-a-uuid"), None);

    let dt = build_device_tree(&[0u8; 64], &[0u8; 16], &[], boot_uuid_arg(args), 100_000_000, &[]);
    let mut off = 0;
    let root = parse_dt_node(&dt, &mut off);
    let chosen = &root.children[0];
    assert!(chosen
        .props
        .contains(&("boot-uuid".into(), b"EC448544-7214-4858-BDD5-5065010092B7\0".to_vec())));
}

// 27.3's Image4 kext (which its apfs links against) panics at boot without these nodes
#[test]
fn device_tree_has_the_nodes_image4_looks_up() {
    let dt = build_device_tree(&[0u8; 64], &[0u8; 16], &[], None, 100_000_000, &[]);
    let mut off = 0;
    let root = parse_dt_node(&dt, &mut off);
    let named = |n: &ParsedDtNode, name: &str| {
        let z = [name.as_bytes(), b"\0"].concat();
        n.children.iter().position(|c| c.props.contains(&("name".into(), z.clone())))
    };
    assert!(named(&root, "product").is_some());
    assert!(named(&root, "defaults").is_some());
    let chosen = &root.children[named(&root, "chosen").unwrap()];
    assert!(named(chosen, "manifest-properties").is_some());
}

#[test]
fn sandbox_tables_sit_behind_the_plist_for_any_reserve() {
    // header: magic, base va, kext bytes, plist off, plist len, cc start, cc kmod, blob len (kcbuild.py layout:
    // plist, zero fill up to the reserve, two spare pages)
    let base = KBASE + 0x200_0000;
    // (reserve, longest plist that leaves the last 8 KB free): the old 0.5 MiB reserve and a 1 MiB one
    for (reserve, plist_len) in [(0x80000u64, 0x7e000u64), (0x100000, 0xbb800)] {
        let plist_off = 0x1000u64;
        let mut blob = vec![0u8; 64];
        for (i, v) in [XKC_MAGIC, base, 0x1000, plist_off, plist_len, 0, 0, plist_off + reserve + 0x2000].iter().enumerate() {
            blob[i * 8..i * 8 + 8].copy_from_slice(&v.to_le_bytes());
        }
        let va = sandbox_tables_va(&blob);
        assert_eq!(va, base + plist_off + reserve - 0x2000);
        assert!(va >= base + plist_off + plist_len);
    }
}

#[test]
fn display_pci_path_takes_the_pci_device_behind_the_gop() {
    use anathema_xboot::dt::{boot_display_device_properties, boot_display_device_properties_for, display_pci_path};
    let root = [0x02u8, 0x01, 12, 0, 0xd0, 0x41, 0x03, 0x0a, 0, 0, 0, 0];
    let igpu = [0x01u8, 0x01, 6, 0, 0x00, 0x02];
    let adr = [0x02u8, 0x03, 8, 0, 0x00, 0x01, 0x01, 0x80];
    let end = [0x7fu8, 0xff, 4, 0];
    // Intel iGPU: the GOP sits on PciRoot(0x0)/Pci(0x2,0x0)/AcpiAdr(0x80010100)
    let gop: Vec<u8> = [&root[..], &igpu, &adr, &end].concat();
    assert_eq!(display_pci_path(&gop).unwrap(), [&root[..], &igpu, &end].concat());
    // a display behind a bridge keeps every PCI node
    let bridge = [0x01u8, 0x01, 6, 0, 0x00, 0x01];
    let dgpu = [0x01u8, 0x01, 6, 0, 0x00, 0x00];
    let gop2: Vec<u8> = [&root[..], &bridge, &dgpu, &end].concat();
    assert_eq!(display_pci_path(&gop2).unwrap(), gop2);
    // no PCI root, no PCI node, or a broken length: no path
    assert!(display_pci_path(&[&adr[..], &end].concat()).is_none());
    assert!(display_pci_path(&[&root[..], &end].concat()).is_none());
    assert!(display_pci_path(&[0x02u8, 0x01, 40, 0]).is_none());
    // the QEMU default is the same blob as the generic builder with PciRoot(0x0)/Pci(0x1,0x0)
    assert_eq!(boot_display_device_properties(), boot_display_device_properties_for(&[&root[..], &bridge, &end].concat()));
}

#[test]
fn display_device_properties_add_the_platform_id_after_boot_display() {
    use anathema_xboot::dt::{boot_display_device_properties_for, display_device_properties};
    let dp = [0x02u8, 0x01, 12, 0, 0xd0, 0x41, 0x03, 0x0a, 0, 0, 0, 0, 0x01, 0x01, 6, 0, 0x00, 0x02, 0x7f, 0xff, 4, 0];
    let id = 0x3e9b_0007u32.to_le_bytes();
    let b = display_device_properties(&dp, &[("AAPL,ig-platform-id", &id)]);
    let rd = |o: usize| u32::from_le_bytes(b[o..o + 4].try_into().unwrap());
    assert_eq!(rd(0) as usize, b.len());
    assert_eq!((rd(4), rd(8)), (1, 1));
    assert_eq!(rd(12) as usize, b.len() - 12);
    assert_eq!(rd(16), 2, "two properties on the node");
    assert_eq!(&b[20..20 + dp.len()], &dp);
    // the second property: UTF-16 name with its NUL, then a 4-byte value holding 0x3e9b0007
    let name: Vec<u8> = "AAPL,ig-platform-id\0".encode_utf16().flat_map(|c| c.to_le_bytes()).collect();
    let at = b.windows(name.len()).position(|w| w == &name[..]).unwrap();
    assert_eq!(u32::from_le_bytes(b[at - 4..at].try_into().unwrap()) as usize, name.len() + 4);
    assert_eq!(u32::from_le_bytes(b[at + name.len()..at + name.len() + 4].try_into().unwrap()), 8);
    assert_eq!(&b[at + name.len() + 4..at + name.len() + 8], &id);
    assert_eq!(at + name.len() + 8, b.len());
    // without extras it is the old blob
    assert_eq!(display_device_properties(&dp, &[]), boot_display_device_properties_for(&dp));
}
