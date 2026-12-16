//! Anathema installer for Linux: GTK4, with anathema-core and anathema-hwdb linked in as libraries.
//!
//!   anathema-installer            the real thing (downloads from Apple, builds, writes a stick)
//!   anathema-installer --mock     replays canned events: nothing is downloaded, built or written
//!   anathema-installer --mock --shots DIR   saves a PNG of every screen into DIR and quits

mod backend;
mod failures;
mod fonts;
mod licenses;
mod mock;
mod preflight;
mod shots;
mod ui;
mod update;
mod widgets;
mod verdict;

use gtk::gdk;
use gtk::glib;
use gtk::prelude::*;

const CSS: &str = include_str!("style.css");

fn main() -> glib::ExitCode {
    let mut args: Vec<String> = std::env::args().collect();
    let prog = args.remove(0);
    let mock = take_flag(&mut args, "--mock");
    let shots = take_value(&mut args, "--shots");
    // --mock-update replays a canned newer release; --mock-update=fail makes the update itself fail
    let mock_update = if take_flag(&mut args, "--mock-update=fail") {
        Some(true)
    } else if take_flag(&mut args, "--mock-update") {
        Some(false)
    } else {
        None
    };
    if shots.is_some() && !mock {
        eprintln!("--shots only works with --mock: it must not touch real disks");
        return glib::ExitCode::from(2);
    }
    if args.iter().any(|a| a == "-h" || a == "--help") {
        println!("usage: anathema-installer [--mock [--shots DIR]] [--mock-update[=fail]]");
        return glib::ExitCode::SUCCESS;
    }
    force_light();
    fonts::register();
    let app = gtk::Application::builder().application_id("net.summyt.anathema.installer").flags(gtk::gio::ApplicationFlags::NON_UNIQUE).build();
    app.connect_startup(|_| load_css());
    app.connect_activate(move |app| ui::build(app, mock, shots.clone(), mock_update));
    let code = app.run_with_args(&[prog]);
    fonts::cleanup();
    code
}

/// Light only (DESIGN.md 9.5): the light variant is asked for whatever the desktop's colour scheme is, unless the desktop
/// asks for high contrast, which overrides the brand.
fn force_light() {
    if std::env::var_os("GTK_THEME").is_some() {
        return;
    }
    let hc = gtk::gio::SettingsSchemaSource::default()
        .and_then(|src| src.lookup("org.gnome.desktop.a11y.interface", true))
        .map(|schema| gtk::gio::Settings::new_full(&schema, None::<&gtk::gio::SettingsBackend>, None).boolean("high-contrast"))
        .unwrap_or(false);
    if !hc {
        std::env::set_var("GTK_THEME", "Adwaita:light");
    }
}

fn take_flag(args: &mut Vec<String>, name: &str) -> bool {
    match args.iter().position(|a| a == name) {
        Some(i) => {
            args.remove(i);
            true
        }
        None => false,
    }
}

fn take_value(args: &mut Vec<String>, name: &str) -> Option<String> {
    let i = args.iter().position(|a| a == name)?;
    args.remove(i);
    (i < args.len()).then(|| args.remove(i))
}

#[allow(deprecated)]
fn load_css() {
    // no hinting: stems keep the weight they have in the outlines, as on the mac
    if let Some(s) = gtk::Settings::default() {
        s.set_gtk_xft_hinting(0);
        s.set_gtk_xft_hintstyle(Some("hintnone"));
        s.set_gtk_xft_antialias(1);
        s.set_gtk_xft_rgba(Some("none"));
        s.set_gtk_hint_font_metrics(false);
        s.set_gtk_application_prefer_dark_theme(false);
    }
    gtk::Window::set_default_icon_name("net.summyt.anathema.installer");
    let p = gtk::CssProvider::new();
    p.load_from_data(CSS);
    if let Some(d) = gdk::Display::default() {
        gtk::style_context_add_provider_for_display(&d, &p, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
    }
}
