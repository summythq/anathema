//! The look: the project's own design system, not one of this installer's making.
//!
//! The authority is the brand kit (edition 3, "The Screen"): a grey desk with white windows on it; what we say
//! is set in condensed Garamond, what the machine says in Pixelify Sans, machine text in Martian Mono; ink
//! borders, hard shadows, one red. `apps/shared/DESIGN.md` applies it to the installer apps, and this file
//! follows it token for token. Where the two differ the kit wins; each such place is marked "kit:" here and
//! listed in tools/m27/gui/DESIGN-GAPS-PROPOSAL.md.

use egui::{Color32, FontData, FontDefinitions, FontFamily, FontId};
use std::sync::Arc;

// ---- colour (DESIGN.md 2.1): no others, no gradients, no translucency except the dialog scrim ----------------
pub const DESK: Color32 = Color32::from_rgb(0xd1, 0xd1, 0xd2);
pub const PAPER: Color32 = Color32::from_rgb(0xff, 0xff, 0xff);
pub const INK: Color32 = Color32::from_rgb(0x11, 0x11, 0x11);
pub const INK2: Color32 = Color32::from_rgb(0x3a, 0x3a, 0x3c);
/// DESIGN.md's `muted`, not the kit's lighter ink-3: text on the desk must reach 4.5 to 1.
pub const MUTED: Color32 = Color32::from_rgb(0x55, 0x55, 0x5a);
pub const LINE: Color32 = Color32::from_rgb(0xbd, 0xbd, 0xbf);
pub const PALE: Color32 = Color32::from_rgb(0xef, 0xef, 0xf0);
pub const RED: Color32 = Color32::from_rgb(0xd7, 0x19, 0x1f);
pub const RED_DARK: Color32 = Color32::from_rgb(0xab, 0x10, 0x16);
pub const ON_RED: Color32 = Color32::from_rgb(0xff, 0xf6, 0xf3);
/// "signal": only ever means "works"
pub const WORKS: Color32 = Color32::from_rgb(0xc6, 0xf0, 0x4e);
pub const WORKS_INK: Color32 = Color32::from_rgb(0x14, 0x1a, 0x04);
pub const NO: Color32 = Color32::from_rgb(0x4c, 0x07, 0x0b);
pub const NO_INK: Color32 = Color32::from_rgb(0xff, 0xda, 0xd6);

/// Relative luminance contrast of two colours (WCAG).
pub fn contrast(a: Color32, b: Color32) -> f32 {
    fn lum(c: Color32) -> f32 {
        let f = |v: u8| {
            let v = v as f32 / 255.0;
            if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
        };
        0.2126 * f(c.r()) + 0.7152 * f(c.g()) + 0.0722 * f(c.b())
    }
    let (x, y) = (lum(a), lum(b));
    (x.max(y) + 0.05) / (x.min(y) + 0.05)
}

// ---- spacing (2.4): 2, 4, 8, 12, 16, 20, 24, 32 and nothing else -------------------------------------------------
pub const S2: f32 = 2.0;
pub const S4: f32 = 4.0;
pub const S8: f32 = 8.0;
pub const S12: f32 = 12.0;
pub const S16: f32 = 16.0;
pub const S20: f32 = 20.0;
pub const S24: f32 = 24.0;
pub const S32: f32 = 32.0;

pub const BORDER: f32 = 2.0;
pub const SHADOW: f32 = 4.0;
pub const RADIUS_BUTTON: u8 = 10;
pub const RADIUS_RING: u8 = 15;
/// kit: buttons are 44 high (DESIGN.md says 38)
pub const BUTTON_H: f32 = 44.0;
pub const FIELD_H: f32 = 38.0;
/// kit: the menu bar of the desk
pub const MENU_H: f32 = 34.0;
/// kit: the striped title bar is 30 high (DESIGN.md says 35)
pub const TITLE_H: f32 = 30.0;
pub const SIDEBAR_W: f32 = 208.0;
/// Body sentences are capped at about seventy characters a line.
pub const TEXT_W: f32 = 640.0;

