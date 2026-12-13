use crate::core;
use crate::session::{DiskInfo, Session};
use eframe::egui;
use std::sync::{Arc, Mutex};
use std::thread;

#[derive(Clone, Copy, PartialEq)]
enum Stage {
    Welcome,
    Check,
    License,
    Account,
    Build,
    Pick,
    Confirm,
    Writing,
    Done,
}

#[derive(Default)]
struct Shared {
    session: Session,
    running: bool,
    finished_exit: Option<i32>,
}

pub struct App {
    core_path: String,
    cache: String,
    out: String,
    stage: Stage,
    shared: Arc<Mutex<Shared>>,
    show_fixed: bool,
    different_pc: bool,
    user: String,
    pw1: String,
    pw2: String,
    selected: Option<DiskInfo>,
    confirm_text: String,
    agreed: bool,
    launched: bool,
    native: Arc<Mutex<Option<Vec<crate::session::CheckItem>>>>,
    detect_started: bool,
    disks: Arc<Mutex<Option<Vec<DiskInfo>>>>,
    disks_scanning: Arc<Mutex<bool>>,
}

impl App {
    pub fn new(core_path: String, cache: String, out: String) -> Self {
        Self {
            core_path,
            cache,
            out,
            stage: Stage::Welcome,
            shared: Arc::new(Mutex::new(Shared::default())),
            show_fixed: false,
            different_pc: false,
            user: String::new(),
            pw1: String::new(),
            pw2: String::new(),
            selected: None,
            confirm_text: String::new(),
            agreed: false,
            launched: false,
            native: Arc::new(Mutex::new(None)),
            detect_started: false,
            disks: Arc::new(Mutex::new(None)),
            disks_scanning: Arc::new(Mutex::new(false)),
        }
    }

    fn scan_disks(&mut self, ctx: &egui::Context) {
        {
            let mut busy = self.disks_scanning.lock().unwrap();
            if *busy {
                return;
            }
            *busy = true;
        }
        let disks = self.disks.clone();
        let busy = self.disks_scanning.clone();
        let ctx = ctx.clone();
        thread::spawn(move || {
            let found = crate::detect::disks();
            if let Ok(mut d) = disks.lock() {
                *d = Some(found);
            }
            if let Ok(mut b) = busy.lock() {
                *b = false;
            }
            ctx.request_repaint();
        });
    }

    fn start_detect(&mut self, ctx: &egui::Context) {
        if self.detect_started {
            return;
        }
        self.detect_started = true;
        let native = self.native.clone();
        let ctx = ctx.clone();
        thread::spawn(move || {
            let checks = crate::detect::checks();
            if let Ok(mut n) = native.lock() {
                *n = Some(checks);
            }
            ctx.request_repaint();
        });
    }

    fn running(&self) -> bool {
        self.shared.lock().map(|s| s.running).unwrap_or(false)
    }

    fn finished(&self) -> Option<i32> {
        self.shared.lock().ok().and_then(|s| s.finished_exit)
    }

    fn spawn(&mut self, ctx: &egui::Context, args: Vec<String>, password: Option<String>) {
        {
            let mut s = self.shared.lock().unwrap();
            s.session = Session::default();
            s.running = true;
            s.finished_exit = None;
        }
        let shared = self.shared.clone();
        let ctx = ctx.clone();
        let core_path = self.core_path.clone();
        thread::spawn(move || {
            let argref: Vec<&str> = args.iter().map(String::as_str).collect();
            let res = core::run(&core_path, &argref, password.as_deref(), |ev| {
                if let Ok(mut s) = shared.lock() {
                    s.session.apply(ev);
                }
                ctx.request_repaint();
            });
            let code = res.map(|o| o.exit_code).unwrap_or(-1);
            if let Ok(mut s) = shared.lock() {
                s.running = false;
                s.finished_exit = Some(code);
            }
            ctx.request_repaint();
        });
    }

    fn password_ok(&self) -> bool {
        let name_ok = self.user.chars().next().map(|c| c.is_ascii_alphabetic()).unwrap_or(false)
            && self.user.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
        name_ok && self.pw1.len() >= 4 && self.pw1 == self.pw2
    }
}

