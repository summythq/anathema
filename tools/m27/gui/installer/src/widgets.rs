//! The components of apps/shared/DESIGN.md section 5, drawn for this toolkit, plus the ones this installer adds
//! in the same style (tools/m27/gui/DESIGN-GAPS-PROPOSAL.md). Every control tells the debug port where it is.

use crate::model::Support;
use crate::theme::*;
use egui::{pos2, vec2, Align, Color32, CornerRadius, CursorIcon, FontFamily, FontId, Id, Layout, Rect, Response, RichText, Sense, Shape, Stroke, StrokeKind, Ui, UiBuilder, Vec2};
use serde::Serialize;

// ---- what is on the screen, for the debug port and tests -----------------------------------------------------
#[derive(Clone, Debug, Serialize)]
pub struct WidgetInfo {
    pub kind: &'static str,
    pub label: String,
    /// in pixels of the screen
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub enabled: bool,
    pub focused: bool,
}

#[derive(Clone, Default)]
pub struct Registry(pub Vec<WidgetInfo>);

fn registry_id() -> Id {
    Id::new("anathema-widget-registry")
}

pub fn registry_take(ctx: &egui::Context) -> Vec<WidgetInfo> {
    ctx.data_mut(|d| std::mem::take(&mut d.get_temp_mut_or_default::<Registry>(registry_id()).0))
}

fn register(ui: &Ui, kind: &'static str, label: &str, rect: Rect, enabled: bool, focused: bool) {
    if !ui.is_rect_visible(rect) {
        return;
    }
    let ppp = ui.ctx().pixels_per_point();
    let info = WidgetInfo { kind, label: label.to_string(), x: rect.min.x * ppp, y: rect.min.y * ppp, w: rect.width() * ppp, h: rect.height() * ppp, enabled, focused };
    ui.ctx().data_mut(|d| d.get_temp_mut_or_default::<Registry>(registry_id()).0.push(info));
}

/// True while the keyboard is what the user steers with: only then is the focus ring drawn (2.5).
pub fn keyboard_mode(ctx: &egui::Context) -> bool {
    ctx.data(|d| d.get_temp::<bool>(Id::new("anathema-kbd")).unwrap_or(false))
}

pub fn track_keyboard_mode(ctx: &egui::Context) {
    use egui::Key;
    let (keys, pointer) = ctx.input(|i| {
        let keys = i.events.iter().any(|e| matches!(e, egui::Event::Key { key: Key::Tab | Key::ArrowDown | Key::ArrowUp | Key::ArrowLeft | Key::ArrowRight, pressed: true, .. }));
        (keys, i.pointer.any_pressed())
    });
    if keys {
        ctx.data_mut(|d| d.insert_temp(Id::new("anathema-kbd"), true));
    } else if pointer {
        ctx.data_mut(|d| d.insert_temp(Id::new("anathema-kbd"), false));
    }
}

// ---- whole pixels ------------------------------------------------------------------------------------------------
/// `n` layout points as a whole number of device pixels (at least one), in points again. Borders, rules and the
/// art's cells go through this, so they stay hard at every scale.
pub fn px(ui: &Ui, n: f32) -> f32 {
    let ppp = ui.ctx().pixels_per_point();
    (n * ppp).round().max(1.0) / ppp
}

/// A hairline: one device pixel whatever the scale (2.4).
pub fn hair(ui: &Ui) -> f32 {
    1.0 / ui.ctx().pixels_per_point()
}

pub fn snap(ui: &Ui, v: f32) -> f32 {
    let ppp = ui.ctx().pixels_per_point();
    (v * ppp).round() / ppp
}

pub fn snap_rect(ui: &Ui, r: Rect) -> Rect {
    Rect::from_min_max(pos2(snap(ui, r.min.x), snap(ui, r.min.y)), pos2(snap(ui, r.max.x), snap(ui, r.max.y)))
}

/// The 2.5 focus ring: 2 px red, 3 px outside the control (and outside its ring), the same corner shape.
fn focus_ring(ui: &Ui, rect: Rect, radius: u8, gap: f32, r: &Response) {
    if r.has_focus() && keyboard_mode(ui.ctx()) {
        let out = gap + BORDER;
        let rad = if radius == 0 { 0 } else { radius.saturating_add(out as u8) };
        ui.painter().rect_stroke(rect.expand(out), CornerRadius::same(rad), Stroke::new(BORDER, RED), StrokeKind::Inside);
    }
}

// ---- text ------------------------------------------------------------------------------------------------
pub fn text(ui: &mut Ui, t: Type, color: Color32, s: impl Into<String>) -> Response {
    ui.add(egui::Label::new(RichText::new(s).font(font(t)).color(color).line_height(Some(leading(t)))).wrap())
}

pub fn text_nowrap(ui: &mut Ui, t: Type, color: Color32, s: impl Into<String>) -> Response {
    ui.add(egui::Label::new(RichText::new(s).font(font(t)).color(color)).truncate())
}

/// Sentences never run wider than about seventy characters (section 3).
pub fn para(ui: &mut Ui, t: Type, color: Color32, s: impl Into<String>) -> Response {
    let w = ui.available_width().min(TEXT_W);
    ui.allocate_ui_with_layout(vec2(w, 0.0), Layout::top_down(Align::Min), |ui| text(ui, t, color, s)).inner
}