// ---- type (2.2, 2.3): a deliberately short scale -----------------------------------------------------------------
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Type {
    // the system voice: Pixelify Sans, for chrome only, never for a sentence we say (kit)
    /// 21 / 600: dialog titles
    SysBrand,
    /// kit: 16 / 600 in title bars and the menu bar (DESIGN.md: 18)
    SysCaption,
    /// 18 / 600: "Before you begin", subheadings
    SysHeading,
    /// 17 / 600
    SysButton,
    /// 16
    SysBody,
    SysBodyBold,
    /// 15: links, chips, row labels, progress numbers
    SysLabel,
    SysLabelBold,
    /// 14
    SysSmall,
    // our voice: EB Garamond Cond
    /// 52 on the bare desk (38 when it does not fit)
    Headline,
    HeadlineSmall,
    /// 34
    Lead,
    /// 30: the big state line
    State,
    /// 24: a drive's name, a loading line
    Item,
    /// 22: the first paragraph of a screen
    Title,
    /// 20: sentences
    Body,
    /// 20: helper lines, the license (18 read as too thin in the condensed face)
    Small,
    /// machine text: Martian Mono 12 at 87 percent width (kit)
    Mono,
}

pub fn font(t: Type) -> FontId {
    let fam = |n: &str| FontFamily::Name(n.into());
    match t {
        Type::SysBrand => FontId::new(21.0, fam("sys-bold")),
        Type::SysCaption => FontId::new(16.0, fam("sys-bold")),
        Type::SysHeading => FontId::new(18.0, fam("sys-bold")),
        Type::SysButton => FontId::new(17.0, fam("sys-bold")),
        Type::SysBody => FontId::new(16.0, fam("sys")),
        Type::SysBodyBold => FontId::new(16.0, fam("sys-bold")),
        Type::SysLabel => FontId::new(15.0, fam("sys")),
        Type::SysLabelBold => FontId::new(15.0, fam("sys-bold")),
        Type::SysSmall => FontId::new(15.0, fam("sys")),
        Type::Headline => FontId::new(52.0, FontFamily::Proportional),
        Type::HeadlineSmall => FontId::new(38.0, FontFamily::Proportional),
        Type::Lead => FontId::new(34.0, FontFamily::Proportional),
        Type::State => FontId::new(30.0, FontFamily::Proportional),
        Type::Item => FontId::new(24.0, FontFamily::Proportional),
        Type::Title => FontId::new(22.0, FontFamily::Proportional),
        Type::Body => FontId::new(20.0, FontFamily::Proportional),
        Type::Small => FontId::new(20.0, FontFamily::Proportional),
        Type::Mono => FontId::new(13.0, FontFamily::Monospace),
    }
}

/// Line height. Garamond headings: size x 1.17 (DESIGN.md). Running sentences: 1.5 (kit; DESIGN.md has 1.17).
pub fn leading(t: Type) -> f32 {
    let size = font(t).size;
    match t {
        Type::Headline | Type::HeadlineSmall => size,
        Type::Lead | Type::State | Type::Item | Type::Title => (size * 1.17).round(),
        Type::Body | Type::Small => (size * 1.5).round(),
        Type::Mono => 18.0,
        _ => (size * 1.3).round(),
    }
}

