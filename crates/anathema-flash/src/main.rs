//! anathema-flash: puts the Anathema online installer on a USB drive.
//!
//!   anathema-flash                     the terminal app (same as `tui`)
//!   anathema-flash disks [--json]      list drives and say which may be written
//!   anathema-flash macos-info [--json] can a copy of macOS be added to the drive, and how large is it
//!   anathema-flash fetch [--json]      download and check the signed image (no privileges); --macos: the copy too
//!   anathema-flash write --json ...    write and check it (administrator); what the apps run
//!
//! `--json` prints one event per line (apps/shared/CONTRACT.md); without it the same events print as text.

mod tui;
#[cfg(debug_assertions)]
mod testrelease;

use anathema_flash::event::{Event, Failure, JsonLines, Sink};
use anathema_flash::flow::{self, Env, WriteRequest};
use anathema_flash::safety::{Picked, Policy};
use anathema_flash::{identity, macos, platform, MIN_DRIVE_BYTES};
use std::collections::HashMap;
use std::path::PathBuf;

const USAGE: &str = "usage:
  anathema-flash [tui] [--version X.Y.Z] [--base URL-OR-FOLDER] [--cache DIR]
  anathema-flash disks [--json] [--allow-fixed]
  anathema-flash macos-info [--json]
  anathema-flash fetch [--json] [--version X.Y.Z] [--base URL-OR-FOLDER] [--cache DIR] [--macos]
  anathema-flash write [--json] --image FILE --sha256 HEX (--disk ID --model NAME --size BYTES --identity HEX --confirm TEXT [--allow-fixed] [--authopen] | --to-file FILE) [--macos PACK]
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
        const SWITCHES: &[&str] = &["json", "allow-fixed", "authopen"];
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
    // the updater starts each program of a new app once before it takes it
    if argv.first().is_some_and(|a| a == "--self-check") {
        return;
    }
    if argv.is_empty() && opened::by_itself() {
        return;
    }
    let (cmd, rest) = match argv.first().map(String::as_str) {
        None => ("tui", &argv[..]),
        Some(c) if c.starts_with("--") => ("tui", &argv[..]),
        Some(c) => (c, &argv[1..]),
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

/// The program opened by itself, as a person does who takes it for the app: no terminal that asks things, it says
/// which program to open and opens it. In a terminal it works as before.
mod opened {
    /// Windows made a console just for this program: it was double clicked.
    #[cfg(windows)]
    pub fn by_itself() -> bool {
        use windows_sys::Win32::System::Console::{FreeConsole, GetConsoleProcessList};
        use windows_sys::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONINFORMATION};
        let mut ids = [0u32; 2];
        if unsafe { GetConsoleProcessList(ids.as_mut_ptr(), 2) } != 1 {
            return false;
        }
        unsafe { FreeConsole() };
        let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
        unsafe { MessageBoxW(std::ptr::null_mut(), wide("Open Anathema.exe instead.").as_ptr(), wide("Anathema").as_ptr(), MB_ICONINFORMATION) };
        // in the download this program is in the folder "files", and the app one folder up
        if let Some(app) = std::env::current_exe().ok().and_then(|e| Some(e.parent()?.parent()?.join("Anathema.exe"))).filter(|p| p.is_file()) {
            // the console is gone and its handles with it: handing them on would fail the start
            use std::process::Stdio;
            let _ = std::process::Command::new(app).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn();
        }
        true
    }

    /// A file manager starts a program without a terminal. The app is beside the folder this one is in.
    #[cfg(target_os = "linux")]
    pub fn by_itself() -> bool {
        use std::io::IsTerminal as _;
        if std::io::stdin().is_terminal() {
            return false;
        }
        match std::env::current_exe().ok().and_then(|e| Some(e.parent()?.parent()?.join("anathema-installer"))).filter(|p| p.is_file()) {
            Some(app) => {
                let _ = std::process::Command::new(app).spawn();
            }
            // nobody who came from a file manager sees this. That is acceptable only because the app is there in the
            // download, so that it normally starts instead.
            None => eprintln!("Open anathema-installer instead."),
        }
        true
    }

    /// On a Mac it is inside the app, where nobody double clicks it.
    #[cfg(not(any(windows, target_os = "linux")))]
    pub fn by_itself() -> bool {
        false
    }
}
