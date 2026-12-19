use anathema_xboot::boot_data::{
    gop_framebuffer_base, init_boot_args, parse_gop_mode, set_boot_args_video,
};

#[test]
fn blt_only_skips_framebuffer_access_and_leaves_video_unset() {
    let mut ba = init_boot_args("-v", 0, 0, 0, 0, 0, 0);
    let before = ba.clone();
    let fb = gop_framebuffer_base(true, || panic!("BltOnly has no framebuffer"));
    assert!(!set_boot_args_video(&mut ba, fb, 1024, 1024, 768, true));
    assert_eq!(ba, before);
}

#[test]
fn direct_modes_preserve_the_full_framebuffer_address() {
    for base in [0, 0xe000_0000, 0xc_7000_0000] {
        assert_eq!(gop_framebuffer_base(false, || base), base);
    }
}

#[test]
fn gop_mode_file_is_parsed() {
    assert_eq!(parse_gop_mode("1440x900\n"), Some((1440, 900)));
    assert_eq!(parse_gop_mode(" 1920 X 1200 "), Some((1920, 1200)));
    assert_eq!(parse_gop_mode("1440"), None);
    assert_eq!(parse_gop_mode("x900"), None);
    assert_eq!(parse_gop_mode(""), None);
}

#[test]
fn zenbook_verbose_bands_are_bounded_and_do_not_truncate_gop() {
    use anathema_xboot::boot_data::loader_band_base as band;
    let fb = 0x80_0000_0000;
    let size = 2880 * 1800 * 4;
    assert_eq!(band(fb, size, 2880, 1800, true), Some(fb));
    assert_eq!(band(fb, size, 2880, 1800, false), None);
    assert_eq!(band(0xe0000000, size, 2880, 1800, false), Some(0xe0000000));
    assert_eq!(band(fb, 2880 * 58 * 4 - 1, 2880, 1800, true), None);
    assert_eq!(band(fb, size, 2880, 57, true), None);
    assert_eq!(band(fb, size, usize::MAX, 1800, true), None);
    for bad in [0, fb + 1, u64::MAX - 3, 1 << 47] {
        assert_eq!(band(bad, size, 2880, 1800, true), None);
    }
}
