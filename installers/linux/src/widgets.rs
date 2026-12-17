//! The design's parts (apps/shared/DESIGN.md): tokens, type scale, pixel art, notices, chips, ticks, fields, the stepping
//! progress bar, the Details disclosure, drive cards and the modal dialog.

use gtk::cairo;
use gtk::glib;
use gtk::pango;
use gtk::prelude::*;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;

// ---------------------------------------------------------------- tokens (DESIGN.md 2.1)

pub const DESK: u32 = 0xD1D1D2;
pub const PAPER: u32 = 0xFFFFFF;
pub const INK: u32 = 0x111111;
pub const INK2: u32 = 0x3A3A3C;
pub const MUTED: u32 = 0x55555A;
pub const LINE: u32 = 0xBDBDBF;
pub const PALE: u32 = 0xEFEFF0;
pub const RED: u32 = 0xD7191F;
#[allow(dead_code)]
pub const RED_DARK: u32 = 0xAB1016;
#[allow(dead_code)]
pub const ON_RED: u32 = 0xFFF6F3;
pub const WORKS: u32 = 0xC6F04E;
pub const WORKS_INK: u32 = 0x141A04;
pub const NO: u32 = 0x4C070B;
pub const NO_INK: u32 = 0xFFDAD6;

// ---------------------------------------------------------------- type scale (2.3)

pub const SYS_BRAND: f64 = 21.0;
pub const SYS_CAPTION: f64 = 18.0;
pub const SYS_BODY: f64 = 16.0;
pub const SYS_LABEL: f64 = 15.0;
pub const SYS_SMALL: f64 = 14.0;
pub const V_HEADLINE: f64 = 52.0;
pub const V_HEADLINE_SMALL: f64 = 38.0;
pub const V_LEAD: f64 = 34.0;
pub const V_STATE: f64 = 30.0;
pub const V_ITEM: f64 = 24.0;
pub const V_TITLE: f64 = 22.0;
pub const V_BODY: f64 = 20.0;
pub const V_SMALL: f64 = 18.0;
pub const MONO: f64 = 12.0;

/// Set once at start when the desktop asks for high contrast: `line` is swapped for `ink` (DESIGN.md 8, 9.3).
static HIGH_CONTRAST: AtomicBool = AtomicBool::new(false);

pub fn set_high_contrast(on: bool) {
    HIGH_CONTRAST.store(on, Ordering::Relaxed);
}

pub fn high_contrast() -> bool {
    HIGH_CONTRAST.load(Ordering::Relaxed)
}

fn line_color() -> u32 {
    if high_contrast() { INK } else { LINE }
}

#[derive(Clone, Copy, PartialEq)]
pub enum Face {
    /// Pixelify Sans: what the system says (titles, buttons, chips, labels)
    Sys,
    /// EB Garamond Cond: what we say
    Voice,
    /// Martian Mono: ids and paths
    Mono,
}

fn family(f: Face) -> &'static str {
    match f {
        Face::Sys => "Pixelify Sans",
        Face::Voice => "EB Garamond Cond",
        Face::Mono => "Martian Mono, Martian Mono SemiExpanded",
    }
}

