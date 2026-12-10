use anathema_xboot::xhci::{cfg_addr, intx_wanted, mcfg_segment0, msi_vectors};

fn cfg(caps: &[(usize, u8, u16)]) -> Vec<u8> {
    let mut c = vec![0u8; 0x100];
    c[6] = 0x10;
    c[0x34] = caps.first().map_or(0, |x| x.0 as u8);
    for (i, &(at, id, ctl)) in caps.iter().enumerate() {
        c[at] = id;
        c[at + 1] = caps.get(i + 1).map_or(0, |x| x.0 as u8);
        c[at + 2..at + 4].copy_from_slice(&ctl.to_le_bytes());
    }
    c
}

#[test]
fn counts_msi_and_msix_vectors() {
    // krackan: msi with one vector, msi-x with one entry
    assert_eq!(msi_vectors(&cfg(&[(0x50, 0x01, 0), (0xa0, 0x05, 0x0080), (0xc0, 0x11, 0x0000)])), 1);
    // msi-x with eight entries
    assert_eq!(msi_vectors(&cfg(&[(0x50, 0x05, 0x0080), (0x70, 0x11, 0x0007)])), 8);
    // msi able to ask for 8 vectors (multiple message capable 3)
    assert_eq!(msi_vectors(&cfg(&[(0x50, 0x05, 0x0086)])), 8);
    // no capability list
    let mut none = cfg(&[]);
    none[6] = 0;
    assert_eq!(msi_vectors(&none), 0);
}

#[test]
fn reads_mcfg_segment0() {
    let mut mcfg = vec![0u8; 44 + 16];
    mcfg[44..52].copy_from_slice(&0xe000_0000u64.to_le_bytes());
    mcfg[54] = 0;
    mcfg[55] = 0x7f;
    assert_eq!(mcfg_segment0(&mcfg), Some((0xe000_0000, 0, 0x7f)));
    assert_eq!(cfg_addr(0xe000_0000, 0, 0x68, 0, 3), 0xe000_0000 + (0x68 << 20) + (3 << 12));
}

#[test]
fn patches_only_when_no_xhci_has_more_vectors() {
    // lenovo 83jn (krackan): four xhcis with one vector each
    assert!(intx_wanted(&[1, 1, 1, 1]));
    // a520 with a gtx 1650: the gpu's usb-c xhci has one, the chipset and cpu ones eight
    assert!(!intx_wanted(&[1, 8, 8, 8]));
    // one without msi does not get in the way, none with one vector has nothing to fix
    assert!(intx_wanted(&[0, 1]));
    assert!(!intx_wanted(&[16]));
    assert!(!intx_wanted(&[]));
}

#[test]
fn usb_handoff_helpers() {
    use anathema_xboot::xhci::{ehci_legacy_cap, is_intel_pch_xhci, legctl_cleared, xhci_legacy_cap};
    assert!(is_intel_pch_xhci(0x8086, 0x8c31) && is_intel_pch_xhci(0x8086, 0x1e31));
    assert!(!is_intel_pch_xhci(0x1022, 0x8c31) && !is_intel_pch_xhci(0x8086, 0xa0ed));
    assert_eq!(legctl_cleared(0xe000_e011, 1 | 1 << 4 | 7 << 13), 0xe000_0000);
    // xecp 4 dwords = 0x10: cap id 2 next 2 dwords, then id 1
    let mem = |o: u32| match o {
        0x10 => 0x0000_0202,
        0x18 => 0x0000_0001,
        _ => 0,
    };
    assert_eq!(xhci_legacy_cap(4, &mut |o| mem(o)), Some(0x18));
    assert_eq!(xhci_legacy_cap(0, &mut |o| mem(o)), None);
    let cfg = |o: u32| match o {
        0x68 => 0x0000_a001,
        _ => 0,
    };
    assert_eq!(ehci_legacy_cap(0x68, &mut |o| cfg(o)), Some(0x68));
    assert_eq!(ehci_legacy_cap(0, &mut |o| cfg(o)), None);
}
