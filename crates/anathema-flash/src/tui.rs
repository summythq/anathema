//! The terminal app: the same steps as the apps, on one screen.
//! Welcome, download and check the image (while the person plugs the drive in), pick the drive, say whether it gets a copy
//! of macOS too (asked only when that can be done), type its name to agree to the erase, write and check, next steps.

use anathema_flash::elevate::{self, Outcome};
use anathema_flash::elevate::failed;
use anathema_flash::event::{Event, Failure, Sink};
use anathema_flash::flow::{self, Env};
use anathema_flash::safety::Policy;
use anathema_flash::{macos, platform, MIN_DRIVE_BYTES};
use crossterm::event::{self, Event as Key, KeyCode, KeyEventKind, KeyModifiers};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Gauge, List, ListItem, ListState, Paragraph, Wrap};
use ratatui::Frame;
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::Duration;

const EMBER: Color = Color::Rgb(0xFF, 0x45, 0x3A);

enum Msg {
    Ev(Event),
    Disks(Vec<serde_json::Value>),
    Fetched(Result<anathema_flash::download::Fetched, Failure>),
    MacosFetched(Result<PathBuf, Failure>),
    Wrote(Result<(), String>),
}

#[derive(PartialEq)]
enum Screen {
    Welcome,
    Fetch,
    Pick,
    Macos,
    FetchMacos,
    Confirm,
    Write,
    Done,
    Failed(String),
}

#[derive(Clone)]
struct Row {
    id: String,
    model: String,
    size: u64,
    bus: String,
    volumes: String,
    /// which drive it is, for the writer
    identity: String,
    serial: String,
    /// what to type to agree to the erase
    confirm: String,
}

impl Row {
    fn of(d: &serde_json::Value) -> Row {
        let s = |k: &str| d[k].as_str().unwrap_or("").to_string();
        Row {
            id: s("id"),
            model: s("model"),
            size: d["size"].as_u64().unwrap_or(0),
            bus: s("bus"),
            volumes: d["volumes"].as_array().map(|a| a.iter().filter_map(|v| v.as_str()).collect::<Vec<_>>().join(", ")).unwrap_or_default(),
            identity: s("identity"),
            serial: s("serial"),
            confirm: s("confirm"),
        }
    }
    fn serial(&self) -> String {
        if self.serial.is_empty() {
            "no serial number".into()
        } else {
            format!("serial {}", self.serial)
        }
    }
    fn name(&self) -> &str {
        if self.model.trim().is_empty() {
            &self.id
        } else {
            self.model.trim()
        }
    }
}

struct App {
    screen: Screen,
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    step: String,
    progress: (u64, u64),
    log: Vec<String>,
    rows: Vec<Row>,
    hidden: usize,
    /// drives that look like another one, and what to do about it
    alike: Vec<String>,
    list: ListState,
    /// the drive as it was when Enter was pressed on it: a listing that comes in later must not put another in its place
    picked: Option<Row>,
    typed: String,
    image: Option<(PathBuf, String)>,
    /// the copy of macOS this build knows, loaded once
    manifest: Option<anathema_mediapack::Manifest>,
    /// the copy of macOS to add, when the person said yes
    pack: Option<PathBuf>,
    next: Vec<String>,
    version: Option<String>,
    base: Option<String>,
    cache: PathBuf,
    want_write: bool,
}

