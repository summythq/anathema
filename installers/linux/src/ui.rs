//! The nine screens (apps/shared/DESIGN.md): a step list on the left, the headline on the bare desk above one window,
//! the window's footer holding links and buttons. Wording is the design's; behaviour is the core's contract
//! (apps/shared/CONTRACT.md).

use crate::backend::{self, Cancel, Dirs, Job, Msg, Outcome};
use crate::failures::{self, Act, UserFail};
use crate::preflight;
use crate::update::{self, AvailableUpdate};
use crate::verdict;
use crate::widgets::*;
use anathema_hwdb::{compat, Compat, MachineInfo, PartVerdict};
use gtk::glib;
use gtk::prelude::*;
use serde_json::Value;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

const TITLES: [&str; 9] = ["Welcome", "Check this PC", "License", "Account", "Download & build", "Choose a USB drive", "Confirm", "Write & verify", "Done"];
const STATEMENTS: [&str; 9] = [
    "macOS 27, on a PC.",
    "Will it run here?",
    "Apple\u{2019}s terms.",
    "Choose a login.",
    "Building the installer.",
    "Choose a USB drive.",
    "This erases it.",
    "Writing the USB drive.",
    "Ready to boot.",
];
const WELCOME: usize = 0;
const CHECK: usize = 1;
const LICENSE: usize = 2;
const ACCOUNT: usize = 3;
const BUILD: usize = 4;
const STICK: usize = 5;
const CONFIRM: usize = 6;
const WRITE: usize = 7;
const DONE: usize = 8;

/// The display order of the parts (DESIGN.md 6.2).
const PART_ORDER: [&str; 9] = ["cpu", "ram", "gpu", "storage", "firmware", "secure-boot", "audio", "network", "usb"];
/// A "32 GB" drive is at least this many bytes (decimal).
const MIN_STICK: u64 = 30_500_000_000;
/// The build id of the macOS the core downloads: the core's own pin, so it cannot drift.
const LICENSE_BUILD: &str = anathema_media::kdk::pin::M27_BUILD;

const FAQ_URL: &str = "https://github.com/summythq/anathema/blob/main/FAQ.md";
const GUIDE_URL: &str = "https://github.com/summythq/anathema/blob/main/docs/install.md";
const DOWNLOAD_URL: &str = "https://github.com/summythq/anathema/releases";

const FALLBACK_LIMITS: [&str; 5] = [
    "The desktop uses software rendering, so graphics are slow.",
    "Wi-Fi, Bluetooth and sound do not work on most PCs.",
    "Most Ethernet adapters are untested.",
    "Spotlight has no search window and speech is silent.",
    "Apple Account services do not work.",
];

const SEP: &str = "  /  ";

#[derive(Clone, Debug)]
pub struct Disk {
    pub id: String,
    pub model: String,
    pub size: u64,
    pub bus: String,
    pub removable: bool,
    pub system: bool,
    pub volumes: Vec<String>,
    /// (id, size) of each partition.
    pub partitions: Vec<(String, u64)>,
}

impl Disk {
    pub fn from_event(v: &Value) -> Option<Disk> {
        Some(Disk {
            id: v.get("id")?.as_str()?.to_string(),
            model: v.get("model").and_then(|x| x.as_str()).unwrap_or("").to_string(),
            size: v.get("size").and_then(|x| x.as_u64()).unwrap_or(0),
            bus: v.get("bus").and_then(|x| x.as_str()).unwrap_or("").to_string(),
            removable: v.get("removable").and_then(|x| x.as_bool()).unwrap_or(false),
            system: v.get("system").and_then(|x| x.as_bool()).unwrap_or(true),
            volumes: v.get("volumes").and_then(|x| x.as_array()).map(|a| a.iter().filter_map(|s| s.as_str().map(String::from)).collect()).unwrap_or_default(),
            partitions: v.get("partitions").and_then(|x| x.as_array()).map(|a| a.iter().map(|p| (p.get("id").and_then(|x| x.as_str()).unwrap_or("").to_string(), p.get("size").and_then(|x| x.as_u64()).unwrap_or(0))).collect()).unwrap_or_default(),
        })
    }

    /// What the user must type to confirm: the model, or the id when the model is empty.
    pub fn name(&self) -> String {
        if self.model.trim().is_empty() { self.id.clone() } else { self.model.trim().to_string() }
    }

    fn location(&self, with_internal: bool) -> String {
        if !self.removable && with_internal { format!("/dev/{} (Internal)", self.id) } else { format!("/dev/{}", self.id) }
    }

    /// Whether `now`, listed again under the same id, is still the drive the user saw. The core reports no serial, so
    /// the partitions and volume names are what tells two drives of one model apart.
    fn still_same(&self, now: &Disk) -> bool {
        let layout = |d: &Disk| {
            let (mut parts, mut names) = (d.partitions.clone(), d.volume_names());
            parts.sort();
            names.sort();
            (parts, names)
        };
        !now.system && now.model == self.model && now.size == self.size && now.removable == self.removable && layout(now) == layout(self)
    }

    fn volume_names(&self) -> Vec<String> {
        self.volumes.iter().map(|v| v.rsplit('/').next().filter(|s| !s.is_empty()).unwrap_or(v).to_string()).collect()
    }

    /// What is on the drive: the volume names, or how many partitions there are when none has a readable name.
    fn contents(&self) -> Option<String> {
        match (self.volumes.is_empty(), self.partitions.len()) {
            (false, _) => Some(self.volume_names().join(", ")),
            (true, 0) => None,
            (true, 1) => Some("1 partition whose name we can\u{2019}t read. It may hold files.".into()),
            (true, n) => Some(format!("{n} partitions whose names we can\u{2019}t read. They may hold files.")),
        }
    }
}

fn size_text(bytes: u64) -> String {
    let b = bytes as f64;
    let trim = |v: f64| {
        let s = format!("{v:.1}");
        s.strip_suffix(".0").map(String::from).unwrap_or(s)
    };
    if b >= 1e12 {
        format!("{} TB", trim(b / 1e12))
    } else if b >= 1e9 {
        format!("{} GB", trim(b / 1e9))
    } else if b >= 1e6 {
        format!("{} MB", trim(b / 1e6))
    } else {
        format!("{bytes} B")
    }
}

/// Why a drive cannot be chosen, in the words of DESIGN.md 7.3. `None` means it can.
fn unavailable_reason(d: &Disk, show_fixed: bool, image: Option<u64>) -> Option<&'static str> {
    if !d.removable && !show_fixed {
        Some("This isn\u{2019}t a removable USB drive.")
    } else if d.size < MIN_STICK {
        Some("Use a drive of 32 GB or larger.")
    } else if image.is_some_and(|i| i > d.size) {
        Some("The installer is larger than this drive.")
    } else {
        None
    }
}

#[derive(Clone, PartialEq)]
enum Lic {
    Idle,
    Loading,
    /// the terms and their digest
    Ready(String, String),
    Failed(UserFail),
}

#[derive(Clone, PartialEq)]
enum Run {
    Idle,
    WaitingAdmin,
    Running,
    AdminRefused,
    Failed(UserFail),
    /// the person stopped the build
    Cancelled,
    Finished,
}

/// The self-update banner's state.
#[derive(Default)]
struct Upd {
    available: Option<AvailableUpdate>,
    later: bool,
    working: bool,
    opened_page: bool,
    /// the release has no good signature: nothing was installed, and the page is offered
    unsigned: bool,
    checks: u32,
}

#[derive(Default)]
struct State {
    screen: usize,
    /// the read-only "USB drives" page, opened from the Welcome footer
    drives_view: bool,
    limitations: Vec<String>,
    checks: Vec<Value>,
    verdicts: Vec<PartVerdict>,
    check_started: bool,
    check_running: bool,
    check_error: Option<UserFail>,
    skip_check: bool,
    license: Option<Lic>,
    free: Option<u64>,
    cache_free: Option<u64>,
    /// what has to be free where the installer is built, and in the download folder when that is another filesystem
    need: u64,
    cache_need: u64,
    /// the compiler `build` will use ("Clang 19"), or what to do about it
    compiler: Option<Result<String, String>>,
    build: Option<Run>,
    disks: Vec<Disk>,
    disks_loading: bool,
    disks_error: Option<UserFail>,
    show_fixed: bool,
    selected: Option<String>,
    backup: bool,
    write: Option<Run>,
    next_steps: Vec<String>,
    report_path: Option<String>,
    report_running: bool,
    report_error: Option<UserFail>,
    last_error: Option<(String, String, String)>,
}

impl State {
    fn run(&self, w: bool) -> Run {
        (if w { &self.write } else { &self.build }).clone().unwrap_or(Run::Idle)
    }
}

// ---------------------------------------------------------------- the build/write activity block

#[derive(Default)]
struct ActState {
    steps: Vec<(String, bool)>,
    title: Option<String>,
    fraction: Option<f64>,
    done: u64,
    total: u64,
    unit: String,
    eta: failures::Eta,
    logs: Vec<String>,
    bucket: i32,
    /// cancelled by the person: what was reached stays, without a time estimate
    stopped: bool,
}

struct ActView {
    root: gtk::Box,
    title: gtk::Label,
    bar: Bar,
    ptext: gtk::Label,
    steps: gtk::Box,
    logs: gtk::Box,
    open: Rc<Cell<bool>>,
    st: RefCell<ActState>,
}

impl ActView {
    fn new(bar_name: &str) -> ActView {
        let root = gtk::Box::new(gtk::Orientation::Vertical, 12);
        let title = text("", Face::Voice, V_STATE, false, INK);
        title.set_wrap(true);
        let bar = Bar::new(bar_name);
        let ptext = text("", Face::Sys, SYS_LABEL, false, MUTED);
        let steps = gtk::Box::new(gtk::Orientation::Vertical, 4);
        let logs = gtk::Box::new(gtk::Orientation::Vertical, 0);
        for w in [title.upcast_ref::<gtk::Widget>(), bar.area.upcast_ref(), ptext.upcast_ref(), steps.upcast_ref(), logs.upcast_ref()] {
            root.append(w);
        }
        let a = ActView { root, title, bar, ptext, steps, logs, open: Rc::new(Cell::new(false)), st: RefCell::new(ActState { bucket: -1, ..Default::default() }) };
        a.render(true);
        a
    }

    fn reset(&self) {
        *self.st.borrow_mut() = ActState { bucket: -1, ..Default::default() };
        self.open.set(false);
        self.bar.set_failed(false);
        self.render(true);
    }

    fn set_failed(&self, f: bool) {
        self.bar.set_failed(f);
    }

    fn apply(&self, v: &Value) {
        let s = |k: &str| v.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string();
        let mut st = self.st.borrow_mut();
        let mut logs_changed = false;
        let mut say: Option<String> = None;
        match v.get("event").and_then(|e| e.as_str()) {
            Some("step") => {
                if let Some(last) = st.steps.last_mut() {
                    last.1 = true;
                }
                let title = failures::step_title(&s("id"));
                st.steps.push((title.clone(), false));
                say = Some(title.clone());
                st.title = Some(title);
                st.eta.reset();
                st.fraction = None;
                st.done = 0;
                st.total = 0;
                st.bucket = -1;
            }
            Some("progress") => {
                let (d, t) = (v.get("done").and_then(|x| x.as_u64()).unwrap_or(0), v.get("total").and_then(|x| x.as_u64()).unwrap_or(0));
                if t > 0 {
                    let f = (d as f64 / t as f64).min(1.0);
                    st.fraction = Some(f);
                    st.eta.add(f);
                    st.done = d;
                    st.total = t;
                    st.unit = s("unit");
                    let b = (f * 10.0).floor() as i32;
                    if b != st.bucket {
                        st.bucket = b;
                        if b > 0 {
                            say = Some(format!("{} percent", b * 10));
                        }
                    }
                }
            }
            Some("log") => {
                st.logs.push(s("text"));
                logs_changed = true;
            }
            Some("warn") => {
                st.logs.push(format!("warning: {}", s("text")));
                logs_changed = true;
            }
            _ => return,
        }
        drop(st);
        self.render(logs_changed);
        if let Some(m) = say {
            self.root.announce(&m, gtk::AccessibleAnnouncementPriority::Medium);
        }
    }

    fn stop(&self) {
        self.st.borrow_mut().stopped = true;
        self.render(false);
    }

    fn finish(&self) {
        {
            let mut st = self.st.borrow_mut();
            if let Some(l) = st.steps.last_mut() {
                l.1 = true;
            }
            st.fraction = Some(1.0);
        }
        self.render(false);
    }

    fn progress_line(st: &ActState) -> Option<String> {
        let f = st.fraction?;
        let mut parts: Vec<String> = Vec::new();
        if st.total > 0 {
            parts.push(match st.unit.as_str() {
                "bytes" => format!("{} of {}", size_text(st.done), size_text(st.total)),
                "binaries" => format!("{} of {} programs", st.done, st.total),
                "files" => format!("{} of {} files", st.done, st.total),
                u => format!("{} of {} {u}", st.done, st.total),
            });
        }
        parts.push(format!("{:.0}%", f * 100.0));
        if f < 1.0 && !st.stopped {
            parts.push(st.eta.text().unwrap_or_else(|| "Estimating the time\u{2026}".into()));
        }
        Some(parts.join(SEP))
    }

    fn render(&self, rebuild_logs: bool) {
        let st = self.st.borrow();
        let running = st.title.is_some();
        self.title.set_visible(running);
        set_text(&self.title, st.title.as_deref().unwrap_or(""), Face::Voice, V_STATE, false, INK);
        self.bar.area.set_visible(running);
        self.bar.set(st.fraction);
        let mut line = Self::progress_line(&st);
        if line.is_none() && running && !st.stopped && reduce_motion() {
            line = Some("Working\u{2026}".into());
        }
        self.ptext.set_visible(line.is_some());
        set_text(&self.ptext, line.as_deref().unwrap_or(""), Face::Sys, SYS_LABEL, false, MUTED);
        while let Some(c) = self.steps.first_child() {
            self.steps.remove(&c);
        }
        for (t, done) in &st.steps {
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
            row.append(&square(8, *done));
            row.append(&text(t, Face::Sys, SYS_LABEL, false, if *done { MUTED } else { INK }));
            name_it(&row, &format!("{t}, {}", if *done { "done" } else if st.stopped { "stopped" } else { "in progress" }));
            self.steps.append(&row);
        }
        if rebuild_logs {
            while let Some(c) = self.logs.first_child() {
                self.logs.remove(&c);
            }
            if !st.logs.is_empty() {
                self.logs.append(&details_open(&st.logs.join("\n"), Some(st.logs.len()), self.open.clone()));
            }
        }
    }
}

// ---------------------------------------------------------------- the window