/// Text that needs a non-Latin fallback font gets the taller line (DESIGN.md 9.7).
fn needs_tall_lines(s: &str) -> bool {
    s.chars().any(|c| (c as u32) >= 0x250 && !(0x2000..=0x206F).contains(&(c as u32)) && !(0x25A0..=0x25FF).contains(&(c as u32)))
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

fn with_line_height(l: pango::AttrList, face: Face, px: f64, s: &str) -> pango::AttrList {
    if face == Face::Voice {
        let k = if needs_tall_lines(s) { 1.4 } else { 1.17 };
        l.insert(pango::AttrInt::new_line_height_absolute(((px * k).round() as i32) * pango::SCALE));
    }
    l
}

/// A wrapping, left-aligned label in one of the faces.
pub fn text(s: &str, face: Face, px: f64, bold: bool, color: u32) -> gtk::Label {
    let l = gtk::Label::builder().label(s).xalign(0.0).wrap(true).wrap_mode(pango::WrapMode::WordChar).build();
    l.set_attributes(Some(&with_line_height(attrs(face, px, bold, color), face, px, s)));
    l
}

pub fn set_text(l: &gtk::Label, s: &str, face: Face, px: f64, bold: bool, color: u32) {
    l.set_label(s);
    l.set_attributes(Some(&with_line_height(attrs(face, px, bold, color), face, px, s)));
}

/// Hides a decorative widget from screen readers.
pub fn hide_from_at(w: &impl IsA<gtk::Accessible>) {
    w.update_state(&[gtk::accessible::State::Hidden(true)]);
}

pub fn name_it(w: &impl IsA<gtk::Accessible>, label: &str) {
    w.update_property(&[gtk::accessible::Property::Label(label)]);
}

// ---------------------------------------------------------------- scale and snapping (2.4, 4)

/// The device scale of the widget's surface: fractional on Wayland (GTK 4.12 and later), whole on X11.
pub fn device_scale(w: &impl IsA<gtk::Widget>) -> f64 {
    let w = w.upcast_ref::<gtk::Widget>();
    let s = w.native().and_then(|n| n.surface()).map(|s| s.scale()).unwrap_or(0.0);
    if s >= 1.0 { s } else { w.scale_factor().max(1) as f64 }
}

/// Whole device pixels per art cell: `max(1, round(2 x scale))`.
pub fn cell_px(scale: f64) -> u32 {
    ((2.0 * scale).round() as u32).max(1)
}

/// How far to move the drawing so its origin lands on a whole device pixel.
fn snap(w: &gtk::Widget, scale: f64) -> (f64, f64) {
    let Some(root) = w.root() else { return (0.0, 0.0) };
    let Some(p) = w.compute_point(root.upcast_ref::<gtk::Widget>(), &gtk::graphene::Point::new(0.0, 0.0)) else { return (0.0, 0.0) };
    let off = |v: f32| {
        let d = v as f64 * scale;
        (d.round() - d) / scale
    };
    (off(p.x()), off(p.y()))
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

fn fill_rect(cr: &cairo::Context, x: f64, y: f64, w: f64, h: f64, color: u32) {
    rgb(cr, color);
    cr.rectangle(x, y, w, h);
    let _ = cr.fill();
}

/// A horizontal hairline: one device pixel of `line`, at every display scale.
pub fn hairline() -> gtk::DrawingArea {
    let a = gtk::DrawingArea::new();
    a.set_content_height(1);
    a.set_hexpand(true);
    hide_from_at(&a);
    a.set_draw_func(|a, cr, w, _| {
        let s = device_scale(a);
        let (_, dy) = snap(a.upcast_ref(), s);
        cr.set_antialias(cairo::Antialias::None);
        fill_rect(cr, 0.0, dy, w as f64, 1.0 / s, line_color());
    });
    a
}

// ---------------------------------------------------------------- artwork from the JSON grids (4)

pub struct Art {
    pub w: usize,
    pub h: usize,
    /// row-major, `None` is transparent
    pub cells: Vec<Option<u32>>,
}

impl Art {
    pub fn parse(json: &str) -> Art {
        let v: serde_json::Value = serde_json::from_str(json).expect("art json");
        let pal = v["palette"].as_object().expect("palette");
        let color = |c: char| pal.get(&c.to_string()).and_then(|x| x.as_str()).and_then(|s| u32::from_str_radix(s.trim_start_matches('#'), 16).ok());
        let rows: Vec<&str> = v["rows"].as_array().expect("rows").iter().filter_map(|r| r.as_str()).collect();
        let (w, h) = (v["width"].as_u64().unwrap() as usize, v["height"].as_u64().unwrap() as usize);
        assert_eq!(rows.len(), h);
        let mut cells = Vec::with_capacity(w * h);
        for r in &rows {
            assert_eq!(r.chars().count(), w);
            cells.extend(r.chars().map(|c| if c == '.' { None } else { color(c) }));
        }
        Art { w, h, cells }
    }
}

pub fn mark_art() -> &'static Art {
    static A: OnceLock<Art> = OnceLock::new();
    A.get_or_init(|| Art::parse(include_str!("../../../apps/shared/art/mark.json")))
}

pub fn welcome_art() -> &'static Art {
    static A: OnceLock<Art> = OnceLock::new();
    A.get_or_init(|| Art::parse(include_str!("../../../apps/shared/art/welcome.json")))
}

/// Paints the grid with every cell `cell` logical units wide, nearest neighbour only.
pub fn paint_art(cr: &cairo::Context, art: &Art, cell: f64) {
    let Ok(mut img) = cairo::ImageSurface::create(cairo::Format::ARgb32, art.w as i32, art.h as i32) else { return };
    let stride = img.stride() as usize;
    if let Ok(mut data) = img.data() {
        for (i, c) in art.cells.iter().enumerate() {
            let (x, y) = (i % art.w, i / art.w);
            let px = match c {
                Some(v) => 0xFF00_0000 | v,
                None => 0,
            };
            data[y * stride + x * 4..y * stride + x * 4 + 4].copy_from_slice(&px.to_ne_bytes());
        }
    }
    cr.save().ok();
    cr.scale(cell, cell);
    cr.set_antialias(cairo::Antialias::None);
    let _ = cr.set_source_surface(&img, 0.0, 0.0);
    cr.source().set_filter(cairo::Filter::Nearest);
    cr.source().set_extend(cairo::Extend::None);
    let _ = cr.paint();
    cr.restore().ok();
}

