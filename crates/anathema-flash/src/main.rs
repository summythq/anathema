//! anathema-flash: puts the Anathema online installer on a USB drive.
//!
//!   anathema-flash                     the terminal app (same as `tui`)
//!   anathema-flash disks [--json]      list drives and say which may be written
//!   anathema-flash macos-info [--json] can a copy of macOS be added to the drive, and how large is it
//!   anathema-flash fetch [--json]      download and check the signed image (no privileges); --macos: the copy too
//!   anathema-flash write --json ...    write and check it (administrator); what the apps run
//!   anathema-flash room list [--json]  Windows: which volume could give room to macOS
//!   anathema-flash room make ...       Windows: make it smaller (administrator); what the app runs
//!
//! `--json` prints one event per line (apps/shared/CONTRACT.md); without it the same events print as text.

mod tui;
#[cfg(debug_assertions)]
mod testrelease;

use anathema_flash::event::{Event, Failure, JsonLines, Sink};
use anathema_flash::flow::{self, Env, WriteRequest};
use anathema_flash::safety::{Picked, Policy};
use anathema_flash::{identity, macos, platform, room, MIN_DRIVE_BYTES};
use std::collections::HashMap;
use std::path::PathBuf;

const USAGE: &str = "usage:
  anathema-flash [tui] [--version X.Y.Z] [--base URL-OR-FOLDER] [--cache DIR]
  anathema-flash disks [--json] [--allow-fixed]
  anathema-flash macos-info [--json]
  anathema-flash fetch [--json] [--version X.Y.Z] [--base URL-OR-FOLDER] [--cache DIR] [--macos]
  anathema-flash write [--json] --image FILE --sha256 HEX (--disk ID --model NAME --size BYTES --identity HEX --confirm TEXT [--allow-fixed] [--authopen] | --to-file FILE) [--macos PACK]
  anathema-flash room list [--json]
  anathema-flash room make [--json] --disk N --volume ID --bytes N --confirm TEXT --have-backup [--have-recovery-key]
";

struct Plain;

impl Sink for Plain {
    fn emit(&mut self, e: Event) {
        match e {
            Event::Step { title, .. } => println!("\n{title}"),
            Event::Progress { done, total, .. } => {
                if total > 0 {
                    eprint!("\r  {:>5.1}%  {:.0} / {:.0} MB   ", done as f64 * 100.0 / total as f64, done as f64 / 1e6, total as f64 / 1e6);
                    if done >= total {
                        eprintln!();
                    }
                }
            }
            Event::Log(t) => println!("  {t}"),
            Event::Warn(t) => println!("  warning: {t}"),
            Event::Disk { disk } => {
                let size = disk["size"].as_u64().unwrap_or(0) as f64 / 1e9;
                let ok = disk["ok"].as_bool().unwrap_or(false);
                let volumes: Vec<&str> = disk["volumes"].as_array().map(|a| a.iter().filter_map(|v| v.as_str()).collect()).unwrap_or_default();
                println!(
                    "  {:<16} {:>7.1} GB  {:<5} {}{}{}{}",
                    disk["id"].as_str().unwrap_or(""),
                    size,
                    disk["bus"].as_str().unwrap_or(""),
                    disk["model"].as_str().unwrap_or(""),
                    if volumes.is_empty() { String::new() } else { format!("   [{}]", volumes.join(", ")) },
                    match disk["serial"].as_str().unwrap_or("") {
                        "" => "   no serial number".to_string(),
                        s => format!("   serial {s}"),
                    },
                    if ok { String::new() } else { format!("   (not offered: {})", disk["why"].as_str().unwrap_or("")) }
                );
            }
            Event::Fetched { path, version, .. } => println!("\nthe image of {version} is ready: {path}"),
            Event::Macos { available: false, .. } => println!("this version cannot add a copy of macOS to the drive"),
            Event::Macos { build, download, drive, .. } => println!("a copy of macOS {build} can be added: {:.1} GB to download, a drive of {:.1} GB or more", download as f64 / 1e9, drive as f64 / 1e9),
            Event::MacosFetched { path, .. } => println!("\nthe copy of macOS is ready: {path}"),
            Event::Next(steps) => {
                println!("\nDone. Next:");
                for (i, s) in steps.iter().enumerate() {
                    println!("  {}. {s}", i + 1);
                }
            }
            Event::Error { code, text, hint, details, .. } => {
                eprintln!("\nerror: {text}\n{hint}");
                if !details.is_empty() {
                    eprintln!("\ndetails (code {code}):\n{details}");
                }
            }
            Event::Room { room } => {
                let gb = |k: &str| room[k].as_u64().unwrap_or(0) / 1_000_000_000;
                let s = |k: &str| room[k].as_str().unwrap_or("").to_string();
                if room["ok"].as_bool() == Some(true) {
                    println!("  disk {} {}: can give {} to {} GB  --volume {}  --confirm \"{}\"", room["disk"], s("letter"), gb("least"), gb("most"), s("volume"), s("confirm"));
                } else {
                    println!("  disk {} {}: {} {}", room["disk"], s("letter"), s("why"), s("hint"));
                }
            }
            Event::RoomMade { freed, .. } => println!("\n{:.1} GB are now empty", freed as f64 / 1e9),
            Event::Done => {}
        }
    }
}

