//! The ASUS Zenbook S 16 (UM5606WA, BIOS 321) tables the loader saved on the stick, when the fixture is there:
//! ANATHEMA_ZENBOOK_ACPI=<dir with DSDT.aml and SSDT-*.aml>. Without it the tests do nothing.
use anathema_xboot::acpi::{aml_hidden_s3, aml_names_s3, build_s3_ssdt};

fn tables() -> Option<Vec<Vec<u8>>> {
    let dir = std::env::var_os("ANATHEMA_ZENBOOK_ACPI")?;
    let mut names: Vec<_> = std::fs::read_dir(dir).ok()?.flatten().map(|e| e.path()).collect();
    names.sort();
    Some(names.iter().filter(|p| p.extension().is_some_and(|e| e == "aml")).filter_map(|p| std::fs::read(p).ok()).collect())
}

#[test]
fn the_zenbook_hides_s3_as_xs3_and_the_loader_finds_it() {
    let Some(t) = tables() else { return };
    let refs: Vec<&[u8]> = t.iter().map(|v| v.as_slice()).collect();
    assert!(refs.iter().any(|b| &b[..4] == b"DSDT"));
    assert!(!aml_names_s3(&refs), "no _S3 package: macOS would only turn the display off");
    assert_eq!(aml_hidden_s3(&refs), Some((3, 0)), "Name (XS3, Package {{0x03, 0, 0, 0}})");
    let ssdt = build_s3_ssdt(3, 0);
    let mut with: Vec<&[u8]> = refs.clone();
    with.push(&ssdt);
    assert!(aml_names_s3(&with));
}