/// The grid at `cell_px(scale)` device pixels per cell; the widget resizes when the scale changes.
pub fn art_view(art: &'static Art, label: Option<&str>) -> gtk::DrawingArea {
    let a = gtk::DrawingArea::new();
    a.set_halign(gtk::Align::Start);
    a.set_valign(gtk::Align::Start);
    a.set_content_width(art.w as i32 * 2);
    a.set_content_height(art.h as i32 * 2);
    match label {
        Some(l) => {
            name_it(&a, l);
        }
        None => hide_from_at(&a),
    }
    a.set_draw_func(move |a, cr, _, _| {
        let s = device_scale(a);
        let cell = cell_px(s) as f64 / s;
        let (want_w, want_h) = ((art.w as f64 * cell).ceil() as i32, (art.h as f64 * cell).ceil() as i32);
        if a.content_width() != want_w || a.content_height() != want_h {
            let a2 = a.clone();
            glib::idle_add_local_once(move || {
                a2.set_content_width(want_w);
                a2.set_content_height(want_h);
            });
        }
        let (dx, dy) = snap(a.upcast_ref(), s);
        cr.translate(dx, dy);
        paint_art(cr, art, cell);
    });
    a
}

// ---------------------------------------------------------------- a clamp for body text (3)

mod clamp_imp {
    use gtk::glib;
    use gtk::prelude::*;
    use gtk::subclass::prelude::*;
    use std::cell::Cell;

    #[derive(Default)]
    pub struct Clamp {
        pub max: Cell<i32>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Clamp {
        const NAME: &'static str = "AnathemaClamp";
        type Type = super::Clamp;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for Clamp {
        fn dispose(&self) {
            while let Some(c) = self.obj().first_child() {
                c.unparent();
            }
        }
    }

    impl WidgetImpl for Clamp {
        fn request_mode(&self) -> gtk::SizeRequestMode {
            gtk::SizeRequestMode::HeightForWidth
        }

        fn measure(&self, orientation: gtk::Orientation, for_size: i32) -> (i32, i32, i32, i32) {
            let Some(child) = self.obj().first_child() else { return (0, 0, -1, -1) };
            let max = self.max.get();
            if orientation == gtk::Orientation::Horizontal {
                let (min, nat, a, b) = child.measure(orientation, for_size);
                (min.min(max), nat.min(max).max(min.min(max)), a, b)
            } else {
                let fs = if for_size < 0 { -1 } else { for_size.min(max) };
                child.measure(orientation, fs)
            }
        }

        fn size_allocate(&self, width: i32, height: i32, baseline: i32) {
            if let Some(child) = self.obj().first_child() {
                child.allocate(width.min(self.max.get()), height, baseline, None);
            }
        }
    }
}

glib::wrapper! {
    /// Holds one child no wider than `max` logical px, left aligned.
    pub struct Clamp(ObjectSubclass<clamp_imp::Clamp>) @extends gtk::Widget;
}

use gtk::subclass::prelude::ObjectSubclassIsExt;

/// Body text is capped at 640 px (about 70 characters) on wide windows.
pub fn clamped(child: &impl IsA<gtk::Widget>) -> Clamp {
    let c: Clamp = glib::Object::new();
    c.imp().max.set(640);
    child.set_parent(&c);
    c.set_hexpand(false);
    c
}

// ---------------------------------------------------------------- buttons and links (5.1, 5.2)

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    Plain,
    /// the ring, and the right-most button of its screen
    Primary,
    /// red fill, with the ring
    Danger,
    /// a primary with no ring (Agree)
    Quiet,
}

/// Pixelify Sans draws "fi" as "A". The stylesheet cannot turn that off for a label, an attribute can.
fn no_ligatures(l: &gtk::Label) {
    let a = pango::AttrList::new();
    a.insert(pango::AttrFontFeatures::new("liga=0, clig=0"));
    l.set_attributes(Some(&a));
}

pub fn btn(label: &str, kind: Kind) -> gtk::Button {
    let b = gtk::Button::with_label(label);
    if let Some(l) = b.child().and_downcast::<gtk::Label>() {
        no_ligatures(&l);
    }
    b.add_css_class("pbtn");
    b.set_valign(gtk::Align::Center);
    set_kind(&b, kind);
    b
}

pub fn set_kind(b: &gtk::Button, kind: Kind) {
    for c in ["ring", "danger"] {
        b.remove_css_class(c);
    }
    match kind {
        Kind::Primary => b.add_css_class("ring"),
        Kind::Danger => {
            b.add_css_class("ring");
            b.add_css_class("danger");
        }
        _ => {}
    }
    b.set_size_request(if matches!(kind, Kind::Primary | Kind::Danger) { 104 } else { 78 }, -1);
}

/// An underlined text button (Rescan, Details toggles, footer links).
pub fn link(label: &str) -> gtk::Button {
    let l = gtk::Label::new(Some(label));
    l.add_css_class("linklabel");
    no_ligatures(&l);
    let b = gtk::Button::new();
    b.set_child(Some(&l));
    b.add_css_class("pbtn");
    b.add_css_class("plain-link");
    b.set_halign(gtk::Align::Start);
    b.set_valign(gtk::Align::Center);
    b.set_size_request(-1, 28);
    name_it(&b, label);
    b
}

// ---------------------------------------------------------------- notice (5.3)

/// A bar, 12 of space, then text. Warning: red bar. Note: ink bar.
pub fn notice(warning: bool, children: &[&gtk::Widget]) -> gtk::Box {
    let b = gtk::Box::new(gtk::Orientation::Vertical, 4);
    b.add_css_class("notice");
    b.add_css_class(if warning { "notice-warn" } else { "notice-note" });
    b.set_valign(gtk::Align::Start);
    for c in children {
        b.append(*c);
    }
    b
}

pub fn notice_text(first: Option<&str>, body: &str) -> Vec<gtk::Widget> {
    let mut v: Vec<gtk::Widget> = Vec::new();
    if let Some(f) = first {
        v.push(text(f, Face::Sys, SYS_LABEL, true, INK).upcast());
    }
    v.push(clamped(&text(body, Face::Voice, V_BODY, false, INK2)).upcast());
    v
}

// ---------------------------------------------------------------- verdict chip (5.6)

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
            Verdict::Works => "Works",
            Verdict::Partly => "Partly",
            Verdict::NotYet => "Not yet",
            Verdict::Unknown => "Untested",
        }
    }

    pub fn spoken(self) -> &'static str {
        match self {
            Verdict::Works => "works",
            Verdict::Partly => "partly works",
            Verdict::NotYet => "not supported yet",
            Verdict::Unknown => "untested",
        }
    }

    fn class(self) -> &'static str {
        match self {
            Verdict::Works => "chip-works",
            Verdict::Partly => "chip-partly",
            Verdict::NotYet => "chip-no",
            Verdict::Unknown => "chip-untested",
        }
    }

    pub fn colors(self) -> (u32, u32) {
        match self {
            Verdict::Works => (WORKS, WORKS_INK),
            Verdict::Partly => (INK, PAPER),
            Verdict::NotYet => (NO, NO_INK),
            Verdict::Unknown => (PALE, INK2),
        }
    }
}