pub fn rule(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), hair(ui)), Sense::hover());
    ui.painter().rect_filled(snap_rect(ui, rect), 0, LINE);
}

// ---- buttons (5.1) ---------------------------------------------------------------------------------------
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Btn {
    /// the default action: it wears the ring. One a screen, the right-most.
    Primary,
    Plain,
    /// erases: red. It never wears the ring here: beside it the safe choice is the default (5.13)
    Danger,
}

pub fn button(ui: &mut Ui, kind: Btn, label: &str, enabled: bool) -> Response {
    let galley = ui.painter().layout_no_wrap(label.to_string(), font(Type::SysButton), INK);
    let ring = kind == Btn::Primary;
    let w = (galley.size().x + 2.0 * S16 + 2.0 * BORDER).max(if kind == Btn::Primary { 104.0 } else { 78.0 });
    // the ring is part of the button's place in the layout: 2 px of paper and 3 px of ink around it
    let out = if ring { 5.0 } else { 0.0 };
    let (outer, r) = ui.allocate_exact_size(vec2(w + 2.0 * out, BUTTON_H + 2.0 * out), if enabled { Sense::click() } else { Sense::hover() });
    let rect = snap_rect(ui, outer.shrink(out));
    register(ui, "button", label, rect, enabled, r.has_focus());
    if ui.is_rect_visible(outer) {
        let down = enabled && r.is_pointer_button_down_on();
        let hot = enabled && r.hovered();
        let (fill, fg, border) = match (enabled, kind, down, hot) {
            (false, _, _, _) => (PALE, MUTED, LINE),
            (_, _, true, _) => (INK, PAPER, INK),
            (_, Btn::Danger, _, true) => (RED_DARK, ON_RED, INK),
            (_, Btn::Danger, _, false) => (RED, ON_RED, INK),
            (_, _, _, true) => (PALE, INK, INK),
            _ => (PAPER, INK, INK),
        };
        if ring {
            ui.painter().rect(rect.expand(5.0), CornerRadius::same(RADIUS_RING), PAPER, Stroke::new(3.0_f32, if enabled { INK } else { LINE }), StrokeKind::Inside);
        }
        ui.painter().rect(rect, CornerRadius::same(RADIUS_BUTTON), fill, Stroke::new(BORDER, border), StrokeKind::Inside);
        // 6 above and 8 below: the pixel face sits a point high in its line
        let p = pos2(snap(ui, rect.center().x - galley.size().x / 2.0), snap(ui, rect.center().y - galley.size().y / 2.0 - 1.0));
        ui.painter().galley_with_override_text_color(p, galley, fg);
        focus_ring(ui, rect, if ring { RADIUS_RING } else { RADIUS_BUTTON }, if ring { 3.0 + 5.0 } else { 3.0 }, &r);
    }
    if enabled { r.on_hover_cursor(CursorIcon::PointingHand) } else { r }
}

/// A link (5.2): underlined system text. Also used for the menu bar's items.
pub fn link(ui: &mut Ui, label: &str) -> Response {
    link_styled(ui, label, true, true)
}

/// One line of a list to choose from: 34 px, the chosen one marked.
pub fn row(ui: &mut Ui, label: &str, selected: bool) -> Response {
    let (rect, r) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::click());
    register(ui, "row", label, rect, true, r.has_focus());
    if selected || r.hovered() || r.has_focus() {
        ui.painter().rect_filled(rect, 0, PALE);
    }
    ui.painter().text(pos2(rect.min.x + S12, rect.center().y - 1.0), egui::Align2::LEFT_CENTER, label, font(if selected { Type::SysBodyBold } else { Type::SysBody }), INK);
    if selected {
        ui.painter().text(pos2(rect.max.x - S16, rect.center().y - 1.0), egui::Align2::RIGHT_CENTER, "Selected", font(Type::SysLabelBold), INK);
    }
    r
}

/// A line of status text that is painted, not a control: listed for tests and the debug port all the same.
pub fn status(ui: &Ui, text: &str, rect: Rect) {
    register(ui, "status", text, rect, false, false);
}

/// The program's name at the left of the menu bar: bold, and a menu item like the others.
pub fn menu_title(ui: &mut Ui, label: &str) -> Response {
    let galley = ui.painter().layout_no_wrap(label.to_string(), font(Type::SysCaption), INK);
    let (rect, r) = ui.allocate_exact_size(vec2(galley.size().x + 2.0 * S4, 28.0), Sense::click());
    register(ui, "link", label, rect, true, r.has_focus());
    let c = if r.is_pointer_button_down_on() { RED } else { INK };
    ui.painter().galley_with_override_text_color(pos2(snap(ui, rect.min.x + S4), snap(ui, rect.center().y - galley.size().y / 2.0 - 1.0)), galley, c);
    focus_ring(ui, rect, 0, 1.0, &r);
    r.on_hover_cursor(CursorIcon::PointingHand)
}