/// Debug builds only, `ANATHEMA_FLASH_AUTORUN=1`: the same steps with no terminal (CI has none on Windows), in this
/// process: fetch, the first drive offered, its name as the confirmation, write. Exit 0 at Done.
#[cfg(debug_assertions)]
fn autorun(version: Option<String>, base: Option<String>, cache: PathBuf) -> i32 {
    let mut out = |e: Event| match e {
        Event::Step { title, .. } => println!("{title}"),
        Event::Next(s) => s.iter().enumerate().for_each(|(i, t)| println!("{}. {t}", i + 1)),
        Event::Error { text, hint, details, .. } => eprintln!("{text} {hint}\n{details}"),
        _ => {}
    };
    let mut run = || -> Result<(), Failure> {
        let f = flow::fetch(version.as_deref(), base.as_deref(), &cache, &mut out)?;
        let found = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let f2 = found.clone();
        let policy = Policy { allow_fixed: false, image_len: MIN_DRIVE_BYTES };
        flow::list_disks(&Env::system(), &policy, &mut move |e: Event| {
            if let Event::Disk { disk } = e {
                f2.lock().unwrap().push(disk);
            }
        })?;
        let d = found.lock().unwrap().iter().find(|d| d["ok"].as_bool() == Some(true)).cloned().ok_or_else(|| Failure::new("disks", "no drive offered", ""))?;
        let d = Row::of(&d);
        let (serial, attachment) = anathema_flash::identity::from_token(&d.identity).unwrap_or_default();
        let req = flow::WriteRequest {
            image: &f.path,
            sha256: &f.sha256,
            picked: anathema_flash::safety::Picked { id: d.id, model: d.model, size: d.size, serial, attachment },
            confirm: &d.confirm,
            policy: Policy { allow_fixed: false, image_len: f.path.metadata().map(|m| m.len()).unwrap_or(0) },
        };
        flow::write_disk(&Env::system(), &req, &mut out)
    };
    match run() {
        Ok(()) => 0,
        Err(f) => {
            eprintln!("{}", f.text);
            1
        }
    }
}

pub fn run(version: Option<String>, base: Option<String>, cache: Option<PathBuf>) -> i32 {
    #[cfg(debug_assertions)]
    if std::env::var_os("ANATHEMA_FLASH_AUTORUN").is_some_and(|v| v == "1") {
        return autorun(version, base, cache.unwrap_or_else(platform::default_cache));
    }
    let (tx, rx) = channel();
    let mut app = App {
        screen: Screen::Welcome,
        tx,
        rx,
        step: String::new(),
        progress: (0, 0),
        log: Vec::new(),
        rows: Vec::new(),
        hidden: 0,
        alike: Vec::new(),
        list: ListState::default(),
        picked: None,
        typed: String::new(),
        image: None,
        manifest: macos::manifest(),
        pack: None,
        next: Vec::new(),
        version,
        base,
        cache: cache.unwrap_or_else(platform::default_cache),
        want_write: false,
    };
    let mut term = ratatui::init();
    #[cfg(debug_assertions)]
    let mut traced = String::new();
    let code = loop {
        // debug builds only: say which screen is showing, for tools/flash/tui-e2e.py
        #[cfg(debug_assertions)]
        if let Some(path) = std::env::var_os("ANATHEMA_FLASH_TUI_TRACE") {
            let now = screen_name(&app.screen);
            if now != traced {
                use std::io::Write;
                if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
                    let _ = writeln!(f, "{now}");
                }
                traced = now;
            }
        }
        if let Err(e) = term.draw(|f| draw(f, &mut app)) {
            ratatui::restore();
            eprintln!("{e}");
            return 1;
        }
        while let Ok(m) = app.rx.try_recv() {
            handle(&mut app, m);
        }
        if app.want_write {
            app.want_write = false;
            if let Some(code) = write_now(&mut app, &mut term) {
                break code;
            }
        }
        if event::poll(Duration::from_millis(80)).unwrap_or(false) {
            if let Ok(Key::Key(k)) = event::read() {
                if k.kind != KeyEventKind::Press {
                    continue;
                }
                if k.code == KeyCode::Char('c') && k.modifiers.contains(KeyModifiers::CONTROL) {
                    if may_quit(&app.screen) {
                        break 130;
                    }
                    continue;
                }
                if let Some(code) = key(&mut app, k.code) {
                    break code;
                }
            }
        }
    };
    ratatui::restore();
    if let Screen::Failed(t) = &app.screen {
        eprintln!("{t}");
    }
    code
}

#[cfg(debug_assertions)]
fn screen_name(s: &Screen) -> String {
    match s {
        Screen::Welcome => "welcome",
        Screen::Fetch => "fetch",
        Screen::Pick => "pick",
        Screen::Macos => "macos",
        Screen::FetchMacos => "fetch-macos",
        Screen::Confirm => "confirm",
        Screen::Write => "write",
        Screen::Done => "done",
        Screen::Failed(_) => "failed",
    }
    .into()
}