pub fn chip(v: Verdict) -> gtk::Label {
    let l = text(v.label(), Face::Sys, SYS_LABEL, true, v.colors().1);
    l.set_wrap(false);
    l.add_css_class("chip");
    l.add_css_class(v.class());
    l.set_halign(gtk::Align::End);
    l.set_valign(gtk::Align::Start);
    name_it(&l, v.spoken());
    l
}

// ---------------------------------------------------------------- step markers and checklist squares (3, 5.7)

/// 12 px marker: now (solid), done (8 px muted square), later (outline).
pub fn step_marker(state: i8) -> gtk::DrawingArea {
    let a = gtk::DrawingArea::new();
    a.set_content_width(12);
    a.set_content_height(12);
    a.set_valign(gtk::Align::Center);
    hide_from_at(&a);
    a.set_draw_func(move |_, cr, _, _| match state {
        0 => {
            fill_rect(cr, 0.0, 0.0, 12.0, 12.0, INK);
            stroke_rect(cr, 12.0, 12.0, 2.0, INK);
        }
        s if s < 0 => fill_rect(cr, 2.0, 2.0, 8.0, 8.0, MUTED),
        _ => {
            fill_rect(cr, 0.0, 0.0, 12.0, 12.0, DESK);
            stroke_rect(cr, 12.0, 12.0, 2.0, MUTED);
        }
    });
    a
}

/// An 8 px square: filled `ink` when done, 2 px outline when running.
pub fn square(size: i32, filled: bool) -> gtk::DrawingArea {
    let a = gtk::DrawingArea::new();
    a.set_content_width(size);
    a.set_content_height(size);
    a.set_valign(gtk::Align::Center);
    hide_from_at(&a);
    a.set_draw_func(move |_, cr, w, h| {
        let (w, h) = (w as f64, h as f64);
        if filled {
            fill_rect(cr, 0.0, 0.0, w, h, INK);
        } else {
            stroke_rect(cr, w, h, 2.0, INK);
        }
    });
    a
}