pub fn install(ctx: &egui::Context) {
    let mut f = FontDefinitions::default();
    let mut add = |name: &str, bytes: &'static [u8]| {
        f.font_data.insert(name.to_owned(), Arc::new(FontData::from_static(bytes)));
    };
    // the faces the Linux installer ships, from its folder: one copy in the repository (all SIL OFL 1.1)
    add("garamond", include_bytes!("../../../../../installers/linux/fonts/EBGaramondCond.ttf"));
    add("pixelify", include_bytes!("../../../../../installers/linux/fonts/PixelifySans.ttf"));
    add("pixelify-600", include_bytes!("../../../../../installers/linux/fonts/PixelifySans-600.ttf"));
    add("martian", include_bytes!("../assets/fonts/MartianMono87.ttf"));
    // egui's own faces stay only as the fallback for scripts ours lack (a Wi-Fi network named in Greek or Cyrillic)
    let fallback = f.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    let with = |first: &str| {
        let mut v = vec![first.to_owned()];
        v.extend(fallback.iter().cloned());
        v
    };
    f.families.insert(FontFamily::Proportional, with("garamond"));
    f.families.insert(FontFamily::Name("sys".into()), with("pixelify"));
    f.families.insert(FontFamily::Name("sys-bold".into()), with("pixelify-600"));
    f.families.insert(FontFamily::Monospace, with("martian"));
    ctx.set_fonts(f);

    // egui takes a press of more than 0.8 s for a drag and then nothing happens. A button held for longer is still pressed
    // here: by a careful person, and on a slow PC, where 0.8 s can pass between two pictures.
    ctx.options_mut(|o| o.input_options.max_click_duration = f64::INFINITY);

    let mut st = (*ctx.global_style()).clone();
    st.visuals = egui::Visuals::light();
    st.visuals.panel_fill = DESK;
    st.visuals.window_fill = PAPER;
    st.visuals.extreme_bg_color = PAPER;
    st.visuals.override_text_color = Some(INK);
    st.visuals.selection.bg_fill = INK;
    st.visuals.selection.stroke = egui::Stroke::new(1.0_f32, PAPER);
    st.visuals.text_cursor.stroke = egui::Stroke::new(2.0_f32, INK);
    st.visuals.text_cursor.blink = false;
    // scroll bars: thin, square, ink on paper, there whenever there is more to see
    st.spacing.scroll = egui::style::ScrollStyle::solid();
    st.spacing.scroll.bar_width = 6.0;
    st.spacing.scroll.bar_inner_margin = 4.0;
    st.spacing.scroll.bar_outer_margin = 2.0;
    st.spacing.scroll.handle_min_length = 30.0;
    st.spacing.scroll.foreground_color = false;
    for w in [&mut st.visuals.widgets.inactive, &mut st.visuals.widgets.hovered, &mut st.visuals.widgets.active, &mut st.visuals.widgets.noninteractive, &mut st.visuals.widgets.open] {
        w.corner_radius = egui::CornerRadius::ZERO;
        w.bg_fill = MUTED;
        w.weak_bg_fill = MUTED;
    }
    st.visuals.widgets.hovered.bg_fill = INK;
    st.visuals.widgets.active.bg_fill = INK;
    st.spacing.item_spacing = egui::vec2(S8, S8);
    st.interaction.selectable_labels = false;
    // hard cuts: nothing fades, slides or eases (2.6)
    st.animation_time = 0.0;
    st.text_styles.insert(egui::TextStyle::Body, font(Type::Body));
    st.text_styles.insert(egui::TextStyle::Button, font(Type::SysButton));
    st.text_styles.insert(egui::TextStyle::Monospace, font(Type::Mono));
    ctx.set_global_style(st);
}

/// Device pixels per layout point. The layout is DESIGN.md's window (982 x 704 points and up) filling the
/// screen. The scale moves in quarter steps so that 2 px borders and the pixel art land on whole pixels at the
/// common sizes: 1 up to 1366x768, 1.5 at 1080p, 2 at 1440p, 3 at 4K.
pub fn scale_for(width: u32, height: u32) -> f32 {
    let s = (width as f32 / 982.0).min(height as f32 / 704.0);
    ((s * 4.0).floor() / 4.0).max(1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// DESIGN.md 2.1 and section 10: the contrast pairs are a unit test in each app.
    #[test]
    fn text_reaches_four_and_a_half_to_one() {
        for (name, fg, bg, least) in [
            ("ink on paper", INK, PAPER, 18.0),
            ("ink2 on paper", INK2, PAPER, 11.0),
            ("muted on paper", MUTED, PAPER, 7.0),
            ("muted on desk", MUTED, DESK, 4.5),
            ("ink on pale", INK, PALE, 16.0),
            ("muted on pale", MUTED, PALE, 6.0),
            ("red on paper", RED, PAPER, 4.5),
            ("on-red on red", ON_RED, RED, 4.5),
            ("works-ink on works", WORKS_INK, WORKS, 13.0),
            ("no-ink on no", NO_INK, NO, 12.0),
        ] {
            let c = contrast(fg, bg);
            assert!(c >= least, "{name}: {c:.1} is under {least}");
        }
        // why red text is used on paper only
        assert!(contrast(RED, DESK) < 4.5);
    }

    #[test]
    fn the_scale_keeps_borders_on_whole_pixels() {
        assert_eq!(scale_for(1024, 768), 1.0);
        assert_eq!(scale_for(1280, 800), 1.0);
        assert_eq!(scale_for(1920, 1080), 1.5);
        assert_eq!(scale_for(2560, 1440), 2.0);
        assert_eq!(scale_for(3840, 2160), 3.0);
        assert_eq!(scale_for(800, 600), 1.0);
    }
}