pub struct Ui {
    win: gtk::ApplicationWindow,
    desk: gtk::Box,
    sidebar: gtk::Box,
    side_steps: gtk::Box,
    head: gtk::Label,
    title: gtk::Label,
    body: gtk::Box,
    foot_left: gtk::Box,
    foot_right: gtk::Box,
    banner: gtk::Box,
    scrim: gtk::Box,
    upd: RefCell<Upd>,
    checker: Option<update::Checker>,
    mock_update_fail: bool,
    back: gtk::Button,
    next: gtk::Button,
    user: gtk::Entry,
    pass: gtk::PasswordEntry,
    pass2: gtk::PasswordEntry,
    typed: gtk::Entry,
    problem: gtk::Label,
    touched: [Cell<bool>; 3],
    acct_gen: Cell<u32>,
    build_act: ActView,
    write_act: ActView,
    /// the running fetch or build, so it can be stopped
    build_job: RefCell<Option<Cancel>>,
    lic_scroll: RefCell<Option<gtk::ScrolledWindow>>,
    err_focus: FocusSlot,
    err_msg: RefCell<String>,
    err_key: RefCell<String>,
    err_seen: Cell<bool>,
    focus_err: Cell<bool>,
    last_screen: Cell<Option<(usize, bool)>>,
    inhibit: Cell<u32>,
    dialog: Rc<RefCell<Option<gtk::Window>>>,
    st: RefCell<State>,
    dirs: Dirs,
    mock: bool,
    compat: Compat,
    shots: bool,
    gen: Cell<u32>,
}

fn vbox(sp: i32) -> gtk::Box {
    gtk::Box::new(gtk::Orientation::Vertical, sp)
}

fn hbox(sp: i32) -> gtk::Box {
    gtk::Box::new(gtk::Orientation::Horizontal, sp)
}

fn clear(b: &gtk::Box) {
    while let Some(c) = b.first_child() {
        b.remove(&c);
    }
}

fn voice(s: &str, px: f64) -> gtk::Label {
    text(s, Face::Voice, px, false, INK)
}

fn voice2(s: &str, px: f64) -> gtk::Label {
    text(s, Face::Voice, px, false, INK2)
}

fn voice_muted(s: &str, px: f64) -> gtk::Label {
    text(s, Face::Voice, px, false, MUTED)
}

fn sys(s: &str, px: f64, bold: bool) -> gtk::Label {
    text(s, Face::Sys, px, bold, INK)
}

fn sys_muted(s: &str, px: f64) -> gtk::Label {
    text(s, Face::Sys, px, false, MUTED)
}

fn mono(s: &str) -> gtk::Label {
    text(s, Face::Mono, MONO, false, INK2)
}

/// A window under 610 high. The height given is the desk's, which leaves out its 26 of margins; 0 is not laid out yet.
fn is_short(desk_height: i32) -> bool {
    desk_height > 0 && desk_height + 26 < 610
}

/// "Erase and write": only with the box ticked and the drive's name typed exactly (spaces around it ignored).
fn may_erase(backup: bool, typed: &str, disk: Option<&Disk>) -> bool {
    backup && disk.is_some_and(|d| typed.trim() == d.name())
}

/// The body text of a screen: capped width, `voice-body`.
fn body_text(s: &str) -> gtk::Widget {
    clamped(&voice2(s, V_BODY)).upcast()
}

/// A page body. When it does not fit, the scroll bar stays on screen and a fade covers the bottom edge while there is
/// more below. `at_end` opens an overflowing page scrolled to its end.
fn scroll(child: &impl IsA<gtk::Widget>, at_end: bool) -> gtk::Widget {
    let sc = gtk::ScrolledWindow::builder().child(child).vexpand(true).hexpand(true).hscrollbar_policy(gtk::PolicyType::Never).overlay_scrolling(false).build();
    let fade = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    fade.add_css_class("fade");
    fade.set_size_request(-1, 24);
    fade.set_valign(gtk::Align::End);
    fade.set_can_target(false);
    fade.set_margin_end(10);
    fade.set_opacity(0.0);
    let adj = sc.vadjustment();
    // opacity, not visibility: this runs while the page is being laid out
    let show = {
        let fade = fade.clone();
        move |a: &gtk::Adjustment| fade.set_opacity(if a.value() + a.page_size() < a.upper() - 0.5 { 1.0 } else { 0.0 })
    };
    adj.connect_value_changed(show.clone());
    let opened = Cell::new(false);
    adj.connect_changed(move |a| {
        show(a);
        if at_end && a.page_size() > 0.0 && !opened.replace(true) {
            let a = a.clone();
            glib::idle_add_local_once(move || a.set_value(a.upper() - a.page_size()));
        }
    });
    // a focused control further down must not scroll a fresh page away from its top
    if !at_end {
        glib::idle_add_local_once(move || adj.set_value(0.0));
    }
    let o = gtk::Overlay::new();
    o.set_child(Some(&sc));
    o.add_overlay(&fade);
    o.set_vexpand(true);
    o.upcast()
}

fn open_link(win: &gtk::ApplicationWindow, url: &str) {
    // only github.com pages are opened from the app
    let ok = url.strip_prefix("https://").map(|r| r.split('/').next().unwrap_or("")).is_some_and(|h| h == "github.com");
    if ok {
        gtk::UriLauncher::new(url).launch(Some(win), gtk::gio::Cancellable::NONE, |_| {});
    }
}

fn high_contrast_wanted() -> bool {
    let mut theme = gtk::Settings::default().and_then(|s| s.gtk_theme_name()).map(|t| t.to_string()).unwrap_or_default();
    theme.push_str(&std::env::var("GTK_THEME").unwrap_or_default());
    if theme.to_lowercase().contains("highcontrast") || theme.to_lowercase().contains("-hc") {
        return true;
    }
    match gtk::gio::SettingsSchemaSource::default().and_then(|src| src.lookup("org.gnome.desktop.a11y.interface", true)) {
        Some(schema) => gtk::gio::Settings::new_full(&schema, None::<&gtk::gio::SettingsBackend>, None).boolean("high-contrast"),
        None => false,
    }
}

fn machine_name(mock: bool) -> String {
    if mock {
        return "Dell OptiPlex 9020".into();
    }
    let read = |f: &str| std::fs::read_to_string(format!("/sys/class/dmi/id/{f}")).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty() && !s.to_lowercase().contains("to be filled") && !s.to_lowercase().contains("system product") && !s.to_lowercase().contains("default string"));
    let product = read("product_name").or_else(|| read("board_name"));
    match (read("sys_vendor").or_else(|| read("board_vendor")), product) {
        (Some(v), Some(p)) if p.starts_with(&v) => p,
        (Some(v), Some(p)) => format!("{v} {p}"),
        (None, Some(p)) => p,
        _ => "This PC".into(),
    }
}

pub fn build(app: &gtk::Application, mock: bool, shots: Option<String>, mock_update: Option<bool>) {
    let win = gtk::ApplicationWindow::builder().application(app).title("Anathema USB Installer").build();
    win.add_css_class("anathema");
    let hc = high_contrast_wanted();
    set_high_contrast(hc);
    if hc {
        win.add_css_class("hc");
    }
    let head = gtk::Label::builder().accessible_role(gtk::AccessibleRole::Heading).build();
    head.update_property(&[gtk::accessible::Property::Level(1)]);
    let ui = Rc::new(Ui {
        win: win.clone(),
        desk: hbox(24),
        sidebar: vbox(0),
        side_steps: gtk::Box::builder().orientation(gtk::Orientation::Vertical).accessible_role(gtk::AccessibleRole::List).build(),
        head,
        title: gtk::Label::new(None),
        body: vbox(0),
        foot_left: hbox(16),
        foot_right: hbox(12),
        banner: hbox(12),
        scrim: vbox(0),
        upd: RefCell::new(Upd::default()),
        // a mock run never touches the network unless --mock-update asks for the canned release
        checker: match (mock, mock_update) {
            (_, Some(_)) => Some(update::mock::checker()),
            (true, None) => None,
            (false, None) => Some(update::Checker::new(env!("CARGO_PKG_VERSION"), update::BundleInfo::built(), update::curl_get(), update::default_cache_file())),
        },
        mock_update_fail: mock_update == Some(true),
        back: btn("Back", Kind::Plain),
        next: btn("Next", Kind::Primary),
        user: gtk::Entry::new(),
        pass: gtk::PasswordEntry::new(),
        pass2: gtk::PasswordEntry::new(),
        typed: gtk::Entry::new(),
        problem: text(" ", Face::Sys, SYS_LABEL, false, RED),
        touched: [Cell::new(false), Cell::new(false), Cell::new(false)],
        acct_gen: Cell::new(0),
        build_act: ActView::new("Download and build progress"),
        write_act: ActView::new("Write progress"),
        build_job: RefCell::new(None),
        lic_scroll: RefCell::new(None),
        err_focus: RefCell::new(None),
        err_msg: RefCell::new(String::new()),
        err_key: RefCell::new(String::new()),
        err_seen: Cell::new(false),
        focus_err: Cell::new(false),
        last_screen: Cell::new(None),
        inhibit: Cell::new(0),
        dialog: Rc::new(RefCell::new(None)),
        st: RefCell::new(State::default()),
        dirs: Dirs::linux(),
        mock,
        compat: verdict::load(),
        shots: shots.is_some(),
        gen: Cell::new(0),
    });
    ui.layout();
    ui.wire();
    ui.refresh();
    ui.ensure_check();
    ui.check_for_update();
    ui.watch_drives();
    win.present();
    if let Some(dir) = shots {
        crate::shots::run(ui.clone(), dir);
    }
}

impl Ui {
    fn layout(self: &Rc<Self>) {
        // window: title bar, body, hairline, footer
        let title_bar = title_bar(&self.title);

        self.body.set_vexpand(true);

        let footer = hbox(12);
        footer.add_css_class("footer");
        footer.set_size_request(-1, 48);
        let spacer = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        spacer.set_hexpand(true);
        self.foot_left.set_valign(gtk::Align::Center);
        self.foot_right.set_valign(gtk::Align::Center);
        for w in [self.foot_left.upcast_ref::<gtk::Widget>(), spacer.upcast_ref(), self.foot_right.upcast_ref()] {
            footer.append(w);
        }
        self.foot_right.append(&self.back);
        self.foot_right.append(&self.next);

        let window = vbox(0);
        window.add_css_class("win");
        window.set_vexpand(true);
        window.set_margin_end(4);
        window.set_margin_bottom(4);
        let rule = hairline();
        for w in [title_bar.upcast_ref::<gtk::Widget>(), self.body.upcast_ref(), rule.upcast_ref(), footer.upcast_ref()] {
            window.append(w);
        }

        self.head.set_halign(gtk::Align::End);
        self.head.set_xalign(1.0);
        self.head.set_wrap(false);
        self.head.set_focusable(true);
        self.head.add_css_class("headline");
        self.head.set_margin_end(4);
        self.head.set_margin_bottom(16);
        let right = vbox(0);
        right.set_hexpand(true);
        right.append(&self.head);
        self.banner.add_css_class("banner");
        self.banner.set_visible(false);
        self.banner.set_margin_bottom(8);
        self.banner.set_margin_end(4);
        right.append(&self.banner);
        right.append(&window);

        self.sidebar.set_size_request(208, -1);
        self.sidebar.set_vexpand(true);
        self.side_steps.set_vexpand(true);
        name_it(&self.side_steps, "Steps");

        self.desk.set_margin_top(3);
        self.desk.set_margin_start(30);
        self.desk.set_margin_end(29);
        self.desk.set_margin_bottom(23);
        // 760 x 560 with the margins above, which a size request does not include
        self.desk.set_size_request(760 - 59, 560 - 26);
        self.desk.append(&self.sidebar);
        self.desk.append(&right);

        self.scrim.add_css_class("scrim");
        self.scrim.set_visible(false);
        let overlay = gtk::Overlay::new();
        overlay.set_child(Some(&self.desk));
        overlay.add_overlay(&self.scrim);
        self.win.set_child(Some(&overlay));

        // the toolkit's own title bar, close and minimise only
        let hb = gtk::HeaderBar::new();
        hb.set_decoration_layout(Some(":minimize,close"));
        self.win.set_titlebar(Some(&hb));
        let (_, nat_h, _, _) = hb.measure(gtk::Orientation::Vertical, -1);
        let (mut w, mut h) = (982, 704 + nat_h.max(37));
        if let Some(mon) = gtk::gdk::Display::default().and_then(|d| d.monitors().item(0)).and_downcast::<gtk::gdk::Monitor>() {
            let g = mon.geometry();
            w = w.min(g.width() - 24);
            h = h.min(g.height() - 24);
        }
        self.win.set_default_size(w, h);

        // size dependent parts: the sidebar width, the headline size, the license box
        let ui = self.clone();
        let key = Cell::new((0, 0, 0usize, false));
        self.win.add_tick_callback(move |_, _| {
            let (dw, dh) = (ui.desk.width(), ui.desk.height());
            let k = (dw, dh, ui.screen(), ui.st.borrow().drives_view);
            if key.get() != k {
                let was = key.replace(k);
                ui.sidebar.set_size_request(if dw + 59 >= 875 { 208 } else { 176 }, -1);
                ui.fit_headline();
                if let Some(sc) = ui.lic_scroll.borrow().as_ref() {
                    sc.set_min_content_height((dh + 26 - 376).clamp(160, 306));
                    sc.set_max_content_height((dh + 26 - 376).clamp(160, 306));
                }
                if ui.screen() == CONFIRM && is_short(was.1) != is_short(dh) {
                    ui.refresh();
                }
            }
            glib::ControlFlow::Continue
        });
    }

    fn fit_headline(&self) {
        let s = self.headline_text();
        let avail = (self.desk.width() - self.sidebar.width() - 24 - 4 - 59).max(200);
        let mut px = if is_short(self.desk.height()) { V_HEADLINE_SMALL } else { V_HEADLINE };
        if px == V_HEADLINE {
            let l = self.head.create_pango_layout(Some(&s));
            l.set_attributes(Some(&attrs(Face::Voice, px, false, INK)));
            if l.pixel_size().0 > avail {
                px = V_HEADLINE_SMALL;
            }
        }
        set_text(&self.head, &s, Face::Voice, px, false, INK);
    }

    fn headline_text(&self) -> String {
        let s = self.st.borrow();
        if s.drives_view { "Your USB drives.".into() } else { STATEMENTS[s.screen].into() }
    }