pub fn link_styled(ui: &mut Ui, label: &str, underline: bool, enabled: bool) -> Response {
    let galley = ui.painter().layout_no_wrap(label.to_string(), font(Type::SysLabelBold), INK2);
    let (rect, r) = ui.allocate_exact_size(vec2(galley.size().x + 2.0 * S4, 28.0), if enabled { Sense::click() } else { Sense::hover() });
    register(ui, "link", label, rect, enabled, r.has_focus());
    let c = if !enabled { MUTED } else if r.is_pointer_button_down_on() { RED } else if r.hovered() { INK } else { INK2 };
    let p = pos2(snap(ui, rect.min.x + S4), snap(ui, rect.center().y - galley.size().y / 2.0 - 1.0));
    let (gw, gh) = (galley.size().x, galley.size().y);
    ui.painter().galley_with_override_text_color(p, galley, c);
    if underline {
        let y = snap(ui, p.y + gh - 1.0);
        ui.painter().rect_filled(Rect::from_min_size(pos2(p.x, y), vec2(gw, px(ui, 1.0))), 0, c);
    }
    focus_ring(ui, rect, 0, 1.0, &r);
    if enabled { r.on_hover_cursor(CursorIcon::PointingHand) } else { r }
}

// ---- notices (5.3, and the kit's 45 degree cut) ----------------------------------------------------------------
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    /// can hurt or block: the kit's hazard stripes down the left edge
    Warn,
    /// useful, calm, nothing is wrong: a 4 px ink bar
    Note,
}

/// Red and white stripes at 45 degrees. Nothing else in the system is striped at that angle.
pub fn hazard(ui: &Ui, rect: Rect) {
    let rect = snap_rect(ui, rect);
    let p = ui.painter().with_clip_rect(rect);
    p.rect_filled(rect, 0, PAPER);
    // 6 px bands measured across the stripe, so 6 x sqrt(2) along the edge
    let band = 6.0 * std::f32::consts::SQRT_2;
    let h = rect.height();
    let mut x = rect.min.x - h - band;
    while x < rect.max.x {
        p.add(Shape::convex_polygon(vec![pos2(x, rect.max.y), pos2(x + band, rect.max.y), pos2(x + band + h, rect.min.y), pos2(x + h, rect.min.y)], RED, Stroke::NONE));
        x += 2.0 * band;
    }
}

/// A notice. `title` is the plain message, `body` what to do next. Sentences we say: Garamond, never pixels.
pub fn notice<R>(ui: &mut Ui, tone: Tone, title: &str, body: &str, extra: impl FnOnce(&mut Ui) -> R) -> R {
    let width = ui.available_width();
    let bg = ui.painter().add(Shape::Noop);
    let (left, pad_y, right) = match tone {
        Tone::Warn => (24.0 + BORDER + S20, S12, S20),
        Tone::Note => (S4 + S12, 0.0, 0.0),
    };
    let inner = ui.allocate_ui_with_layout(vec2(width, 0.0), Layout::top_down(Align::Min), |ui| {
        egui::Frame::NONE.inner_margin(egui::Margin { left: left as i8, right: right as i8, top: pad_y as i8, bottom: pad_y as i8 }).show(ui, |ui| {
            ui.set_width(width - left - right);
            ui.spacing_mut().item_spacing.y = S4;
            if !title.is_empty() {
                text(ui, Type::Title, INK, title);
            }
            if !body.is_empty() {
                para(ui, if tone == Tone::Warn { Type::Small } else { Type::Body }, INK2, body);
            }
            extra(ui)
        })
        .inner
    });
    let rect = snap_rect(ui, inner.response.rect);
    match tone {
        Tone::Warn => {
            let p = ui.painter();
            p.set(bg, egui::epaint::RectShape::new(rect, 0, PAPER, Stroke::new(BORDER, INK), StrokeKind::Inside));
            let stripes = Rect::from_min_max(rect.min + vec2(BORDER, BORDER), pos2(rect.min.x + BORDER + 24.0, rect.max.y - BORDER));
            hazard(ui, stripes);
            ui.painter().rect_filled(Rect::from_min_max(pos2(stripes.max.x, rect.min.y), pos2(stripes.max.x + BORDER, rect.max.y)), 0, INK);
        }
        Tone::Note => {
            ui.painter().set(bg, egui::epaint::RectShape::filled(Rect::from_min_max(rect.min, pos2(rect.min.x + S4, rect.max.y)), 0, INK));
        }
    }
    inner.inner
}

/// A one-paragraph note whose words change while it is on the screen. It keeps the height of the longest of `others`, so
/// what is under it stays where it is.
pub fn notice_reserved(ui: &mut Ui, line: &str, others: &[&str]) {
    let width = (ui.available_width() - S4 - S12).min(TEXT_W);
    let rows = |ui: &Ui, s: &str| ui.painter().layout(s.to_string(), font(Type::Body), INK2, width).rows.len();
    let (now, most) = (rows(ui, line), others.iter().map(|s| rows(ui, s)).max().unwrap_or(0));
    notice(ui, Tone::Note, "", line, |_| {});
    ui.add_space(most.saturating_sub(now) as f32 * leading(Type::Body));
}

// ---- fields (5.5) and ticks (5.4) --------------------------------------------------------------------------------
pub struct Field<'a> {
    pub label: &'a str,
    pub hint: &'a str,
    /// its text is dots right now
    pub masked: bool,
    /// a password field, shown or not: the debug port never sees inside it
    pub secret: bool,
    /// the problem line under the field, in red; its height is reserved so nothing jumps
    pub problem: Option<&'a str>,
    pub help: Option<&'a str>,
    pub reserve: bool,
    pub width: f32,
}