// ---------------------------------------------------------------- tick (5.4)

/// A 22 px square with a 3 px check, 12 to the label. The whole row is the control.
pub fn tick(label: &gtk::Label, active: bool) -> gtk::CheckButton {
    label.set_hexpand(true);
    label.set_valign(gtk::Align::Center);
    let c = gtk::CheckButton::new();
    c.add_css_class("tick");
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    let boxed = gtk::DrawingArea::new();
    boxed.set_content_width(22);
    boxed.set_content_height(22);
    boxed.set_valign(gtk::Align::Start);
    hide_from_at(&boxed);
    let weak = c.downgrade();
    boxed.set_draw_func(move |_, cr, w, h| {
        let (w, h) = (w as f64, h as f64);
        fill_rect(cr, 0.0, 0.0, w, h, PAPER);
        stroke_rect(cr, w, h, 2.0, INK);
        if weak.upgrade().is_some_and(|c| c.is_active()) {
            rgb(cr, INK);
            cr.set_line_width(3.0);
            cr.set_line_cap(cairo::LineCap::Butt);
            cr.move_to(5.0, 11.5);
            cr.line_to(9.5, 16.0);
            cr.line_to(17.0, 6.5);
            let _ = cr.stroke();
        }
    });
    row.append(&boxed);
    row.append(label);
    c.set_child(Some(&row));
    c.set_active(active);
    c.connect_toggled(move |_| boxed.queue_draw());
    c
}

// ---------------------------------------------------------------- field (5.5)

pub fn field(label: &str, entry: &impl IsA<gtk::Widget>) -> gtk::Box {
    let b = gtk::Box::new(gtk::Orientation::Vertical, 4);
    let l = text(label, Face::Sys, SYS_LABEL, false, MUTED);
    b.append(&l);
    entry.unparent();
    b.append(entry);
    name_it(entry.upcast_ref::<gtk::Widget>(), label);
    b
}

// ---------------------------------------------------------------- progress bar (5.7, 2.6)

pub struct Bar {
    pub area: gtk::DrawingArea,
    frac: Rc<Cell<Option<f64>>>,
    failed: Rc<Cell<bool>>,
    phase: Rc<Cell<u32>>,
    bucket: Cell<i32>,
}

pub fn reduce_motion() -> bool {
    gtk::Settings::default().map(|s| !s.is_gtk_enable_animations()).unwrap_or(false)
}

impl Bar {
    pub fn new(name: &str) -> Bar {
        let area = gtk::DrawingArea::builder().accessible_role(gtk::AccessibleRole::ProgressBar).build();
        area.set_content_height(24);
        area.set_hexpand(true);
        area.set_valign(gtk::Align::Start);
        name_it(&area, name);
        let frac: Rc<Cell<Option<f64>>> = Rc::new(Cell::new(None));
        let failed = Rc::new(Cell::new(false));
        let phase = Rc::new(Cell::new(0u32));
        let (f, fl, ph) = (frac.clone(), failed.clone(), phase.clone());
        area.set_draw_func(move |_, cr, w, h| {
            let (w, h) = (w as f64, h as f64);
            fill_rect(cr, 0.0, 0.0, w, h, PAPER);
            stroke_rect(cr, w, h, 2.0, INK);
            let (x0, y0, iw, ih) = (4.0, 4.0, w - 8.0, h - 8.0);
            let color = if fl.get() { RED } else { INK };
            match f.get() {
                Some(v) => fill_rect(cr, x0, y0, (iw * v.clamp(0.0, 1.0)).round(), ih, color),
                None => {
                    let bw = (iw * 0.2).round();
                    let x = if reduce_motion() { 0.0 } else { ((ph.get() as f64) * 8.0) % (iw + bw) - bw };
                    cr.rectangle(x0, y0, iw, ih);
                    cr.clip();
                    fill_rect(cr, x0 + x, y0, bw, ih, color);
                }
            }
        });
        let weak = area.downgrade();
        let (f2, ph2) = (frac.clone(), phase.clone());
        glib::timeout_add_local(std::time::Duration::from_millis(120), move || {
            let Some(a) = weak.upgrade() else { return glib::ControlFlow::Break };
            if f2.get().is_none() && a.is_mapped() && !reduce_motion() {
                ph2.set(ph2.get().wrapping_add(1));
                a.queue_draw();
            }
            glib::ControlFlow::Continue
        });
        let bar = Bar { area, frac, failed, phase, bucket: Cell::new(-1) };
        bar.set(None);
        bar
    }

    /// A bar that is full, for a finished step.
    pub fn finished(name: &str) -> gtk::DrawingArea {
        let b = Bar::new(name);
        b.set(Some(1.0));
        b.area
    }

