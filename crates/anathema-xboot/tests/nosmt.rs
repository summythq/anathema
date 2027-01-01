use anathema_xboot::acpi::{acpi_sum, madt_with_local_apics, madt_without_smt, smt_id_bits, xsdt_repoint};

fn madt(entries: &[Vec<u8>]) -> Vec<u8> {
    let mut t = vec![0u8; 44];
    t[..4].copy_from_slice(b"APIC");
    t[8] = 5;
    t[36..40].copy_from_slice(&0xfee0_0000u32.to_le_bytes());
    for e in entries {
        t.extend_from_slice(e);
    }
    let l = t.len() as u32;
    t[4..8].copy_from_slice(&l.to_le_bytes());
    t[9] = acpi_sum(&t);
    t
}

fn lapic(uid: u8, id: u8, flags: u32) -> Vec<u8> {
    let mut e = vec![0, 8, uid, id];
    e.extend_from_slice(&flags.to_le_bytes());
    e
}

fn x2apic(id: u32, flags: u32) -> Vec<u8> {
    let mut e = vec![9, 16, 0, 0];
    e.extend_from_slice(&id.to_le_bytes());
    e.extend_from_slice(&flags.to_le_bytes());
    e.extend_from_slice(&id.to_le_bytes());
    e
}

#[test]
fn thread_bits_come_from_cpuid() {
    // Ryzen AI 300 (Krackan): leaf 0xB.0 = 1 2 0x100 0, leaf 0x8000001E ebx 0x100
    assert_eq!(smt_id_bits(Some([1, 2, 0x100, 0]), Some([0, 0x100, 0, 0])), Some(1));
    // no SMT level in leaf 0xB: amd leaf decides
    assert_eq!(smt_id_bits(Some([4, 16, 0x201, 0]), Some([0, 0x100, 0, 0])), Some(1));
    assert_eq!(smt_id_bits(None, Some([0, 0x000, 0, 0])), Some(0));
    assert_eq!(smt_id_bits(None, Some([0, 0x300, 0, 0])), Some(2));
    // SMT off: one logical cpu at the SMT level
    assert_eq!(smt_id_bits(Some([0, 1, 0x100, 0]), None), Some(0));
    assert_eq!(smt_id_bits(None, None), None);
}

#[test]
fn second_threads_are_turned_off_and_the_rest_kept() {
    let ioapic = vec![1, 12, 0x21, 0, 0, 0, 0xc0, 0xfe, 0, 0, 0, 0];
    let mut entries: Vec<Vec<u8>> = (0..8).map(|i| lapic(i, i, 1)).collect();
    entries.push(lapic(8, 0xff, 0)); // unused slot stays as it is
    entries.push(ioapic.clone());
    entries.push(x2apic(9, 2)); // online capable only, odd: turned off too
    entries.push(x2apic(10, 1));
    let t = madt(&entries);
    let (c, kept, off) = madt_without_smt(&t, 1).unwrap();
    assert_eq!(kept, vec![0, 2, 4, 6, 10]);
    assert_eq!(off, vec![1, 3, 5, 7, 9]);
    assert_eq!(acpi_sum(&c), 0);
    assert_eq!(c.len(), t.len());
    for i in 0..8usize {
        assert_eq!(c[44 + i * 8 + 4], if i % 2 == 0 { 1 } else { 0 }, "lapic {i}");
    }
    assert_eq!(&c[44 + 64..44 + 72], &t[44 + 64..44 + 72]);
    assert_eq!(&c[44 + 72..44 + 84], &ioapic[..]);
    assert_eq!(c[44 + 84 + 8], 0);
    // no thread bits: nothing changes
    let (same, _, none) = madt_without_smt(&t, 0).unwrap();
    assert!(none.is_empty());
    assert_eq!(same, t);
    // bad entry length or table length
    let mut bad = t.clone();
    bad[45] = 0;
    assert!(madt_without_smt(&bad, 1).is_none());
    assert!(madt_without_smt(&t[..t.len() - 1], 1).is_none());
}