impl<'a> Field<'a> {
    pub fn new(label: &'a str) -> Self {
        Field { label, hint: "", masked: false, secret: false, problem: None, help: None, reserve: true, width: 320.0 }
    }
    pub fn hint(mut self, h: &'a str) -> Self {
        self.hint = h;
        self
    }
    /// A password field; `masked` says whether its text is dots at the moment.
    pub fn password(mut self, masked: bool) -> Self {
        self.masked = masked;
        self.secret = true;
        self
    }
    pub fn error(mut self, e: Option<&'a str>) -> Self {
        self.problem = e;
        self
    }
    pub fn help(mut self, h: &'a str) -> Self {
        self.help = Some(h);
        self
    }
    pub fn no_line(mut self) -> Self {
        self.reserve = false;
        self
    }
    pub fn width(mut self, w: f32) -> Self {
        self.width = w;
        self
    }

    pub fn show(self, ui: &mut Ui, value: &mut String) -> Response {
        let width = self.width.min(ui.available_width());
        ui.allocate_ui_with_layout(vec2(width, 0.0), Layout::top_down(Align::Min), |ui| {
            ui.spacing_mut().item_spacing.y = S4;
            if !self.label.is_empty() {
                text_nowrap(ui, Type::SysLabel, MUTED, self.label);
            }
            let (rect, _) = ui.allocate_exact_size(vec2(width, FIELD_H), Sense::hover());
            let rect = snap_rect(ui, rect);
            ui.painter().rect(rect, 0, PAPER, Stroke::new(BORDER, INK), StrokeKind::Inside);
            let inner = rect.shrink2(vec2(10.0, 0.0));
            let edit = egui::TextEdit::singleline(value)
                .id(Id::new(("field", self.label)))
                .frame(egui::Frame::NONE)
                .password(self.masked)
                .hint_text(RichText::new(self.hint).color(MUTED).font(font(Type::SysBody)))
                .font(font(Type::SysBody))
                .text_color(INK)
                .margin(egui::Margin::ZERO)
                .vertical_align(Align::Center)
                .desired_width(inner.width());
            let r = ui.put(inner, edit);
            focus_ring(ui, rect, 0, 3.0, &r);
            register(ui, if self.secret { "password" } else { "field" }, self.label, rect, true, r.has_focus());
            // one line, always there, for the problem or the help
            let line = leading(Type::Small);
            let (lr, _) = ui.allocate_exact_size(vec2(width, if self.reserve || self.problem.is_some() || self.help.is_some() { line } else { 0.0 }), Sense::hover());
            let (s, c) = match (self.problem, self.help) {
                (Some(p), _) => (p, RED),
                (None, Some(h)) => (h, MUTED),
                _ => ("", MUTED),
            };
            if !s.is_empty() {
                let g = ui.painter().layout(s.to_string(), font(Type::Small), c, f32::INFINITY);
                ui.painter().galley(pos2(lr.min.x, lr.min.y), g, c);
            }
            r
        })
        .inner
    }
}

/// A tick (5.4): a 22 px square and its sentence; the whole row is the control.
pub fn tick(ui: &mut Ui, on: &mut bool, label: &str) -> Response {
    let galley = ui.painter().layout(label.to_string(), font(Type::Body), INK, (ui.available_width() - 22.0 - S12).max(80.0));
    let h = galley.size().y.max(22.0);
    let (rect, r) = ui.allocate_exact_size(vec2(22.0 + S12 + galley.size().x, h + S8), Sense::click());
    register(ui, "tick", label, rect, true, r.has_focus());
    let sq = snap_rect(ui, Rect::from_min_size(pos2(rect.min.x, rect.center().y - 11.0), Vec2::splat(22.0)));
    ui.painter().rect(sq, 0, PAPER, Stroke::new(BORDER, INK), StrokeKind::Inside);
    if *on {
        let s = Stroke::new(3.0_f32, INK);
        ui.painter().line_segment([sq.min + vec2(5.0, 11.0), sq.min + vec2(9.5, 16.0)], s);
        ui.painter().line_segment([sq.min + vec2(9.5, 16.0), sq.min + vec2(17.0, 6.0)], s);
    }
    ui.painter().galley(pos2(sq.max.x + S12, rect.center().y - galley.size().y / 2.0), galley, INK);
    focus_ring(ui, rect, 0, 3.0, &r);
    if r.clicked() {
        *on = !*on;
    }
    r.on_hover_cursor(CursorIcon::PointingHand)
}