    /// `None` is the stepping block. Screen readers hear the value at most every 10 percent.
    pub fn set(&self, v: Option<f64>) {
        self.frac.set(v);
        if v.is_none() {
            self.phase.set(0);
            self.bucket.set(-1);
        } else if let Some(v) = v {
            let pct = (v.clamp(0.0, 1.0) * 100.0).round();
            let b = (pct / 10.0).floor() as i32;
            if b != self.bucket.get() {
                self.bucket.set(b);
                self.area.update_property(&[
                    gtk::accessible::Property::ValueMin(0.0),
                    gtk::accessible::Property::ValueMax(100.0),
                    gtk::accessible::Property::ValueNow(pct),
                    gtk::accessible::Property::ValueText(&format!("{pct:.0} percent")),
                ]);
            }
        }
        self.area.queue_draw();
    }

    pub fn set_failed(&self, f: bool) {
        self.failed.set(f);
        self.area.queue_draw();
    }
}

// ---------------------------------------------------------------- Details disclosure (5.9)

/// A closed disclosure: a real button with a triangle and `Details`, then a mono box and `Copy details`.
pub fn details(body: &str, count: Option<usize>) -> gtk::Box {
    details_open(body, count, Rc::new(Cell::new(false)))
}

/// Like `details`, but the open state lives in `open`, so a rebuilt control keeps what the person chose.
pub fn details_open(body: &str, count: Option<usize>, open: Rc<Cell<bool>>) -> gtk::Box {
    let root = gtk::Box::new(gtk::Orientation::Vertical, 8);
    root.set_valign(gtk::Align::Start);
    let tri = gtk::Label::new(Some(if open.get() { "\u{25BE}" } else { "\u{25B8}" }));
    tri.add_css_class("linktri");
    let name = match count {
        Some(n) if n > 0 => format!("Details ({n} notes)"),
        _ => "Details".to_string(),
    };
    let word = gtk::Label::new(Some(&name));
    word.add_css_class("linklabel");
    let head = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    head.append(&tri);
    head.append(&word);
    let toggle = gtk::Button::new();
    toggle.set_child(Some(&head));
    toggle.add_css_class("pbtn");
    toggle.add_css_class("plain-link");
    toggle.set_halign(gtk::Align::Start);
    toggle.set_size_request(-1, 28);
    name_it(&toggle, &name);
    toggle.update_state(&[gtk::accessible::State::Expanded(Some(open.get()))]);

    let inner = gtk::Box::new(gtk::Orientation::Vertical, 8);
    inner.set_visible(open.get());
    let mono = text(body, Face::Mono, MONO, false, INK2);
    mono.set_selectable(true);
    mono.set_wrap_mode(pango::WrapMode::WordChar);
    let boxed = gtk::Box::new(gtk::Orientation::Vertical, 0);
    boxed.add_css_class("detailbox");
    boxed.append(&mono);
    inner.append(&boxed);
    let copy = link("Copy details");
    let text_owned = body.to_string();
    copy.connect_clicked(move |b| b.clipboard().set_text(&text_owned));
    inner.append(&copy);

    hide_from_at(&tri);
    let (i2, t2) = (inner.clone(), tri.clone());
    toggle.connect_clicked(move |b| {
        let now = !i2.is_visible();
        open.set(now);
        let open = now;
        i2.set_visible(open);
        t2.set_label(if open { "\u{25BE}" } else { "\u{25B8}" });
        b.update_state(&[gtk::accessible::State::Expanded(Some(open))]);
    });
    root.append(&toggle);
    root.append(&inner);
    root
}

// ---------------------------------------------------------------- drive card (5.11)

pub struct CardInfo<'a> {
    pub name: &'a str,
    pub meta: &'a str,
    pub reason: Option<&'a str>,
    pub selected: bool,
    pub available: bool,
    pub status: &'a str,
}