const RED: egui::Color32 = egui::Color32::from_rgb(176, 26, 30);
const INK: egui::Color32 = egui::Color32::from_rgb(2, 2, 2);
const TEXT: egui::Color32 = egui::Color32::from_rgb(214, 214, 220);

pub fn install_theme(ctx: &egui::Context) {
    let mut v = egui::Visuals::dark();
    v.panel_fill = INK;
    v.window_fill = INK;
    v.faint_bg_color = egui::Color32::from_rgb(20, 20, 24);
    v.extreme_bg_color = egui::Color32::from_rgb(16, 16, 19);
    v.override_text_color = Some(TEXT);
    v.hyperlink_color = egui::Color32::from_rgb(200, 90, 90);
    v.selection.bg_fill = egui::Color32::from_rgb(90, 24, 26);
    v.selection.stroke = egui::Stroke::new(1.0, RED);
    v.widgets.noninteractive.bg_stroke = egui::Stroke::new(1.0, egui::Color32::from_rgb(34, 34, 38));
    v.widgets.inactive.weak_bg_fill = egui::Color32::from_rgb(26, 26, 30);
    v.widgets.inactive.bg_fill = egui::Color32::from_rgb(30, 30, 34);
    v.widgets.hovered.weak_bg_fill = egui::Color32::from_rgb(60, 22, 24);
    v.widgets.hovered.bg_fill = egui::Color32::from_rgb(70, 24, 26);
    v.widgets.hovered.bg_stroke = egui::Stroke::new(1.0, RED);
    v.widgets.active.weak_bg_fill = RED;
    v.widgets.active.bg_fill = RED;
    v.widgets.active.bg_stroke = egui::Stroke::new(1.0, RED);
    ctx.set_visuals(v);

    let mut style = (*ctx.style()).clone();
    style.spacing.item_spacing = egui::vec2(9.0, 11.0);
    style.spacing.button_padding = egui::vec2(16.0, 9.0);
    style.spacing.window_margin = egui::Margin::same(0);
    ctx.set_style(style);
}

fn dark_frame(ctx: &egui::Context) -> egui::Frame {
    egui::Frame::central_panel(&ctx.style())
        .fill(INK)
        .inner_margin(egui::Margin::symmetric(28, 22))
}

fn red_rule(ui: &mut egui::Ui) {
    let w = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(egui::vec2(w, 2.0), egui::Sense::hover());
    ui.painter().rect_filled(rect, 0.0, RED);
}

fn slim_header(ui: &mut egui::Ui) {
    ui.add_space(2.0);
    ui.label(egui::RichText::new("A N A T H E M A").size(21.0).strong().color(egui::Color32::from_rgb(228, 228, 233)));
    ui.add_space(6.0);
    red_rule(ui);
    ui.add_space(14.0);
}

fn accent_button(ui: &mut egui::Ui, text: &str, enabled: bool) -> egui::Response {
    ui.add_enabled(
        enabled,
        egui::Button::new(egui::RichText::new(text).color(egui::Color32::WHITE).strong()).fill(RED),
    )
}

fn progress_bar(ui: &mut egui::Ui, s: &Session) {
    if let Some((id, title)) = &s.step {
        ui.label(format!("{title}  ({id})"));
    }
    if let Some((done, total, unit)) = &s.progress {
        let frac = if *total > 0 { *done as f32 / *total as f32 } else { 0.0 };
        ui.add(egui::ProgressBar::new(frac).show_percentage());
        ui.small(format!("{done} / {total} {unit}"));
    }
    if let Some((code, text, hint)) = &s.last_error {
        ui.colored_label(egui::Color32::LIGHT_RED, format!("Error [{code}]: {text}"));
        if !hint.is_empty() {
            ui.small(hint);
        }
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if self.running() {
            ctx.request_repaint();
        }
        egui::CentralPanel::default().frame(dark_frame(ctx)).show(ctx, |ui| {
            if self.stage != Stage::Welcome {
                slim_header(ui);
            }
            let stage = self.stage;
            match stage {
                Stage::Welcome => self.welcome(ui, ctx),
                Stage::Check => self.check(ui, ctx),
                Stage::License => self.license(ui, ctx),
                Stage::Account => self.account(ui, ctx),
                Stage::Build => self.build(ui, ctx),
                Stage::Pick => self.pick(ui, ctx),
                Stage::Confirm => self.confirm(ui, ctx),
                Stage::Writing => self.writing(ui, ctx),
                Stage::Done => self.done(ui),
            }
        });
    }
}