/// A whole number on a line between two others: dragged, clicked, or moved with the arrow keys. True when it changed.
pub fn slider(ui: &mut Ui, label: &str, value: &mut u64, range: std::ops::RangeInclusive<u64>) -> bool {
    let (lo, hi) = (*range.start(), (*range.end()).max(*range.start()));
    let (rect, r) = ui.allocate_exact_size(vec2(ui.available_width(), 44.0), Sense::click_and_drag());
    register(ui, "slider", label, rect, true, r.has_focus());
    let (from, to, y) = (rect.min.x + 14.0, rect.max.x - 14.0, rect.min.y + 14.0);
    let before = *value;
    if let Some(at) = r.interact_pointer_pos() {
        *value = lo + (((at.x - from) / (to - from)).clamp(0.0, 1.0) as f64 * (hi - lo) as f64).round() as u64;
        r.request_focus();
    }
    if r.has_focus() {
        // the arrows are for the number, not for the way to the next control
        ui.memory_mut(|m| m.set_focus_lock_filter(r.id, egui::EventFilter { horizontal_arrows: true, ..Default::default() }));
        let (less, more) = ui.input(|i| (i.num_presses(egui::Key::ArrowLeft) as u64, i.num_presses(egui::Key::ArrowRight) as u64));
        *value = value.saturating_add(more).saturating_sub(less);
    }
    *value = (*value).clamp(lo, hi);
    let x = from + (to - from) * if hi > lo { (*value - lo) as f32 / (hi - lo) as f32 } else { 0.0 };
    ui.painter().rect_filled(snap_rect(ui, Rect::from_min_max(pos2(from, y - 2.0), pos2(to, y + 2.0))), 0, LINE);
    ui.painter().rect_filled(snap_rect(ui, Rect::from_min_max(pos2(from, y - 2.0), pos2(x, y + 2.0))), 0, INK);
    ui.painter().rect(snap_rect(ui, Rect::from_center_size(pos2(x, y), vec2(14.0, 24.0))), 0, PAPER, Stroke::new(BORDER, INK), StrokeKind::Inside);
    for (n, right) in [(lo, false), (hi, true)] {
        let g = ui.painter().layout_no_wrap(format!("{n} GB"), font(Type::SysLabel), INK2);
        ui.painter().galley(pos2(if right { rect.max.x - g.size().x } else { rect.min.x }, rect.max.y - g.size().y), g, INK2);
    }
    focus_ring(ui, rect, 0, 3.0, &r);
    r.on_hover_cursor(CursorIcon::PointingHand);
    *value != before
}

/// A choice that can't be taken now: the same line in grey, no button.
pub fn tick_off(ui: &mut Ui, label: &str) {
    let galley = ui.painter().layout(label.to_string(), font(Type::Body), MUTED, (ui.available_width() - 22.0 - S12).max(80.0));
    let h = galley.size().y.max(22.0);
    let (rect, _) = ui.allocate_exact_size(vec2(22.0 + S12 + galley.size().x, h + S8), Sense::hover());
    register(ui, "tick", label, rect, false, false);
    let sq = snap_rect(ui, Rect::from_min_size(pos2(rect.min.x, rect.center().y - 11.0), Vec2::splat(22.0)));
    ui.painter().rect(sq, 0, PAPER, Stroke::new(BORDER, LINE), StrokeKind::Inside);
    ui.painter().galley(pos2(sq.max.x + S12, rect.center().y - galley.size().y / 2.0), galley, MUTED);
}

// ---- chips (5.6; the kit gives them a 2 px border) ---------------------------------------------------------------
pub fn chip(ui: &mut Ui, s: Support) -> Rect {
    let (word, fill, fg, border) = match s {
        Support::Supported => ("Works", WORKS, WORKS_INK, INK),
        Support::Partial => ("Partly", PAPER, INK, INK),
        Support::Unsupported => ("Not yet", NO, NO_INK, NO),
        Support::Unknown => ("Untested", PALE, INK2, LINE),
    };
    chip_word(ui, word, fill, fg, border)
}

/// The badge of a status with another word on it.
pub fn chip_as(ui: &mut Ui, s: Support, word: &str) -> Rect {
    let (fill, fg, border) = match s {
        Support::Supported => (WORKS, WORKS_INK, INK),
        Support::Partial => (PAPER, INK, INK),
        Support::Unsupported => (NO, NO_INK, NO),
        Support::Unknown => (PALE, INK2, LINE),
    };
    chip_word(ui, word, fill, fg, border)
}

pub fn chip_word(ui: &mut Ui, word: &str, fill: Color32, fg: Color32, border: Color32) -> Rect {
    let galley = ui.painter().layout_no_wrap(word.to_string(), FontId::new(14.0, FontFamily::Name("sys-bold".into())), fg);
    let (rect, _) = ui.allocate_exact_size(galley.size() + vec2(2.0 * S12, 2.0 * 6.0), Sense::hover());
    let rect = snap_rect(ui, rect);
    ui.painter().rect(rect, 0, fill, Stroke::new(BORDER, border), StrokeKind::Inside);
    ui.painter().galley(pos2(snap(ui, rect.min.x + S12), snap(ui, rect.center().y - galley.size().y / 2.0 - 1.0)), galley, fg);
    rect
}

// ---- progress (5.7) --------------------------------------------------------------------------------------
/// The hard bar: 24 high with its border, a flat fill that grows with the value and does not ease. `None`
/// is the one moving thing in the system: a block a fifth of the bar wide that jumps 8 px every 120 ms.
pub fn progress(ui: &mut Ui, fraction: Option<f32>, failed: bool) -> Rect {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::hover());
    let rect = snap_rect(ui, rect);
    ui.painter().rect(rect, 0, PAPER, Stroke::new(BORDER, INK), StrokeKind::Inside);
    let trough = rect.shrink(BORDER + 2.0);
    let fill = if failed { RED } else { INK };
    match fraction {
        Some(f) => {
            let w = snap(ui, trough.width() * f.clamp(0.0, 1.0));
            if w > 0.0 {
                ui.painter().rect_filled(Rect::from_min_size(trough.min, vec2(w, trough.height())), 0, fill);
            }
        }
        None => {
            let t = ui.input(|i| i.time);
            let step = (t / 0.12).floor() as i64;
            let block = (trough.width() * 0.2).round();
            let span = trough.width() + block;
            let x = (step * 8).rem_euclid(span as i64) as f32 - block;
            let b = Rect::from_min_max(pos2((trough.min.x + x).max(trough.min.x), trough.min.y), pos2((trough.min.x + x + block).min(trough.max.x), trough.max.y));
            if b.width() > 0.0 {
                ui.painter().rect_filled(snap_rect(ui, b), 0, fill);
            }
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(120));
        }
    }
    rect
}

