//! `--mock --shots DIR`: walks the nine screens with the mock backend and saves a PNG of each (no screenshot tool needed,
//! the widget tree is rendered by GTK itself, so it works on a headless broadway or X display).

use crate::ui::Ui;
use gtk::prelude::*;
use std::rc::Rc;

const NAMES: [&str; 9] = ["1-welcome", "2-check", "3-license", "4-account", "5-build", "6-disk", "7-confirm", "8-write", "9-done"];
/// how long each screen settles before its picture (ms)
const SETTLE: [u64; 9] = [1800, 1500, 1200, 600, 2600, 1200, 600, 2200, 600];

pub fn run(ui: Rc<Ui>, dir: String) {
    let _ = std::fs::create_dir_all(&dir);
    step(ui, dir, 0);
}

fn step(ui: Rc<Ui>, dir: String, i: usize) {
    if i >= NAMES.len() {
        if let Some(app) = ui.window().application() {
            app.quit();
        }
        return;
    }
    ui.shots_pre(i);
    if i == 8 {
        ui.shots_force_done();
    } else if i > 0 {
        ui.go(i);
    }
    ui.shots_prepare(i);
    if i == 5 {
        let u = ui.clone();
        Ui::delay(move || u.shots_select_first_disk(), SETTLE[i] - 200);
    }
    let u = ui.clone();
    Ui::delay(
        move || {
            let path = format!("{dir}/{}.png", NAMES[i]);
            let w = u.window().clone();
            let r = save(w.upcast_ref::<gtk::Widget>(), &path);
            if r.is_err() {
                // the first frame after a list rebuild can be empty: try once more shortly after
                Ui::delay(
                    move || {
                        match save(w.upcast_ref::<gtk::Widget>(), &path) {
                            Ok(()) => eprintln!("saved {path}"),
                            Err(e) => eprintln!("could not save {path}: {e}"),
                        }
                        step(u, dir, i + 1);
                    },
                    500,
                );
            } else {
                eprintln!("saved {path}");
                step(u, dir, i + 1);
            }
        },
        SETTLE[i],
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
