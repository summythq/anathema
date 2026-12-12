use anathema_xboot::boot_data::parse_gop_mode;

#[test]
fn gop_mode_file_is_parsed() {
    assert_eq!(parse_gop_mode("1440x900\n"), Some((1440, 900)));
    assert_eq!(parse_gop_mode(" 1920 X 1200 "), Some((1920, 1200)));
    assert_eq!(parse_gop_mode("1440"), None);
    assert_eq!(parse_gop_mode("x900"), None);
    assert_eq!(parse_gop_mode(""), None);
}
