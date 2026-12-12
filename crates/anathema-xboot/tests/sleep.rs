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