fn handle(app: &mut App, m: Msg) {
    match m {
        Msg::Ev(Event::Step { title, .. }) => {
            app.step = title;
            app.progress = (0, 0);
        }
        Msg::Ev(Event::Progress { done, total, .. }) => app.progress = (done, total),
        Msg::Ev(Event::Log(t)) | Msg::Ev(Event::Warn(t)) => app.log.push(t),
        Msg::Ev(Event::Next(s)) => app.next = s,
        Msg::Ev(Event::Error { text, hint, .. }) => app.log.push(format!("{text} {hint}")),
        Msg::Ev(_) => {}
        Msg::Disks(list) => {
            let before = chosen(app).map(|r| (r.id.clone(), r.identity.clone()));
            app.rows.clear();
            app.hidden = 0;
            app.alike.clear();
            for d in list {
                if d["ok"].as_bool().unwrap_or(false) {
                    app.rows.push(Row::of(&d));
                } else if d["reason"] == "not-alone" || d["reason"] == "sector-size" {
                    let r = Row::of(&d);
                    app.alike.push(format!("{} ({}, {:.1} GB): {}", r.name(), r.id, r.size as f64 / 1e9, d["why"].as_str().unwrap_or("")));
                } else if !d["system"].as_bool().unwrap_or(true) || d["reason"] == "internal-disk" {
                    app.hidden += 1;
                }
            }
            // the mark stays on its drive; when that one is gone, none is chosen for the person
            let keep = match before {
                Some(b) => app.rows.iter().position(|r| (&r.id, &r.identity) == (&b.0, &b.1)),
                None => (!app.rows.is_empty()).then_some(0),
            };
            app.list.select(keep);
        }
        Msg::Fetched(Ok(f)) => {
            // a copy of macOS the installer would not use is not offered
            app.manifest = app.manifest.take().filter(|m| macos::check_fit(&f.needs, m).is_ok());
            app.image = Some((f.path, f.sha256));
            app.screen = Screen::Pick;
            refresh(app);
        }
        Msg::Fetched(Err(f)) => app.screen = Screen::Failed(failed(&f.code, &f.text, &f.hint, &f.details)),
        Msg::MacosFetched(Ok(pack)) => {
            app.pack = Some(pack);
            app.typed.clear();
            app.screen = Screen::Confirm;
        }
        Msg::MacosFetched(Err(f)) => app.screen = Screen::Failed(failed(&f.code, &f.text, &f.hint, &f.details)),
        Msg::Wrote(Ok(())) => app.screen = Screen::Done,
        Msg::Wrote(Err(e)) => app.screen = Screen::Failed(e),
    }
}

fn refresh(app: &App) {
    let tx = app.tx.clone();
    let policy = Policy { allow_fixed: false, image_len: MIN_DRIVE_BYTES };
    std::thread::spawn(move || {
        let found = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let f2 = found.clone();
        let mut sink = move |e: Event| {
            if let Event::Disk { disk } = e {
                f2.lock().unwrap().push(disk);
            }
        };
        let _ = flow::list_disks(&Env::system(), &policy, &mut sink);
        let v = found.lock().unwrap().clone();
        let _ = tx.send(Msg::Disks(v));
    });
}

struct Forward(Sender<Msg>);

impl Sink for Forward {
    fn emit(&mut self, e: Event) {
        let _ = self.0.send(Msg::Ev(e));
    }
}

/// The writer is another process with other rights: it would go on after this program has gone, with nothing on the
/// screen, and the drive would be pulled out half written.
fn may_quit(s: &Screen) -> bool {
    !matches!(s, Screen::Write)
}