    fn wire(self: &Rc<Self>) {
        {
            let u = self.clone();
            self.next.connect_clicked(move |_| u.advance());
        }
        {
            let u = self.clone();
            self.back.connect_clicked(move |_| u.go_back());
        }
        for (i, e) in [self.user.clone().upcast::<gtk::Editable>(), self.pass.clone().upcast(), self.pass2.clone().upcast()].into_iter().enumerate() {
            let u = self.clone();
            e.connect_changed(move |_| u.account_changed(i));
            let leave = gtk::EventControllerFocus::new();
            let u = self.clone();
            leave.connect_leave(move |_| {
                u.touched[i].set(true);
                u.show_problem();
            });
            e.upcast_ref::<gtk::Widget>().add_controller(leave);
        }
        self.user.set_max_length(31);
        self.user.set_placeholder_text(Some("e.g. alex"));
        self.typed.set_placeholder_text(Some("Exact drive name"));
        for e in [self.user.upcast_ref::<gtk::Widget>(), self.pass.upcast_ref(), self.pass2.upcast_ref(), self.typed.upcast_ref()] {
            e.add_css_class("pfield");
        }
        {
            let u = self.clone();
            self.typed.connect_changed(move |_| u.refresh_nav());
        }
        {
            let u = self.clone();
            self.win.connect_close_request(move |_| {
                let (writing, building) = {
                    let s = u.st.borrow();
                    (s.run(true) == Run::Running, s.run(false) == Run::Running)
                };
                if writing {
                    u.dlg_keep_writing();
                    glib::Propagation::Stop
                } else if building {
                    u.dlg_stop_build(true);
                    glib::Propagation::Stop
                } else {
                    glib::Propagation::Proceed
                }
            });
        }
        // Escape is Back, Ctrl+Q and Ctrl+W close (through the same guard as the close button), F1 opens the FAQ
        let keys = gtk::ShortcutController::new();
        keys.set_scope(gtk::ShortcutScope::Global);
        let add = |trigger: &str, f: Box<dyn Fn() + 'static>| {
            if let Some(t) = gtk::ShortcutTrigger::parse_string(trigger) {
                keys.add_shortcut(gtk::Shortcut::new(Some(t), Some(gtk::CallbackAction::new(move |_, _| {
                    f();
                    glib::Propagation::Stop
                }))));
            }
        };
        let u = self.clone();
        add("Escape", Box::new(move || u.escape()));
        let u = self.clone();
        add("<Control>q", Box::new(move || u.win.close()));
        let u = self.clone();
        add("<Control>w", Box::new(move || u.win.close()));
        let u = self.clone();
        add("F1", Box::new(move || open_link(&u.win, FAQ_URL)));
        self.win.add_controller(keys);
    }

    fn escape(self: &Rc<Self>) {
        let drives = self.st.borrow().drives_view;
        if drives {
            self.st.borrow_mut().drives_view = false;
            self.refresh();
        } else if !matches!(self.screen(), BUILD | WRITE | DONE) {
            self.go_back();
        }
    }

    fn screen(&self) -> usize {
        self.st.borrow().screen
    }

    // ------------------------------------------------------------ dialogs (5.13)

    fn show_dialog(&self, title: &str, body: Vec<gtk::Widget>, buttons: Vec<DlgButton>, must_answer: bool) {
        let d = dialog(&self.win, self.scrim.upcast_ref(), title, body, buttons, must_answer);
        let slot = self.dialog.clone();
        *self.dialog.borrow_mut() = Some(d.clone());
        d.connect_close_request(move |_| {
            slot.borrow_mut().take();
            glib::Propagation::Proceed
        });
    }

    fn dlg_keep_writing(&self) {
        self.show_dialog(
            "The USB drive is still being written",
            vec![clamped(&voice2("Closing now would leave it half written, and it won\u{2019}t start up. Keep this window open until it finishes.", V_BODY)).upcast()],
            vec![dlg_button("Keep writing", Kind::Primary, || {})],
            true,
        );
    }

    fn dlg_stop_build(self: &Rc<Self>, closing: bool) {
        let u = self.clone();
        self.show_dialog(
            "Stop building?",
            vec![clamped(&voice2("What was downloaded and finished is kept, so you can carry on later.", V_BODY)).upcast()],
            vec![
                dlg_button("Stop build", Kind::Plain, move || {
                    u.cancel_build();
                    if closing {
                        u.win.destroy();
                    }
                }),
                dlg_button("Keep building", Kind::Primary, || {}),
            ],
            false,
        );
    }

    fn cancel_build(self: &Rc<Self>) {
        // it may have ended while the question was open
        if self.st.borrow().run(false) != Run::Running {
            return;
        }
        if let Some(job) = self.build_job.borrow_mut().take() {
            job.cancel();
        }
        self.build_act.stop();
        self.st.borrow_mut().build = Some(Run::Cancelled);
        self.refresh();
    }

    fn dlg_limits(self: &Rc<Self>) {
        let mut items: Vec<String> = self.st.borrow().limitations.iter().map(|t| t.replace('`', "")).collect();
        if items.is_empty() {
            items = FALLBACK_LIMITS.iter().map(|s| s.to_string()).collect();
        }
        let list = vbox(8);
        for t in &items {
            let row = hbox(12);
            let sq = square(7, true);
            sq.set_valign(gtk::Align::Start);
            sq.set_margin_top(8);
            row.append(&sq);
            row.append(&clamped(&voice2(t, V_BODY)));
            list.append(&row);
        }
        let warn = notice(true, &notice_text(None, "Use a test account and keep personal data off this system. The loader is unsigned, and some macOS protections are incomplete.").iter().collect::<Vec<_>>());
        self.show_dialog("What does not work yet", vec![list.upcast(), warn.upcast()], vec![dlg_button("Close", Kind::Primary, || {})], false);
    }

    fn dlg_licenses(self: &Rc<Self>) {
        let tv = gtk::TextView::builder().editable(false).cursor_visible(false).wrap_mode(gtk::WrapMode::WordChar).accepts_tab(false).build();
        tv.add_css_class("notices");
        tv.buffer().set_text(&crate::licenses::text());
        name_it(&tv, "Licenses");
        let sc = gtk::ScrolledWindow::builder().child(&tv).hscrollbar_policy(gtk::PolicyType::Never).vscrollbar_policy(gtk::PolicyType::Always).overlay_scrolling(false).build();
        sc.add_css_class("licbox");
        sc.set_size_request(640, 320);
        let lead = clamped(&voice2("Anathema and the open source software it includes.", V_BODY));
        self.show_dialog("Licenses", vec![lead.upcast(), sc.upcast()], vec![dlg_button("Close", Kind::Primary, || {})], false);
    }

    fn dlg_hardware(self: &Rc<Self>) {
        let u = self.clone();
        let body: Vec<gtk::Widget> = vec![
            clamped(&voice2("Open a GitHub issue draft with the board, CPU, device names and PCI IDs shown here. You can edit the draft before posting it publicly.", V_BODY)).upcast(),
            clamped(&voice_muted("GitHub receives the draft text when you open the link. Nothing else is sent, and nothing is posted until you post it on GitHub.", V_SMALL)).upcast(),
        ];
        self.show_dialog(
            "Add my hardware",
            body,
            vec![dlg_button("Cancel", Kind::Plain, || {}), dlg_button("Open draft", Kind::Primary, move || u.open_issue())],
            false,
        );
    }

    // ------------------------------------------------------------ jobs

    /// Runs `job` off the UI thread; events and the end come back here on the UI thread.
    fn run(self: &Rc<Self>, job: Job, on_event: impl Fn(&Rc<Ui>, &Value) + 'static, on_done: impl Fn(&Rc<Ui>, Outcome) + 'static) -> Cancel {
        let (tx, rx) = async_channel::unbounded();
        self.st.borrow_mut().last_error = None;
        let gen = self.gen.get();
        let cancel = backend::spawn(job, self.dirs.clone(), self.mock, tx);
        let (ui, stop) = (self.clone(), cancel.clone());
        glib::spawn_future_local(async move {
            while let Ok(m) = rx.recv().await {
                // a job from before a --shots reset must not touch the new run
                if ui.gen.get() != gen || stop.is_cancelled() {
                    break;
                }
                match m {
                    Msg::Event(v) => {
                        if v.get("event").and_then(|e| e.as_str()) == Some("error") {
                            let g = |k: &str| v.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string();
                            ui.st.borrow_mut().last_error = Some((g("code"), g("text"), g("hint")));
                        }
                        on_event(&ui, &v)
                    }
                    Msg::Finished(o) => {
                        on_done(&ui, o);
                        break;
                    }
                }
            }
        });
        cancel
    }

    /// What to show when a job failed: a plain message and one button, the raw text kept for Details.
    fn failure(&self, o: &Outcome) -> UserFail {
        match self.st.borrow().last_error.clone() {
            Some((c, t, h)) => failures::failure(&c, &t, &h, Some(o.code), &o.detail),
            None => failures::failure("", "", "", Some(o.code), &o.detail),
        }
    }

    fn last_error_code(&self) -> String {
        self.st.borrow().last_error.as_ref().map(|e| e.0.clone()).unwrap_or_default()
    }

    pub fn ensure_check(self: &Rc<Self>) {
        {
            let mut s = self.st.borrow_mut();
            if s.check_started {
                return;
            }
            s.check_started = true;
            s.check_running = true;
            s.check_error = None;
            s.compiler = Some(self.probe_compiler());
            s.checks.clear();
            s.verdicts.clear();
            // the list comes from the hardware database (the copy built into the app); the core's own list is not used
            s.limitations = anathema_hwdb::Limits::embedded().limits.into_iter().map(|l| l.text).collect();
        }
        self.run(
            Job::Check,
            |ui, v| match v.get("event").and_then(|e| e.as_str()) {
                Some("check") => {
                    let pv = verdict::for_check(&ui.compat, v);
                    let mut s = ui.st.borrow_mut();
                    s.checks.push(v.clone());
                    if let Some(pv) = pv {
                        s.verdicts.push(pv);
                    }
                    drop(s);
                    ui.refresh_screens(&[WELCOME, CHECK]);
                }
                _ => {}
            },
            |ui, o| {
                {
                    let mut s = ui.st.borrow_mut();
                    s.check_running = false;
                    if o.code != 0 {
                        drop(s);
                        let f = ui.failure(&o);
                        ui.st.borrow_mut().check_error = Some(f);
                    }
                }
                ui.refresh_screens(&[WELCOME, CHECK]);
            },
        );
    }

    /// The read-only "USB drives" page. The drive list waits for the hardware check, which owns the core's event sink.
    fn open_drives_view(self: &Rc<Self>) {
        self.st.borrow_mut().drives_view = true;
        self.st.borrow_mut().disks_loading = true;
        self.st.borrow_mut().disks.clear();
        self.refresh();
        let u = self.clone();
        let gen = self.gen.get();
        fn when_idle(u: Rc<Ui>, gen: u32) {
            if u.gen.get() != gen || !u.st.borrow().drives_view {
                return;
            }
            if u.st.borrow().check_running {
                Ui::delay(move || when_idle(u, gen), 300);
            } else {
                u.load_disks();
            }
        }
        when_idle(u, gen);
    }

    fn rescan_check(self: &Rc<Self>) {
        // the core's event sink is process wide: never start a second job while the first still talks
        if self.st.borrow().check_running {
            return;
        }
        self.st.borrow_mut().check_started = false;
        self.ensure_check();
        self.refresh();
    }

    fn load_license(self: &Rc<Self>) {
        self.st.borrow_mut().license = Some(Lic::Loading);
        self.refresh_screens(&[LICENSE]);
        self.run(
            Job::Fetch { accept: false, reviewed: None },
            |ui, v| {
                if v.get("event").and_then(|e| e.as_str()) == Some("license") {
                    let t = v.get("text").and_then(|x| x.as_str()).unwrap_or("").to_string();
                    let sha = v.get("sha256").and_then(|x| x.as_str()).unwrap_or("").to_string();
                    ui.st.borrow_mut().license = Some(Lic::Ready(t, sha));
                    ui.refresh_screens(&[LICENSE]);
                }
            },
            |ui, o| {
                // exit code 3 with the license shown is the expected outcome here
                if !matches!(ui.st.borrow().license, Some(Lic::Ready(..))) {
                    let f = ui.failure(&o);
                    ui.st.borrow_mut().license = Some(Lic::Failed(f));
                }
                ui.refresh_screens(&[LICENSE]);
            },
        );
    }

    fn free_space(&self, dir: &std::path::Path) -> Option<u64> {
        if self.mock {
            return Some(if crate::mock::scenario() == "space" { 21_000_000_000 } else { 128_000_000_000 });
        }
        std::fs::create_dir_all(dir).ok()?;
        let out = std::process::Command::new("df").args(["--output=avail", "-B1"]).arg(dir).output().ok()?;
        String::from_utf8_lossy(&out.stdout).lines().nth(1)?.trim().parse().ok()
    }

    fn probe_compiler(&self) -> Result<String, String> {
        if self.mock {
            return if crate::mock::scenario() == "no-clang" { Err("Install Clang 17 or later, then check again.".into()) } else { Ok("Clang 19".into()) };
        }
        preflight::compiler(&backend::assets_dir()).map(|(_, v)| format!("Clang {v}"))
    }

    /// What the finished installer takes on a drive: the APFS image plus the boot partition (stick.rs layout).
    fn installer_size(&self) -> Option<u64> {
        if self.mock {
            return Some(30_279_000_000);
        }
        let apfs = std::fs::metadata(self.dirs.out.join("apfs.img")).ok()?.len();
        Some(apfs + (201 << 20) + (1 << 20))
    }

    fn done_esp_exists(&self) -> bool {
        !self.mock && self.dirs.out.join(".done").join("esp").exists()
    }

    fn space_ok(&self) -> bool {
        self.space_ok_in(&self.st.borrow())
    }

    fn space_ok_in(&self, s: &State) -> bool {
        self.done_esp_exists() || (s.free.is_some_and(|f| f >= s.need) && (s.cache_need == 0 || s.cache_free.is_some_and(|f| f >= s.cache_need)))
    }

    /// Free space, the room the build needs and the compiler, looked at again each time the account screen opens.
    fn refresh_space(&self) {
        use std::os::unix::fs::MetadataExt;
        let (free, cache_free) = (self.free_space(&self.dirs.out), self.free_space(&self.dirs.cache));
        let dev = |p: &std::path::Path| std::fs::metadata(p).ok().map(|m| m.dev());
        let len = |n: &str| std::fs::metadata(self.dirs.cache.join(n)).map(|m| m.len()).unwrap_or(0);
        let (need, cache_need) = if self.mock {
            preflight::space_need(0, false, true)
        } else {
            let complete = self.dirs.cache.join("InstallAssistant.sha256").is_file() && len("InstallAssistant.pkg") > 0;
            let have = len("InstallAssistant.pkg").max(len("InstallAssistant.pkg.part"));
            preflight::space_need(have, complete, dev(&self.dirs.out) == dev(&self.dirs.cache))
        };
        let compiler = self.probe_compiler();
        let mut s = self.st.borrow_mut();
        (s.free, s.cache_free, s.need, s.cache_need, s.compiler) = (free, cache_free, need, cache_need, Some(compiler));
    }

    fn start_build(self: &Rc<Self>) {
        if self.st.borrow().run(false) == Run::Running {
            return;
        }
        self.st.borrow_mut().build = Some(Run::Running);
        self.build_act.reset();
        let (user, password) = (self.user.text().to_string(), self.pass.text().to_string());
        // the password is not kept in the fields while the build runs
        self.pass.set_text("");
        self.pass2.set_text("");
        let reviewed = match &self.st.borrow().license {
            Some(Lic::Ready(_, sha)) if !sha.is_empty() => Some(sha.clone()),
            _ => None,
        };
        self.refresh();
        let fail = |ui: &Rc<Ui>, o: Outcome| {
            let f = ui.failure(&o);
            ui.build_act.set_failed(true);
            ui.st.borrow_mut().build = Some(Run::Failed(f));
            ui.refresh();
        };
        let job = self.run(
            Job::Fetch { accept: true, reviewed },
            |ui, v| ui.build_act.apply(v),
            move |ui, o| {
                if o.code != 0 {
                    // changed terms are read and agreed to again
                    if ui.last_error_code() == "license" {
                        ui.st.borrow_mut().license = None;
                        ui.st.borrow_mut().build = None;
                        ui.go(LICENSE);
                        return;
                    }
                    return fail(ui, o);
                }
                let job = ui.run(
                    Job::Build { user: user.clone(), password: password.clone() },
                    |ui, v| ui.build_act.apply(v),
                    move |ui, o| {
                        if o.code == 0 {
                            ui.build_act.finish();
                            ui.st.borrow_mut().build = Some(Run::Finished);
                            ui.refresh();
                        } else {
                            fail(ui, o)
                        }
                    },
                );
                *ui.build_job.borrow_mut() = Some(job);
            },
        );
        *self.build_job.borrow_mut() = Some(job);
    }

    fn load_disks(self: &Rc<Self>) {
        {
            let mut s = self.st.borrow_mut();
            s.disks.clear();
            s.disks_loading = true;
            s.disks_error = None;
        }
        self.refresh_screens(&[STICK, WELCOME]);
        self.run(
            Job::Disks,
            |ui, v| {
                if v.get("event").and_then(|e| e.as_str()) == Some("disk") {
                    if let Some(d) = Disk::from_event(v) {
                        ui.st.borrow_mut().disks.push(d);
                    }
                }
            },
            |ui, o| {
                let failed = if o.code != 0 { Some(ui.failure(&o)) } else { None };
                {
                    let mut s = ui.st.borrow_mut();
                    s.disks_loading = false;
                    s.disks_error = failed;
                    // a selection that is no longer offered is dropped
                    let offered: Vec<String> = ui.offered_in(&s).iter().map(|d| d.id.clone()).collect();
                    if s.selected.as_ref().is_some_and(|id| !offered.contains(id)) {
                        s.selected = None;
                    }
                }
                ui.refresh_screens(&[STICK, WELCOME]);
            },
        );
    }

    /// The drives that can be chosen (the system drive is never in `disks` here).
    fn offered_in(&self, s: &State) -> Vec<Disk> {
        let image = self.installer_size();
        s.disks.iter().filter(|d| !d.system && unavailable_reason(d, s.show_fixed, image).is_none()).cloned().collect()
    }

    fn offered(&self) -> Vec<Disk> {
        self.offered_in(&self.st.borrow())
    }

    fn selected_disk(&self) -> Option<Disk> {
        let s = self.st.borrow();
        let id = s.selected.clone()?;
        s.disks.iter().find(|d| d.id == id).cloned()
    }

    /// The list refreshes by itself when a drive is plugged in or taken out (a watch on /dev).
    fn watch_drives(self: &Rc<Self>) {
        if self.mock {
            return;
        }
        let dev = gtk::gio::File::for_path("/dev");
        let Ok(mon) = dev.monitor_directory(gtk::gio::FileMonitorFlags::NONE, gtk::gio::Cancellable::NONE) else { return };
        let ui = self.clone();
        let pending = Rc::new(Cell::new(false));
        mon.connect_changed(move |_, f, _, _| {
            let name = f.basename().map(|b| b.to_string_lossy().to_string()).unwrap_or_default();
            if !["sd", "nvme", "mmcblk", "vd"].iter().any(|p| name.starts_with(p)) || pending.replace(true) {
                return;
            }
            let (u, p) = (ui.clone(), pending.clone());
            Ui::delay(move || {
                p.set(false);
                let (on_list, loading) = {
                    let s = u.st.borrow();
                    ((s.screen == STICK || s.drives_view) && u.dialog.borrow().is_none(), s.disks_loading)
                };
                if on_list && !loading {
                    u.load_disks();
                }
            }, 600);
        });
        // the monitor lives as long as the window
        std::mem::forget(mon);
    }

    fn start_write(self: &Rc<Self>) {
        let Some(sel) = self.selected_disk() else { return };
        {
            let mut s = self.st.borrow_mut();
            s.write = Some(Run::WaitingAdmin);
        }
        self.write_act.reset();
        self.refresh();
        // list the drives again right before writing: the drive must still be the one the user saw
        let found: Rc<RefCell<Option<Disk>>> = Rc::new(RefCell::new(None));
        let (f2, want) = (found.clone(), sel.clone());
        self.run(
            Job::Disks,
            move |_, v| {
                if let Some(d) = Disk::from_event(v).filter(|d| d.id == want.id) {
                    *f2.borrow_mut() = Some(d);
                }
            },
            move |ui, _| {
                let now = found.borrow().clone();
                let gone = match &now {
                    None => true,
                    Some(d) => !sel.still_same(d),
                };
                if gone {
                    let mut f = failures::failure("drive-gone", "", "", None, "");
                    f.details.clear();
                    ui.st.borrow_mut().write = Some(Run::Failed(f));
                    ui.refresh();
                    return;
                }
                let d = now.unwrap();
                ui.st.borrow_mut().write = Some(Run::Running);
                ui.refresh();
                ui.run(
                    Job::WriteStick { disk: d.id.clone(), allow_fixed: !d.removable },
                    |ui, v| {
                        if v.get("event").and_then(|e| e.as_str()) == Some("next") {
                            let steps = v.get("steps").and_then(|x| x.as_array()).map(|a| a.iter().filter_map(|s| s.as_str().map(String::from)).collect()).unwrap_or_default();
                            ui.st.borrow_mut().next_steps = steps;
                        } else {
                            ui.write_act.apply(v)
                        }
                    },
                    |ui, o| {
                        if o.code == 0 {
                            ui.write_act.finish();
                            ui.st.borrow_mut().write = Some(Run::Finished);
                            ui.refresh();
                            // the bar shows 100 percent for a second, then the screen moves on by itself
                            Ui::delay({
                                let u = ui.clone();
                                move || {
                                    if u.screen() == WRITE && u.st.borrow().run(true) == Run::Finished {
                                        u.go(DONE);
                                    }
                                }
                            }, 1000);
                            return;
                        } else if ui.last_error_code() == "admin" {
                            ui.st.borrow_mut().write = Some(Run::AdminRefused);
                        } else {
                            let f = ui.failure(&o);
                            ui.write_act.set_failed(true);
                            ui.st.borrow_mut().write = Some(Run::Failed(f));
                        }
                        ui.refresh();
                    },
                );
            },
        );
    }

    fn report_zip(&self) -> std::path::PathBuf {
        let dir = glib::user_special_dir(glib::UserDirectory::Downloads).unwrap_or_else(|| std::env::var_os("HOME").map(std::path::PathBuf::from).unwrap_or_default().join("Downloads"));
        let _ = std::fs::create_dir_all(&dir);
        dir.join("anathema-report.zip")
    }

    fn make_report(self: &Rc<Self>) {
        let zip = self.report_zip();
        {
            let mut s = self.st.borrow_mut();
            s.report_running = true;
            s.report_error = None;
        }
        self.refresh();
        self.run(
            Job::Report { zip },
            |ui, v| {
                if v.get("event").and_then(|e| e.as_str()) == Some("report") {
                    ui.st.borrow_mut().report_path = v.get("path").and_then(|x| x.as_str()).map(String::from);
                }
            },
            |ui, o| {
                let failed = if o.code != 0 { Some(ui.failure(&o)) } else { None };
                {
                    let mut s = ui.st.borrow_mut();
                    s.report_running = false;
                    s.report_error = failed;
                }
                ui.refresh();
            },
        );
    }

    /// `Show in Files`: ask the file manager over D-Bus, fall back to opening the folder.
    fn show_in_files(&self, path: &str) {
        let file = gtk::gio::File::for_path(path);
        let uri = file.uri().to_string();
        let folder = file.parent();
        let win = self.win.clone();
        let fallback = move || {
            if let Some(f) = &folder {
                gtk::FileLauncher::new(Some(f)).launch(Some(&win), gtk::gio::Cancellable::NONE, |_| {});
            }
        };
        let fb = fallback.clone();
        gtk::gio::bus_get(gtk::gio::BusType::Session, gtk::gio::Cancellable::NONE, move |conn| {
            let Ok(conn) = conn else { return fallback() };
            conn.call(
                Some("org.freedesktop.FileManager1"),
                "/org/freedesktop/FileManager1",
                "org.freedesktop.FileManager1",
                "ShowItems",
                Some(&(vec![uri], "").to_variant()),
                None,
                gtk::gio::DBusCallFlags::NONE,
                2000,
                gtk::gio::Cancellable::NONE,
                move |r| {
                    if r.is_err() {
                        fb()
                    }
                },
            );
        });
    }

    // ------------------------------------------------------------ navigation

    /// (user name problem, password problem, which password field the second belongs to)
    fn account_problem(&self) -> (Option<&'static str>, Option<(&'static str, usize)>) {
        let u = self.user.text();
        let up = if !(u.chars().next().is_some_and(|c| c.is_ascii_alphabetic()) && u.chars().count() <= 31 && u.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')) {
            Some("Start with a letter. Use up to 31 letters, numbers or underscores.")
        } else {
            None
        };
        let (p, p2) = (self.pass.text(), self.pass2.text());
        let pp = if p.chars().count() < 4 {
            Some(("Use at least 4 characters.", 1))
        } else if p != p2 {
            Some(("The two passwords don\u{2019}t match.", 2))
        } else {
            None
        };
        (up, pp)
    }

    fn account_changed(self: &Rc<Self>, field: usize) {
        self.touched[field].set(true);
        // a mid-word problem is never shown: wait for 600 ms of quiet
        let gen = self.acct_gen.get().wrapping_add(1);
        self.acct_gen.set(gen);
        let u = self.clone();
        Ui::delay(move || {
            if u.acct_gen.get() == gen {
                u.show_problem();
            }
        }, 600);
        self.refresh_nav();
    }

    fn show_problem(&self) {
        let (u, p) = self.account_problem();
        let shown = match (u, p) {
            (Some(m), _) if self.touched[0].get() => Some((m, true)),
            (_, Some((m, f))) if self.touched[f].get() => Some((m, true)),
            (None, None) => Some(("Your password stays on this PC. It is never saved or logged.", false)),
            _ => None,
        };
        match shown {
            Some((m, true)) => set_text(&self.problem, m, Face::Sys, SYS_LABEL, false, RED),
            Some((m, false)) => set_text(&self.problem, m, Face::Sys, SYS_LABEL, false, MUTED),
            None => set_text(&self.problem, " ", Face::Sys, SYS_LABEL, false, RED),
        }
    }

    fn check_blocks_in(&self, s: &State) -> bool {
        s.checks.iter().any(|c| {
            let item = c.get("item").and_then(|v| v.as_str()).unwrap_or("");
            (item == "cpu" || item == "firmware") && c.get("status").and_then(|v| v.as_str()) == Some("unsupported")
        })
    }

    fn can_advance(&self) -> bool {
        let s = self.st.borrow();
        match s.screen {
            WELCOME => backend::app_complete(self.mock),
            CHECK => s.skip_check || (!s.check_running && s.check_error.is_none() && !s.checks.is_empty() && !self.check_blocks_in(&s)),
            LICENSE => matches!(s.license, Some(Lic::Ready(..))),
            ACCOUNT => {
                let (u, p) = self.account_problem();
                u.is_none() && p.is_none() && matches!(s.compiler, Some(Ok(_))) && self.space_ok_in(&s)
            }
            BUILD => matches!(s.run(false), Run::Finished | Run::Cancelled),
            STICK => s.selected.as_ref().is_some_and(|id| self.offered_in(&s).iter().any(|d| &d.id == id)),
            CONFIRM => {
                let sel = s.selected.as_ref().and_then(|id| s.disks.iter().find(|d| &d.id == id));
                may_erase(s.backup, &self.typed.text(), sel)
            }
            WRITE => false,
            _ => true,
        }
    }

    pub fn go(self: &Rc<Self>, i: usize) {
        {
            let mut s = self.st.borrow_mut();
            s.screen = i;
            s.drives_view = false;
        }
        match i {
            CHECK | WELCOME => {
                self.ensure_check();
                if i == WELCOME {
                    self.check_for_update();
                }
            }
            LICENSE => {
                if !matches!(self.st.borrow().license, Some(Lic::Ready(..)) | Some(Lic::Loading)) {
                    self.load_license();
                }
            }
            ACCOUNT => {
                self.refresh_space();
                self.show_problem();
            }
            BUILD => {
                if matches!(self.st.borrow().run(false), Run::Idle) {
                    self.start_build();
                }
            }
            STICK => self.load_disks(),
            CONFIRM => {
                if !self.shots {
                    self.st.borrow_mut().backup = false;
                    self.typed.set_text("");
                }
            }
            WRITE => {
                let run = self.st.borrow().run(true);
                // the pictures show a failed or refused write as it is instead of trying again
                if matches!(run, Run::Idle) || (!self.shots && matches!(run, Run::Failed(..) | Run::AdminRefused)) {
                    self.start_write();
                }
            }
            _ => {}
        }
        self.refresh();
    }

    fn advance(self: &Rc<Self>) {
        if self.st.borrow().drives_view {
            self.st.borrow_mut().drives_view = false;
            self.refresh();
            return;
        }
        match self.screen() {
            DONE => self.win.close(),
            BUILD if self.st.borrow().run(false) == Run::Cancelled => self.go(ACCOUNT),
            // a password given again always builds; finished steps are kept by the core
            ACCOUNT => {
                self.st.borrow_mut().build = None;
                self.go(BUILD);
            }
            i if i + 1 < TITLES.len() => self.go(i + 1),
            _ => {}
        }
    }

    fn go_back(self: &Rc<Self>) {
        let i = self.screen();
        if i > 0 && i != WRITE && i != DONE {
            if i == ACCOUNT {
                // the password is wiped when the person leaves the account screen backwards
                self.pass.set_text("");
                self.pass2.set_text("");
            }
            self.go(i - 1);
        }
    }

    // ------------------------------------------------------------ drawing the window

    fn refresh_screens(self: &Rc<Self>, screens: &[usize]) {
        if screens.contains(&self.screen()) {
            self.refresh();
        }
    }

    pub fn refresh(self: &Rc<Self>) {
        let (cur, drives_view) = {
            let s = self.st.borrow();
            (s.screen, s.drives_view)
        };
        // sidebar
        clear(&self.sidebar);
        clear(&self.side_steps);
        let brand = hbox(10);
        brand.set_margin_top(8);
        brand.set_margin_bottom(24);
        let mark = art_view(mark_art(), None);
        mark.set_valign(gtk::Align::Center);
        brand.append(&mark);
        let name = text("Anathema", Face::Sys, SYS_BRAND, true, INK);
        name.set_wrap(false);
        hide_from_at(&name);
        brand.append(&name);
        self.sidebar.append(&brand);
        for (i, t) in TITLES.iter().enumerate() {
            let row = gtk::Box::builder().orientation(gtk::Orientation::Horizontal).spacing(12).accessible_role(gtk::AccessibleRole::ListItem).build();
            row.set_size_request(-1, 37);
            let state = if i == cur { "current" } else if i < cur { "complete" } else { "later" };
            name_it(&row, &format!("Step {} of 9, {t}, {state}", i + 1));
            let m = step_marker(if i == cur { 0 } else if i < cur { -1 } else { 1 });
            let mc = gtk::Box::new(gtk::Orientation::Horizontal, 0);
            mc.set_size_request(12, -1);
            mc.append(&m);
            row.append(&mc);
            let l = text(t, Face::Sys, SYS_BODY, i == cur, if i == cur { INK } else { MUTED });
            l.set_wrap(false);
            l.set_valign(gtk::Align::Center);
            hide_from_at(&l);
            row.append(&l);
            self.side_steps.append(&row);
        }
        self.sidebar.append(&self.side_steps);
        let foot = vbox(2);
        foot.append(&text("Linux  /  Beta 1", Face::Sys, SYS_SMALL, false, MUTED));
        foot.append(&text(&format!("Version {}", env!("CARGO_PKG_VERSION")), Face::Sys, SYS_SMALL, false, MUTED));
        self.sidebar.append(&foot);

        // headline and caption
        let caption = if drives_view { "USB drives" } else { TITLES[cur] };
        set_text(&self.title, caption, Face::Sys, SYS_CAPTION, true, INK);
        self.fit_headline();

        // body: the persistent widgets are taken out of the old page before it is thrown away
        for e in [self.user.upcast_ref::<gtk::Widget>(), self.pass.upcast_ref(), self.pass2.upcast_ref(), self.typed.upcast_ref(), self.build_act.root.upcast_ref(), self.write_act.root.upcast_ref(), self.problem.upcast_ref()] {
            e.unparent();
        }
        self.err_seen.set(false);
        *self.err_focus.borrow_mut() = None;
        *self.lic_scroll.borrow_mut() = None;
        clear(&self.body);
        let page = if drives_view {
            self.page_stick(true)
        } else {
            match cur {
                WELCOME => self.page_welcome(),
                CHECK => self.page_check(),
                LICENSE => self.page_license(),
                ACCOUNT => self.page_account(),
                BUILD => self.page_build(),
                STICK => self.page_stick(false),
                CONFIRM => self.page_confirm(),
                WRITE => self.page_write(),
                _ => self.page_done(),
            }
        };
        self.body.append(&page);
        if !self.err_seen.get() {
            self.err_key.borrow_mut().clear();
        }
        self.refresh_nav();
        // a new screen: the headline takes focus so a screen reader reads it, and the first Tab reaches the first control
        let key = (cur, drives_view);
        if self.last_screen.get() != Some(key) {
            self.last_screen.set(Some(key));
            GtkWindowExt::set_focus(&self.win, Some(&self.head));
        } else if GtkWindowExt::focus(&self.win).is_none() {
            GtkWindowExt::set_focus(&self.win, Some(&self.head));
        }
        if self.focus_err.replace(false) {
            if let Some(w) = self.err_focus.borrow().clone() {
                w.grab_focus();
                // errors are announced at once, and focus is on the button that fixes them
                w.announce(&self.err_msg.borrow(), gtk::AccessibleAnnouncementPriority::High);
            }
        }
    }

    pub fn refresh_nav(self: &Rc<Self>) {
        let (cur, build, drives_view) = {
            let s = self.st.borrow();
            (s.screen, s.run(false), s.drives_view)
        };
        let label = if drives_view {
            "Back to steps"
        } else {
            match cur {
                WELCOME => "Begin",
                LICENSE => "Agree",
                ACCOUNT => "Download & build",
                BUILD if build == Run::Cancelled => "Back to account",
                BUILD => "Choose a USB drive",
                CONFIRM => "Erase and write",
                DONE => "Finish",
                _ => "Next",
            }
        };
        self.next.set_label(label);
        let kind = match (cur, drives_view) {
            (_, true) => Kind::Primary,
            (LICENSE, _) => Kind::Quiet,
            (CONFIRM, _) => Kind::Danger,
            _ => Kind::Primary,
        };
        set_kind(&self.next, kind);
        // only the license and erase screens have no default button: Return must never accept or erase
        let default = (cur != LICENSE && cur != CONFIRM) || drives_view;
        self.win.set_default_widget(if default { Some(self.next.upcast_ref::<gtk::Widget>()) } else { None });
        self.back.set_visible(!drives_view && !matches!(cur, WELCOME | WRITE | DONE) && !(cur == BUILD && build == Run::Cancelled));
        self.back.set_sensitive(!(cur == BUILD && build == Run::Running));
        self.next.set_visible(drives_view || cur != WRITE);
        self.next.set_sensitive(drives_view || self.can_advance());

        // links on the left
        clear(&self.foot_left);
        let add = |l: gtk::Button, f: Box<dyn Fn(&Rc<Ui>) + 'static>| {
            let u = self.clone();
            l.connect_clicked(move |_| f(&u));
            self.foot_left.append(&l);
        };
        if drives_view {
            // nothing on the left
        } else {
            match cur {
                WELCOME => add(link("USB drives"), Box::new(|u| u.open_drives_view())),
                CHECK => {
                    add(link("Rescan"), Box::new(|u| u.rescan_check()));
                    if !self.st.borrow().checks.is_empty() {
                        add(link("Add my hardware"), Box::new(|u| u.dlg_hardware()));
                    }
                }
                ACCOUNT => {
                    if !self.space_ok() || matches!(self.st.borrow().compiler, Some(Err(_))) {
                        add(link("Check again"), Box::new(|u| {
                            u.refresh_space();
                            u.refresh();
                        }));
                    }
                }
                BUILD => {
                    if build == Run::Running {
                        add(link("Cancel"), Box::new(|u| u.dlg_stop_build(false)));
                    }
                }
                STICK => add(link("Rescan"), Box::new(|u| u.load_disks())),
                DONE => add(link("Installation guide"), Box::new(|u| open_link(&u.win, GUIDE_URL))),
                _ => {}
            }
        }
        self.update_inhibit();
        self.refresh_update();
    }

    /// Keep the PC awake while building and writing (DESIGN.md 9.3).
    fn update_inhibit(&self) {
        let want = self.busy();
        let Some(app) = self.win.application() else { return };
        if want && self.inhibit.get() == 0 && !self.shots {
            let c = app.inhibit(Some(&self.win), gtk::ApplicationInhibitFlags::IDLE | gtk::ApplicationInhibitFlags::SUSPEND, Some("Anathema is working on your USB drive"));
            self.inhibit.set(c);
        } else if !want && self.inhibit.get() != 0 {
            app.uninhibit(self.inhibit.get());
            self.inhibit.set(0);
        }
    }

    // ------------------------------------------------------------ installer updates

    fn busy(&self) -> bool {
        let s = self.st.borrow();
        s.run(false) == Run::Running || matches!(s.run(true), Run::Running | Run::WaitingAdmin)
    }

    /// At most two checks per launch (start, and the Welcome screen once more). Every problem is silent.
    fn check_for_update(self: &Rc<Self>) {
        let Some(checker) = self.checker.clone() else { return };
        {
            let mut u = self.upd.borrow_mut();
            if u.checks >= 2 || u.available.is_some() {
                return;
            }
            u.checks += 1;
        }
        let (tx, rx) = async_channel::bounded(1);
        std::thread::spawn(move || {
            let _ = tx.send_blocking(checker.check());
        });
        let ui = self.clone();
        glib::spawn_future_local(async move {
            if let Ok(Some(found)) = rx.recv().await {
                ui.upd.borrow_mut().available = Some(found);
                ui.refresh_update();
            }
        });
    }

    fn refresh_update(self: &Rc<Self>) {
        let (avail, later, working, opened, unsigned) = {
            let u = self.upd.borrow();
            (u.available.is_some(), u.later, u.working, u.opened_page, u.unsigned)
        };
        // held back while a build or a write runs; an update already under way keeps its message
        let show = update::show_banner(avail, later, self.busy()) || ((working || opened || unsigned) && avail && !later);
        self.banner.set_visible(show);
        if !show {
            return;
        }
        clear(&self.banner);
        let msg = if working {
            "Updating\u{2026} Anathema will restart."
        } else if unsigned {
            "This update isn\u{2019}t signed by Anathema, so it wasn\u{2019}t installed."
        } else if opened {
            "We couldn\u{2019}t install the update here, so the download page is open in your browser."
        } else {
            "A new version of Anathema is available."
        };
        let l = sys(msg, SYS_LABEL, true);
        l.set_hexpand(true);
        l.set_valign(gtk::Align::Center);
        self.banner.append(&l);
        if unsigned {
            let page = btn("Open download page", Kind::Plain);
            let u = self.clone();
            page.connect_clicked(move |_| {
                let Some(found) = u.upd.borrow().available.clone() else { return };
                gtk::UriLauncher::new(&found.page).launch(Some(&u.win), gtk::gio::Cancellable::NONE, |_| {});
                {
                    let mut s = u.upd.borrow_mut();
                    s.unsigned = false;
                    s.opened_page = true;
                }
                u.refresh_update();
            });
            self.banner.append(&page);
        }
        if !working && !opened && !unsigned {
            let go = btn("Update", Kind::Plain);
            let u = self.clone();
            go.connect_clicked(move |_| u.start_update());
            self.banner.append(&go);
        }
        if !working {
            let later_b = btn("Later", Kind::Plain);
            let u = self.clone();
            later_b.connect_clicked(move |_| {
                u.upd.borrow_mut().later = true;
                u.refresh_update();
            });
            self.banner.append(&later_b);
        }
    }

    fn start_update(self: &Rc<Self>) {
        let Some(found) = self.upd.borrow().available.clone() else { return };
        if !update::can_start(self.busy(), self.upd.borrow().working) {
            return;
        }
        self.upd.borrow_mut().working = true;
        self.refresh_update();
        let open_page = |ui: &Rc<Ui>, page: &str| {
            gtk::UriLauncher::new(page).launch(Some(&ui.win), gtk::gio::Cancellable::NONE, |_| {});
            let mut u = ui.upd.borrow_mut();
            u.working = false;
            u.opened_page = true;
            drop(u);
            ui.refresh_update();
        };
        if self.checker.is_some() && self.mock && !self.shots && !self.mock_update_fail {
            // --mock-update: show the working state, then behave as if the restart happened
            let ui = self.clone();
            Ui::delay(move || {
                let mut u = ui.upd.borrow_mut();
                u.working = false;
                u.available = None;
                drop(u);
                ui.refresh_update();
            }, 1500);
            return;
        }
        if self.mock_update_fail {
            let (ui, page) = (self.clone(), found.page.clone());
            Ui::delay(move || open_page(&ui, &page), 800);
            return;
        }
        let (tx, rx) = async_channel::bounded(1);
        let f2 = found.clone();
        std::thread::spawn(move || {
            let out = match update::Installer::target() {
                Some(t) => update::Installer::real().install(&f2, &t),
                None => update::Outcome::OpenPage(f2.page.clone(), "the program's own file was not found".into()),
            };
            let _ = tx.send_blocking(out);
        });
        let ui = self.clone();
        glib::spawn_future_local(async move {
            match rx.recv().await {
                Ok(update::Outcome::Relaunch(path)) => {
                    let args: Vec<String> = std::env::args().skip(1).collect();
                    let started = std::process::Command::new(&path).args(args).spawn().is_ok();
                    if started {
                        if let Some(app) = ui.win.application() {
                            app.quit();
                        }
                        std::process::exit(0);
                    }
                    open_page(&ui, &found.page);
                }
                Ok(update::Outcome::OpenPage(page, _why)) => open_page(&ui, &page),
                Ok(update::Outcome::Unsigned) => {
                    {
                        let mut u = ui.upd.borrow_mut();
                        u.working = false;
                        u.unsigned = true;
                    }
                    ui.refresh_update();
                }
                Err(_) => open_page(&ui, &found.page),
            }
        });
    }

    pub fn shots_update(self: &Rc<Self>) {
        self.upd.borrow_mut().available = update::mock::checker().check();
        self.refresh_update();
    }

    pub fn shots_update_fell_back(self: &Rc<Self>) {
        {
            let mut u = self.upd.borrow_mut();
            u.available = update::mock::checker().check();
            u.opened_page = true;
        }
        self.refresh_update();
    }

    pub fn shots_update_working(self: &Rc<Self>) {
        {
            let mut u = self.upd.borrow_mut();
            u.available = update::mock::checker().check();
            u.working = true;
        }
        self.refresh_update();
    }

    // ------------------------------------------------------------ screens

    /// A screen's body: padding 24 / 20, 12 between blocks, scrolls when it does not fit.
    fn page(&self, rows: Vec<gtk::Widget>) -> gtk::Widget {
        self.page_with(rows, 12, 20, false)
    }

    fn page_with(&self, rows: Vec<gtk::Widget>, gap: i32, pad: i32, at_end: bool) -> gtk::Widget {
        let b = vbox(gap);
        b.set_margin_start(24);
        b.set_margin_end(24);
        b.set_margin_top(pad);
        b.set_margin_bottom(pad);
        for r in rows {
            b.append(&r);
        }
        scroll(&b, at_end)
    }

    /// A failure: warning notice, one primary button, an optional plain one, then Details (DESIGN.md 5.10).
    fn back_to_stick(self: &Rc<Self>) {
        self.st.borrow_mut().write = None;
        self.write_act.reset();
        self.go(STICK);
    }

    fn error_panel(self: &Rc<Self>, f: &UserFail, retry: impl Fn(&Rc<Ui>) + 'static, extra: Option<(&str, Box<dyn Fn(&Rc<Ui>)>)>) -> gtk::Box {
        self.err_seen.set(true);
        let key = format!("{}:{}:{}", self.screen(), f.message, self.st.borrow().drives_view);
        if *self.err_key.borrow() != key {
            *self.err_key.borrow_mut() = key;
            self.focus_err.set(true);
            *self.err_msg.borrow_mut() = format!("{} {}", f.message, f.todo);
        }
        let b = vbox(12);
        let n = notice(true, &notice_text(Some(&f.message), &f.todo).iter().collect::<Vec<_>>());
        n.update_property(&[gtk::accessible::Property::Label(&format!("{} {}", f.message, f.todo))]);
        b.append(&n);
        let row = hbox(12);
        let go = btn(f.action.label(), Kind::Primary);
        go.set_halign(gtk::Align::Start);
        let (u, act) = (self.clone(), f.action);
        go.connect_clicked(move |_| match act {
            Act::TryAgain => retry(&u),
            Act::ChooseDrive => u.back_to_stick(),
            Act::ConfirmAgain => {
                u.st.borrow_mut().write = None;
                u.write_act.reset();
                u.go(CONFIRM);
            }
            Act::GoBack => u.go_back(),
        });
        row.append(&go);
        *self.err_focus.borrow_mut() = Some(go.upcast());
        if let Some((label, act)) = extra {
            let e = btn(label, Kind::Plain);
            let u = self.clone();
            e.connect_clicked(move |_| act(&u));
            row.append(&e);
        }
        b.append(&row);
        if !f.details.is_empty() {
            b.append(&details(&f.details, None));
        }
        b
    }

    fn page_welcome(self: &Rc<Self>) -> gtk::Widget {
        let present = backend::app_complete(self.mock);
        let col = vbox(12);
        col.set_hexpand(true);
        col.append(&clamped(&voice("Make an installer USB.", V_LEAD)));
        col.append(&clamped(&voice2("Anathema checks your PC, downloads macOS 27.3 from Apple and builds a USB drive you can start up from.", V_TITLE)));
        let top = hbox(24);
        top.append(&col);
        let art = art_view(welcome_art(), Some("A desktop computer and a red USB drive"));
        let art_col = gtk::Box::new(gtk::Orientation::Vertical, 0);
        art_col.set_size_request(155, -1);
        art_col.set_valign(gtk::Align::Center);
        art_col.append(&art);
        top.append(&art_col);

        let items = vbox(9);
        for t in [
            "A 32 GB or larger USB drive. Back it up first. Writing erases it.",
            "An administrator account. Your system asks for your password once, when the drive is written.",
            "A fast connection and room to build. The download is about 19 GB.",
            "Clang 17 or newer. We\u{2019}ll check this PC before the build.",
        ] {
            let row = hbox(0);
            let sq = square(7, true);
            sq.set_valign(gtk::Align::Start);
            sq.set_margin_top(8);
            let sc = gtk::Box::new(gtk::Orientation::Horizontal, 0);
            sc.set_size_request(22, -1);
            sc.set_valign(gtk::Align::Start);
            sc.append(&sq);
            row.append(&sc);
            row.append(&clamped(&voice2(t, V_BODY)));
            items.append(&row);
        }
        let mut rows: Vec<gtk::Widget> = vec![top.upcast(), hairline().upcast(), sys("Before you begin", SYS_CAPTION, true).upcast(), items.upcast(), hairline().upcast()];
        if present {
            rows.push(notice(true, &notice_text(None, "Early research software. Graphics acceleration, Wi-Fi and sound are limited. Some PCs won\u{2019}t boot.").iter().collect::<Vec<_>>()).upcast());
        } else {
            let n = notice(true, &notice_text(None, "A part of this app is missing. Download the installer again.").iter().collect::<Vec<_>>());
            rows.push(n.upcast());
            let l = link("Open the download page");
            let u = self.clone();
            l.connect_clicked(move |_| open_link(&u.win, DOWNLOAD_URL));
            rows.push(l.upcast());
        }
        let links = hbox(16);
        let lim = link("Known limitations");
        let u = self.clone();
        lim.connect_clicked(move |_| u.dlg_limits());
        let faq = link("Project FAQ");
        let u = self.clone();
        faq.connect_clicked(move |_| open_link(&u.win, FAQ_URL));
        links.append(&lim);
        links.append(&faq);
        let lic = link("Licenses");
        let u = self.clone();
        lic.connect_clicked(move |_| u.dlg_licenses());
        links.append(&lic);
        rows.push(links.upcast());
        self.page(rows)
    }

    fn page_check(self: &Rc<Self>) -> gtk::Widget {
        let s = self.st.borrow();
        let mut rows: Vec<gtk::Widget> = Vec::new();
        let reading = s.check_running && s.checks.is_empty();
        rows.push(sys(&machine_name(self.mock), SYS_BODY, true).upcast());
        if reading {
            rows.push(voice("Reading this PC\u{2019}s hardware\u{2026}", V_ITEM).upcast());
            rows.push(Bar::new("Reading hardware").area.upcast());
            rows.push(voice_muted(if reduce_motion() { "Working\u{2026}" } else { "This takes a few seconds." }, V_SMALL).upcast());
            drop(s);
            return self.page(rows);
        }
        if let Some(f) = s.check_error.clone() {
            rows.push(self.error_panel(&f, |u| u.rescan_check(), None).upcast());
            drop(s);
            return self.page(rows);
        }
        if !s.check_running && s.checks.is_empty() {
            let f = UserFail::plain("We couldn\u{2019}t read this PC\u{2019}s hardware.", "Try again, or build for another PC.", Act::TryAgain);
            let skip_u = self.clone();
            rows.push(self.error_panel(&f, |u| u.rescan_check(), Some(("Build for another PC", Box::new(move |_| {
                skip_u.st.borrow_mut().skip_check = true;
                skip_u.refresh();
            })))).upcast());
            drop(s);
            return self.page(rows);
        }
        match &s.compiler {
            Some(Ok(c)) => rows.push(voice2(&format!("{c} is ready."), V_SMALL).upcast()),
            Some(Err(problem)) => rows.push(notice(true, &notice_text(None, &format!("{problem} You can still review the license.")).iter().collect::<Vec<_>>()).upcast()),
            None => {}
        }
        let skip = tick(&voice("I\u{2019}m building the USB drive for another PC.", V_BODY), s.skip_check);
        {
            let u = self.clone();
            skip.connect_toggled(move |c| {
                u.st.borrow_mut().skip_check = c.is_active();
                u.refresh();
            });
        }
        rows.push(skip.upcast());
        // rows that read the same (three HD Audio controllers) become one with a count, even when their ids differ
        let mut checks = s.checks.clone();
        checks.sort_by_key(|c| PART_ORDER.iter().position(|p| Some(*p) == c.get("item").and_then(|v| v.as_str())).unwrap_or(99));
        let list = vbox(0);
        for part in group_parts(checks.iter().map(|c| self.part(c)).collect()) {
            list.append(&hairline());
            list.append(&self.part_row(&part));
        }
        list.append(&hairline());
        rows.push(list.upcast());
        if self.check_blocks_in(&s) && !s.skip_check {
            rows.push(notice(true, &notice_text(Some("This PC can\u{2019}t run macOS 27 yet."), "The processor or the firmware isn\u{2019}t supported. You can still build the USB drive here for another PC.").iter().collect::<Vec<_>>()).upcast());
        }
        drop(s);
        self.page(rows)
    }

    fn part(&self, c: &Value) -> Part {
        let get = |k: &str| c.get(k).and_then(|v| v.as_str()).unwrap_or("").to_string();
        let (item, name, detail) = (get("item"), get("name"), get("detail"));
        // the chip comes from the hwdb verdict when the part has one, so chip and note can never disagree
        let mut tech = String::new();
        let (verdict, note) = match verdict::for_check(&self.compat, c) {
            Some(p) => {
                tech = format!("{}\n{}{}", p.id, p.kext.as_ref().map(|k| format!("{k}\n")).unwrap_or_default(), p.detail);
                verdict::display(&p)
            }
            None => (
                match get("status").as_str() {
                    "supported" => Verdict::Works,
                    "partial" => Verdict::Partly,
                    "unsupported" => Verdict::NotYet,
                    _ => Verdict::Unknown,
                },
                detail.clone(),
            ),
        };
        // the pci id is for Details, not for the person
        let shown = match name.rfind(" [") {
            Some(i) if name.ends_with(']') => name[..i].to_string(),
            _ => generic_name(&item, &name).unwrap_or_else(|| name.clone()),
        };
        if name != shown {
            let id = if pci_id(&name).is_some() { format!("Device ID: {name}") } else { name.clone() };
            tech = format!("{id}\n{tech}");
        }
        if !detail.is_empty() && tech.is_empty() {
            tech = detail;
        }
        Part { item, shown, verdict, note, tech: tech.trim().to_string(), count: 1 }
    }

    fn part_row(&self, part: &Part) -> gtk::Box {
        let (item, note, v) = (part.item.as_str(), &part.note, part.verdict);
        let row = hbox(12);
        row.set_margin_top(12);
        row.set_margin_bottom(12);
        let lab = text(part_title(item), Face::Sys, SYS_LABEL, true, MUTED);
        lab.set_wrap(false);
        let labc = gtk::Box::new(gtk::Orientation::Vertical, 0);
        labc.set_size_request(104, -1);
        labc.set_valign(gtk::Align::Start);
        labc.set_margin_top(4);
        labc.append(&lab);
        row.append(&labc);
        let mid = vbox(4);
        mid.set_hexpand(true);
        let title = if part.count > 1 { format!("{}  \u{00D7}{}", part.shown, part.count) } else { part.shown.clone() };
        mid.append(&voice(&title, V_TITLE));
        if !note.is_empty() {
            mid.append(&voice2(note, V_SMALL));
        }
        if !part.tech.is_empty() {
            mid.append(&details(&part.tech, None));
        }
        row.append(&mid);
        let chipc = gtk::Box::new(gtk::Orientation::Vertical, 0);
        chipc.set_size_request(102, -1);
        chipc.set_valign(gtk::Align::Start);
        chipc.set_margin_top(2);
        chipc.append(&chip(v));
        row.append(&chipc);
        name_it(&row, &format!("{}, {}, {}. {}.", part_title(item), title, note, v.spoken()));
        row.update_property(&[gtk::accessible::Property::Description("")]);
        row
    }

    fn open_issue(&self) {
        let parts = self.st.borrow().verdicts.clone();
        let url = compat::issue_url(compat::REPO_URL, &MachineInfo::default(), &parts);
        open_link(&self.win, &url);
    }

    fn page_license(self: &Rc<Self>) -> gtk::Widget {
        let s = self.st.borrow();
        let mut rows: Vec<gtk::Widget> = Vec::new();
        match s.license.clone().unwrap_or(Lic::Idle) {
            Lic::Idle | Lic::Loading => {
                rows.push(voice("Getting Apple\u{2019}s license\u{2026}", V_ITEM).upcast());
                rows.push(Bar::new("Loading the license").area.upcast());
                rows.push(voice_muted(if reduce_motion() { "Working\u{2026}" } else { "This takes a few seconds." }, V_SMALL).upcast());
            }
            Lic::Failed(f) => {
                drop(s);
                let p = self.error_panel(&f, |u| u.load_license(), None);
                return self.page(vec![p.upcast()]);
            }
            Lic::Ready(body, _) => {
                let id = hbox(12);
                id.append(&sys("macOS 27.3", SYS_BODY, true));
                let b = mono(LICENSE_BUILD);
                b.set_attributes(Some(&attrs(Face::Mono, MONO, false, MUTED)));
                b.set_valign(gtk::Align::Center);
                id.append(&b);
                rows.push(id.upcast());
                rows.push(clamped(&voice("Read Apple\u{2019}s terms before continuing. Choose Agree only if you accept them.", V_TITLE)).upcast());
                let tv = gtk::TextView::builder().editable(false).cursor_visible(false).wrap_mode(gtk::WrapMode::Word).accepts_tab(false).build();
                tv.add_css_class("license");
                tv.buffer().set_text(&body);
                name_it(&tv, "Apple software license");
                let focus = gtk::EventControllerFocus::new();
                let tv_win = self.win.clone();
                let e = Rc::new(RefCell::new(None::<gtk::ScrolledWindow>));
                let slot = e.clone();
                focus.connect_enter(move |_| {
                    if let Some(sc) = slot.borrow().as_ref() {
                        if tv_win.property::<bool>("focus-visible") {
                            sc.add_css_class("kbfocus");
                        }
                    }
                });
                let slot = e.clone();
                focus.connect_leave(move |_| {
                    if let Some(sc) = slot.borrow().as_ref() {
                        sc.remove_css_class("kbfocus");
                    }
                });
                tv.add_controller(focus);
                let sc = gtk::ScrolledWindow::builder().child(&tv).hscrollbar_policy(gtk::PolicyType::Never).vscrollbar_policy(gtk::PolicyType::Always).overlay_scrolling(false).build();
                sc.add_css_class("licbox");
                *e.borrow_mut() = Some(sc.clone());
                let h = (self.desk.height() - 376).clamp(160, 306);
                sc.set_min_content_height(h);
                sc.set_max_content_height(h);
                *self.lic_scroll.borrow_mut() = Some(sc.clone());
                rows.push(sc.upcast());
                rows.push(voice_muted("The download starts after you set up your local account.", V_SMALL).upcast());
            }
        }
        drop(s);
        self.page(rows)
    }

    fn page_account(self: &Rc<Self>) -> gtk::Widget {
        let mut rows: Vec<gtk::Widget> = Vec::new();
        rows.push(clamped(&voice("Choose a login for the installed Mac.", V_TITLE)).upcast());
        rows.push(body_text("Keep it separate from your Apple Account and use a password you don\u{2019}t use anywhere else."));
        rows.push(field("User name", &self.user).upcast());
        let two = hbox(16);
        let a = field("Password", &self.pass);
        a.set_hexpand(true);
        let b = field("Repeat password", &self.pass2);
        b.set_hexpand(true);
        two.append(&a);
        two.append(&b);
        rows.push(two.upcast());
        self.problem.set_wrap(true);
        self.problem.set_valign(gtk::Align::Start);
        self.problem.set_size_request(-1, 22);
        rows.push(self.problem.clone().upcast());
        rows.push(hairline().upcast());
        let (free, cache_free, need, cache_need, compiler) = {
            let s = self.st.borrow();
            (s.free, s.cache_free, s.need, s.cache_need, s.compiler.clone())
        };
        let amount = |f: Option<u64>| f.map(size_text).unwrap_or_else(|| "an unknown amount".into());
        if !self.space_ok() {
            let short = if free.is_some_and(|f| f >= need) {
                format!("The macOS download needs {} free. You have {}.", size_text(cache_need), amount(cache_free))
            } else {
                format!("The build needs {} free. You have {}.", size_text(need), amount(free))
            };
            rows.push(notice(true, &notice_text(None, &short).iter().collect::<Vec<_>>()).upcast());
        } else if let Some(f) = free {
            rows.push(clamped(&voice2(&format!("You have {} free. The build needs about {}.", size_text(f), size_text(need)), V_SMALL)).upcast());
        } else {
            rows.push(sys_muted("Checking free space\u{2026}", SYS_LABEL).upcast());
        }
        if let Some(Err(problem)) = compiler {
            rows.push(notice(true, &notice_text(None, &problem).iter().collect::<Vec<_>>()).upcast());
        }
        let home = std::env::var("HOME").unwrap_or_default();
        let short = |p: &std::path::Path| match p.strip_prefix(&home) {
            Ok(rest) if !home.is_empty() => format!("~/{}", rest.display()),
            _ => p.display().to_string(),
        };
        let places = format!("The macOS download goes to {} and the installer is built in {}.", short(&self.dirs.cache), short(&self.dirs.out));
        rows.push(clamped(&voice2(&places, V_SMALL)).upcast());
        self.page(rows)
    }

    fn page_build(self: &Rc<Self>) -> gtk::Widget {
        let run = self.st.borrow().run(false);
        let mut rows: Vec<gtk::Widget> = Vec::new();
        match &run {
            Run::Failed(f) => {
                // the password was not kept, so trying again starts at the account screen
                rows.push(self.error_panel(f, |u| u.go(ACCOUNT), None).upcast());
                rows.push(self.build_act.root.clone().upcast());
            }
            Run::Cancelled => {
                rows.push(notice(false, &notice_text(None, "Build cancelled. What was downloaded is kept. Enter your password again to carry on.").iter().collect::<Vec<_>>()).upcast());
                rows.push(self.build_act.root.clone().upcast());
            }
            Run::Finished => {
                let size = self.installer_size().map(size_text).unwrap_or_default();
                let sizes = if size.is_empty() { String::new() } else { format!("{SEP}{size}") };
                rows.push(voice(&format!("Installer ready{sizes}"), V_STATE).upcast());
                rows.push(Bar::finished("Download and build progress").upcast());
                rows.push(body_text("Next, choose the USB drive to write it to."));
                rows.push(self.build_act.root.clone().upcast());
                self.build_act.title.set_visible(false);
                self.build_act.bar.area.set_visible(false);
                self.build_act.ptext.set_visible(false);
            }
            _ => {
                if self.build_act.st.borrow().title.is_none() {
                    set_text(&self.build_act.title, "Getting ready\u{2026}", Face::Voice, V_STATE, false, INK);
                    self.build_act.title.set_visible(true);
                    self.build_act.bar.area.set_visible(true);
                }
                rows.push(self.build_act.root.clone().upcast());
                rows.push(body_text("Keep this PC awake and plugged in. You can cancel and carry on later. Nothing is written to your USB drive during this step."));
                rows.push(clamped(&voice_muted("The first download is about 19 GB. This can take a while.", V_SMALL)).upcast());
            }
        }
        self.page(rows)
    }

    /// Every non-system drive, available ones first as radio cards, unavailable ones with the reason.
    fn page_stick(self: &Rc<Self>, read_only: bool) -> gtk::Widget {
        let (loading, err, sel, show_fixed, disks) = {
            let s = self.st.borrow();
            (s.disks_loading, s.disks_error.clone(), s.selected.clone(), s.show_fixed, s.disks.clone())
        };
        let image = self.installer_size();
        let mut rows: Vec<gtk::Widget> = Vec::new();
        if read_only {
            rows.push(clamped(&voice("This is a read-only list. You\u{2019}ll choose the destination after the installer is ready.", V_TITLE)).upcast());
        } else {
            let what = match self.installer_size() {
                Some(b) => format!("the {} installer", size_text(b)),
                None => "the installer".into(),
            };
            rows.push(clamped(&voice(&format!("Choose the USB drive for {what}. Only removable drives of 32 GB or more can be chosen. Nothing is erased until you confirm."), V_TITLE)).upcast());
        }
        let mut list: Vec<Disk> = disks.into_iter().filter(|d| !d.system).collect();
        list.sort_by(|a, b| a.id.cmp(&b.id));
        if loading && list.is_empty() {
            rows.push(voice("Looking for USB drives\u{2026}", V_ITEM).upcast());
            rows.push(Bar::new("Looking for USB drives").area.upcast());
        }
        if let Some(f) = &err {
            rows.push(self.error_panel(f, |u| u.load_disks(), None).upcast());
        }
        if !loading && list.is_empty() && err.is_none() {
            rows.push(notice(false, &notice_text(None, "No USB drives found. Plug in a USB drive of 32 GB or more. This list updates by itself, or choose Rescan.").iter().collect::<Vec<_>>()).upcast());
        }
        let cards = vbox(8);
        for d in &list {
            let reason = unavailable_reason(d, show_fixed, if read_only { None } else { image });
            let selected = !read_only && sel.as_ref() == Some(&d.id);
            let mut meta = format!("{}{SEP}{}", size_text(d.size), d.location(show_fixed));
            if let Some(contents) = d.contents() {
                meta.push_str(SEP);
                meta.push_str(&contents);
            }
            let status = if reason.is_some() { "Unavailable" } else if read_only { "Eligible" } else if selected { "Selected" } else { "Select" };
            let u = self.clone();
            let id = d.id.clone();
            let card = drive_card(
                &CardInfo { name: &d.name(), meta: &meta, reason, selected, available: reason.is_none() && !read_only, status },
                move || {
                    u.st.borrow_mut().selected = Some(id.clone());
                    u.refresh();
                },
            );
            cards.append(&card);
        }
        rows.push(cards.upcast());
        rows.push(clamped(&voice_muted("This PC\u{2019}s own drives are hidden. The list updates when you plug a drive in or take it out.", V_SMALL)).upcast());
        if !read_only {
            let fixed = tick(&voice("Show internal drives (advanced)", V_BODY), show_fixed);
            let u = self.clone();
            fixed.connect_toggled(move |c| {
                {
                    let mut s = u.st.borrow_mut();
                    s.show_fixed = c.is_active();
                    let offered: Vec<String> = u.offered_in(&s).iter().map(|d| d.id.clone()).collect();
                    if s.selected.as_ref().is_some_and(|id| !offered.contains(id)) {
                        s.selected = None;
                    }
                }
                u.refresh();
            });
            rows.push(fixed.upcast());
        }
        self.page(rows)
    }

    fn page_confirm(self: &Rc<Self>) -> gtk::Widget {
        let Some(d) = self.selected_disk() else {
            return self.page(vec![body_text("No USB drive is chosen. Go back and choose one.")]);
        };
        let internal = !d.removable;
        // the partition sentence brings its own full stop
        let on_it = d.contents().unwrap_or_else(|| "nothing we can read".to_string());
        let stop = if on_it.ends_with('.') { "" } else { "." };
        // In a short window the size sits beside the name, so the drive name field stays above the footer.
        let short = is_short(self.desk.height());
        let heading = if short { hbox(16) } else { vbox(12) };
        let name = clamped(&voice(&d.name(), V_STATE));
        let size = sys(&format!("{}{SEP}{}", size_text(d.size), d.location(true)), SYS_BODY, true);
        if short {
            name.set_valign(gtk::Align::Baseline);
            size.set_valign(gtk::Align::Baseline);
        }
        heading.append(&name);
        heading.append(&size);
        let mut rows: Vec<gtk::Widget> = vec![
            notice(true, &notice_text(None, "Warning. This erases the selected drive completely. Everything on it will be lost.").iter().collect::<Vec<_>>()).upcast(),
            heading.upcast(),
            clamped(&voice2(&format!("On it now: {on_it}{stop}"), V_SMALL)).upcast(),
        ];
        if internal {
            rows.push(notice(true, &notice_text(None, "This is a drive inside a computer, not a USB drive. Check that it is the right one.").iter().collect::<Vec<_>>()).upcast());
        }
        rows.push(hairline().upcast());
        let t = tick(&voice("Writing erases the drive I choose. All files, other systems and partitions on it will be permanently lost. I have a backup.", V_BODY), self.st.borrow().backup);
        {
            let u = self.clone();
            t.connect_toggled(move |c| {
                u.st.borrow_mut().backup = c.is_active();
                u.refresh_nav();
            });
        }
        rows.push(t.upcast());
        let prompt = format!("Type {} to confirm you want to erase this {} drive.", d.name(), size_text(d.size));
        rows.push(clamped(&voice2(&prompt, V_BODY)).upcast());
        self.typed.unparent();
        name_it(&self.typed, &prompt);
        rows.push(self.typed.clone().upcast());
        rows.push(clamped(&voice_muted("Type it exactly, including capitals and spaces.", V_SMALL)).upcast());
        rows.push(clamped(&voice_muted("Your system will ask you to approve this. You can\u{2019}t cancel once writing starts.", V_SMALL)).upcast());
        // an internal drive's second warning or the update banner push the field out: open at the end
        let at_end = internal || self.banner.is_visible();
        let (gap, pad) = if short { (8, 10) } else { (12, 20) };
        self.page_with(rows, gap, pad, at_end)
    }

    fn page_write(self: &Rc<Self>) -> gtk::Widget {
        let run = self.st.borrow().run(true);
        let mut rows: Vec<gtk::Widget> = Vec::new();
        if let Some(d) = self.selected_disk() {
            rows.push(sys(&format!("{}{SEP}{}", d.name(), d.location(true)), SYS_BODY, true).upcast());
        }
        let warning = notice(true, &notice_text(None, "Keep the USB drive connected and the PC awake until checking finishes. You can\u{2019}t cancel a write once it has started.").iter().collect::<Vec<_>>());
        match &run {
            Run::WaitingAdmin | Run::Idle => {
                rows.push(voice("Waiting for administrator access\u{2026}", V_STATE).upcast());
                rows.push(body_text("Linux asks for your approval so the USB drive can be written. Only the write is given that access."));
                rows.push(warning.upcast());
            }
            Run::Running | Run::Finished => {
                rows.push(self.write_act.root.clone().upcast());
                rows.push(warning.upcast());
            }
            Run::Cancelled => {}
            Run::AdminRefused => {
                let f = failures::failure("admin", "", "", None, "");
                rows.push(self.error_panel(&f, |u| u.start_write(), Some(("Choose another USB drive", Box::new(|u| u.back_to_stick())))).upcast());
            }
            Run::Failed(f) => {
                let f = f.clone().after_write();
                let other: Option<(&str, Box<dyn Fn(&Rc<Ui>)>)> = (f.action != Act::ChooseDrive).then(|| ("Choose another USB drive", Box::new(|u: &Rc<Ui>| u.back_to_stick()) as Box<dyn Fn(&Rc<Ui>)>));
                rows.push(self.error_panel(&f, |u| u.start_write(), other).upcast());
                rows.push(body_text("If writing had started, the drive may be incomplete. Unplug it, plug it back in and confirm again before trying again."));
                rows.push(self.write_act.root.clone().upcast());
            }
        }
        self.page(rows)
    }

    fn page_done(self: &Rc<Self>) -> gtk::Widget {
        let s = self.st.borrow();
        let name = self.selected_name_for_done(&s);
        let mut rows: Vec<gtk::Widget> = vec![
            clamped(&voice(&format!("{name} is written and checked."), V_STATE)).upcast(),
            clamped(&voice2(&format!("You can unplug it now. Use your PC\u{2019}s boot menu to start from it. Your login on the new system is \u{201C}{}\u{201D}.", self.user.text()), V_TITLE)).upcast(),
            hairline().upcast(),
        ];
        let steps = if s.next_steps.is_empty() {
            let storage_unsupported = s.checks.iter().any(|c| c.get("item").and_then(|v| v.as_str()) == Some("storage") && c.get("status").and_then(|v| v.as_str()) == Some("unsupported"));
            fallback_steps(storage_unsupported)
        } else {
            s.next_steps.clone()
        };
        rows.push(numbered_steps(&steps).upcast());
        rows.push(notice(false, &notice_text(None, "The drive was checked, but we haven\u{2019}t tested booting on your hardware yet.").iter().collect::<Vec<_>>()).upcast());
        let rep = hbox(12);
        let b = btn("Make a report", Kind::Plain);
        b.set_sensitive(!s.report_running);
        let u = self.clone();
        b.connect_clicked(move |_| u.make_report());
        rep.append(&b);
        if let Some(p) = s.report_path.clone() {
            let l = mono(&p);
            l.set_wrap(false);
            l.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
            l.set_valign(gtk::Align::Center);
            l.set_hexpand(true);
            l.set_max_width_chars(48);
            rep.append(&l);
            let show = link("Show in Files");
            let u = self.clone();
            show.connect_clicked(move |_| u.show_in_files(&p));
            rep.append(&show);
        } else if s.report_running {
            let l = sys_muted("Making the report\u{2026}", SYS_LABEL);
            l.set_valign(gtk::Align::Center);
            rep.append(&l);
        }
        rows.push(rep.upcast());
        if let Some(f) = s.report_error.clone() {
            drop(s);
            rows.push(self.error_panel(&f, |u| u.make_report(), None).upcast());
        }
        self.page(rows)
    }

    fn selected_name_for_done(&self, s: &State) -> String {
        s.selected.as_ref().and_then(|id| s.disks.iter().find(|d| &d.id == id)).map(|d| d.name()).unwrap_or_else(|| "The USB drive".into())
    }

    // ------------------------------------------------------------ for --shots

    pub fn window(&self) -> &gtk::ApplicationWindow {
        &self.win
    }

    pub fn open_dialog(&self) -> Option<gtk::Window> {
        self.dialog.borrow().clone()
    }

    pub fn close_dialog(&self) {
        let d = self.dialog.borrow_mut().take();
        if let Some(d) = d {
            d.close();
        }
        self.scrim.set_visible(false);
    }

    /// A fresh run: all state and fields cleared, as if the app had just started.
    pub fn shots_reset(self: &Rc<Self>) {
        self.close_dialog();
        self.gen.set(self.gen.get() + 1);
        *self.st.borrow_mut() = State::default();
        *self.upd.borrow_mut() = Upd::default();
        self.banner.set_visible(false);
        self.user.set_text("");
        self.typed.set_text("");
        self.pass.set_text("");
        self.pass2.set_text("");
        for t in &self.touched {
            t.set(false);
        }
        self.build_act.reset();
        self.write_act.reset();
        self.last_screen.set(None);
        self.go(WELCOME);
    }

    pub fn shots_account(&self) {
        self.user.set_text("aiyan");
        self.pass.set_text("hunter22");
        self.pass2.set_text("hunter22");
    }

    /// Fields as typed, with the problems shown at once.
    pub fn shots_account_text(self: &Rc<Self>, user: &str, p1: &str, p2: &str) {
        self.user.set_text(user);
        self.pass.set_text(p1);
        self.pass2.set_text(p2);
        for t in &self.touched {
            t.set(true);
        }
        self.show_problem();
        self.refresh_nav();
    }

    pub fn shots_pick_disk(&self) {
        let disks: Vec<Disk> = crate::mock::disks_json().iter().filter_map(Disk::from_event).collect();
        let mut s = self.st.borrow_mut();
        s.disks = disks;
        s.selected = s.disks.iter().find(|d| !d.system && d.removable && d.size >= MIN_STICK).map(|d| d.id.clone());
    }

    pub fn shots_confirm(&self) {
        self.shots_pick_disk();
        self.st.borrow_mut().backup = true;
        if let Some(d) = self.selected_disk() {
            self.typed.set_text(&d.name());
        }
    }

    pub fn shots_finish_write(&self) {
        self.shots_pick_disk();
        self.st.borrow_mut().write = Some(Run::Finished);
    }

    /// Direct state for the pictures: `f` edits the state, then the screen is shown.
    pub fn shots_state(self: &Rc<Self>, screen: usize, f: impl FnOnce(&mut StateHandle)) {
        {
            let mut s = self.st.borrow_mut();
            let mut h = StateHandle { s: &mut s };
            f(&mut h);
        }
        self.go(screen);
    }

    pub fn shots_build_events(&self, w: bool, events: &[Value]) {
        let a = if w { &self.write_act } else { &self.build_act };
        for e in events {
            a.apply(e);
        }
    }

    pub fn shots_build_finish(&self, w: bool) {
        (if w { &self.write_act } else { &self.build_act }).finish();
    }

    pub fn shots_set_failed(&self, w: bool) {
        (if w { &self.write_act } else { &self.build_act }).set_failed(true);
    }

    pub fn shots_build_stop(&self) {
        self.build_act.stop();
    }

    pub fn shots_open_dialog(self: &Rc<Self>, which: &str) {
        match which {
            "limits" => self.dlg_limits(),
            "hardware" => self.dlg_hardware(),
            "licenses" => self.dlg_licenses(),
            "stop" => self.dlg_stop_build(false),
            _ => self.dlg_keep_writing(),
        }
    }

    pub fn shots_drives_view(self: &Rc<Self>) {
        self.open_drives_view();
    }

    pub fn shots_disk_name(&self, id: &str) -> Option<String> {
        crate::mock::disks_json().iter().filter_map(Disk::from_event).find(|d| d.id == id).map(|d| d.name())
    }

    pub fn shots_type(&self, s: &str) {
        self.typed.set_text(s);
    }

    pub fn shots_focus(&self, w: &str) {
        self.win.set_focus_visible(true);
        let target = match w {
            "next" => Some(self.next.clone().upcast::<gtk::Widget>()),
            "back" => Some(self.back.clone().upcast()),
            "user" => Some(self.user.clone().upcast()),
            _ => None,
        };
        if let Some(t) = target {
            t.grab_focus();
        }
    }

    pub fn shots_focus_first_card_or_link(&self) {
        self.win.set_focus_visible(true);
        let mut c = self.body.first_child();
        // walk to the first focusable descendant (the first card or the first tick)
        fn find(w: &gtk::Widget) -> Option<gtk::Widget> {
            if w.is_focusable() && w.is_visible() && w.is::<gtk::Button>() || w.is::<gtk::CheckButton>() {
                return Some(w.clone());
            }
            let mut ch = w.first_child();
            while let Some(x) = ch {
                if let Some(f) = find(&x) {
                    return Some(f);
                }
                ch = x.next_sibling();
            }
            None
        }
        while let Some(w) = c {
            if let Some(f) = find(&w) {
                f.grab_focus();
                return;
            }
            c = w.next_sibling();
        }
    }

    pub fn delay(f: impl FnOnce() + 'static, ms: u64) {
        glib::timeout_add_local_once(Duration::from_millis(ms), f);
    }
}