/// One drive. Available cards are radio buttons; unavailable ones are not controls at all.
pub fn drive_card(i: &CardInfo, on_pick: impl Fn() + 'static) -> gtk::Widget {
    let left = gtk::Box::new(gtk::Orientation::Vertical, 2);
    left.set_hexpand(true);
    left.append(&text(i.name, Face::Voice, V_ITEM, false, INK));
    left.append(&text(i.meta, Face::Sys, SYS_LABEL, false, INK2));
    if let Some(r) = i.reason {
        left.append(&text(r, Face::Voice, V_SMALL, false, MUTED));
    }
    let status = text(i.status, Face::Sys, SYS_BODY, true, if i.available { INK } else { MUTED });
    status.set_wrap(false);
    status.set_valign(gtk::Align::Center);
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    row.append(&left);
    row.append(&status);
    let spoken = format!(
        "{}, {}, {}",
        i.name,
        i.meta.replace("  /  ", ", "),
        if !i.available { format!("unavailable, {}", i.reason.unwrap_or("")) } else if i.selected { "selected".to_string() } else { "not selected".to_string() }
    );
    if i.available {
        let b = gtk::Button::builder().accessible_role(gtk::AccessibleRole::Radio).build();
        b.set_child(Some(&row));
        b.add_css_class("card");
        if i.selected {
            b.add_css_class("selected");
        }
        name_it(&b, &spoken);
        b.update_state(&[gtk::accessible::State::Checked(if i.selected { gtk::AccessibleTristate::True } else { gtk::AccessibleTristate::False })]);
        b.connect_clicked(move |_| on_pick());
        for c in [row.upcast_ref::<gtk::Widget>()] {
            hide_from_at(c);
        }
        b.upcast()
    } else {
        let b = gtk::Box::builder().accessible_role(gtk::AccessibleRole::ListItem).build();
        b.add_css_class("card");
        b.add_css_class("unavailable");
        b.append(&row);
        name_it(&b, &spoken);
        b.upcast()
    }
}

// ---------------------------------------------------------------- numbered steps (5.12)

pub fn numbered_steps(steps: &[String]) -> gtk::Box {
    let list = gtk::Box::new(gtk::Orientation::Vertical, 12);
    for (i, t) in steps.iter().enumerate() {
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        let n = text(&format!("{:02}", i + 1), Face::Sys, SYS_BODY, true, MUTED);
        n.set_wrap(false);
        n.set_size_request(32, -1);
        n.set_valign(gtk::Align::Start);
        hide_from_at(&n);
        row.append(&n);
        let l = text(t, Face::Voice, V_BODY, false, INK);
        l.set_hexpand(true);
        name_it(&row, &format!("Step {}. {}", i + 1, t));
        row.append(&clamped(&l));
        list.append(&row);
    }
    list
}

// ---------------------------------------------------------------- the window panel and its title bar (2.7)

/// The title bar: 35 px of paper, six 1 px rules with 3 px between, the caption on a plate, a 2 px line under it.
pub fn title_bar(caption: &gtk::Label) -> gtk::Overlay {
    let rules = gtk::DrawingArea::new();
    rules.set_content_height(35);
    rules.set_hexpand(true);
    hide_from_at(&rules);
    rules.set_draw_func(|a, cr, w, h| {
        let s = device_scale(a);
        let (_, dy) = snap(a.upcast_ref(), s);
        cr.set_antialias(cairo::Antialias::None);
        let top = ((h as f64 - 21.0) / 2.0).floor();
        for i in 0..6 {
            // each rule is one device pixel tall at every scale
            let y = ((top + 4.0 * i as f64) * s).round() / s;
            fill_rect(cr, 6.0, y + dy, w as f64 - 12.0, 1.0 / s, INK);
        }
    });
    caption.set_wrap(false);
    caption.add_css_class("caption");
    caption.set_halign(gtk::Align::Center);
    caption.set_valign(gtk::Align::Center);
    hide_from_at(caption);
    let o = gtk::Overlay::new();
    o.add_css_class("wintitle");
    o.set_child(Some(&rules));
    o.add_overlay(caption);
    o
}

// ---------------------------------------------------------------- modal dialog (5.13)

pub struct DlgButton {
    pub label: String,
    pub kind: Kind,
    pub act: Box<dyn Fn()>,
}

pub fn dlg_button(label: &str, kind: Kind, act: impl Fn() + 'static) -> DlgButton {
    DlgButton { label: label.into(), kind, act: Box::new(act) }
}

