//! `--mock --shots DIR`: walks every screen and state with the mock backend (or with the state set directly) and saves a
//! PNG of each. The widget tree is rendered by GTK itself, so it works on a headless X display. Dialogs are separate
//! windows: they are composited over the dimmed window, centred. The art is also written at 1x, 2x and 3x so it can be
//! compared byte for byte with apps/shared/art/png.

use crate::mock;
use crate::ui::Ui;
use crate::widgets::{self, cell_px, paint_art};
use gtk::prelude::*;
use serde_json::{json, Value};
use std::rc::Rc;

type Setup = Box<dyn Fn(&Rc<Ui>)>;

struct Scene {
    name: &'static str,
    scenario: &'static str,
    speed: &'static str,
    settle: u64,
    setup: Setup,
}

fn sc(name: &'static str, scenario: &'static str, speed: &'static str, settle: u64, setup: impl Fn(&Rc<Ui>) + 'static) -> Scene {
    Scene { name, scenario, speed, settle, setup: Box::new(setup) }
}

fn ev_step(id: &str) -> Value {
    json!({"event": "step", "id": id, "title": "core text that must never show"})
}

fn ev_progress(done: u64, total: u64, unit: &str) -> Value {
    json!({"event": "progress", "done": done, "total": total, "unit": unit})
}

fn build_events() -> Vec<Value> {
    vec![
        ev_step("catalog"),
        ev_step("download"),
        ev_progress(8_437_500_000, 18_750_000_000, "bytes"),
        json!({"event": "warn", "text": "m27aot: usr/libexec/examplehelperd: unsupported instruction"}),
        json!({"event": "log", "level": "info", "text": "catalog: 27.3 found"}),
    ]
}

fn drive_state(ui: &Rc<Ui>, screen: usize, f: impl FnOnce(&mut crate::ui::StateHandle)) {
    ui.shots_state(screen, f);
}