/// What the picture code may change in the state.
pub struct StateHandle<'a> {
    s: &'a mut State,
}

impl StateHandle<'_> {
    pub fn check_reading(&mut self) {
        self.s.check_started = true;
        self.s.check_running = true;
        self.s.checks.clear();
    }
    pub fn check_empty(&mut self) {
        self.s.check_started = true;
        self.s.check_running = false;
        self.s.checks.clear();
    }
    pub fn check_error(&mut self) {
        self.s.check_started = true;
        self.s.check_running = false;
        self.s.check_error = Some(failures::failure("failed", "the hardware read stopped", "", Some(1), ""));
    }
    pub fn license_loading(&mut self) {
        self.s.license = Some(Lic::Loading);
    }
    pub fn build_running(&mut self) {
        self.s.build = Some(Run::Running);
    }
    pub fn build_cancelled(&mut self) {
        self.s.build = Some(Run::Cancelled);
    }
    pub fn build_finished(&mut self) {
        self.s.build = Some(Run::Finished);
    }
    pub fn build_failed(&mut self, code: &str) {
        self.s.build = Some(Run::Failed(failures::failure(code, "step root: the dyld cache has an unexpected layout", "", Some(1), "")));
    }
    pub fn disks_loading(&mut self) {
        self.s.disks_loading = true;
    }
    pub fn show_fixed(&mut self, on: bool) {
        self.s.show_fixed = on;
    }
    pub fn disks(&mut self, v: Vec<Value>, select: Option<&str>) {
        self.s.disks = v.iter().filter_map(Disk::from_event).collect();
        self.s.selected = select.map(String::from);
    }
    pub fn backup(&mut self, on: bool) {
        self.s.backup = on;
    }
    pub fn write(&mut self, w: u8, code: &str) {
        self.s.write = Some(match w {
            0 => Run::WaitingAdmin,
            1 => Run::Running,
            2 => Run::AdminRefused,
            3 => Run::Failed(failures::failure(code, "writing at byte 18253611008: Input/output error", "", Some(1), "")),
            _ => Run::Finished,
        });
    }
    pub fn report(&mut self, path: Option<&str>, running: bool, failed: bool) {
        self.s.report_path = path.map(String::from);
        self.s.report_running = running;
        self.s.report_error = failed.then(|| failures::failure("failed", "the report could not be written", "", Some(1), ""));
    }
    pub fn skip_check(&mut self, on: bool) {
        self.s.skip_check = on;
    }
}