fn key(app: &mut App, code: KeyCode) -> Option<i32> {
    match (&app.screen, code) {
        (Screen::Welcome, KeyCode::Enter) => {
            app.screen = Screen::Fetch;
            let (tx, cache, v, b) = (app.tx.clone(), app.cache.clone(), app.version.clone(), app.base.clone());
            std::thread::spawn(move || {
                let r = flow::fetch(v.as_deref(), b.as_deref(), &cache, &mut Forward(tx.clone()));
                let _ = tx.send(Msg::Fetched(r));
            });
        }
        (Screen::Welcome, KeyCode::Char('q') | KeyCode::Esc) | (Screen::Pick, KeyCode::Char('q') | KeyCode::Esc) => return Some(0),
        (Screen::Done, _) => return Some(0),
        // not any key: what went wrong is read, and copied, first
        (Screen::Failed(_), KeyCode::Char('q') | KeyCode::Esc) => return Some(1),
        (Screen::Pick, KeyCode::Down | KeyCode::Char('j')) => {
            let n = app.rows.len();
            if n > 0 {
                app.list.select(Some(app.list.selected().map_or(0, |i| (i + 1) % n)));
            }
        }
        (Screen::Pick, KeyCode::Up | KeyCode::Char('k')) => {
            let n = app.rows.len();
            if n > 0 {
                app.list.select(Some((app.list.selected().unwrap_or(0) + n - 1) % n));
            }
        }
        (Screen::Pick, KeyCode::Char('r')) => refresh(app),
        (Screen::Pick, KeyCode::Enter) if chosen(app).is_some() => {
            app.picked = chosen(app).cloned();
            app.typed.clear();
            app.pack = None;
            app.screen = if offered(app).is_some() { Screen::Macos } else { Screen::Confirm };
        }
        // no is the default: only `y` adds the copy
        (Screen::Macos, KeyCode::Enter | KeyCode::Char('n')) => app.screen = Screen::Confirm,
        (Screen::Macos, KeyCode::Char('y')) => {
            if let Some(m) = offered(app).cloned() {
                app.screen = Screen::FetchMacos;
                app.progress = (0, 0);
                app.step = "Getting macOS".into();
                let (tx, cache) = (app.tx.clone(), app.cache.clone());
                std::thread::spawn(move || {
                    let r = macos::fetch(&m, &cache, &mut Forward(tx.clone()));
                    let _ = tx.send(Msg::MacosFetched(r));
                });
            }
        }
        (Screen::Macos | Screen::Confirm, KeyCode::Esc) => app.screen = Screen::Pick,
        (Screen::Confirm, KeyCode::Backspace) => {
            app.typed.pop();
        }
        (Screen::Confirm, KeyCode::Char(c)) => app.typed.push(c),
        (Screen::Confirm, KeyCode::Enter) => {
            if app.picked.as_ref().is_some_and(|r| !r.confirm.is_empty() && app.typed == r.confirm) {
                app.screen = Screen::Write;
                app.progress = (0, 0);
                app.step = "Waiting for administrator access".into();
                app.want_write = true;
            }
        }
        _ => {}
    }
    None
}

/// The copy of macOS, when this build has one and the drive picked is large enough for it.
fn offered(app: &App) -> Option<&anathema_mediapack::Manifest> {
    let r = app.picked.as_ref()?;
    app.manifest.as_ref().filter(|m| r.size >= macos::smallest_drive(m))
}

fn chosen(app: &App) -> Option<&Row> {
    app.list.selected().and_then(|i| app.rows.get(i))
}