#[test]
fn xsdt_entry_is_repointed() {
    let mut x = vec![0u8; 36];
    x[..4].copy_from_slice(b"XSDT");
    for a in [0x1000u64, 0x2000, 0x3000] {
        x.extend_from_slice(&a.to_le_bytes());
    }
    let l = x.len() as u32;
    x[4..8].copy_from_slice(&l.to_le_bytes());
    x[9] = acpi_sum(&x);
    assert!(xsdt_repoint(&mut x, 0x2000, 0x9000));
    assert_eq!(u64::from_le_bytes(x[44..52].try_into().unwrap()), 0x9000);
    assert_eq!(acpi_sum(&x), 0);
    assert!(!xsdt_repoint(&mut x, 0x2000, 0x9000));
}

/// What the kernel's acpi_count_enabled_logical_processors makes of a MADT
fn kernel_count(t: &[u8]) -> usize {
    let (mut i, mut n) = (44, 0);
    while i < t.len() {
        n += (t[i] == 0 && t[i + 4] & 1 == 1) as usize;
        i += t[i + 1] as usize;
    }
    n
}

#[test]
fn x2apic_only_firmware_gets_local_apic_entries() {
    // ThinkPad P1 Gen 7 (Core Ultra 7 165H): 856 bytes, 48 x2APIC entries, 22 of them processors
    let ioapic = vec![1, 12, 2, 0, 0, 0, 0xc0, 0xfe, 0, 0, 0, 0];
    let iso = vec![2, 10, 0, 0, 2, 0, 0, 0, 0, 0];
    let nmi = vec![10, 12, 5, 0, 0xff, 0xff, 0xff, 0xff, 1, 0, 0, 0];
    let mut entries: Vec<Vec<u8>> = (0..48).map(|i| if i < 22 { x2apic(i * 2, 1) } else { x2apic(u32::MAX, 0) }).collect();
    entries.extend([ioapic.clone(), iso.clone(), iso.clone(), nmi.clone()]);
    let t = madt(&entries);
    assert_eq!(t.len(), 856);
    assert_eq!(kernel_count(&t), 0, "this is what makes the kernel panic");
    let (c, enabled) = madt_with_local_apics(&t).unwrap();
    assert_eq!((enabled, kernel_count(&c)), (22, 22));
    assert_eq!(acpi_sum(&c), 0);
    assert_eq!(c.len(), t.len() - 22 * 8);
    assert_eq!(u32::from_le_bytes(c[4..8].try_into().unwrap()) as usize, c.len());
    assert_eq!(&c[44 + 8..44 + 16], &lapic(2, 2, 1)[..]);
    // unused slots and the interrupt entries are copied as they are
    assert_eq!(&c[44 + 22 * 8..], &t[44 + 22 * 16..]);
    // an ID that a local APIC entry cannot hold stays an x2APIC entry
    let (big, n) = madt_with_local_apics(&madt(&[x2apic(4, 1), x2apic(300, 1)])).unwrap();
    assert_eq!((n, big[44], big[52]), (1, 0, 9));
    // local APIC entries only, or malformed: left alone
    assert!(madt_with_local_apics(&madt(&[lapic(0, 0, 1), lapic(1, 2, 1)])).is_none());
    assert!(madt_with_local_apics(&t[..t.len() - 1]).is_none());
    let mut bad = t.clone();
    bad[45] = 0;
    assert!(madt_with_local_apics(&bad).is_none());
}

#[test]
fn mixed_madt_never_gains_a_second_entry_for_a_cpu() {
    for local in [lapic(2, 2, 1), lapic(2, 2, 0), lapic(7, 7, 1)] {
        for entries in [[local.clone(), x2apic(2, 1)], [x2apic(2, 1), local]] {
            assert!(madt_with_local_apics(&madt(&entries)).is_none());
        }
    }
}

#[test]
fn ambiguous_x2apic_tables_are_left_alone() {
    let mut same_uid = x2apic(3, 1);
    same_uid[12] = 2;
    let mut same_id = x2apic(2, 1);
    same_id[12] = 3;
    for extra in [same_uid, same_id, vec![9, 2]] {
        assert!(madt_with_local_apics(&madt(&[x2apic(2, 1), extra])).is_none());
    }
}
