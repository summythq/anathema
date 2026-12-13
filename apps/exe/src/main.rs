mod app;
mod core;
mod events;
mod session;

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

fn run_gui() {
    let core_path = std::env::var("ANATHEMA_CORE")
        .unwrap_or_else(|_| "apps/shared/mock/anathema-core".into());
    let cache = std::env::var("ANATHEMA_CACHE").unwrap_or_else(|_| default_cache());
    let out = std::env::var("ANATHEMA_OUT").unwrap_or_else(|_| default_out());
    let options = eframe::NativeOptions::default();
    let _ = eframe::run_native(
        "Anathema installer",
        options,
        Box::new(move |_cc| Ok(Box::new(app::App::new(core_path, cache, out)))),
    );
}

fn main() {
    let core_path =
        std::env::var("ANATHEMA_CORE").unwrap_or_else(|_| "apps/shared/mock/anathema-core".into());
    let args: Vec<String> = std::env::args().skip(1).collect();
    // No args, or `gui`: launch the window. Otherwise run one core command headless (for testing).
    if args.is_empty() || args[0] == "gui" {
        run_gui();
        return;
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