/// A modal window in the panel style. The safe choice is the last button: it is the default and takes focus.
/// `scrim` is shown over the window behind while it is open. Escape closes it unless `must_answer`.
pub fn dialog(parent: &gtk::ApplicationWindow, scrim: &gtk::Widget, title: &str, body: Vec<gtk::Widget>, buttons: Vec<DlgButton>, must_answer: bool) -> gtk::Window {
    let win = gtk::Window::builder().transient_for(parent).modal(true).decorated(false).resizable(false).title(title).accessible_role(gtk::AccessibleRole::Dialog).build();
    win.add_css_class("dialogwin");
    if high_contrast() {
        win.add_css_class("hc");
    }
    win.set_default_size(520, -1);
    let panel = gtk::Box::new(gtk::Orientation::Vertical, 12);
    panel.add_css_class("dlg");
    let t = text(title, Face::Sys, SYS_BRAND, true, INK);
    t.set_wrap(true);
    panel.append(&t);
    for b in &body {
        panel.append(b);
    }
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    row.set_halign(gtk::Align::End);
    row.set_margin_top(8);
    let last = buttons.len().saturating_sub(1);
    let mut safe: Option<gtk::Button> = None;
    for (i, d) in buttons.into_iter().enumerate() {
        let b = btn(&d.label, d.kind);
        let (w2, act) = (win.clone(), d.act);
        b.connect_clicked(move |_| {
            w2.close();
            act();
        });
        if i == last {
            safe = Some(b.clone());
        }
        row.append(&b);
    }
    panel.append(&row);
    let outer = gtk::Box::new(gtk::Orientation::Vertical, 0);
    outer.add_css_class("dlgouter");
    outer.append(&panel);
    win.set_child(Some(&outer));
    if let Some(s) = &safe {
        win.set_default_widget(Some(s));
    }
    let keys = gtk::EventControllerKey::new();
    let w3 = win.clone();
    keys.connect_key_pressed(move |_, k, _, _| {
        if k == gtk::gdk::Key::Escape && !must_answer {
            w3.close();
            glib::Propagation::Stop
        } else {
            glib::Propagation::Proceed
        }
    });
    win.add_controller(keys);
    let sc = scrim.clone();
    win.connect_close_request(move |_| {
        sc.set_visible(false);
        glib::Propagation::Proceed
    });
    scrim.set_visible(true);
    win.present();
    if let Some(s) = safe {
        s.grab_focus();
    }
    win
}

/// `ui` keeps the focus target of the last error panel here.
pub type FocusSlot = RefCell<Option<gtk::Widget>>;

#[cfg(test)]
mod tests {
    use super::*;

    fn lum(c: u32) -> f64 {
        let f = |v: u32| {
            let s = v as f64 / 255.0;
            if s <= 0.03928 { s / 12.92 } else { ((s + 0.055) / 1.055).powf(2.4) }
        };
        0.2126 * f((c >> 16) & 0xff) + 0.7152 * f((c >> 8) & 0xff) + 0.0722 * f(c & 0xff)
    }

    fn ratio(a: u32, b: u32) -> f64 {
        let (x, y) = (lum(a), lum(b));
        (x.max(y) + 0.05) / (x.min(y) + 0.05)
    }

    /// DESIGN.md 2.1: every text pair reaches 4.5 to 1.
    #[test]
    fn text_pairs_reach_4_5() {
        for (name, fg, bg) in [
            ("ink on paper", INK, PAPER),
            ("ink2 on paper", INK2, PAPER),
            ("muted on paper", MUTED, PAPER),
            ("muted on desk", MUTED, DESK),
            ("ink on pale", INK, PALE),
            ("muted on pale", MUTED, PALE),
            ("red on paper", RED, PAPER),
            ("on-red on red", ON_RED, RED),
            ("works-ink on works", WORKS_INK, WORKS),
            ("no-ink on no", NO_INK, NO),
            ("paper on ink", PAPER, INK),
            ("ink2 on pale", INK2, PALE),
        ] {
            assert!(ratio(fg, bg) >= 4.5, "{name}: {:.2}", ratio(fg, bg));
        }
    }

    /// The pixels painted at a whole cell size are the grid, cell for cell (S1).
    #[test]
    fn art_paints_its_grid() {
        for art in [mark_art(), welcome_art()] {
            for cell in [1usize, 2, 4, 6] {
                let (w, h) = (art.w * cell, art.h * cell);
                let mut surf = cairo::ImageSurface::create(cairo::Format::ARgb32, w as i32, h as i32).unwrap();
                {
                    let cr = cairo::Context::new(&surf).unwrap();
                    paint_art(&cr, art, cell as f64);
                }
                surf.flush();
                let stride = surf.stride() as usize;
                let data = surf.data().unwrap();
                for y in 0..h {
                    for x in 0..w {
                        let px = u32::from_ne_bytes(data[y * stride + x * 4..y * stride + x * 4 + 4].try_into().unwrap());
                        let want = match art.cells[(y / cell) * art.w + x / cell] {
                            Some(c) => 0xFF00_0000 | c,
                            None => 0,
                        };
                        assert_eq!(px, want, "{}x{} cell {cell} at {x},{y}", art.w, art.h);
                    }
                }
            }
        }
    }

    #[test]
    fn art_grids_match_the_design() {
        assert_eq!((mark_art().w, mark_art().h), (13, 13));
        assert_eq!((welcome_art().w, welcome_art().h), (64, 56));
        assert_eq!(cell_px(1.0), 2);
        assert_eq!(cell_px(1.25), 3);
        assert_eq!(cell_px(1.5), 3);
        assert_eq!(cell_px(2.0), 4);
        assert_eq!(cell_px(3.0), 6);
    }
}
