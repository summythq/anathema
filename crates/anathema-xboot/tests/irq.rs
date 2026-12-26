use anathema_xboot::irq::*;

fn madt(entries: &[&[u8]]) -> Vec<u8> {
    let mut t = vec![0u8; 44];
    t[..4].copy_from_slice(b"APIC");
    for e in entries {
        t.extend_from_slice(e);
    }
    let len = t.len() as u32;
    t[4..8].copy_from_slice(&len.to_le_bytes());
    t
}

#[test]
fn madt_walk_finds_every_io_apic() {
    let lapic = [0u8, 8, 0, 0, 1, 0, 0, 0];
    let first = [1u8, 12, 1, 0, 0, 0, 0xc0, 0xfe, 0, 0, 0, 0];
    let second = [1u8, 12, 2, 0, 0, 0x10, 0xc0, 0xfe, 24, 0, 0, 0];
    let t = madt(&[&lapic, &first, &[2, 10, 0, 0, 2, 0, 0, 0, 0, 0], &second]);
    assert_eq!(
        madt_ioapics(&t),
        [IoApic { id: 1, address: 0xfec0_0000, gsi_base: 0 }, IoApic { id: 2, address: 0xfec0_1000, gsi_base: 24 }]
    );
    assert!(madt_ioapics(&madt(&[])).is_empty());
    assert!(madt_ioapics(&[]).is_empty());
    // a length of 0 or one that runs past the end stops the walk instead of looping or panicking
    assert!(madt_ioapics(&madt(&[&[0, 0], &first])).is_empty());
    assert!(madt_ioapics(&madt(&[&first[..6]])).is_empty());
}

struct Fake([u32; 256], Vec<u8>);
impl IoApicRegs for Fake {
    fn read(&mut self, r: u8) -> u32 {
        self.0[r as usize]
    }
    fn write(&mut self, r: u8, v: u32) {
        self.1.push(r);
        self.0[r as usize] = v;
    }
}

#[test]
fn every_entry_is_masked_and_keeps_the_rest() {
    let mut f = Fake([0; 256], Vec::new());
    f.0[1] = 23 << 16 | 0x20;
    for n in 0..24 {
        f.0[0x10 + 2 * n] = 0x8000 | n as u32;
        f.0[0x11 + 2 * n] = 0x0100_0000;
    }
    f.0[0x40] = 7;
    assert_eq!(entries(&mut f), 24);
    mask_all(&mut f);
    for n in 0..24u8 {
        assert_eq!(entry(&mut f, n), (MASKED | 0x8000 | n as u32, 0x0100_0000));
    }
    assert_eq!((f.1.len(), f.0[0x40]), (24, 7));

    let mut absent = Fake([u32::MAX; 256], Vec::new());
    mask_all(&mut absent);
    assert!(absent.1.is_empty());
}

#[test]
fn lint_entries_with_refused_vectors() {
    assert!(fixed_below_16(0)); // LINT1 as the HP's firmware leaves it
    assert!(fixed_below_16(MASKED | 0x0f));
    assert!(!fixed_below_16(0x10));
    assert!(!fixed_below_16(0x400)); // NMI
    assert!(!fixed_below_16(0x700)); // ExtINT
}

#[test]
fn fadt_fields() {
    let mut t = vec![0u8; 116];
    t[46] = 9;
    t[48] = 0xb2;
    t[52] = 0xf0;
    t[64..66].copy_from_slice(&0x1804u16.to_le_bytes());
    assert_eq!(fadt_acpi_mode(&t), Some(AcpiMode { sci_int: 9, smi_cmd: 0xb2, acpi_enable: 0xf0, pm1a_cnt: 0x1804 }));
    assert_eq!(fadt_acpi_mode(&t[..60]), None);
}

#[test]
fn the_argument_is_added_once() {
    assert_eq!(with_lapic_dont_panic("-v debug=0x14e"), "-v debug=0x14e lapic_dont_panic=1");
    assert_eq!(with_lapic_dont_panic(""), "lapic_dont_panic=1");
    for has in ["-v lapic_dont_panic=1", "lapic_dont_panic=0 -v", "lapic_dont_panic"] {
        assert_eq!(with_lapic_dont_panic(has), has);
    }
}
