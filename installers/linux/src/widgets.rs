//! The kit's parts, drawn the way the macOS installer draws them: text faces, verdict chips, hazard boxes, the pixel mark.

use gtk::cairo;
use gtk::pango;
use gtk::prelude::*;

pub const DESK: u32 = 0xD1D1D2;
pub const WHITE: u32 = 0xFFFFFF;
pub const INK: u32 = 0x111111;
pub const INK2: u32 = 0x3A3A3C;
pub const INK3: u32 = 0x6B6B6E;
pub const RULE: u32 = 0xBDBDBF;
pub const BLADE: u32 = 0xD7191F;
pub const SIGNAL: u32 = 0xC6F04E;
pub const SIGNAL_INK: u32 = 0x141A04;
pub const NO: u32 = 0x4C070B;
pub const NO_INK: u32 = 0xFFDAD6;
pub const HATCH: u32 = 0xFFB4AB;

#[derive(Clone, Copy, PartialEq)]
pub enum Face {
    /// Pixelify Sans: what the system says (titles, buttons, chips, labels)
    Sys,
    /// EB Garamond: what we say
    Voice,
    /// Martian Mono: ids and paths
    Mono,
}

fn family(f: Face) -> &'static str {
    match f {
        Face::Sys => "Pixelify Sans",
        Face::Voice => "EB Garamond",
        Face::Mono => "Martian Mono, Martian Mono SemiExpanded",
    }
}

pub fn attrs(face: Face, px: f64, bold: bool, color: u32) -> pango::AttrList {
    let l = pango::AttrList::new();
    l.insert(pango::AttrString::new_family(family(face)));
    l.insert(pango::AttrSize::new_size_absolute((px * pango::SCALE as f64) as i32));
    if bold {
        l.insert(pango::AttrInt::new_weight(pango::Weight::Semibold));
    }
    let c = |v: u32| (v as u16) * 257;
    l.insert(pango::AttrColor::new_foreground(c((color >> 16) & 0xff), c((color >> 8) & 0xff), c(color & 0xff)));
    if face != Face::Voice {
        l.insert(pango::AttrFontFeatures::new("liga=0, clig=0"));
    }
    l
}

/// A wrapping, left-aligned label in one of the faces.
pub fn text(s: &str, face: Face, px: f64, bold: bool, color: u32) -> gtk::Label {
    let l = gtk::Label::builder().label(s).xalign(0.0).wrap(true).wrap_mode(pango::WrapMode::WordChar).build();
    l.set_attributes(Some(&attrs(face, px, bold, color)));
    l
}

pub fn set_text(l: &gtk::Label, s: &str, face: Face, px: f64, bold: bool, color: u32) {
    l.set_label(s);
    l.set_attributes(Some(&attrs(face, px, bold, color)));
}

fn rgb(cr: &cairo::Context, c: u32) {
    cr.set_source_rgb(((c >> 16) & 0xff) as f64 / 255.0, ((c >> 8) & 0xff) as f64 / 255.0, (c & 0xff) as f64 / 255.0);
}

fn stroke_rect(cr: &cairo::Context, w: f64, h: f64, line: f64, color: u32) {
    rgb(cr, color);
    cr.set_line_width(line);
    cr.rectangle(line / 2.0, line / 2.0, w - line, h - line);
    let _ = cr.stroke();
}