struct Args {
    flags: HashMap<String, String>,
    switches: Vec<String>,
}

impl Args {
    fn parse(cmd: &str, list: &[String]) -> Result<Args, String> {
        const SWITCHES: &[&str] = &["json", "allow-fixed", "authopen", "have-backup", "have-recovery-key"];
        let (mut flags, mut switches) = (HashMap::new(), Vec::new());
        let mut it = list.iter();
        while let Some(a) = it.next() {
            let k = a.strip_prefix("--").ok_or_else(|| format!("unexpected `{a}`"))?;
            // `fetch --macos` asks for the copy, `write --macos PACK` names it
            if SWITCHES.contains(&k) || (cmd == "fetch" && k == "macos") {
                switches.push(k.to_string());
            } else {
                flags.insert(k.to_string(), it.next().ok_or_else(|| format!("`--{k}` needs a value"))?.clone());
            }
        }
        Ok(Args { flags, switches })
    }
    fn get(&self, k: &str) -> Option<&str> {
        self.flags.get(k).map(String::as_str)
    }
    fn has(&self, k: &str) -> bool {
        self.switches.iter().any(|s| s == k)
    }
}

fn sink(json: bool) -> Box<dyn Sink> {
    if json {
        Box::new(JsonLines)
    } else {
        Box::new(Plain)
    }
}

fn report(out: &mut dyn Sink, r: Result<(), Failure>) -> i32 {
    match r {
        Ok(()) => 0,
        Err(f) => {
            out.emit(f.event());
            1
        }
    }
}

fn main() {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let (cmd, rest) = match argv.first().map(String::as_str) {
        None => ("tui", &argv[..]),
        Some(c) if c.starts_with("--") => ("tui", &argv[..]),
        Some(c) => (c, &argv[1..]),
    };
    // `room list` and `room make` are one command each
    let (cmd, rest) = match (cmd, rest.first().map(String::as_str)) {
        ("room", Some("list")) => ("room list", &rest[1..]),
        ("room", Some("make")) => ("room make", &rest[1..]),
        _ => (cmd, rest),
    };
    if matches!(cmd, "help" | "-h" | "--help") {
        print!("{USAGE}");
        return;
    }
    let args = match Args::parse(cmd, rest) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("{e}\n{USAGE}");
            std::process::exit(2);
        }
    };
    let code = match cmd {
        "tui" => tui::run(args.get("version").map(String::from), args.get("base").map(String::from), args.get("cache").map(PathBuf::from)),
        "disks" => {
            let mut out = sink(args.has("json"));
            let policy = Policy { allow_fixed: args.has("allow-fixed"), image_len: MIN_DRIVE_BYTES };
            let r = flow::list_disks(&Env::system(), &policy, out.as_mut());
            report(out.as_mut(), r)
        }
        "fetch" => {
            let mut out = sink(args.has("json"));
            let cache = args.get("cache").map(PathBuf::from).unwrap_or_else(platform::default_cache);
            #[allow(unused_mut)]
            let (mut version, mut base) = (args.get("version").map(String::from), args.get("base").map(String::from));
            // debug builds only: the apps pass nothing, the test run sets these
            #[cfg(debug_assertions)]
            {
                version = version.or_else(|| std::env::var("ANATHEMA_FLASH_VERSION").ok().filter(|v| !v.is_empty()));
                base = base.or_else(|| std::env::var("ANATHEMA_FLASH_BASE").ok().filter(|v| !v.is_empty()));
            }
            let copy = args.has("macos").then(macos::manifest);
            let r = match copy {
                Some(None) => Err(macos::unavailable()),
                copy => flow::fetch(version.as_deref(), base.as_deref(), &cache, out.as_mut()).and_then(|f| match copy.flatten() {
                    None => Ok(()),
                    Some(m) => macos::check_fit(&f.needs, &m).and_then(|()| macos::fetch(&m, &cache, out.as_mut())).map(|p| out.emit(Event::MacosFetched { path: p.display().to_string(), bytes: m.pack_len })),
                }),
            };
            report(out.as_mut(), r)
        }
        "macos-info" => {
            sink(args.has("json")).emit(macos::info(macos::manifest().as_ref()));
            0
        }
        "write" => write_cmd(&args),
        "room list" | "room make" => room_cmd(cmd == "room make", &args),
        #[cfg(debug_assertions)]
        "test-release" => match testrelease::run(&PathBuf::from(args.get("out").unwrap_or("test-release")), args.get("version").unwrap_or("0.0.1"), args.get("mb").and_then(|m| m.parse().ok()).unwrap_or(24)) {
            Ok(()) => 0,
            Err(e) => {
                eprintln!("{e}");
                1
            }
        },
        other => {
            eprintln!("unknown command `{other}`\n{USAGE}");
            2
        }
    };
    std::process::exit(code);
}

