use anathema_xboot::acpi::aml_names_s3;

#[test]
fn s3_is_found_in_any_aml_table_but_not_in_a_header() {
    let table = |sig: &[u8; 4], body: &[u8]| {
        let mut t = vec![0u8; 36];
        t[..4].copy_from_slice(sig);
        t[10..16].copy_from_slice(b"_S3_XX"); // oem id: header bytes never count
        t.extend_from_slice(body);
        t
    };
    // Name (_S0, …), Name (_S4, …), Name (_S5, …) as a Modern Standby DSDT has them, plus Name (_S3D, …)
    let dsdt = table(b"DSDT", b"\x08_S0_\x12\x04\x01\x00\x08_S4_\x12\x04\x01\x0a\x08_S5_\x12\x04\x01\x0a\x08_S3D\x0a\x03");
    let ssdt = table(b"SSDT", b"\x08\\_S3_\x12\x04\x01\x05"); // Name (\_S3, …) from an SSDT
    assert!(!aml_names_s3(&[&dsdt]));
    assert!(aml_names_s3(&[&dsdt, &ssdt]));
    assert!(!aml_names_s3(&[&dsdt[..20]]));
}

#[test]
fn inactive_s3_declaration_still_matches_the_loader_scan() {
    let mut dsdt = vec![0; 36];
    // If (Zero) { Name (_S3, Package () { Zero, Zero }) }
    dsdt.extend_from_slice(b"\xa0\x0c\x00\x08_S3_\x12\x04\x02\x00\x00");
    assert!(aml_names_s3(&[&dsdt]));
}

#[test]
fn firmware_memory_under_the_kernel_is_found_joined_and_laid_out() {
    use anathema_xboot::s3::*;
    // OVMF's, in no order: (type, start, pages). 7 is free memory, 10 ACPI NVS, 0 reserved, 6 runtime data
    let map = [(7, 0x10_0000, 0x700), (10, 0x81_4000, 0xec), (10, 0x80_0000, 8), (7, 0x80_8000, 3), (10, 0x80_b000, 1), (0, 0x90_0000, 2), (6, 0x7ee0_0000, 16)];
    let ranges = firmware_ranges(map.iter().copied(), 0x10_0000, 0x608_0000);
    assert_eq!(ranges, [(0x80_0000, 0x8000), (0x80_b000, 0x1000), (0x81_4000, 0xee000)]);
    // cut at the edges of the load area
    assert_eq!(firmware_ranges([(10, 0, 0x200)].into_iter(), 0x10_0000, 0x18_0000), [(0x10_0000, 0x8_0000)]);

    assert_eq!(block_pages(&ranges), HEAD_PAGES + 2 * (8 + 1 + 0xee));
    let l = layout(0x7000_0000, &ranges);
    assert_eq!(l[0], Region { pa: 0x80_0000, len: 0x8000, firmware: 0x7000_8000, kernel: 0x7001_0000 });
    assert_eq!(l[1].firmware, 0x7001_8000);
    assert_eq!(l[2].kernel + l[2].len, 0x7000_0000 + block_pages(&ranges) * 4096);

    // filling the node in must not move anything behind it
    let node = s3_node(0x7000_0000, &l);
    assert_eq!(node.len(), s3_node(0, &[]).len());
    let at = node.windows(8).position(|w| w == 0x81_4000u64.to_le_bytes()).unwrap();
    assert_eq!(node[at + 8..at + 16], 0xee000u64.to_le_bytes());
}

#[test]
fn the_s3_node_can_give_way_to_sleep_disabled() {
    use anathema_xboot::{dt::*, s3::s3_node};
    let mut dt = build_device_tree(&[0u8; 64], &[0u8; 16], &[], None, 100_000_000, &[]);
    let mut plain = dt.clone();
    let at = dt.len();
    add_child(&mut dt, s3_node(0, &[]));
    let room = dt.len();
    drop_last_child(&mut dt, at);
    assert_eq!(dt, plain);
    add_sleep_disabled(&mut dt);
    add_sleep_disabled(&mut plain);
    assert_eq!(dt, plain);
    assert!(dt.len() <= room);
}

#[test]
fn firmware_memory_that_cannot_be_kept_is_refused_not_tried() {
    use anathema_xboot::s3::*;
    let ovmf = vec![(0x80_0000, 0x8000), (0x81_4000, 0xee000)];
    assert_eq!(usable(Some(ovmf.clone()), |_| true), Ok(ovmf.clone()));
    assert_eq!(usable(Some(vec![]), |_| false), Ok(vec![]));
    // a failed memory map says nothing about what is there
    assert!(usable(None, |_| true).is_err());
    assert!(usable(Some(ovmf), |pa| pa != 0x81_4000 + 0xed000).is_err());
    assert!(usable(Some(vec![(0x10_0000, MAX_BYTES + 4096)]), |_| true).is_err());
    assert!(usable(Some((0..17).map(|i| (0x10_0000 + i * 0x2000, 0x1000)).collect()), |_| true).is_err());
}