/// One row of the hardware check.
struct Part {
    item: String,
    shown: String,
    verdict: Verdict,
    note: String,
    tech: String,
    count: usize,
}

/// Folds rows that read the same into one; Details keeps every id.
fn group_parts(parts: Vec<Part>) -> Vec<Part> {
    let mut out: Vec<Part> = Vec::new();
    for p in parts {
        match out.iter_mut().find(|g| g.item == p.item && g.shown == p.shown && g.verdict == p.verdict && g.note == p.note) {
            Some(g) => {
                g.count += 1;
                if !p.tech.is_empty() && !g.tech.contains(&p.tech) {
                    g.tech = format!("{}\n\n{}", g.tech, p.tech);
                }
            }
            None => out.push(p),
        }
    }
    out
}

/// The core names a part it has no name for by its bare id, "8086:0412".
fn pci_id(name: &str) -> Option<(u16, u16)> {
    let (v, d) = name.split_once(':')?;
    if v.len() != 4 || d.len() != 4 {
        return None;
    }
    Some((u16::from_str_radix(v, 16).ok()?, u16::from_str_radix(d, 16).ok()?))
}

/// "Intel graphics" for a bare id: the vendor and the kind of part. The id itself goes under Details.
fn generic_name(item: &str, name: &str) -> Option<String> {
    let (vendor, _) = pci_id(name)?;
    let vendor = match vendor {
        0x8086 => "Intel",
        0x1002 | 0x1022 => "AMD",
        0x10de => "NVIDIA",
        0x10ec => "Realtek",
        0x14e4 => "Broadcom",
        0x168c => "Qualcomm Atheros",
        0x144d => "Samsung",
        0x15b7 => "SanDisk",
        0x1c5c => "SK hynix",
        0x1987 => "Phison",
        0xc0a9 => "Micron",
        0x1b4b => "Marvell",
        0x1b21 => "ASMedia",
        0x1106 => "VIA",
        0x1af4 => "Virtio",
        _ => "",
    };
    let kind = match item {
        "gpu" => "graphics",
        "storage" => "storage controller",
        "network" => "network adapter",
        "audio" => "audio controller",
        "usb" => "USB controller",
        _ => "device",
    };
    Some(if vendor.is_empty() {
        let mut c = kind.chars();
        c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
    } else {
        format!("{vendor} {kind}")
    })
}