fn write_cmd(args: &Args) -> i32 {
    let mut out = sink(args.has("json"));
    let (Some(image), Some(sha)) = (args.get("image"), args.get("sha256")) else {
        eprintln!("write needs --image and --sha256\n{USAGE}");
        return 2;
    };
    let image = PathBuf::from(image);
    let copy = match args.get("macos").map(|p| (macos::manifest(), PathBuf::from(p))) {
        None => None,
        Some((Some(m), pack)) => Some((m, pack)),
        Some((None, _)) => return report(out.as_mut(), Err(macos::unavailable())),
    };
    if let Some(to) = args.get("to-file") {
        let r = match copy {
            None => flow::write_file(&image, sha, &PathBuf::from(to), out.as_mut()),
            Some((m, pack)) => flow::write_file_macos(&image, sha, &PathBuf::from(to), m, &pack, out.as_mut()),
        };
        return report(out.as_mut(), r);
    }
    let (Some(disk), Some(confirm)) = (args.get("disk"), args.get("confirm")) else {
        eprintln!("write needs --disk and --confirm, or --to-file\n{USAGE}");
        return 2;
    };
    // what `disks --json` said of the drive when it was picked
    let Some((serial, attachment)) = args.get("identity").and_then(identity::from_token) else {
        eprintln!("write needs the --identity that `disks --json` shows for the drive\n{USAGE}");
        return 2;
    };
    let len = image.metadata().map(|m| m.len()).unwrap_or(0);
    let picked = Picked { id: disk.to_string(), model: args.get("model").unwrap_or_default().to_string(), size: args.get("size").and_then(|s| s.parse().ok()).unwrap_or(0), serial, attachment };
    let policy = Policy { allow_fixed: args.has("allow-fixed"), image_len: len };
    let req = WriteRequest { image: &image, sha256: sha, picked, confirm, policy };
    let env = if args.has("authopen") { Env::system_authorized() } else { Env::system() };
    let r = match copy {
        None => flow::write_disk(&env, &req, out.as_mut()),
        Some((m, pack)) => flow::write_disk_macos(&env, &req, m, &pack, out.as_mut()),
    };
    report(out.as_mut(), r)
}

fn room_cmd(make: bool, args: &Args) -> i32 {
    let mut out = sink(args.has("json"));
    let request = if make {
        let number = |k: &str| args.get(k).and_then(|v| v.parse::<u64>().ok());
        let (Some(disk), Some(volume), Some(bytes), Some(confirm)) = (number("disk").and_then(|n| u32::try_from(n).ok()), args.get("volume"), number("bytes"), args.get("confirm")) else {
            eprintln!("room make needs --disk, --volume, --bytes and --confirm\n{USAGE}");
            return 2;
        };
        Some(room::Request { disk, volume: volume.into(), bytes, confirm: confirm.into(), backup: args.has("have-backup"), recovery_key: args.has("have-recovery-key") })
    } else {
        None
    };
    #[cfg(windows)]
    let r = anathema_flash::room_windows::with_system(|env| match &request {
        Some(req) => room::make(env, req, out.as_mut()),
        None => room::list(env, out.as_mut()),
    });
    #[cfg(not(windows))]
    let r = {
        let _ = request;
        Err(Failure::new("room-system", "Making room works only on Windows.", "Nothing was changed."))
    };
    report(out.as_mut(), r)
}
