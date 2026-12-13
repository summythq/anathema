#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod core;
mod detect;
mod events;
mod hwdetect;
mod platform;
mod session;
mod writestick;

use events::Event;

fn render(ev: &Event) {
    match ev {
        Event::Step { id, title } => println!("STEP {id}: {title}"),
        Event::Progress { done, total, unit } => println!("  {done}/{total} {unit}"),
        Event::Log { level, text } => println!("  log[{level}] {text}"),
        Event::Warn { text } => println!("  warn: {text}"),
        Event::Error { code, text, hint } => println!("  ERROR[{code}] {text} :: {hint}"),
        Event::Next { steps } => {
            println!("NEXT STEPS:");
            for (i, s) in steps.iter().enumerate() {
                println!("  {}. {s}", i + 1);
            }
        }
        Event::Done => println!("DONE"),
        Event::Check { item, name, status, detail } => {
            println!("  check {item}: {name} [{status}] {detail}")
        }
        Event::Limitation { text } => println!("  limitation: {text}"),
        Event::Disk { id, model, size, removable, system, .. } => println!(
            "  disk {id} {model} {}GB removable={removable} system={system} selectable={:?}",
            size / 1_000_000_000,
            ev.disk_selectable(false)
        ),
        Event::License { sha256, .. } => {
            println!("  license sha256={}", &sha256[..sha256.len().min(12)])
        }
        Event::Fetched { path, build } => println!("  fetched build {build} -> {path}"),
        Event::Built { out, user } => println!("  built out={out} user={user}"),
        Event::Report { path, files } => println!("  report {path} ({} files)", files.len()),
    }
}

fn default_cache() -> String {
    if cfg!(windows) {
        format!("{}\\Anathema\\cache", std::env::var("LOCALAPPDATA").unwrap_or_else(|_| ".".into()))
    } else {
        format!("{}/anathema/cache", std::env::var("XDG_CACHE_HOME").unwrap_or_else(|_| format!("{}/.cache", std::env::var("HOME").unwrap_or_else(|_| ".".into()))))
    }
}

fn default_out() -> String {
    if cfg!(windows) {
        format!("{}\\Anathema\\out", std::env::var("LOCALAPPDATA").unwrap_or_else(|_| ".".into()))
    } else {
        format!("{}/anathema/out", std::env::var("XDG_DATA_HOME").unwrap_or_else(|_| format!("{}/.local/share", std::env::var("HOME").unwrap_or_else(|_| ".".into()))))
    }
}

fn core_default() -> String {
    if let Ok(p) = std::env::var("ANATHEMA_CORE") {
        return p;
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            for name in ["anathema-core.exe", "anathema-core", "anathema-core-mock.exe"] {
                let c = dir.join(name);
                if c.exists() {
                    return c.to_string_lossy().into_owned();
                }
            }
        }
    }
    "anathema-core".into()
}

fn run_gui() {
    let core_path = core_default();
    let cache = std::env::var("ANATHEMA_CACHE").unwrap_or_else(|_| default_cache());
    let out = std::env::var("ANATHEMA_OUT").unwrap_or_else(|_| default_out());
    let options = eframe::NativeOptions {
        centered: true,
        viewport: eframe::egui::ViewportBuilder::default()
            .with_inner_size([1000.0, 880.0])
            .with_resizable(false)
            .with_maximize_button(false)
            .with_fullscreen(false)
            .with_title("Anathema"),
        ..Default::default()
    };
    let _ = eframe::run_native(
        "Anathema",
        options,
        Box::new(move |cc| {
            egui_extras::install_image_loaders(&cc.egui_ctx);
            app::install_theme(&cc.egui_ctx);
            Ok(Box::new(app::App::new(core_path, cache, out)))
        }),
    );
}

fn main() {
    let core_path = core_default();
    let args: Vec<String> = std::env::args().skip(1).collect();
    // No args, or `gui`: launch the window. Otherwise run one core command headless (for testing).
    if args.is_empty() || args[0] == "gui" {
        run_gui();
        return;
    }
    if args[0] == "write-image" {
        let image = std::path::PathBuf::from(args.get(1).cloned().unwrap_or_default());
        let num: u32 = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(u32::MAX);
        if !image.exists() || num == u32::MAX {
            eprintln!("usage: write-image <image> <physical-drive-number>");
            std::process::exit(2);
        }
        eprintln!("writing {} to PhysicalDrive{num} ...", image.display());
        let mut last = 0u64;
        if let Err(e) = writestick::write_image(&image, num, |d, t| {
            if d - last >= (2u64 << 30) || d == t {
                eprintln!("  write  {:.1}/{:.1} GB", d as f64 / 1e9, t as f64 / 1e9);
                last = d;
            }
        }) {
            eprintln!("WRITE FAILED: {e}");
            std::process::exit(1);
        }
        eprintln!("verifying ...");
        last = 0;
        match writestick::verify_image(&image, num, |d, t| {
            if d - last >= (2u64 << 30) || d == t {
                eprintln!("  verify {:.1}/{:.1} GB", d as f64 / 1e9, t as f64 / 1e9);
                last = d;
            }
        }) {
            Ok(()) => {
                eprintln!("OK: written and verified");
                std::process::exit(0);
            }
            Err(e) => {
                eprintln!("VERIFY FAILED: {e}");
                std::process::exit(1);
            }
        }
    }
    let argref: Vec<&str> = args.iter().map(String::as_str).collect();
    let password = std::env::var("ANATHEMA_PW").ok();
    match core::run(&core_path, &argref, password.as_deref(), render) {
        Ok(outcome) => {
            println!("--- exit {} ---", outcome.exit_code);
            if let Some((c, t, h)) = outcome.last_error() {
                println!("last error: [{c}] {t} ({h})");
            }
            std::process::exit(outcome.exit_code);
        }
        Err(e) => {
            eprintln!("could not run core {core_path:?}: {e}");
            std::process::exit(2);
        }
    }
}