fn part_title(item: &str) -> &'static str {
    match item {
        "cpu" => "Processor",
        "ram" => "Memory",
        "firmware" => "Firmware",
        "secure-boot" => "Secure Boot",
        "storage" => "Storage",
        "network" => "Network",
        "gpu" => "Graphics",
        "audio" => "Audio",
        "usb" => "USB",
        _ => "Other",
    }
}

/// Used when the core sends no `next` event (DESIGN.md 7.5).
fn fallback_steps(storage_unsupported: bool) -> Vec<String> {
    let sata = if storage_unsupported {
        "Switch the SATA mode to AHCI. This PC\u{2019}s storage controller isn\u{2019}t supported in its current mode."
    } else {
        "SATA mode: AHCI. Intel RAID mode works as it is."
    };
    vec![
        "Restart the PC and open the firmware setup (Del or F2). Set UEFI boot, Secure Boot off and CSM off.".into(),
        sata.into(),
        "Open the boot menu (F12 on Dell and Lenovo, F11 on MSI and ASRock, F8 on ASUS, F9 on HP) and pick the USB drive.".into(),
        "If it fails: plug the USB drive back into this computer, make the report here, and post the zip in #hardware-reports on the Discord.".into(),
        "The install onto the internal drive happens from the booted USB drive, not in this app.".into(),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn disk(removable: bool, size: u64) -> Disk {
        Disk { id: "sdx".into(), model: "X".into(), size, bus: "usb".into(), removable, system: false, volumes: vec![], partitions: vec![] }
    }

    #[test]
    fn the_recheck_tells_identical_drives_apart() {
        let mut seen = disk(true, 64_000_000_000);
        seen.partitions = vec![("sdx1".into(), 100), ("sdx2".into(), 200)];
        seen.volumes = vec!["/media/a/PHOTOS".into(), "/media/a/MUSIC".into()];
        let changed = |f: fn(&mut Disk)| {
            let mut now = seen.clone();
            f(&mut now);
            !seen.still_same(&now)
        };
        assert!(!changed(|_| {}));
        assert!(!changed(|d| {
            d.partitions.reverse();
            d.volumes.reverse();
        }));
        assert!(changed(|d| d.removable = false));
        assert!(changed(|d| d.system = true));
        assert!(changed(|d| d.model = "Y".into()));
        assert!(changed(|d| d.size += 1));
        assert!(changed(|d| d.partitions[0].1 = 101));
        assert!(changed(|d| d.partitions[0].0 = "sdx3".into()));
        assert!(changed(|d| {
            d.partitions.pop();
        }));
        assert!(changed(|d| d.volumes[0] = "/media/a/BACKUP".into()));
        assert!(changed(|d| d.volumes.clear()));
    }

    #[test]
    fn bare_ids_and_unnamed_partitions_read_as_words() {
        assert_eq!(generic_name("gpu", "8086:0412").as_deref(), Some("Intel graphics"));
        assert_eq!(generic_name("storage", "8086:2822").as_deref(), Some("Intel storage controller"));
        assert_eq!(generic_name("network", "ffff:0001").as_deref(), Some("Network adapter"));
        assert_eq!(generic_name("ram", "15.9 GB"), None);
        let mut d = Disk { id: "sdx".into(), model: "X".into(), size: 1, bus: "usb".into(), removable: true, system: false, volumes: vec![], partitions: vec![] };
        assert_eq!(d.contents(), None);
        d.partitions = vec![("sdx1".into(), 1), ("sdx2".into(), 1)];
        assert_eq!(d.contents().unwrap(), "2 partitions whose names we can\u{2019}t read. They may hold files.");
        d.volumes = vec!["/media/a/PHOTOS".into()];
        assert_eq!(d.contents().unwrap(), "PHOTOS");
    }

    #[test]
    fn reasons_follow_the_design() {
        assert_eq!(unavailable_reason(&disk(false, 1_000_000_000_000), false, None), Some("This isn\u{2019}t a removable USB drive."));
        assert_eq!(unavailable_reason(&disk(false, 1_000_000_000_000), true, None), None);
        assert_eq!(unavailable_reason(&disk(true, 8_000_000_000), false, None), Some("Use a drive of 32 GB or larger."));
        assert_eq!(unavailable_reason(&disk(true, 31_000_000_000), false, Some(32_000_000_000)), Some("The installer is larger than this drive."));
        assert_eq!(unavailable_reason(&disk(true, 61_000_000_000), false, Some(30_000_000_000)), None);
    }

    #[test]
    fn parts_that_read_the_same_fold_and_keep_their_ids() {
        let p = |tech: &str| Part { item: "audio".into(), shown: "HD Audio".into(), verdict: Verdict::NotYet, note: "no sound".into(), tech: tech.into(), count: 1 };
        let rows = group_parts(vec![p("[8086:8c20]"), p("[10de:0e0f]"), p("[8086:8c20]")]);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].count, 3);
        assert_eq!(rows[0].tech, "[8086:8c20]\n\n[10de:0e0f]");
    }

    #[test]
    fn erase_needs_the_tick_and_the_exact_name() {
        let mut d = disk(true, 61_000_000_000);
        d.model = "SanDisk Ultra".into();
        assert!(may_erase(true, "SanDisk Ultra", Some(&d)));
        assert!(!may_erase(false, "SanDisk Ultra", Some(&d)), "not ticked");
        for typed in ["", "SanDisk", "sandisk ultra", "SanDisk  Ultra", "sdx"] {
            assert!(!may_erase(true, typed, Some(&d)), "{typed:?}");
        }
        assert!(may_erase(true, " SanDisk Ultra ", Some(&d)), "spaces around the name are ignored, as on macOS");
        assert!(!may_erase(true, "SanDisk Ultra", None), "no drive chosen");
    }

    #[test]
    fn the_build_id_is_the_final_release() {
        assert_eq!(LICENSE_BUILD, "26C62");
    }

    #[test]
    fn sizes_are_decimal_with_one_decimal() {
        assert_eq!(size_text(31_900_000_000), "31.9 GB");
        assert_eq!(size_text(32_000_000_000), "32 GB");
    }

    #[test]
    fn the_design_strings_are_typographic() {
        for s in STATEMENTS.iter().chain(TITLES.iter()) {
            assert!(!s.contains('\''), "{s}");
        }
        assert!(TITLES.iter().all(|t| !t.to_lowercase().contains("stick")));
    }
}
