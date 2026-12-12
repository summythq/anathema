use anathema_xboot::acpi::acpi_sum;

#[test]
fn file_tables_are_checked_and_listed_in_a_new_xsdt() {
    use anathema_xboot::acpi::{check_file_table, xsdt_block_len, xsdt_with_tables, FILE_TABLE_MAX};

    let table = |len: usize| {
        let mut t = vec![0x5au8; len];
        t[..4].copy_from_slice(b"SSDT");
        t[4..8].copy_from_slice(&(len as u32).to_le_bytes());
        t[9] = 0;
        t[9] = acpi_sum(&t);
        t
    };
    let good = table(100);
    assert_eq!(check_file_table(&good), Ok(()));
    assert!(check_file_table(&good[..20]).is_err());
    assert!(check_file_table(&good[..99]).is_err(), "truncated file");
    let mut bad = good.clone();
    bad[50] ^= 1;
    assert_eq!(check_file_table(&bad), Err("bad checksum"));
    let mut text = good.clone();
    text[..4].copy_from_slice(b"/* a");
    assert!(check_file_table(&text).is_err(), "a .dsl saved as .aml");
    assert_eq!(check_file_table(&table(FILE_TABLE_MAX)), Ok(()));
    assert!(check_file_table(&table(FILE_TABLE_MAX + 1)).is_err());

    let mut xsdt = vec![0u8; 44];
    xsdt[..4].copy_from_slice(b"XSDT");
    xsdt[4..8].copy_from_slice(&44u32.to_le_bytes());
    xsdt[36..44].copy_from_slice(&0x1000_0000u64.to_le_bytes());
    xsdt[9] = acpi_sum(&xsdt);
    let other = table(64);
    let tables: [&[u8]; 2] = [&good, &other];
    let base = 0x7000_0000u64;
    let block = xsdt_with_tables(&xsdt, &tables, base).unwrap();
    assert_eq!(block.len(), xsdt_block_len(xsdt.len(), &tables));
    assert_eq!(u32::from_le_bytes(block[4..8].try_into().unwrap()), 60);
    assert_eq!(block[..60].iter().fold(0u8, |a, &b| a.wrapping_add(b)), 0);
    assert_eq!(&block[36..44], &xsdt[36..44], "firmware entries stay first");
    for (i, t) in tables.iter().enumerate() {
        let at = u64::from_le_bytes(block[44 + 8 * i..52 + 8 * i].try_into().unwrap());
        assert_eq!(at % 64, 0);
        let off = (at - base) as usize;
        assert_eq!(&block[off..off + t.len()], *t);
    }
    assert!(xsdt_with_tables(b"BAD!", &tables, base).is_none());
}