fn scenes() -> Vec<Scene> {
    fn mock_disks() -> Vec<Value> {
        mock::disks_json()
    }
    let mut v: Vec<Scene> = Vec::new();
    v.push(sc("01-welcome", "ok", "0.6", 1200, |_| {}));
    v.push(sc("02-welcome-core-missing", "core-missing", "0.6", 1200, |_| {}));
    v.push(sc("03-welcome-update-available", "ok", "0.6", 1200, |u| u.shots_update()));
    v.push(sc("04-welcome-update-working", "ok", "0.6", 1200, |u| u.shots_update_working()));
    v.push(sc("05-welcome-update-fell-back", "ok", "0.6", 1200, |u| u.shots_update_fell_back()));
    v.push(sc("06-welcome-limitations-dialog", "ok", "0.6", 1500, |u| u.shots_open_dialog("limits")));
    v.push(sc("06b-welcome-licenses-dialog", "ok", "0.6", 1500, |u| u.shots_open_dialog("licenses")));
    v.push(sc("07-usb-drives-readonly", "ok", "0.6", 1500, |u| u.shots_drives_view()));
    v.push(sc("08-check-reading", "ok", "30", 800, |u| drive_state(u, 1, |h| h.check_reading())));
    v.push(sc("09-check", "ok", "0.6", 1600, |u| u.go(1)));
    v.push(sc("10-check-blocked", "bad-hardware", "0.6", 1600, |u| u.go(1)));
    v.push(sc("11-check-other-pc-ticked", "bad-hardware", "0.6", 1600, |u| drive_state(u, 1, |h| h.skip_check(true))));
    v.push(sc("12-check-nothing-read", "ok", "30", 800, |u| drive_state(u, 1, |h| h.check_empty())));
    v.push(sc("13-check-error", "ok", "30", 800, |u| drive_state(u, 1, |h| h.check_error())));
    v.push(sc("14-check-add-my-hardware-dialog", "ok", "0.6", 1800, |u| {
        u.go(1);
        let u2 = u.clone();
        Ui::delay(move || u2.shots_open_dialog("hardware"), 1200);
    }));
    v.push(sc("15-license-loading", "ok", "0.6", 800, |u| drive_state(u, 2, |h| h.license_loading())));
    v.push(sc("16-license", "ok", "0.6", 1300, |u| u.go(2)));
    v.push(sc("17-license-error", "fetch-network", "0.1", 1500, |u| u.go(2)));
    v.push(sc("18-account-empty", "ok", "0.6", 700, |u| u.go(3)));
    v.push(sc("19-account-bad-name", "ok", "0.6", 700, |u| {
        u.go(3);
        u.shots_account_text("1alex", "hunter22", "hunter22");
    }));
    v.push(sc("20-account-mismatch", "ok", "0.6", 700, |u| {
        u.go(3);
        u.shots_account_text("alex", "hunter22", "hunter23");
    }));
    v.push(sc("21-account-ready", "ok", "0.6", 700, |u| {
        u.go(3);
        u.shots_account_text("alex", "hunter22", "hunter22");
    }));
    v.push(sc("22-account-no-space", "space", "0.6", 700, |u| {
        u.go(3);
        u.shots_account_text("alex", "hunter22", "hunter22");
    }));
    v.push(sc("23-build-getting-ready", "ok", "0.6", 600, |u| drive_state(u, 4, |h| h.build_running())));
    v.push(sc("24-build-running", "ok", "0.6", 600, |u| {
        u.shots_build_events(false, &build_events());
        drive_state(u, 4, |h| h.build_running());
    }));
    v.push(sc("25-build-finished", "ok", "0.6", 600, |u| {
        u.shots_build_events(false, &[ev_step("catalog"), ev_step("download"), ev_step("extract"), ev_step("esp")]);
        u.shots_build_finish(false);
        drive_state(u, 4, |h| h.build_finished());
    }));
    v.push(sc("26-build-failed", "ok", "0.6", 600, |u| {
        u.shots_build_events(false, &build_events()[..3]);
        u.shots_set_failed(false);
        drive_state(u, 4, |h| h.build_failed("failed"));
    }));
    v.push(sc("27-build-stop-dialog", "ok", "0.6", 900, |u| {
        u.shots_build_events(false, &build_events());
        drive_state(u, 4, |h| h.build_running());
        u.shots_open_dialog("stop");
    }));
    v.push(sc("27b-build-cancelled", "ok", "0.6", 600, |u| {
        u.shots_build_events(false, &build_events());
        u.shots_build_stop();
        drive_state(u, 4, |h| h.build_cancelled());
    }));
    v.push(sc("09b-check-no-compiler", "no-clang", "0.6", 1600, |u| {
        u.go(0);
        u.go(1);
    }));
    v.push(sc("28-drives-looking", "ok", "20", 200, |u| u.go(5)));
    v.push(sc("29-drives", "ok", "0.6", 1200, |u| u.go(5)));
    v.push(sc("30-drives-selected", "ok", "0.6", 1500, |u| {
        u.go(5);
        let u2 = u.clone();
        Ui::delay(move || {
            u2.shots_pick_disk();
            u2.refresh();
        }, 1000);
    }));
    v.push(sc("31-drives-none-qualify", "no-disks", "0.6", 1200, |u| u.go(5)));
    v.push(sc("32-drives-none-connected", "no-drives", "0.6", 1200, |u| u.go(5)));
    v.push(sc("33-drives-internal-shown", "ok", "0.6", 1500, |u| {
        drive_state(u, 5, |h| h.show_fixed(true));
        let u2 = u.clone();
        Ui::delay(move || {
            u2.shots_pick_disk();
            u2.refresh();
        }, 1000);
    }));
    v.push(sc("34-confirm", "ok", "0.6", 700, |u| {
        drive_state(u, 6, |h| h.disks(mock_disks(), Some("sdc")));
    }));
    v.push(sc("35-confirm-ready", "ok", "0.6", 700, |u| {
        u.shots_confirm();
        u.go(6);
    }));
    v.push(sc("36-confirm-internal", "ok", "0.6", 700, |u| {
        drive_state(u, 6, |h| {
            h.show_fixed(true);
            h.disks(mock_disks(), Some("sdb"));
            h.backup(true);
        });
        if let Some(d) = u.shots_disk_name("sdb") {
            u.shots_type(&d);
        }
    }));
    v.push(sc("37-write-waiting", "ok", "0.6", 600, |u| drive_state(u, 7, |h| {
        h.disks(mock_disks(), Some("sdc"));
        h.write(0, "");
    })));
    v.push(sc("38-write-running", "ok", "0.6", 600, |u| {
        u.shots_build_events(true, &[ev_step("write"), ev_progress(13_625_000_000, 30_279_000_000, "bytes")]);
        drive_state(u, 7, |h| {
            h.disks(mock_disks(), Some("sdc"));
            h.write(1, "");
        });
    }));
    v.push(sc("39-write-reading-back", "ok", "0.6", 600, |u| {
        u.shots_build_events(true, &[ev_step("write"), ev_step("verify"), ev_progress(29_000_000_000, 30_279_000_000, "bytes")]);
        drive_state(u, 7, |h| {
            h.disks(mock_disks(), Some("sdc"));
            h.write(1, "");
        });
    }));
    v.push(sc("40-write-admin-refused", "ok", "0.6", 600, |u| drive_state(u, 7, |h| {
        h.disks(mock_disks(), Some("sdc"));
        h.write(2, "");
    })));
    v.push(sc("41-write-failed", "ok", "0.6", 600, |u| {
        u.shots_build_events(true, &[ev_step("write"), ev_progress(18_000_000_000, 30_279_000_000, "bytes")]);
        u.shots_set_failed(true);
        drive_state(u, 7, |h| {
            h.disks(mock_disks(), Some("sdc"));
            h.write(3, "failed");
        });
    }));
    v.push(sc("42-write-drive-gone", "ok", "0.6", 600, |u| drive_state(u, 7, |h| {
        h.disks(mock_disks(), Some("sdc"));
        h.write(3, "drive-gone");
    })));
    v.push(sc("43-write-close-dialog", "ok", "0.6", 900, |u| {
        u.shots_build_events(true, &[ev_step("write"), ev_progress(13_625_000_000, 30_279_000_000, "bytes")]);
        drive_state(u, 7, |h| {
            h.disks(mock_disks(), Some("sdc"));
            h.write(1, "");
        });
        u.shots_open_dialog("keep");
    }));
    v.push(sc("44-done", "ok", "0.6", 700, |u| {
        u.shots_account();
        drive_state(u, 8, |h| {
            h.disks(mock_disks(), Some("sdc"));
            h.write(4, "");
        });
    }));
    v.push(sc("45-done-making-report", "ok", "0.6", 700, |u| {
        u.shots_account();
        drive_state(u, 8, |h| {
            h.disks(mock_disks(), Some("sdc"));
            h.write(4, "");
            h.report(None, true, false);
        });
    }));
    v.push(sc("46-done-report-saved", "ok", "0.6", 700, |u| {
        u.shots_account();
        drive_state(u, 8, |h| {
            h.disks(mock_disks(), Some("sdc"));
            h.write(4, "");
            h.report(Some("/home/alex/Downloads/anathema-report.zip"), false, false);
        });
    }));
    v.push(sc("47-done-report-failed", "ok", "0.6", 700, |u| {
        u.shots_account();
        drive_state(u, 8, |h| {
            h.disks(mock_disks(), Some("sdc"));
            h.write(4, "");
            h.report(None, false, true);
        });
    }));
    v.push(sc("48-focus-primary", "ok", "0.6", 900, |u| {
        let u2 = u.clone();
        Ui::delay(move || u2.shots_focus("next"), 500);
    }));
    v.push(sc("49-focus-card", "ok", "0.6", 1800, |u| {
        u.go(5);
        let u2 = u.clone();
        Ui::delay(move || {
            u2.shots_pick_disk();
            u2.refresh();
            u2.shots_focus_first_card_or_link();
        }, 1000);
    }));
    v.push(sc("50-focus-field", "ok", "0.6", 900, |u| {
        u.go(3);
        let u2 = u.clone();
        Ui::delay(move || u2.shots_focus("user"), 400);
    }));
    v
}