/// A wait: what is happening, in a sentence, the stepping bar, and how long it tends to take. Never a bare
/// spinner (section 6, common rules).
pub fn waiting(ui: &mut Ui, what: &str, how_long: &str) {
    text(ui, Type::Item, INK, what);
    progress(ui, None, false);
    if !how_long.is_empty() {
        text(ui, Type::Small, INK2, how_long);
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Mark {
    Done,
    Running,
    Later,
    Failed,
}

/// One line of a checklist: an 8 px square (filled when done, outlined when running), what the step is, and at
/// the right its count or time. The step's name is a sentence we say, so it is Garamond (kit); the numbers are
/// the machine's, so they are Pixelify.
/// `estimate`: the text on the right is a guess about the future ("about 4 minutes"), set lighter than a time that
/// was measured, so the two kinds never read as one column of facts.
pub fn check_row(ui: &mut Ui, mark: Mark, left: &str, right: &str, estimate: bool) {
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 26.0), Sense::hover());
    let c = pos2(row.min.x + 6.0, row.center().y);
    // Progress marks, the same as in the list of steps at the left: a tick for what is done, a solid block for what
    // is running, a small dot for what is ahead. Not boxes: nothing here is for ticking.
    let color = match mark {
        Mark::Done => {
            tick_mark(ui, c, MUTED);
            MUTED
        }
        Mark::Running => {
            ui.painter().rect_filled(snap_rect(ui, Rect::from_center_size(c, Vec2::splat(10.0))), 0, INK);
            INK
        }
        Mark::Failed => {
            ui.painter().rect_filled(snap_rect(ui, Rect::from_center_size(c, Vec2::splat(10.0))), 0, RED);
            INK
        }
        Mark::Later => {
            ui.painter().rect_filled(snap_rect(ui, Rect::from_center_size(c, Vec2::splat(4.0))), 0, MUTED);
            MUTED
        }
    };
    let lg = ui.painter().layout_no_wrap(left.to_string(), font(Type::Small), color);
    let left_end = row.min.x + 22.0 + lg.size().x;
    ui.painter().galley(pos2(row.min.x + 22.0, row.center().y - lg.size().y / 2.0), lg, color);
    if !right.is_empty() {
        let rg = ui.painter().layout_no_wrap(right.to_string(), font(Type::SysLabel), if estimate { MUTED } else { INK });
        let right_start = row.max.x - rg.size().x;
        ui.painter().galley(pos2(right_start, row.center().y - rg.size().y / 2.0 - 1.0), rg, if estimate { MUTED } else { INK });
        // a dotted leader from the step to its time: on a wide window the eye has a long way to go between the two,
        // and must not arrive a row too high or too low
        let y = snap(ui, row.center().y + 5.0);
        let u = px(ui, 1.0).max(1.0);
        let mut x = snap(ui, left_end + 10.0);
        while x < right_start - 10.0 {
            ui.painter().rect_filled(Rect::from_min_size(pos2(x, y), vec2(u * 2.0, u)), 0, LINE);
            x += 6.0;
        }
    }
}

/// A tick drawn in squares, centred on `c`: "done", in the system's own pixel manner.
pub fn tick_mark(ui: &Ui, c: egui::Pos2, color: Color32) {
    let u = px(ui, 2.0).max(2.0);
    let o = pos2(snap(ui, c.x - 6.0), snap(ui, c.y - 5.0));
    for (x, y) in [(0.0, 2.0), (1.0, 3.0), (2.0, 4.0), (3.0, 3.0), (4.0, 2.0), (5.0, 1.0), (6.0, 0.0)] {
        ui.painter().rect_filled(Rect::from_min_size(pos2(o.x + x * u * 0.85, o.y + y * u), vec2(u, u * 1.5)), 0, color);
    }
}

/// The closed disclosure of 5.9: a triangle and the underlined word. A real button.
pub fn details(ui: &mut Ui, label: &str, open: &mut bool) -> Response {
    let galley = ui.painter().layout_no_wrap(label.to_string(), font(Type::SysLabelBold), INK2);
    let (rect, r) = ui.allocate_exact_size(vec2(16.0 + galley.size().x + S4, 28.0), Sense::click());
    register(ui, "link", label, rect, true, r.has_focus());
    let c = if r.hovered() { INK } else { INK2 };
    let m = pos2(rect.min.x + 6.0, rect.center().y);
    let tri = if *open { vec![m + vec2(-4.0, -2.5), m + vec2(4.0, -2.5), m + vec2(0.0, 3.5)] } else { vec![m + vec2(-2.5, -4.0), m + vec2(3.5, 0.0), m + vec2(-2.5, 4.0)] };
    ui.painter().add(Shape::convex_polygon(tri, c, Stroke::NONE));
    let p = pos2(snap(ui, rect.min.x + 16.0), snap(ui, rect.center().y - galley.size().y / 2.0));
    let (gw, gh) = (galley.size().x, galley.size().y);
    ui.painter().galley_with_override_text_color(p, galley, c);
    ui.painter().rect_filled(Rect::from_min_size(pos2(p.x, snap(ui, p.y + gh - 1.0)), vec2(gw, px(ui, 1.0))), 0, c);
    focus_ring(ui, rect, 0, 1.0, &r);
    if r.clicked() {
        *open = !*open;
    }
    r.on_hover_cursor(CursorIcon::PointingHand)
}

