use anathema_xboot::ivrs::{control_names, disable_steps, parse, status_names, CTRL_IOMMU_EN};

fn ivhd(kind: u8, base: u64) -> Vec<u8> {
    let len = if kind == 0x10 { 28 } else { 44 };
    let mut b = vec![0u8; len];
    b[0] = kind;
    b[1] = 0x30;
    b[2..4].copy_from_slice(&(len as u16).to_le_bytes());
    b[4..6].copy_from_slice(&0x0002u16.to_le_bytes());
    b[8..16].copy_from_slice(&base.to_le_bytes());
    b
}

fn table(ivinfo: u32, blocks: &[Vec<u8>]) -> Vec<u8> {
    let mut t = vec![0u8; 48];
    t[..4].copy_from_slice(b"IVRS");
    t[36..40].copy_from_slice(&ivinfo.to_le_bytes());
    for b in blocks {
        t.extend_from_slice(b);
    }
    let n = t.len() as u32;
    t[4..8].copy_from_slice(&n.to_le_bytes());
    t
}

#[test]
fn one_entry_per_register_block() {
    // the same unit as 10h and 11h, an IVMD to skip, and a second unit
    let mut ivmd = vec![0u8; 32];
    ivmd[0] = 0x20;
    ivmd[2] = 32;
    let t = table(3, &[ivhd(0x10, 0xfd20_0000), ivhd(0x11, 0xfd20_0000), ivmd, ivhd(0x40, 0xfd30_0000)]);
    let v = parse(&t).unwrap();
    assert!(v.preboot_dma_remap());
    let bases: Vec<u64> = v.iommus.iter().map(|i| i.mmio_base).collect();
    assert_eq!(bases, [0xfd20_0000, 0xfd30_0000]);
    assert_eq!((v.iommus[0].kind, v.iommus[0].device_id, v.iommus[0].flags), (0x10, 2, 0x30));
}

#[test]
fn bad_tables_do_not_run_off_the_end() {
    assert!(parse(b"IVRS").is_none());
    assert!(parse(&[0u8; 64]).is_none());
    let mut zero_len = ivhd(0x10, 0xfd20_0000);
    zero_len[2] = 0;
    assert!(parse(&table(0, &[zero_len])).unwrap().iommus.is_empty());
    let mut too_long = ivhd(0x10, 0xfd20_0000);
    too_long[2] = 200;
    let v = parse(&table(0, &[too_long])).unwrap();
    assert!(v.iommus.is_empty() && !v.preboot_dma_remap());
}

#[test]
fn control_decode_and_disable() {
    // translation, event log + interrupt, command buffer, GA, and two bits that must survive (PassPW, Coherent)
    let keep = 1 << 8 | 1 << 10;
    let c = 1 | 1 << 2 | 1 << 3 | 1 << 12 | 1 << 17 | keep;
    assert_eq!(control_names(c), "IommuEn EventLogEn EventIntEn CmdBufEn GAEn");
    assert_eq!(control_names(0), "none");
    assert_eq!(status_names(1 << 3 | 1 << 4), "EventLogRun CmdBufRun");
    let [a, b, z] = disable_steps(c);
    assert!(a & (1 << 12) == 0 && a & CTRL_IOMMU_EN != 0);
    assert!(b & (1 << 2 | 1 << 3) == 0 && b & CTRL_IOMMU_EN != 0);
    assert_eq!(z, keep);
}