/// Called from the main loop so it can hand the terminal to `sudo` for its password.
fn write_now(app: &mut App, term: &mut ratatui::DefaultTerminal) -> Option<i32> {
    let (Some((image, sha)), Some(row)) = (app.image.clone(), app.picked.as_ref()) else { return Some(1) };
    let mut args = elevate::write_args(&image, &sha, &row.id, &app.typed, &row.model, row.size, &row.identity);
    if let Some(pack) = &app.pack {
        args.extend(["--macos".into(), pack.display().to_string()]);
    }
    let exe = match std::env::current_exe() {
        Ok(e) => e,
        Err(e) => {
            app.screen = Screen::Failed(format!("could not find this program: {e}"));
            return None;
        }
    };
    #[cfg(unix)]
    let sudo = platform::needs_elevation();
    #[cfg(not(unix))]
    let sudo = false;
    if sudo {
        // the password prompt needs the real terminal for a moment
        ratatui::restore();
        println!("The drive is erased and written as administrator. Enter your password if asked.\n");
        let ok = std::process::Command::new("sudo").arg("-v").status().map(|s| s.success()).unwrap_or(false);
        *term = ratatui::init();
        if !ok {
            app.screen = Screen::Failed("Administrator access is needed to write the drive. Nothing was written.".into());
            return None;
        }
    }
    let tx = app.tx.clone();
    std::thread::spawn(move || {
        let mut out = Forward(tx.clone());
        let r = if sudo {
            elevate::run_sudo_cached(&exe, &args, &mut out)
        } else {
            elevate::run_elevated(&exe, &args, &mut out)
        };
        let _ = tx.send(Msg::Wrote(match r {
            Outcome::Done => Ok(()),
            Outcome::Declined => Err("Administrator access is needed to write the drive. Nothing was written.".into()),
            Outcome::Failed(t) => Err(t),
        }));
    });
    None
}

fn draw(f: &mut Frame, app: &mut App) {
    let area = f.area();
    let rows = Layout::vertical([Constraint::Length(3), Constraint::Min(5), Constraint::Length(1)]).split(area);
    let title = Line::from(vec![Span::styled(" anathema ", Style::new().fg(Color::Black).bg(EMBER).add_modifier(Modifier::BOLD)), Span::raw("  USB installer maker")]);
    f.render_widget(Paragraph::new(title).block(Block::new().borders(Borders::BOTTOM)), rows[0]);
    let body = rows[1];
    let help = match app.screen {
        Screen::Welcome => "Enter start   q quit",
        Screen::Write => "Writing. Don't quit or unplug the drive: it would be left incomplete.",
        Screen::Fetch | Screen::FetchMacos => "please wait   Ctrl-C quits (nothing is erased until the writing step)",
        Screen::Macos => "y add macOS   Enter or n no   Esc back",
        Screen::Pick => "Up/Down choose   Enter use this drive   r look again   q quit",
        Screen::Confirm => "type what is asked for, then Enter   Esc back",
        Screen::Done => "press any key",
        Screen::Failed(_) => "Press q to quit. Copy the text above first if you want to report it.",
    };
    f.render_widget(Paragraph::new(help).style(Style::new().add_modifier(Modifier::DIM)), rows[2]);
    match &app.screen {
        Screen::Welcome => para(f, body, vec![
            "This makes a USB drive that installs Anathema on a PC.".into(),
            "".into(),
            "It downloads the installer (about 150 MB), checks that it is the real one, and writes it to a USB drive.".into(),
            "Writing erases everything on that drive. Nothing on this computer is changed.".into(),
            "".into(),
            "Plug in the USB drive you want to use while the download runs.".into(),
        ]),
        Screen::Fetch | Screen::FetchMacos | Screen::Write => progress(f, body, app),
        Screen::Macos => {
            let size = offered(app).map(|m| m.download_len() as f64 / 1e9).unwrap_or(0.0);
            para(f, body, vec![
                Line::styled(format!("Also put a copy of macOS on the drive? ({size:.1} GB to download)  [y/N]"), Style::new().add_modifier(Modifier::BOLD)),
                "".into(),
                "The PC being installed then doesn't have to download it.".into(),
                "Adding it means agreeing to Apple's software license: https://www.apple.com/legal/sla/".into(),
            ]);
        }
        Screen::Pick => {
            let parts = Layout::vertical([Constraint::Min(3), Constraint::Length(2 + 2 * app.alike.len() as u16)]).split(body);
            let items: Vec<ListItem> = app
                .rows
                .iter()
                .map(|r| ListItem::new(format!("{:<28} {:<15} {:>7.1} GB   {:<4} {}   {}", r.name(), r.id, r.size as f64 / 1e9, r.bus.to_uppercase(), r.serial(), r.volumes)))
                .collect();
            if items.is_empty() && app.alike.is_empty() {
                para(f, parts[0], vec!["No USB drive found.".into(), "Plug one in (2 GB or bigger) and press r.".into()]);
            } else {
                let list = List::new(items).block(Block::new().borders(Borders::ALL).title(" Choose a USB drive ")).highlight_style(Style::new().fg(Color::Black).bg(EMBER)).highlight_symbol("> ");
                f.render_stateful_widget(list, parts[0], &mut app.list);
            }
            let mut below: Vec<Line> = app.alike.iter().map(|t| Line::styled(t.clone(), Style::new().fg(EMBER))).collect();
            if app.hidden > 0 {
                below.push(Line::styled(format!("{} drive(s) inside this computer are not shown on purpose.", app.hidden), Style::new().add_modifier(Modifier::DIM)));
            }
            para(f, parts[1], below);
        }
        Screen::Confirm => {
            let Some(r) = &app.picked else { return };
            let on_it = if r.volumes.is_empty() { "no volume with a name" } else { &r.volumes };
            let lines = vec![
                Line::styled("This erases the whole drive. Everything on it is lost.", Style::new().fg(EMBER).add_modifier(Modifier::BOLD)),
                "".into(),
                format!("Drive: {}  ({}, {:.1} GB, {})", r.name(), r.id, r.size as f64 / 1e9, r.serial()).into(),
                format!("On it now: {on_it}").into(),
                "".into(),
                (if r.serial.is_empty() { "To go on, type the name exactly:" } else { "To go on, type the name and the end of the serial number, exactly like this:" }).into(),
                Line::styled(r.confirm.clone(), Style::new().add_modifier(Modifier::BOLD)),
                Line::from(vec![Span::raw("> "), Span::styled(app.typed.clone(), Style::new().add_modifier(Modifier::BOLD)), Span::raw("_")]),
            ];
            para(f, body, lines);
        }
        Screen::Done => {
            let mut v: Vec<Line> = vec![Line::styled("The USB drive is ready.", Style::new().fg(Color::Green).add_modifier(Modifier::BOLD)), "".into()];
            for (i, s) in app.next.iter().enumerate() {
                v.push(format!("{}. {s}", i + 1).into());
            }
            para(f, body, v);
        }
        Screen::Failed(t) => {
            let mut lines = vec![Line::styled("That did not work.", Style::new().fg(EMBER).add_modifier(Modifier::BOLD)), "".into()];
            lines.extend(t.lines().map(|l| Line::from(l.to_string())));
            para(f, body, lines)
        }
    }
}