// ---- cards (5.11) --------------------------------------------------------------------------------------------
/// A full-width choice: 2 px border (`line`, or `ink` when selected), square, `pale` when selected or under the
/// pointer. An unavailable card is not a button.
pub fn card<R>(ui: &mut Ui, id: impl std::hash::Hash, label: &str, selected: bool, enabled: bool, add: impl FnOnce(&mut Ui) -> R) -> (Response, R) {
    let id = Id::new(id);
    let width = ui.available_width();
    let bg = ui.painter().add(Shape::Noop);
    let inner = ui.allocate_ui_with_layout(vec2(width, 0.0), Layout::top_down(Align::Min), |ui| {
        egui::Frame::NONE.inner_margin(egui::Margin { left: 14, right: 14, top: 10, bottom: 12 }).show(ui, |ui| {
            ui.set_width(width - 28.0);
            add(ui)
        })
        .inner
    });
    let rect = snap_rect(ui, inner.response.rect);
    let r = ui.interact(rect, id, if enabled { Sense::click() } else { Sense::hover() });
    register(ui, "choice", label, rect, enabled, r.has_focus());
    let fill = if enabled && (selected || r.hovered()) { PALE } else { PAPER };
    ui.painter().set(bg, egui::epaint::RectShape::new(rect, 0, fill, Stroke::new(BORDER, if selected && enabled { INK } else { LINE }), StrokeKind::Inside));
    focus_ring(ui, rect, 0, 3.0, &r);
    let r = if enabled { r.on_hover_cursor(CursorIcon::PointingHand) } else { r };
    (r, inner.inner)
}

/// Numbered steps (5.12): `01`, `02` in a 32 px column, then the instruction.
pub fn numbered(ui: &mut Ui, n: usize, title: &str, body: &str) {
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        let (col, _) = ui.allocate_exact_size(vec2(32.0, leading(Type::Body)), Sense::hover());
        ui.painter().text(pos2(col.min.x, col.center().y), egui::Align2::LEFT_CENTER, format!("{n:02}"), font(Type::SysBodyBold), MUTED);
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            if !title.is_empty() {
                para(ui, Type::Body, INK, title);
            }
            if !body.is_empty() {
                para(ui, Type::Small, INK2, body);
            }
        });
    });
}

/// Wi-Fi strength as four bars: the bars say it, no colour does.
pub fn signal_bars(ui: &mut Ui, signal: u8) {
    let (rect, _) = ui.allocate_exact_size(vec2(22.0, 16.0), Sense::hover());
    let level = match signal {
        0..=24 => 1,
        25..=49 => 2,
        50..=74 => 3,
        _ => 4,
    };
    for k in 0..4 {
        let h = 4.0 + k as f32 * 4.0;
        let x = rect.min.x + k as f32 * 6.0;
        let bar = snap_rect(ui, Rect::from_min_max(pos2(x, rect.max.y - h), pos2(x + 4.0, rect.max.y)));
        if k < level {
            ui.painter().rect_filled(bar, 0, INK);
        } else {
            ui.painter().rect(bar, 0, PAPER, Stroke::new(px(ui, 1.0), LINE), StrokeKind::Inside);
        }
    }
}

// ---- windows (2.7, kit) ----------------------------------------------------------------------------------------
/// The striped title bar with its name on a paper plate. kit: 30 high, an ink rule every 5 px across a 19 px band.
pub fn title_bar(ui: &Ui, rect: Rect, caption: &str) {
    let p = ui.painter();
    p.rect_filled(rect, 0, PAPER);
    let one = px(ui, 1.0);
    for k in 0..4 {
        let y = snap(ui, rect.min.y + 6.0 + k as f32 * 5.0);
        p.rect_filled(Rect::from_min_max(pos2(rect.min.x + 6.0, y), pos2(rect.max.x - 6.0, y + one)), 0, INK);
    }
    let galley = p.layout_no_wrap(caption.to_string(), font(Type::SysCaption), INK);
    let plate = Rect::from_center_size(rect.center(), vec2(galley.size().x + 2.0 * S12, rect.height()));
    p.rect_filled(snap_rect(ui, plate), 0, PAPER);
    p.galley(pos2(snap(ui, plate.center().x - galley.size().x / 2.0), snap(ui, rect.center().y - galley.size().y / 2.0 - 1.0)), galley, INK);
    p.rect_filled(Rect::from_min_max(pos2(rect.min.x, rect.max.y), pos2(rect.max.x, rect.max.y + BORDER)), 0, INK);
}

