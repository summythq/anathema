//! `--mock --shots DIR`: walks the nine screens and the error states with the mock backend and saves a PNG of each (the
//! widget tree is rendered by GTK itself, so it works on a headless X display).

use crate::ui::Ui;
use gtk::prelude::*;
use std::rc::Rc;

struct Scene {
    name: &'static str,
    scenario: &'static str,
    speed: &'static str,
    screen: usize,
    settle: u64,
}

const fn sc(name: &'static str, scenario: &'static str, speed: &'static str, screen: usize, settle: u64) -> Scene {
    Scene { name, scenario, speed, screen, settle }
}

const SCENES: [Scene; 16] = [
    sc("01-welcome", "ok", "0.6", 0, 1600),
    sc("02-check", "ok", "0.6", 1, 1600),
    sc("03-license", "ok", "0.6", 2, 1300),
    sc("04-account", "ok", "0.6", 3, 700),
    sc("05-build", "ok", "0.6", 4, 2600),
    sc("06-stick", "ok", "0.6", 5, 1200),
    sc("07-confirm", "ok", "0.6", 6, 700),
    sc("08-write", "ok", "0.6", 7, 2200),
    sc("09-done", "ok", "0.6", 8, 700),
    sc("10-check-bad-hardware", "bad-hardware", "0.6", 1, 1600),
    sc("11-stick-no-disks", "no-disks", "0.6", 5, 1200),
    sc("12-write-error", "write-error", "0.1", 7, 3200),
    sc("13-write-admin-refused", "admin", "0.1", 7, 1800),
    sc("14-license-error", "fetch-network", "0.1", 2, 1500),
    sc("15-build-error", "build-error", "0.1", 4, 4500),
    sc("16-update-banner", "ok", "0.6", 0, 1600),
];

pub fn run(ui: Rc<Ui>, dir: String) {
    let _ = std::fs::create_dir_all(&dir);
    // the first frames of the window need a moment before a picture is meaningful
    Ui::delay(move || step(ui, dir, 0), 600);
}

fn step(ui: Rc<Ui>, dir: String, i: usize) {
    let Some(s) = SCENES.get(i) else {
        if let Some(app) = ui.window().application() {
            app.quit();
        }
        return;
    };
    std::env::set_var("ANATHEMA_MOCK_SCENARIO", s.scenario);
    std::env::set_var("ANATHEMA_MOCK_SPEED", s.speed);
    ui.shots_reset();
    match s.screen {
        3 | 4 => ui.shots_account(),
        6 => ui.shots_confirm(),
        7 | 8 => {
            ui.shots_account();
            ui.shots_pick_disk();
            if s.screen == 8 {
                ui.shots_finish_write();
            }
        }
        _ => {}
    }
    ui.go(s.screen);
    if s.name == "16-update-banner" {
        ui.shots_update();
    }
    if s.screen == 5 && s.scenario == "ok" {
        let u = ui.clone();
        Ui::delay(move || {
            u.shots_pick_disk();
            u.refresh();
        }, s.settle - 300);
    }
    let u = ui.clone();
    let name = s.name;
    Ui::delay(
        move || {
            let path = format!("{dir}/{name}.png");
            let w = u.window().clone();
            attempt(u, w, dir, path, i, 0);
        },
        s.settle,
    );
}

fn save(w: &gtk::Widget, path: &str) -> Result<(), String> {
    let (width, height) = (w.width(), w.height());
    if width == 0 || height == 0 {
        return Err("window has no size yet".into());
    }
    let paintable = gtk::WidgetPaintable::new(Some(w));
    let snap = gtk::Snapshot::new();
    paintable.snapshot(&snap, width as f64, height as f64);
    let node = snap.to_node().ok_or("nothing to draw")?;
    let renderer = w.native().and_then(|n| n.renderer()).ok_or("no renderer")?;
    let texture = renderer.render_texture(&node, None);
    texture.save_to_png(path).map_err(|e| e.to_string())
}

/// The first frame after a rebuild can be empty: try a few times before giving up on a picture.
fn attempt(u: Rc<Ui>, w: gtk::ApplicationWindow, dir: String, path: String, i: usize, n: u32) {
    match save(w.upcast_ref::<gtk::Widget>(), &path) {
        Ok(()) => {
            eprintln!("saved {path}");
            step(u, dir, i + 1);
        }
        Err(e) if n < 4 => {
            let _ = e;
            Ui::delay(move || attempt(u, w, dir, path, i, n + 1), 500);
        }
        Err(e) => {
            eprintln!("could not save {path}: {e}");
            step(u, dir, i + 1);
        }
    }
}