impl App {
    fn welcome(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        ui.add_space(20.0);
        ui.vertical_centered(|ui| {
            let w = ui.available_width().min(520.0);
            ui.add(egui::Image::new(egui::include_image!("../assets/banner.png")).max_width(w));
        });
        ui.add_space(22.0);
        ui.vertical_centered(|ui| {
            ui.label(
                egui::RichText::new(
                    "Boots macOS 27 on a regular PC. This downloads macOS from Apple, builds an \
                     installer stick and writes it. Early research software.",
                )
                .size(15.0),
            );
            ui.add_space(4.0);
            ui.hyperlink_to("Read the FAQ", "https://github.com/summythq/anathema/blob/main/FAQ.md");
        });
        self.start_detect(ctx);
        ui.add_space(26.0);
        ui.vertical_centered(|ui| {
            if accent_button(ui, "Begin", true).clicked() {
                self.stage = Stage::Check;
            }
        });
        ui.add_space(22.0);
        let cap = |ui: &mut egui::Ui, t: &str| {
            ui.label(egui::RichText::new(t).color(egui::Color32::from_rgb(150, 150, 156)).size(13.0));
            ui.add_space(5.0);
        };
        ui.columns(2, |cols| {
            cols[0].vertical_centered(|ui| {
                cap(ui, "Desktop");
                ui.add(egui::Image::new(egui::include_image!("../assets/desktop.png")).max_width(440.0));
            });
            cols[1].vertical_centered(|ui| {
                cap(ui, "Lock screen");
                ui.add(egui::Image::new(egui::include_image!("../assets/lockscreen.webp")).max_width(440.0));
            });
        });
        ui.add_space(16.0);
        });
    }

    fn check(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        self.start_detect(ctx);
        ui.label(egui::RichText::new("This PC").size(16.0).strong());
        ui.add_space(8.0);
        let native = self.native.lock().unwrap().clone();
        let blocks = match &native {
            None => {
                ui.add_space(6.0);
                ui.label("Detecting this PC…");
                false
            }
            Some(checks) => {
                egui::Grid::new("checks").striped(true).num_columns(4).spacing([16.0, 7.0]).show(ui, |ui| {
                    for c in checks {
                        let color = match c.status.as_str() {
                            "supported" => egui::Color32::from_rgb(120, 200, 120),
                            "partial" => egui::Color32::from_rgb(222, 198, 90),
                            "unsupported" => egui::Color32::from_rgb(210, 90, 90),
                            _ => egui::Color32::from_rgb(140, 140, 146),
                        };
                        ui.label(egui::RichText::new(&c.item).color(egui::Color32::from_rgb(150, 150, 156)));
                        ui.label(egui::RichText::new(&c.name).strong());
                        ui.colored_label(color, &c.status);
                        ui.label(egui::RichText::new(&c.detail).color(egui::Color32::from_rgb(150, 150, 156)).size(12.0));
                        ui.end_row();
                    }
                });
                crate::detect::blocks(checks)
            }
        };
        ui.add_space(10.0);
        red_rule(ui);
        ui.add_space(10.0);
        ui.checkbox(&mut self.different_pc, "I'm building the stick for a different PC");
        let can_next = self.different_pc || !blocks;
        if blocks && !self.different_pc {
            ui.colored_label(egui::Color32::from_rgb(210, 90, 90), "This PC's CPU or firmware is unsupported.");
        }
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            if ui.button("Back").clicked() {
                self.stage = Stage::Welcome;
            }
            if accent_button(ui, "Next", can_next).clicked() {
                self.launched = false;
                self.stage = Stage::License;
            }
        });
    }

    fn license(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        if self.finished().is_none() && !self.running() {
            let cache = self.cache.clone();
            self.spawn(ctx, vec!["fetch".into(), "--cache".into(), cache], None);
        }
        let s = self.shared.lock().unwrap();
        ui.label("Apple software license");
        egui::ScrollArea::vertical().max_height(260.0).show(ui, |ui| {
            if let Some(t) = &s.session.license_text {
                ui.monospace(t);
            } else {
                ui.small("Fetching the license from Apple…");
            }
        });
        drop(s);
        ui.separator();
        ui.horizontal(|ui| {
            if ui.button("Back").clicked() {
                self.stage = Stage::Check;
            }
            // Agree is not the default button; Return never accepts.
            if ui.button("Agree").clicked() {
                self.agreed = true;
                self.stage = Stage::Account;
            }
        });
    }

    fn account(&mut self, ui: &mut egui::Ui, _ctx: &egui::Context) {
        ui.label("Create the macOS account (you log in with this; there is no autologin).");
        ui.horizontal(|ui| {
            ui.label("User name");
            ui.text_edit_singleline(&mut self.user);
        });
        ui.horizontal(|ui| {
            ui.label("Password");
            ui.add(egui::TextEdit::singleline(&mut self.pw1).password(true));
        });
        ui.horizontal(|ui| {
            ui.label("Repeat");
            ui.add(egui::TextEdit::singleline(&mut self.pw2).password(true));
        });
        ui.small("Letters, digits or _, starting with a letter. Password at least 4 characters.");
        ui.horizontal(|ui| {
            if ui.button("Back").clicked() {
                self.stage = Stage::License;
            }
            if ui.add_enabled(self.password_ok(), egui::Button::new("Next")).clicked() {
                self.launched = false;
                self.stage = Stage::Build;
            }
        });
    }

    fn build(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        if !self.launched {
            self.launched = true;
            let cache = self.cache.clone();
            let out = self.out.clone();
            // accept license + build; password to stdin
            let steps: Vec<Vec<String>> = vec![
                vec!["fetch".into(), "--accept-license".into(), "--cache".into(), cache.clone()],
                vec![
                    "build".into(),
                    "--cache".into(),
                    cache,
                    "--out".into(),
                    out,
                    "--user".into(),
                    self.user.clone(),
                    "--password-stdin".into(),
                ],
            ];
            // run fetch then build sequentially in one thread
            self.spawn_sequence(ctx, steps, Some(self.pw1.clone()));
        }
        let s = self.shared.lock().unwrap();
        ui.label("Downloading macOS from Apple and building the stick image. This is slow.");
        progress_bar(ui, &s.session);
        let built = s.session.built_out.is_some();
        drop(s);
        if let Some(code) = self.finished() {
            if code == 0 && built {
                ui.colored_label(egui::Color32::LIGHT_GREEN, "Build complete.");
                if ui.button("Next: choose the stick").clicked() {
                    self.launched = false;
                    self.stage = Stage::Pick;
                }
            } else {
                ui.colored_label(egui::Color32::LIGHT_RED, "Build failed.");
                if ui.button("Back").clicked() {
                    self.launched = false;
                    self.stage = Stage::Account;
                }
            }
        }
    }

    fn pick(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        if self.disks.lock().unwrap().is_none() {
            self.scan_disks(ctx);
        }
        ui.label(egui::RichText::new("Choose the USB stick to install to").size(16.0).strong());
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.checkbox(&mut self.show_fixed, "Show fixed disks (advanced)");
            ui.add_space(12.0);
            if ui.button("Rescan").clicked() {
                *self.disks.lock().unwrap() = None;
                self.selected = None;
                self.scan_disks(ctx);
            }
        });
        ui.add_space(6.0);
        red_rule(ui);
        ui.add_space(10.0);

        let disks = self.disks.lock().unwrap().clone();
        let scanning = *self.disks_scanning.lock().unwrap();
        match disks {
            None => {
                ui.label("Scanning disks…");
            }
            Some(list) => {
                if !list.iter().any(|d| d.eligible(self.show_fixed)) {
                    ui.colored_label(
                        egui::Color32::from_rgb(222, 198, 90),
                        "No eligible USB stick found. Plug in a USB stick of at least 32 GB, then Rescan.",
                    );
                    ui.add_space(8.0);
                }
                for d in &list {
                    let eligible = d.eligible(self.show_fixed);
                    let letters = if d.volumes.is_empty() { String::new() } else { format!("  ({})", d.volumes.join(" ")) };
                    let reason = if d.system {
                        "  — system disk"
                    } else if d.size < crate::events::MIN_STICK_BYTES {
                        "  — too small (needs 32 GB)"
                    } else if !d.removable && !self.show_fixed {
                        "  — not removable"
                    } else {
                        ""
                    };
                    let label = format!("{}   {:.0} GB   {}{}{}", d.label(), d.size as f64 / 1e9, d.bus, letters, reason);
                    if eligible {
                        let selected = self.selected.as_ref().map(|x| &x.id) == Some(&d.id);
                        if ui.selectable_label(selected, egui::RichText::new(label).strong()).clicked() {
                            self.selected = Some(d.clone());
                        }
                    } else {
                        ui.add_enabled(
                            false,
                            egui::Button::new(egui::RichText::new(label).color(egui::Color32::from_rgb(110, 110, 116))).frame(false),
                        );
                    }
                }
            }
        }
        if scanning {
            ctx.request_repaint();
        }
        ui.add_space(12.0);
        red_rule(ui);
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            if ui.button("Back").clicked() {
                self.stage = Stage::Build;
            }
            if accent_button(ui, "Next", self.selected.is_some()).clicked() {
                self.confirm_text.clear();
                self.stage = Stage::Confirm;
            }
        });
    }

    fn confirm(&mut self, ui: &mut egui::Ui, _ctx: &egui::Context) {
        let Some(d) = self.selected.clone() else {
            self.stage = Stage::Pick;
            return;
        };
        ui.colored_label(
            egui::Color32::LIGHT_RED,
            "Warning: this erases the selected disk completely. Everything on it is lost.",
        );
        ui.label(format!("{}  —  {:.0} GB", d.label(), d.size as f64 / 1e9));
        if !d.volumes.is_empty() {
            ui.small(format!("Volumes: {}", d.volumes.join(", ")));
        }
        ui.label(format!("Type the disk name to confirm:  {}", d.label()));
        ui.text_edit_singleline(&mut self.confirm_text);
        let matches = self.confirm_text == d.label();
        ui.horizontal(|ui| {
            if ui.button("Back").clicked() {
                self.stage = Stage::Pick;
            }
            if accent_button(ui, "Erase and write", matches).clicked() {
                self.launched = false;
                self.stage = Stage::Writing;
            }
        });
    }

    fn start_native_write(&mut self, ctx: &egui::Context, image: std::path::PathBuf, sel: DiskInfo) {
        {
            let mut s = self.shared.lock().unwrap();
            s.session = Session::default();
            s.running = true;
            s.finished_exit = None;
        }
        let shared = self.shared.clone();
        let ctx = ctx.clone();
        let allow_fixed = self.show_fixed || !sel.removable;
        thread::spawn(move || {
            use crate::events::Event;
            let apply = |ev: Event| {
                if let Ok(mut s) = shared.lock() {
                    s.session.apply(&ev);
                }
                ctx.request_repaint();
            };
            let fail = |e: String| {
                apply(Event::Error { code: "failed".into(), text: e, hint: String::new() });
                if let Ok(mut s) = shared.lock() {
                    s.running = false;
                    s.finished_exit = Some(1);
                }
                ctx.request_repaint();
            };
            let num = match crate::writestick::verify_target(&sel, allow_fixed) {
                Ok(n) => n,
                Err(e) => {
                    fail(e);
                    return;
                }
            };
            apply(Event::Step { id: "write".into(), title: "Writing the stick".into() });
            let (s2, c2) = (shared.clone(), ctx.clone());
            let on_w = move |done, total| {
                if let Ok(mut s) = s2.lock() {
                    s.session.apply(&Event::Progress { done, total, unit: "bytes".into() });
                }
                c2.request_repaint();
            };
            if let Err(e) = crate::writestick::write_image(&image, num, on_w) {
                fail(e);
                return;
            }
            apply(Event::Step { id: "verify".into(), title: "Reading the stick back".into() });
            let (s3, c3) = (shared.clone(), ctx.clone());
            let on_v = move |done, total| {
                if let Ok(mut s) = s3.lock() {
                    s.session.apply(&Event::Progress { done, total, unit: "bytes".into() });
                }
                c3.request_repaint();
            };
            if let Err(e) = crate::writestick::verify_image(&image, num, on_v) {
                fail(e);
                return;
            }
            apply(Event::Next {
                steps: vec![
                    "Leave the stick in and restart this PC.".into(),
                    "At startup press the boot-menu key (often F12, F8, Esc or F2) and choose the Anathema USB.".into(),
                    "The live macOS is slow because the CPU draws everything. Be patient.".into(),
                    "Open Install macOS and install to an internal disk, then remove the stick.".into(),
                    "Wi-Fi may not work; use Ethernet. Log in with the name and password you set.".into(),
                ],
            });
            if let Ok(mut s) = shared.lock() {
                s.session.done = true;
                s.running = false;
                s.finished_exit = Some(0);
            }
            ctx.request_repaint();
        });
    }

    fn writing(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        if !self.launched {
            self.launched = true;
            if let Some(d) = self.selected.clone() {
                let image = std::env::var("ANATHEMA_STICK_IMAGE")
                    .ok()
                    .map(std::path::PathBuf::from)
                    .filter(|p| p.exists())
                    .or_else(|| {
                        let p = std::path::Path::new(&self.out).join("stick.img");
                        p.exists().then_some(p)
                    });
                match image {
                    Some(img) => self.start_native_write(ctx, img, d),
                    None => {
                        let mut args = vec![
                            "write-stick".into(),
                            "--disk".into(),
                            d.id.clone(),
                            "--confirm".into(),
                            d.id.clone(),
                            "--out".into(),
                            self.out.clone(),
                        ];
                        if !d.removable {
                            args.push("--allow-fixed".into());
                        }
                        self.spawn(ctx, args, None);
                    }
                }
            }
        }
        ui.label("Writing and verifying the stick. Do not remove it. This cannot be cancelled.");
        let s = self.shared.lock().unwrap();
        progress_bar(ui, &s.session);
        let ok = s.session.done || !s.session.next_steps.is_empty();
        drop(s);
        if let Some(code) = self.finished() {
            if code == 0 && ok {
                self.stage = Stage::Done;
            } else {
                ui.colored_label(egui::Color32::LIGHT_RED, "Write failed.");
                if ui.button("Back to disks").clicked() {
                    self.launched = false;
                    self.stage = Stage::Pick;
                }
            }
        }
    }

    fn done(&mut self, ui: &mut egui::Ui) {
        ui.colored_label(egui::Color32::LIGHT_GREEN, "The stick is ready.");
        let s = self.shared.lock().unwrap();
        ui.label("Next steps:");
        for (i, step) in s.session.next_steps.iter().enumerate() {
            ui.label(format!("{}. {step}", i + 1));
        }
        if s.session.next_steps.is_empty() {
            ui.small("The live system is slow. Install to the internal disk, then remove the stick. Wi-Fi may not work.");
        }
    }

    /// Run a sequence of core commands in one background thread (fetch then build).
    fn spawn_sequence(&mut self, ctx: &egui::Context, steps: Vec<Vec<String>>, password: Option<String>) {
        {
            let mut s = self.shared.lock().unwrap();
            s.session = Session::default();
            s.running = true;
            s.finished_exit = None;
        }
        let shared = self.shared.clone();
        let ctx = ctx.clone();
        let core_path = self.core_path.clone();
        thread::spawn(move || {
            let mut last = 0;
            for (i, args) in steps.iter().enumerate() {
                let argref: Vec<&str> = args.iter().map(String::as_str).collect();
                let pw = if i == steps.len() - 1 { password.as_deref() } else { None };
                let res = core::run(&core_path, &argref, pw, |ev| {
                    if let Ok(mut s) = shared.lock() {
                        s.session.apply(ev);
                    }
                    ctx.request_repaint();
                });
                last = res.map(|o| o.exit_code).unwrap_or(-1);
                if last != 0 {
                    break;
                }
            }
            if let Ok(mut s) = shared.lock() {
                s.running = false;
                s.finished_exit = Some(last);
            }
            ctx.request_repaint();
        });
    }
}
