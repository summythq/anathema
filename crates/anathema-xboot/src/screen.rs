//! Which of the firmware's graphics modes macOS is started in. macOS keeps the mode it is handed, and some firmware
//! leaves a 1920x1080 monitor at 800x600.

use alloc::format;
use alloc::string::String;

/// The size of the preferred timing of an EDID base block: the monitor's own size. None for anything that is not a
/// whole, correct block, that names no timing, or whose timing is interlaced or too small to be a screen.
pub fn edid_native_size(edid: &[u8]) -> Option<(usize, usize)> {
    let block = edid.get(..128)?;
    if block[..8] != [0, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0] || block.iter().fold(0u8, |s, &b| s.wrapping_add(b)) != 0 {
        return None;
    }
    // the first of the four 18-byte descriptors is the preferred timing; a pixel clock of 0 makes it something else
    let t = &block[54..72];
    if t[0] == 0 && t[1] == 0 || t[17] & 0x80 != 0 {
        return None;
    }
    let w = t[2] as usize | (t[4] as usize & 0xf0) << 4;
    let h = t[5] as usize | (t[7] as usize & 0xf0) << 4;
    (w >= 640 && h >= 480).then_some((w, h))
}

/// A graphics mode, as far as the choice needs it. `format` is only compared.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Size<F> {
    pub width: usize,
    pub height: usize,
    pub format: F,
}

/// Above this macOS is not started by default: most PCs draw its desktop in software today.
const LARGEST: (usize, usize) = (2560, 1600);

fn too_large((width, height): (usize, usize)) -> bool {
    width > LARGEST.0 || height > LARGEST.1
}

/// Picks the mode to set, as an index into `modes`, or none to stay in `current`, and says why for boot.log.
/// `file` is the text of `\anathema\xgop` ("WIDTHxHEIGHT" or "keep"), which wins over everything else. Without it:
/// the monitor's own size from its EDID, and for a monitor larger than 2560x1600 the largest mode of its shape up to
/// that. With no EDID, or none of those offered, a screen below 1024x768 or above 2560x1600 goes to the largest mode up
/// to 1920x1080. Only modes in the current pixel format are taken, and none when the screen has no framebuffer
/// (`blt_only`).
pub fn choose_mode<F: PartialEq + Copy>(
    file: Option<&str>,
    edid: Option<(usize, usize)>,
    current: Size<F>,
    blt_only: bool,
    modes: &[Size<F>],
) -> (Option<usize>, String) {
    let now = (current.width, current.height);
    let find = |(width, height): (usize, usize)| {
        let want = Size { width, height, format: current.format };
        modes.iter().position(|m| !blt_only && *m == want)
    };
    let stay = |why: String| (None, why);
    if let Some(text) = file {
        if text.trim().eq_ignore_ascii_case("keep") {
            return stay(String::from("\\anathema\\xgop says keep, mode unchanged"));
        }
        let Some((w, h)) = crate::boot_data::parse_gop_mode(text) else {
            return stay(String::from("\\anathema\\xgop is not WIDTHxHEIGHT or keep, mode unchanged"));
        };
        return match find((w, h)) {
            Some(i) => (Some(i), format!("\\anathema\\xgop {w}x{h}")),
            None => stay(format!("\\anathema\\xgop {w}x{h}: no such mode, unchanged")),
        };
    }
    if blt_only {
        return stay(String::from("no framebuffer, mode unchanged"));
    }
    // the largest mode of the current pixel format that fits `limit` and passes `shape`
    let largest = |limit: (usize, usize), shape: &dyn Fn(&Size<F>) -> bool| {
        modes
            .iter()
            .enumerate()
            .filter(|(_, m)| m.format == current.format && m.width <= limit.0 && m.height <= limit.1 && shape(m))
            .max_by_key(|(_, m)| m.width * m.height)
    };
    // why the monitor's own size is not taken, for the lines below
    let mut why = String::from("no EDID");
    if let Some((w, h)) = edid {
        if too_large((w, h)) {
            let same = |m: &Size<F>| m.width * h == m.height * w;
            if let Some((i, m)) = largest(LARGEST, &same) {
                let note = format!("the monitor's own {w}x{h} is above 2560x1600, its shape at {}x{}", m.width, m.height);
                return if (m.width, m.height) == now { stay(note + ", already set") } else { (Some(i), note) };
            }
            why = format!("the monitor's own {w}x{h} is above 2560x1600 and no mode of its shape is offered");
        } else if (w, h) == now {
            return stay(format!("already at the monitor's own {w}x{h}"));
        } else if let Some(i) = find((w, h)) {
            return (Some(i), format!("the monitor's own {w}x{h}"));
        } else {
            why = format!("the monitor's own {w}x{h} is not offered");
        }
    }
    let large = too_large(now);
    if !large && current.width >= 1024 && current.height >= 768 {
        return stay(format!("{why}, {}x{} is large enough, mode unchanged", current.width, current.height));
    }
    let best = largest((1920, 1080), &|m| large || m.width * m.height > current.width * current.height);
    match best {
        Some((i, m)) => (Some(i), format!("{why}, the largest mode up to 1920x1080 is {}x{}", m.width, m.height)),
        None => stay(format!("{why}, no better mode, unchanged")),
    }
}
