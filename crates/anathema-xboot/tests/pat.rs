use anathema_xboot::patches::{pat_pa6_wc, Patch, AMD_PATCHES};

#[test]
fn pat_wc_turns_only_pa6_into_write_combining() {
    let pats: Vec<&Patch> = AMD_PATCHES.iter().filter(|p| p.why.contains("fix PAT")).collect();
    assert_eq!(pats.len(), 2);
    for p in pats {
        let mut site = p.replace.to_vec();
        assert!(pat_pa6_wc(&mut site, p));
        let lo = u32::from_le_bytes(site[3..7].try_into().unwrap());
        let hi = u32::from_le_bytes(site[8..12].try_into().unwrap());
        // amd_vanilla's 0x0007010600070106 with PA6 (byte 6) 0x07 UC- -> 0x01 WC, everything else as before
        assert_eq!(((hi as u64) << 32) | lo as u64, 0x0001_0106_0007_0106);
        // a site where the patch did not land stays as it is
        let mut other = p.expect.to_vec();
        assert!(!pat_pa6_wc(&mut other, p));
        assert_eq!(other, p.expect);
    }
}