/// A window on the desk: paper, a 2 px ink border, a hard 4 px shadow, a striped title bar. Returns the area
/// under the title bar.
pub fn window(ui: &Ui, rect: Rect, caption: &str) -> Rect {
    let rect = snap_rect(ui, rect);
    let p = ui.painter();
    p.rect_filled(rect.translate(vec2(SHADOW, SHADOW)), 0, INK);
    p.rect(rect, 0, PAPER, Stroke::new(BORDER, INK), StrokeKind::Inside);
    let inner = rect.shrink(BORDER);
    let bar = Rect::from_min_size(inner.min, vec2(inner.width(), TITLE_H));
    title_bar(ui, bar, caption);
    Rect::from_min_max(pos2(inner.min.x, bar.max.y + BORDER), inner.max)
}

/// A child area with its own layout that does not move the parent's cursor.
pub fn area(ui: &mut Ui, rect: Rect, layout: Layout) -> Ui {
    ui.new_child(UiBuilder::new().max_rect(rect).layout(layout))
}

/// A dialog (5.13): a window over the dimmed desk (ink at 40 percent, the only translucency in the system).
/// kit: its title is in a striped title bar like any other window.
pub fn modal<R>(ctx: &egui::Context, id: &str, caption: &str, width: f32, add: impl FnOnce(&mut Ui) -> R) -> R {
    let frame = egui::Frame::NONE
        .fill(PAPER)
        .stroke(Stroke::new(BORDER, INK))
        .shadow(egui::Shadow { offset: [SHADOW as i8, SHADOW as i8], blur: 0, spread: 0, color: INK });
    egui::Modal::new(Id::new(id))
        .frame(frame)
        .backdrop_color(Color32::from_rgba_unmultiplied(0x11, 0x11, 0x11, 102))
        .show(ctx, |ui| {
            let w = width.min(ui.ctx().content_rect().width() - 64.0);
            ui.set_width(w);
            ui.spacing_mut().item_spacing.y = 0.0;
            let (bar, _) = ui.allocate_exact_size(vec2(w, TITLE_H + BORDER), Sense::hover());
            title_bar(ui, Rect::from_min_size(bar.min, vec2(w, TITLE_H)), caption);
            egui::Frame::NONE.inner_margin(egui::Margin::same(S24 as i8)).show(ui, |ui| {
                ui.set_width(w - 2.0 * S24);
                ui.spacing_mut().item_spacing.y = S12;
                add(ui)
            })
            .inner
        })
        .inner
}

// ---- art (section 4): data, not code -------------------------------------------------------------------------
pub struct Art {
    pub width: usize,
    pub height: usize,
    rows: Vec<Vec<Option<Color32>>>,
}

impl Art {
    /// From apps/shared/art/*.json: a grid of palette letters, `.` transparent.
    pub fn parse(json: &str) -> Art {
        let v: serde_json::Value = serde_json::from_str(json).expect("art json");
        let hex = |s: &str| {
            let n = u32::from_str_radix(s.trim_start_matches('#'), 16).unwrap_or(0);
            Color32::from_rgb((n >> 16) as u8, (n >> 8) as u8, n as u8)
        };
        let palette: std::collections::HashMap<char, Color32> = v["palette"].as_object().map(|m| m.iter().filter_map(|(k, c)| Some((k.chars().next()?, hex(c.as_str()?)))).collect()).unwrap_or_default();
        let rows: Vec<Vec<Option<Color32>>> = v["rows"].as_array().map(|r| r.iter().map(|row| row.as_str().unwrap_or("").chars().map(|c| palette.get(&c).copied()).collect()).collect()).unwrap_or_default();
        Art { width: v["width"].as_u64().unwrap_or(0) as usize, height: rows.len(), rows }
    }

    /// The size it takes at `points` layout points per cell: a whole number of device pixels per cell, so the
    /// picture is a little bigger or smaller than nominal on odd scales, which is correct.
    pub fn size(&self, ui: &Ui, points: f32) -> Vec2 {
        let cell = px(ui, points);
        vec2(self.width as f32 * cell, self.height as f32 * cell)
    }

    /// Nearest neighbour only: every cell is a hard rectangle of whole device pixels.
    pub fn paint(&self, ui: &Ui, at: egui::Pos2, points: f32) {
        let cell = px(ui, points);
        let at = pos2(snap(ui, at.x), snap(ui, at.y));
        let p = ui.painter();
        for (y, row) in self.rows.iter().enumerate() {
            let mut x = 0;
            while x < row.len() {
                let Some(c) = row[x] else {
                    x += 1;
                    continue;
                };
                let mut end = x + 1;
                while end < row.len() && row[end] == Some(c) {
                    end += 1;
                }
                p.rect_filled(Rect::from_min_max(pos2(at.x + x as f32 * cell, at.y + y as f32 * cell), pos2(at.x + end as f32 * cell, at.y + (y + 1) as f32 * cell)), 0, c);
                x = end;
            }
        }
    }
}

pub fn mark() -> &'static Art {
    static A: std::sync::OnceLock<Art> = std::sync::OnceLock::new();
    A.get_or_init(|| Art::parse(include_str!("../../../../../apps/shared/art/mark.json")))
}

pub fn welcome_art() -> &'static Art {
    static A: std::sync::OnceLock<Art> = std::sync::OnceLock::new();
    A.get_or_init(|| Art::parse(include_str!("../../../../../apps/shared/art/welcome.json")))
}
