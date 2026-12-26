use anathema_xboot::screen::{choose_mode, edid_native_size, Size};

/// A base block whose first descriptor is a timing of `w` by `h`.
fn edid(w: usize, h: usize) -> [u8; 128] {
    let mut e = [0u8; 128];
    e[..8].copy_from_slice(&[0, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0]);
    e[18..20].copy_from_slice(&[1, 4]);
    e[54..56].copy_from_slice(&[0x02, 0x3a]);
    e[56] = w as u8;
    e[58] = ((w >> 8) << 4) as u8 | 1;
    e[59] = h as u8;
    e[61] = ((h >> 8) << 4) as u8;
    fix(&mut e);
    e
}

fn fix(e: &mut [u8; 128]) {
    e[127] = 0;
    e[127] = 0u8.wrapping_sub(e.iter().fold(0u8, |s, &b| s.wrapping_add(b)));
}

#[test]
fn native_size_is_the_preferred_timing() {
    for (w, h) in [(1920, 1080), (1366, 768), (2560, 1440), (3840, 2160)] {
        assert_eq!(edid_native_size(&edid(w, h)), Some((w, h)));
    }
    // extension blocks after the base block are not looked at
    let mut long = edid(1920, 1200).to_vec();
    long.extend_from_slice(&[7; 128]);
    assert_eq!(edid_native_size(&long), Some((1920, 1200)));
}

#[test]
fn broken_edid_names_nothing() {
    let good = edid(1920, 1080);
    assert_eq!(edid_native_size(&[]), None);
    assert_eq!(edid_native_size(&good[..127]), None);
    assert_eq!(edid_native_size(&[0; 128]), None);
    assert_eq!(edid_native_size(&[0xff; 128]), None);
    let changed = |f: &dyn Fn(&mut [u8; 128]), sum: bool| {
        let mut e = good;
        f(&mut e);
        if sum {
            fix(&mut e);
        }
        edid_native_size(&e)
    };
    assert_eq!(changed(&|e| e[1] = 0, true), None); // header
    assert_eq!(changed(&|e| e[20] = 1, false), None); // checksum
    assert_eq!(changed(&|e| e[54..56].fill(0), true), None); // not a timing
    assert_eq!(changed(&|e| e[71] |= 0x80, true), None); // interlaced
    assert_eq!(edid_native_size(&edid(0, 0)), None);
    assert_eq!(edid_native_size(&edid(320, 200)), None);
}

fn s(width: usize, height: usize) -> Size<u32> {
    Size { width, height, format: 1 }
}

// the Acer TC-885's list, and a mode in another format
fn modes() -> Vec<Size<u32>> {
    vec![s(1920, 1080), s(640, 480), s(800, 600), s(1024, 768), s(1280, 1024), Size { width: 2560, height: 1440, format: 2 }]
}

fn choose(file: Option<&str>, edid: Option<(usize, usize)>, now: Size<u32>) -> Option<usize> {
    choose_mode(file, edid, now, false, &modes()).0
}

#[test]
fn the_monitors_own_size_wins_over_the_firmwares() {
    assert_eq!(choose(None, Some((1920, 1080)), s(800, 600)), Some(0));
    assert_eq!(choose(None, Some((1280, 1024)), s(1920, 1080)), Some(4));
    assert_eq!(choose(None, Some((1920, 1080)), s(1920, 1080)), None);
}

#[test]
fn a_size_the_firmware_does_not_offer_is_treated_as_unknown() {
    // not offered, or only in another pixel format: a small screen still grows, a large enough one stays
    for native in [(1680, 1050), (2560, 1440)] {
        assert_eq!(choose(None, Some(native), s(800, 600)), Some(0), "{native:?}");
        assert_eq!(choose(None, Some(native), s(1280, 1024)), None, "{native:?}");
    }
}

#[test]
fn nothing_above_2560x1600_by_default() {
    let all = [s(800, 600), s(1920, 1080), s(2560, 1440), s(2560, 1600), s(3840, 2160), s(3840, 2400), s(5120, 2880)];
    let pick = |file, edid, now: Size<u32>, modes: &[Size<u32>]| choose_mode(file, edid, now, false, modes).0.map(|i| (modes[i].width, modes[i].height));
    // 4K and 5K take their own shape, from a small mode and from the firmware's own 4K
    for native in [(3840, 2160), (5120, 2880)] {
        assert_eq!(pick(None, Some(native), s(800, 600), &all), Some((2560, 1440)));
        assert_eq!(pick(None, Some(native), s(3840, 2160), &all), Some((2560, 1440)));
        assert_eq!(pick(None, Some(native), s(2560, 1440), &all), None);
    }
    assert_eq!(pick(None, Some((3840, 2400)), s(800, 600), &all), Some((2560, 1600)));
    // without a 2560 mode, the next one of that shape
    let no_1440 = [s(800, 600), s(1920, 1080), s(3840, 2160)];
    assert_eq!(pick(None, Some((3840, 2160)), s(3840, 2160), &no_1440), Some((1920, 1080)));
    // no mode of that shape, or no EDID: the no EDID rule, which leaves no screen above the limit either
    assert_eq!(pick(None, Some((3440, 1440)), s(1024, 768), &all), None);
    assert_eq!(pick(None, Some((3440, 1440)), s(800, 600), &all), Some((1920, 1080)));
    assert_eq!(pick(None, None, s(3840, 2160), &all), Some((1920, 1080)));
    // the file still wins
    assert_eq!(pick(Some("3840x2160"), Some((3840, 2160)), s(800, 600), &all), Some((3840, 2160)));
    assert_eq!(pick(Some("keep"), Some((3840, 2160)), s(3840, 2160), &all), None);
}

#[test]
fn without_edid_only_a_small_screen_changes() {
    assert_eq!(choose(None, None, s(800, 600)), Some(0));
    assert_eq!(choose(None, None, s(1024, 600)), Some(0));
    assert_eq!(choose(None, None, s(1024, 768)), None);
    assert_eq!(choose(None, None, s(1280, 720)), Some(0)); // below 768 high
    let large = [s(800, 600), s(2560, 1440), s(1600, 900), s(1280, 1024)];
    assert_eq!(choose_mode(None, None, s(800, 600), false, &large).0, Some(2));
    assert_eq!(choose_mode(None, None, s(800, 600), false, &[s(800, 600), s(640, 480)]).0, None);
}

#[test]
fn the_file_wins_and_keep_leaves_the_mode() {
    let native = Some((1920, 1080));
    assert_eq!(choose(Some("1024x768\n"), native, s(800, 600)), Some(3));
    for file in ["keep", " Keep\r\n", "1700x1000", "large", ""] {
        assert_eq!(choose(Some(file), native, s(800, 600)), None, "{file:?}");
        assert_eq!(choose(Some(file), None, s(800, 600)), None, "{file:?}");
    }
}

#[test]
fn no_framebuffer_no_change() {
    for file in [None, Some("1920x1080")] {
        assert_eq!(choose_mode(file, Some((1920, 1080)), s(800, 600), true, &modes()).0, None);
    }
}