/// Diagonal stripes: `band` of `stripe` inside each `period`, over `gap` (measured perpendicular to the lines).
pub fn draw_hatch(cr: &cairo::Context, w: f64, h: f64, slash: bool, period: f64, band: f64, stripe: u32, gap: Option<u32>) {
    if let Some(g) = gap {
        rgb(cr, g);
        cr.rectangle(0.0, 0.0, w, h);
        let _ = cr.fill();
    }
    let k = 2f64.sqrt();
    let (step, width) = (period * k, band * k);
    rgb(cr, stripe);
    let mut c = -h;
    while c < w + h {
        if slash {
            cr.move_to(c, 0.0);
            cr.line_to(c + width, 0.0);
            cr.line_to(c + width - h, h);
            cr.line_to(c - h, h);
        } else {
            cr.move_to(c, 0.0);
            cr.line_to(c + width, 0.0);
            cr.line_to(c + width + h, h);
            cr.line_to(c + h, h);
        }
        cr.close_path();
        let _ = cr.fill();
        c += step;
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Verdict {
    Works,
    Partly,
    NotYet,
    Unknown,
}

impl Verdict {
    pub fn label(self) -> &'static str {
        match self {
            Verdict::Works => "works",
            Verdict::Partly => "partly",
            Verdict::NotYet => "not yet",
            Verdict::Unknown => "unknown",
        }
    }
}

/// The verdict chip: lime for works, red hazard stripes for partly, dark red for not yet, grey for unknown.
pub fn chip(v: Verdict) -> gtk::DrawingArea {
    let area = gtk::DrawingArea::new();
    area.set_valign(gtk::Align::Start);
    area.set_halign(gtk::Align::End);
    let (fg, border) = match v {
        Verdict::Works => (SIGNAL_INK, INK),
        Verdict::Partly => (INK, INK),
        Verdict::NotYet => (NO_INK, NO),
        Verdict::Unknown => (INK2, INK),
    };
    let layout = area.create_pango_layout(Some(v.label()));
    layout.set_attributes(Some(&attrs(Face::Sys, 14.0, true, fg)));
    let (tw, th) = layout.pixel_size();
    let (w, h) = (tw + 24 + 4, th + 12 + 4);
    area.set_content_width(w);
    area.set_content_height(h);
    area.set_draw_func(move |_, cr, w, h| {
        let (w, h) = (w as f64, h as f64);
        match v {
            Verdict::Works => {
                rgb(cr, SIGNAL);
                cr.rectangle(0.0, 0.0, w, h);
                let _ = cr.fill();
            }
            Verdict::Partly => draw_hatch(cr, w, h, false, 6.0, 3.0, HATCH, Some(WHITE)),
            Verdict::NotYet => {
                rgb(cr, NO);
                cr.rectangle(0.0, 0.0, w, h);
                let _ = cr.fill();
            }
            Verdict::Unknown => {
                rgb(cr, RULE);
                cr.rectangle(0.0, 0.0, w, h);
                let _ = cr.fill();
            }
        }
        stroke_rect(cr, w, h, 2.0, border);
        let (tw, th) = layout.pixel_size();
        cr.move_to((w - tw as f64) / 2.0, (h - th as f64) / 2.0);
        rgb(cr, fg);
        pangocairo::functions::show_layout(cr, &layout);
    });
    area
}

/// The warning box: red slash stripes down the left edge, ink border, white inside.
pub fn hazard(children: &[&gtk::Widget]) -> gtk::Box {
    let outer = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    outer.add_css_class("hazard");
    outer.set_valign(gtk::Align::Start);
    let strip = gtk::DrawingArea::new();
    strip.set_content_width(24);
    strip.set_vexpand(true);
    strip.set_margin_end(2);
    strip.set_draw_func(|_, cr, w, h| {
        let (w, h) = (w as f64, h as f64);
        draw_hatch(cr, w, h, true, 12.0, 6.0, BLADE, Some(WHITE));
        rgb(cr, INK);
        cr.rectangle(w - 2.0, 0.0, 2.0, h);
        let _ = cr.fill();
    });
    let body = gtk::Box::new(gtk::Orientation::Vertical, 6);
    body.set_hexpand(true);
    body.set_margin_top(14);
    body.set_margin_bottom(14);
    body.set_margin_start(14);
    body.set_margin_end(18);
    for c in children {
        body.append(*c);
    }
    outer.append(&strip);
    outer.append(&body);
    outer
}

/// A 12 px step marker: current (solid), done (small grey square) or still ahead (grey outline).
pub fn step_marker(state: i8) -> gtk::DrawingArea {
    let a = gtk::DrawingArea::new();
    a.set_content_width(12);
    a.set_content_height(12);
    a.set_valign(gtk::Align::Center);
    a.set_draw_func(move |_, cr, _, _| match state {
        0 => {
            rgb(cr, INK);
            cr.rectangle(0.0, 0.0, 12.0, 12.0);
            let _ = cr.fill();
        }
        s if s < 0 => {
            rgb(cr, INK3);
            cr.rectangle(2.0, 2.0, 8.0, 8.0);
            let _ = cr.fill();
        }
        _ => stroke_rect(cr, 12.0, 12.0, 2.0, INK3),
    });
    a
}

/// A small filled or outlined square for the step lists and disk rows.
pub fn square(size: i32, filled: bool) -> gtk::DrawingArea {
    let a = gtk::DrawingArea::new();
    a.set_content_width(size);
    a.set_content_height(size);
    a.set_valign(gtk::Align::Center);
    a.set_draw_func(move |_, cr, w, h| {
        let (w, h) = (w as f64, h as f64);
        if filled {
            rgb(cr, INK);
            cr.rectangle(0.0, 0.0, w, h);
            let _ = cr.fill();
        } else {
            stroke_rect(cr, w, h, 2.0, INK);
        }
    });
    a
}

/// The radio square of a disk row.
pub fn radio(selected: bool) -> gtk::DrawingArea {
    let a = gtk::DrawingArea::new();
    a.set_content_width(20);
    a.set_content_height(20);
    a.set_valign(gtk::Align::Start);
    a.set_draw_func(move |_, cr, w, h| {
        let (w, h) = (w as f64, h as f64);
        stroke_rect(cr, w, h, 2.0, INK);
        if selected {
            rgb(cr, INK);
            cr.rectangle(4.0, 4.0, w - 8.0, h - 8.0);
            let _ = cr.fill();
        }
    });
    a
}

/// The headline: Apple Garamond was ITC Garamond condensed to 80%, so it is set at 125% size and squeezed back.
/// Pango cannot squeeze, so the line is drawn through a cairo scale. Right-anchored by the caller.
pub fn statement(s: &str, px: f64) -> gtk::DrawingArea {
    const SQUEEZE: f64 = 0.8;
    let area = gtk::DrawingArea::new();
    let layout = area.create_pango_layout(Some(s));
    layout.set_attributes(Some(&attrs(Face::Voice, px * 1.25, false, INK)));
    let (pw, ph) = layout.pixel_size();
    area.set_content_width((pw as f64 * SQUEEZE).ceil() as i32 + 4);
    area.set_content_height(ph + 4);
    area.set_draw_func(move |_, cr, _, _| {
        cr.scale(SQUEEZE, 1.0);
        rgb(cr, INK);
        cr.move_to(0.0, 0.0);
        pangocairo::functions::show_layout(cr, &layout);
    });
    area
}

const MARK_RING: &str = "M4 1h5v1h2v2h1v5h-1v2h-2v1H4v-1H2V9H1V4h1V2h2zm0 2v1H3v5h1v1h5V9h1V4H9V3z";
const MARK_BLADE: &str = "M11 0h2v2h-1v1h-1v1h-1v1H9v1H8v1H7v1H6v1H5v1H4v1H3v1H2v1H0v-2h1v-1h1V9h1V8h1V7h1V6h1V5h1V4h1V3h1V2h1V1h1z";

fn svg_path(cr: &cairo::Context, d: &str, s: f64) {
    let (mut cur, mut start) = ((0.0f64, 0.0f64), (0.0f64, 0.0f64));
    let mut cmd = 'M';
    let mut nums: Vec<f64> = Vec::new();
    let mut tok = String::new();
    let flush = |cr: &cairo::Context, cmd: char, nums: &mut Vec<f64>, cur: &mut (f64, f64), start: &mut (f64, f64)| {
        match cmd {
            'M' | 'm' | 'L' | 'l' => {
                let mut i = 0;
                while i + 1 < nums.len() {
                    let rel = cmd == 'm' || cmd == 'l';
                    let pt = ((if rel { cur.0 } else { 0.0 }) + nums[i], (if rel { cur.1 } else { 0.0 }) + nums[i + 1]);
                    if matches!(cmd, 'M' | 'm') && i == 0 {
                        cr.move_to(pt.0 * s, pt.1 * s);
                        *start = pt;
                    } else {
                        cr.line_to(pt.0 * s, pt.1 * s);
                    }
                    *cur = pt;
                    i += 2;
                }
            }
            'H' | 'h' => {
                for n in nums.iter() {
                    cur.0 = if cmd == 'h' { cur.0 + n } else { *n };
                    cr.line_to(cur.0 * s, cur.1 * s);
                }
            }
            'V' | 'v' => {
                for n in nums.iter() {
                    cur.1 = if cmd == 'v' { cur.1 + n } else { *n };
                    cr.line_to(cur.0 * s, cur.1 * s);
                }
            }
            'Z' | 'z' => {
                cr.close_path();
                *cur = *start;
            }
            _ => {}
        }
        nums.clear();
    };
    for ch in d.chars() {
        if ch.is_ascii_alphabetic() {
            if let Ok(v) = tok.parse::<f64>() {
                nums.push(v);
            }
            tok.clear();
            flush(cr, cmd, &mut nums, &mut cur, &mut start);
            cmd = ch;
            if ch == 'Z' || ch == 'z' {
                flush(cr, cmd, &mut nums, &mut cur, &mut start);
            }
        } else if ch == ' ' || ch == ',' {
            if let Ok(v) = tok.parse::<f64>() {
                nums.push(v);
            }
            tok.clear();
        } else if ch == '-' {
            if let Ok(v) = tok.parse::<f64>() {
                nums.push(v);
            }
            tok = "-".into();
        } else {
            tok.push(ch);
        }
    }
    if let Ok(v) = tok.parse::<f64>() {
        nums.push(v);
    }
    flush(cr, cmd, &mut nums, &mut cur, &mut start);
}

/// The brand mark (13 px grid): a ring cut by a red blade.
pub fn pixel_mark(size: i32) -> gtk::DrawingArea {
    let a = gtk::DrawingArea::new();
    a.set_content_width(size);
    a.set_content_height(size);
    a.set_draw_func(|_, cr, w, _| {
        let s = w as f64 / 13.0;
        cr.set_fill_rule(cairo::FillRule::EvenOdd);
        svg_path(cr, MARK_RING, s);
        rgb(cr, INK);
        let _ = cr.fill();
        cr.set_fill_rule(cairo::FillRule::Winding);
        svg_path(cr, MARK_BLADE, s);
        rgb(cr, BLADE);
        let _ = cr.fill();
    });
    a
}
