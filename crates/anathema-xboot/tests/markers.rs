use anathema_xboot::macho::KBASE;
use anathema_xboot::patches::{relocate_marker_cave, LOG_PA};

/// framebuffer above 4 GiB (FB_BASE 0, e.g. a GOP framebuffer at 0xc70000000): the caves that draw are left out, the amfi
/// constraint-match cave in the 27.3 xmark.bin (site 0xac4b4a, cave 0xc4d900) still relocates, unchanged
#[test]
fn marker_caves_without_framebuffer() {
    let mut draws = 0x1122_3344_5566_0300u64.to_le_bytes().to_vec();
    assert!(relocate_marker_cave(&draws, 0, 0, LOG_PA).is_none());
    draws = 0xdead_0001u32.to_le_bytes().to_vec();
    assert!(relocate_marker_cave(&draws, 0, 0, LOG_PA).is_none());
    let log_only = 0x5566_7788_99aa_0700u64.to_le_bytes();
    assert_eq!(&relocate_marker_cave(&log_only, 0, 0, LOG_PA).unwrap()[..], &(KBASE + LOG_PA + 7).to_le_bytes());

    let p = format!("{}/../../tools/m27/debian/xmark-273.bin", env!("CARGO_MANIFEST_DIR"));
    let b = std::fs::read(&p).unwrap();
    let (mut o, mut found) = (8usize, false);
    for _ in 0..u32::from_le_bytes(b[4..8].try_into().unwrap()) {
        let site = u64::from_le_bytes(b[o..o + 8].try_into().unwrap());
        let clen = u16::from_le_bytes([b[o + 25], b[o + 26]]) as usize;
        let raw = &b[o + 27..o + 27 + clen];
        let r = relocate_marker_cave(raw, 0, 0, LOG_PA);
        if site == 0xac_4b4a {
            assert_eq!(&r.expect("amfi cm cave must not need the framebuffer")[..], raw);
            found = true;
        }
        o += 27 + clen;
    }
    assert!(found && o == b.len());
}
