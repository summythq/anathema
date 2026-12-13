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

fn main() {
    let core_path =
        std::env::var("ANATHEMA_CORE").unwrap_or_else(|_| "apps/shared/mock/anathema-core".into());
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() {
        eprintln!("usage: anathema-exe <core-subcommand> [args...]  (core path via ANATHEMA_CORE)");
        std::process::exit(2);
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