fn para(f: &mut Frame, area: Rect, lines: Vec<Line>) {
    f.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), area);
}

fn progress(f: &mut Frame, area: Rect, app: &App) {
    let parts = Layout::vertical([Constraint::Length(2), Constraint::Length(3), Constraint::Min(1)]).split(area);
    f.render_widget(Paragraph::new(app.step.clone()).style(Style::new().add_modifier(Modifier::BOLD)), parts[0]);
    let (d, t) = app.progress;
    let ratio = if t == 0 { 0.0 } else { (d as f64 / t as f64).min(1.0) };
    let label = if t == 0 { String::new() } else { format!("{:.0}%   {:.0} / {:.0} MB", ratio * 100.0, d as f64 / 1e6, t as f64 / 1e6) };
    f.render_widget(Gauge::default().gauge_style(Style::new().fg(EMBER)).ratio(ratio).label(label), parts[1]);
    let last: Vec<Line> = app.log.iter().rev().take(6).rev().map(|l| Line::from(l.clone())).collect();
    f.render_widget(Paragraph::new(last).style(Style::new().add_modifier(Modifier::DIM)), parts[2]);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ctrl_c_does_not_leave_a_writer_behind() {
        assert!(!may_quit(&Screen::Write));
        for s in [Screen::Welcome, Screen::Fetch, Screen::Pick, Screen::Macos, Screen::FetchMacos, Screen::Confirm, Screen::Done, Screen::Failed(String::new())] {
            assert!(may_quit(&s));
        }
    }
}