fn export_art(dir: &str) {
    for (name, art) in [("mark", widgets::mark_art()), ("welcome", widgets::welcome_art())] {
        for (suffix, scale) in [("1x", 1.0), ("2x", 2.0), ("3x", 3.0)] {
            let cell = cell_px(scale) as usize;
            let (w, h) = (art.w * cell, art.h * cell);
            let Ok(mut surf) = gtk::cairo::ImageSurface::create(gtk::cairo::Format::ARgb32, w as i32, h as i32) else { continue };
            {
                let Ok(cr) = gtk::cairo::Context::new(&surf) else { continue };
                paint_art(&cr, art, cell as f64);
            }
            surf.flush();
            let stride = surf.stride() as usize;
            let Ok(data) = surf.data() else { continue };
            let bytes = gtk::glib::Bytes::from(&data[..]);
            let tex = gtk::gdk::MemoryTexture::new(w as i32, h as i32, gtk::gdk::MemoryFormat::B8g8r8a8Premultiplied, &bytes, stride);
            let _ = tex.save_to_png(format!("{dir}/art-{name}@{suffix}.png"));
        }
    }
}

pub fn run(ui: Rc<Ui>, dir: String) {
    let _ = std::fs::create_dir_all(&dir);
    export_art(&dir);
    // the first frames of the window need a moment before a picture is meaningful
    // ANATHEMA_SHOTS_ONLY=44,45 limits the run to scenes whose name starts with one of the prefixes
    let only: Vec<String> = std::env::var("ANATHEMA_SHOTS_ONLY").map(|v| v.split(',').map(String::from).collect()).unwrap_or_default();
    let list: Vec<Scene> = scenes().into_iter().filter(|s| only.is_empty() || only.iter().any(|p| s.name.starts_with(p.as_str()))).collect();
    // ANATHEMA_SHOTS_MIN=1 takes the pictures at the smallest size the window can have
    if std::env::var_os("ANATHEMA_SHOTS_MIN").is_some() {
        ui.window().set_default_size(1, 1);
    }
    Ui::delay(move || step(ui, dir, Rc::new(list), 0), 800);
}

fn step(ui: Rc<Ui>, dir: String, all: Rc<Vec<Scene>>, i: usize) {
    let Some(s) = all.get(i) else {
        if let Some(app) = ui.window().application() {
            app.quit();
        }
        return;
    };
    std::env::set_var("ANATHEMA_MOCK_SCENARIO", s.scenario);
    std::env::set_var("ANATHEMA_MOCK_SPEED", s.speed);
    ui.shots_reset();
    (s.setup)(&ui);
    let u = ui.clone();
    let (name, settle) = (s.name, s.settle);
    let all2 = all.clone();
    Ui::delay(
        move || {
            let path = format!("{dir}/{name}.png");
            attempt(u, dir, all2, path, i, 0);
        },
        settle,
    );
}

fn save(ui: &Ui, path: &str) -> Result<(), String> {
    let w = ui.window().upcast_ref::<gtk::Widget>().clone();
    let (width, height) = (w.width(), w.height());
    if width == 0 || height == 0 {
        return Err("window has no size yet".into());
    }
    let snap = gtk::Snapshot::new();
    gtk::WidgetPaintable::new(Some(&w)).snapshot(&snap, width as f64, height as f64);
    if let Some(d) = ui.open_dialog() {
        let (dw, dh) = (d.width(), d.height());
        if dw > 0 && dh > 0 {
            snap.save();
            snap.translate(&gtk::graphene::Point::new(((width - dw) / 2) as f32, ((height - dh) / 2) as f32));
            gtk::WidgetPaintable::new(Some(&d)).snapshot(&snap, dw as f64, dh as f64);
            snap.restore();
        } else {
            return Err("dialog has no size yet".into());
        }
    }
    let node = snap.to_node().ok_or("nothing to draw")?;
    let renderer = w.native().and_then(|n| n.renderer()).ok_or("no renderer")?;
    let texture = renderer.render_texture(&node, None);
    texture.save_to_png(path).map_err(|e| e.to_string())
}

/// The first frame after a rebuild can be empty: try a few times before giving up on a picture.
fn attempt(u: Rc<Ui>, dir: String, all: Rc<Vec<Scene>>, path: String, i: usize, n: u32) {
    match save(&u, &path) {
        Ok(()) => {
            eprintln!("saved {path}");
            step(u, dir, all, i + 1);
        }
        Err(e) if n < 4 => {
            let _ = e;
            Ui::delay(move || attempt(u, dir, all, path, i, n + 1), 500);
        }
        Err(e) => {
            eprintln!("could not save {path}: {e}");
            step(u, dir, all, i + 1);
        }
    }
}
