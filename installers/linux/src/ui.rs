//! The nine screens, laid out like the macOS installer: a step list on the left, the headline on the bare desk above one
//! window, the window's footer holding Back and Next. Wording comes from apps/shared/CONTRACT.md.

use crate::backend::{self, Dirs, Job, Msg, Outcome};
use crate::failures::{self, Act, UserFail};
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

const TITLES: [&str; 9] = ["Welcome", "Check this PC", "License", "Account", "Download and build", "Choose the stick", "Confirm", "Write", "Done"];
const STATEMENTS: [&str; 9] = ["macOS 27, on a PC.", "Will it run here?", "Apple's terms.", "Pick a login.", "Getting macOS.", "Pick a stick.", "This erases it.", "Writing the stick.", "Now boot it."];
const WELCOME: usize = 0;
const CHECK: usize = 1;
const LICENSE: usize = 2;
const ACCOUNT: usize = 3;
const BUILD: usize = 4;
const STICK: usize = 5;
const CONFIRM: usize = 6;
const WRITE: usize = 7;
const DONE: usize = 8;

const PART_ORDER: [&str; 9] = ["cpu", "ram", "firmware", "secure-boot", "storage", "network", "gpu", "audio", "usb"];
/// A "32 GB" stick is at least this many bytes (decimal).
const MIN_STICK: u64 = 30_500_000_000;
/// A fresh build needs about this much free space.
const MIN_FREE: u64 = 40_000_000_000;

const WELCOME_TEXT: &str = "Anathema boots macOS 27 on a regular PC. This app downloads macOS from Apple, builds an installer stick and writes it. It is early research software.";
const ERASE_TICK: &str = "Writing ERASES the disk I choose. Everything on it (files, other systems, and all its partitions) is permanently lost. I have a backup.";

#[derive(Clone, Debug)]
pub struct Disk {
    pub id: String,
    pub model: String,
    pub size: u64,
    pub bus: String,
    pub removable: bool,
    pub system: bool,
    pub volumes: Vec<String>,
    pub partitions: usize,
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
            partitions: v.get("partitions").and_then(|x| x.as_array()).map(|a| a.len()).unwrap_or(0),
        })
    }

    /// What the user must type to confirm: the model, or the id when the model is empty.
    pub fn name(&self) -> String {
        if self.model.trim().is_empty() { self.id.clone() } else { self.model.trim().to_string() }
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

#[derive(Clone, PartialEq)]
enum Lic {
    Idle,
    Loading,
    Ready(String),
    Failed(UserFail),
}

#[derive(Clone, PartialEq)]
enum Run {
    Idle,
    WaitingAdmin,
    Running,
    AdminRefused,
    Failed(UserFail),
    Finished,
}

/// The self-update banner's state.
#[derive(Default)]
struct Upd {
    available: Option<AvailableUpdate>,
    later: bool,
    working: bool,
    opened_page: bool,
    checks: u32,
}

#[derive(Default)]
struct State {
    screen: usize,
    limitations: Vec<String>,
    checks: Vec<Value>,
    verdicts: Vec<PartVerdict>,
    check_started: bool,
    check_running: bool,
    check_error: Option<String>,
    skip_check: bool,
    license: Option<Lic>,
    free: Option<u64>,
    build: Option<Run>,
    disks: Vec<Disk>,
    disks_loading: bool,
    disks_error: Option<String>,
    show_fixed: bool,
    selected: Option<String>,
    backup: bool,
    write: Option<Run>,
    recheck: Option<String>,
    next_steps: Vec<String>,
    report_path: Option<String>,
    report_running: bool,
    report_error: Option<String>,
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
    ptext: Option<String>,
    eta: failures::Eta,
    warnings: Vec<String>,
    logs: Vec<String>,
}

struct ActView {
    root: gtk::Box,
    title: gtk::Label,
    bar: gtk::ProgressBar,
    ptext: gtk::Label,
    steps: gtk::Box,
    warn: gtk::Box,
    logs: gtk::Label,
    logbox: gtk::Expander,
    st: RefCell<ActState>,
}

impl ActView {
    fn new() -> ActView {
        let root = gtk::Box::new(gtk::Orientation::Vertical, 10);
        let title = text("", Face::Sys, 15.0, true, INK);
        let bar = gtk::ProgressBar::new();
        let ptext = text("", Face::Sys, 13.0, false, INK3);
        let steps = gtk::Box::new(gtk::Orientation::Vertical, 3);
        let warn = gtk::Box::new(gtk::Orientation::Vertical, 0);
        let logs = text("", Face::Mono, 10.0, false, INK2);
        logs.set_wrap(false);
        logs.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
        let logbox = gtk::Expander::new(None);
        logbox.set_label_widget(Some(&sys_dim("Details", 13.0)));
        logbox.add_css_class("details");
        logbox.set_child(Some(&logs));
        for w in [title.upcast_ref::<gtk::Widget>(), bar.upcast_ref(), ptext.upcast_ref(), steps.upcast_ref(), warn.upcast_ref(), logbox.upcast_ref()] {
            root.append(w);
        }
        let a = ActView { root, title, bar, ptext, steps, warn, logs, logbox, st: RefCell::new(ActState::default()) };
        a.render();
        a
    }

    fn reset(&self) {
        *self.st.borrow_mut() = ActState::default();
        self.set_failed(false);
        self.render();
    }

    fn set_failed(&self, f: bool) {
        if f {
            self.bar.add_css_class("failed")
        } else {
            self.bar.remove_css_class("failed")
        }
    }

    fn apply(&self, v: &Value) {
        let s = |k: &str| v.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string();
        let mut st = self.st.borrow_mut();
        match v.get("event").and_then(|e| e.as_str()) {
            Some("step") => {
                if let Some(last) = st.steps.last_mut() {
                    last.1 = true;
                }
                let title = failures::step_title(&s("id"), &s("title"));
                st.steps.push((title.clone(), false));
                st.title = Some(title);
                st.eta.reset();
                st.fraction = Some(0.0);
                st.ptext = None;
            }
            Some("progress") => {
                let (d, t) = (v.get("done").and_then(|x| x.as_u64()).unwrap_or(0), v.get("total").and_then(|x| x.as_u64()).unwrap_or(0));
                if t > 0 {
                    let f = (d as f64 / t as f64).min(1.0);
                    st.fraction = Some(f);
                    st.eta.add(f);
                    let unit = s("unit");
                    let base = if unit == "bytes" { format!("{} of {}", size_text(d), size_text(t)) } else { format!("{d} of {t} {unit}") };
                    st.ptext = Some(match st.eta.text() {
                        Some(e) => format!("{base}, {e}"),
                        None => base,
                    });
                }
            }
            Some("log") => st.logs.push(s("text")),
            Some("warn") => st.logs.push(format!("warning: {}", s("text"))),
            _ => return,
        }
        drop(st);
        self.render();
    }

    fn finish(&self) {
        if let Some(l) = self.st.borrow_mut().steps.last_mut() {
            l.1 = true;
        }
        self.render();
    }

    fn render(&self) {
        let st = self.st.borrow();
        self.title.set_visible(st.title.is_some());
        set_text(&self.title, st.title.as_deref().unwrap_or(""), Face::Sys, 15.0, true, INK);
        self.bar.set_visible(st.title.is_some());
        self.bar.set_fraction(st.fraction.unwrap_or(0.0));
        self.ptext.set_visible(st.ptext.is_some());
        set_text(&self.ptext, st.ptext.as_deref().unwrap_or(""), Face::Sys, 13.0, false, INK3);
        while let Some(c) = self.steps.first_child() {
            self.steps.remove(&c);
        }
        for (t, done) in &st.steps {
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
            row.append(&square(8, *done));
            row.append(&text(t, Face::Sys, 13.0, false, if *done { INK3 } else { INK }));
            self.steps.append(&row);
        }
        while let Some(c) = self.warn.first_child() {
            self.warn.remove(&c);
        }
        self.logbox.set_visible(!st.logs.is_empty());
        let tail: Vec<&str> = st.logs.iter().rev().take(4).map(|s| s.as_str()).collect::<Vec<_>>().into_iter().rev().collect();
        self.logs.set_label(&tail.join("\n"));
    }
}

// ---------------------------------------------------------------- the window

pub struct Ui {
    win: gtk::ApplicationWindow,
    sidebar: gtk::Box,
    head: gtk::Box,
    title: gtk::Label,
    body: gtk::Box,
    foot_left: gtk::Box,
    banner: gtk::Box,
    version: gtk::Label,
    upd: RefCell<Upd>,
    checker: Option<update::Checker>,
    mock_update_fail: bool,
    back: gtk::Button,
    next: gtk::Button,
    cancel: gtk::Button,
    user: gtk::Entry,
    pass: gtk::PasswordEntry,
    pass2: gtk::PasswordEntry,
    typed: gtk::Entry,
    user_problem: gtk::Label,
    pass_problem: gtk::Label,
    build_act: ActView,
    write_act: ActView,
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

fn sys(s: &str, px: f64, bold: bool) -> gtk::Label {
    text(s, Face::Sys, px, bold, INK)
}

fn sys_dim(s: &str, px: f64) -> gtk::Label {
    text(s, Face::Sys, px, false, INK3)
}

fn mono(s: &str, px: f64) -> gtk::Label {
    text(s, Face::Mono, px, false, INK2)
}

fn btn(label: &str, default: bool) -> gtk::Button {
    let b = gtk::Button::with_label(label);
    if default {
        b.add_css_class("default-action");
    }
    b
}

fn scroll(child: &impl IsA<gtk::Widget>) -> gtk::ScrolledWindow {
    let sc = gtk::ScrolledWindow::builder().child(child).vexpand(true).hexpand(true).hscrollbar_policy(gtk::PolicyType::Never).overlay_scrolling(true).build();
    // a focused control further down must not scroll a fresh page away from its top
    let adj = sc.vadjustment();
    glib::idle_add_local_once(move || adj.set_value(0.0));
    sc
}

/// A closed "Details" disclosure holding technical text for people who want it.
fn details_box(body: &str) -> gtk::Expander {
    let e = gtk::Expander::new(None);
    e.set_label_widget(Some(&sys_dim("Details", 13.0)));
    e.add_css_class("details");
    let l = text(body, Face::Mono, 11.0, false, INK2);
    l.set_selectable(true);
    l.set_margin_top(4);
    e.set_child(Some(&l));
    e
}

fn checkbox(label: &gtk::Label, active: bool) -> gtk::CheckButton {
    // single-line labels stay on one line; the long erase tick still wraps in its own wide column
    if label.label().chars().count() < 60 {
        label.set_wrap(false);
    }
    label.set_hexpand(true);
    let c = gtk::CheckButton::new();
    c.set_child(Some(label));
    c.set_active(active);
    c
}

fn field(label: &str, entry: &impl IsA<gtk::Widget>) -> gtk::Box {
    let b = vbox(4);
    b.append(&sys_dim(label, 13.0));
    entry.unparent();
    b.append(entry);
    b
}

pub fn build(app: &gtk::Application, mock: bool, shots: Option<String>, mock_update: Option<bool>) {
    let win = gtk::ApplicationWindow::builder().application(app).title("Anathema").default_width(880).default_height(640).build();
    win.add_css_class("anathema");
    let ui = Rc::new(Ui {
        win: win.clone(),
        sidebar: vbox(0),
        head: vbox(0),
        title: gtk::Label::new(None),
        body: vbox(0),
        foot_left: hbox(0),
        banner: hbox(12),
        version: text(&format!("Anathema {}", env!("CARGO_PKG_VERSION")), Face::Sys, 12.0, false, INK3),
        upd: RefCell::new(Upd::default()),
        // a mock run never touches the network unless --mock-update asks for the canned release
        checker: match (mock, mock_update) {
            (_, Some(_)) => Some(update::mock::checker()),
            (true, None) => None,
            (false, None) => Some(update::Checker::new(env!("CARGO_PKG_VERSION"), update::BundleInfo::built(), update::curl_get(), update::default_cache_file())),
        },
        mock_update_fail: mock_update == Some(true),
        back: btn("Back", false),
        next: btn("Next", true),
        cancel: btn("Cancel", false),
        user: gtk::Entry::new(),
        pass: gtk::PasswordEntry::new(),
        pass2: gtk::PasswordEntry::new(),
        typed: gtk::Entry::new(),
        user_problem: text(" ", Face::Sys, 13.0, false, BLADE),
        pass_problem: text(" ", Face::Sys, 13.0, false, BLADE),
        build_act: ActView::new(),
        write_act: ActView::new(),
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
    win.present();
    if let Some(dir) = shots {
        crate::shots::run(ui.clone(), dir);
    }
}

impl Ui {
    fn layout(&self) {
        // window: striped title bar, body, rule, footer
        let title_bar = hbox(0);
        title_bar.add_css_class("win-title-bar");
        self.title.add_css_class("win-title");
        self.title.set_halign(gtk::Align::Center);
        self.title.set_hexpand(true);
        title_bar.append(&self.title);

        self.body.set_vexpand(true);
        self.body.set_margin_top(18);
        self.body.set_margin_bottom(8);
        self.body.set_margin_start(22);
        self.body.set_margin_end(22);

        let rule = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        rule.add_css_class("rule");
        let footer = hbox(6);
        footer.set_margin_start(16);
        footer.set_margin_end(16);
        footer.set_margin_top(6);
        footer.set_margin_bottom(6);
        footer.set_size_request(-1, 56);
        let spacer = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        spacer.set_hexpand(true);
        self.version.set_valign(gtk::Align::Center);
        self.version.set_margin_end(10);
        self.version.set_wrap(false);
        for w in [self.version.upcast_ref::<gtk::Widget>(), self.foot_left.upcast_ref::<gtk::Widget>(), spacer.upcast_ref(), self.back.upcast_ref(), self.next.upcast_ref()] {
            footer.append(w);
        }
        self.back.set_valign(gtk::Align::Center);
        self.next.set_valign(gtk::Align::Center);

        let window = vbox(0);
        window.add_css_class("win");
        window.set_vexpand(true);
        window.set_margin_end(4);
        window.set_margin_bottom(4);
        for w in [title_bar.upcast_ref::<gtk::Widget>(), self.body.upcast_ref(), rule.upcast_ref(), footer.upcast_ref()] {
            window.append(w);
        }

        self.head.set_halign(gtk::Align::End);
        self.head.set_margin_end(4);
        self.head.set_margin_bottom(9);
        let right = vbox(0);
        right.set_hexpand(true);
        right.append(&self.head);
        self.banner.add_css_class("banner");
        self.banner.set_visible(false);
        self.banner.set_margin_end(4);
        self.banner.set_margin_bottom(12);
        right.append(&self.banner);
        right.append(&window);

        self.sidebar.set_size_request(150, -1);
        let desk = hbox(26);
        desk.set_margin_top(40);
        desk.set_margin_start(26);
        desk.set_margin_end(26);
        desk.set_margin_bottom(22);
        desk.append(&self.sidebar);
        desk.append(&right);
        self.win.set_child(Some(&desk));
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
        {
            let u = self.clone();
            self.cancel.connect_clicked(move |_| u.confirm_cancel());
        }
        for e in [self.user.clone().upcast::<gtk::Editable>(), self.pass.clone().upcast(), self.pass2.clone().upcast()] {
            let u = self.clone();
            e.connect_changed(move |_| u.account_changed());
        }
        {
            let u = self.clone();
            self.typed.connect_changed(move |_| u.refresh_nav());
        }
        {
            let u = self.clone();
            self.win.connect_close_request(move |_| {
                if u.st.borrow().run(true) == Run::Running {
                    let d = gtk::AlertDialog::builder().message("The stick is being written").detail("Closing now would leave it half written and useless. Wait for it to finish.").buttons(["Keep waiting"]).build();
                    d.choose(Some(&u.win), gtk::gio::Cancellable::NONE, |_| {});
                    glib::Propagation::Stop
                } else {
                    glib::Propagation::Proceed
                }
            });
        }
    }

    fn screen(&self) -> usize {
        self.st.borrow().screen
    }

    // ------------------------------------------------------------ jobs

    /// Runs `job` off the UI thread; events and the end come back here on the UI thread.
    fn run(self: &Rc<Self>, job: Job, on_event: impl Fn(&Rc<Ui>, &Value) + 'static, on_done: impl Fn(&Rc<Ui>, Outcome) + 'static) {
        let (tx, rx) = async_channel::unbounded();
        self.st.borrow_mut().last_error = None;
        let gen = self.gen.get();
        backend::spawn(job, self.dirs.clone(), self.mock, tx);
        let ui = self.clone();
        glib::spawn_future_local(async move {
            while let Ok(m) = rx.recv().await {
                // a job from before a --shots reset must not touch the new run
                if ui.gen.get() != gen {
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
    }

    /// What to show when a job failed: a plain message and one button, the raw text kept for Details.
    fn failure(&self, o: &Outcome) -> UserFail {
        match self.st.borrow().last_error.clone() {
            Some((c, t, h)) => failures::failure(&c, &t, &h, Some(o.code), &o.detail),
            None => failures::failure("", "", "", Some(o.code), &o.detail),
        }
    }

    fn failure_text(&self, o: &Outcome) -> String {
        let f = self.failure(o);
        format!("{} {}", f.message, f.todo)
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
                        s.check_error = Some(ui.failure_text(&o));
                    }
                }
                ui.refresh_screens(&[WELCOME, CHECK]);
            },
        );
    }

    fn load_license(self: &Rc<Self>) {
        self.st.borrow_mut().license = Some(Lic::Loading);
        self.refresh_screens(&[LICENSE]);
        self.run(
            Job::Fetch { accept: false },
            |ui, v| {
                if v.get("event").and_then(|e| e.as_str()) == Some("license") {
                    let t = v.get("text").and_then(|x| x.as_str()).unwrap_or("").to_string();
                    ui.st.borrow_mut().license = Some(Lic::Ready(t));
                    ui.refresh_screens(&[LICENSE]);
                }
            },
            |ui, o| {
                // exit code 3 with the license shown is the expected outcome here
                if !matches!(ui.st.borrow().license, Some(Lic::Ready(_))) {
                    let f = ui.failure(&o);
                    ui.st.borrow_mut().license = Some(Lic::Failed(f));
                }
                ui.refresh_screens(&[LICENSE]);
            },
        );
    }

    fn free_space(&self) -> Option<u64> {
        if self.mock {
            return Some(if crate::mock::scenario() == "space" { 21_000_000_000 } else { 128_000_000_000 });
        }
        std::fs::create_dir_all(&self.dirs.out).ok()?;
        let out = std::process::Command::new("df").args(["--output=avail", "-B1"]).arg(&self.dirs.out).output().ok()?;
        String::from_utf8_lossy(&out.stdout).lines().nth(1)?.trim().parse().ok()
    }

    fn done_esp_exists(&self) -> bool {
        !self.mock && self.dirs.out.join(".done").join("esp").exists()
    }

    fn space_ok(&self) -> bool {
        self.done_esp_exists() || self.st.borrow().free.is_some_and(|f| f >= MIN_FREE)
    }

    fn refresh_space(&self) {
        let f = self.free_space();
        self.st.borrow_mut().free = f;
    }

    fn start_build(self: &Rc<Self>) {
        if self.st.borrow().run(false) == Run::Running {
            return;
        }
        self.st.borrow_mut().build = Some(Run::Running);
        self.build_act.reset();
        let (user, password) = (self.user.text().to_string(), self.pass.text().to_string());
        self.refresh();
        let fail = |ui: &Rc<Ui>, o: Outcome| {
            let f = ui.failure(&o);
            ui.build_act.set_failed(true);
            ui.st.borrow_mut().build = Some(Run::Failed(f));
            ui.refresh();
        };
        self.run(
            Job::Fetch { accept: true },
            |ui, v| ui.build_act.apply(v),
            move |ui, o| {
                if o.code != 0 {
                    return fail(ui, o);
                }
                ui.run(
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
            },
        );
    }

    fn load_disks(self: &Rc<Self>) {
        {
            let mut s = self.st.borrow_mut();
            s.disks.clear();
            s.disks_loading = true;
            s.disks_error = None;
        }
        self.refresh_screens(&[STICK]);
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
                {
                    let mut s = ui.st.borrow_mut();
                    s.disks_loading = false;
                    if o.code != 0 {
                        s.disks_error = Some(ui.failure_text(&o));
                    }
                    // a selection that is no longer offered is dropped
                    let offered: Vec<String> = ui.offered_in(&s).iter().map(|d| d.id.clone()).collect();
                    if s.selected.as_ref().is_some_and(|id| !offered.contains(id)) {
                        s.selected = None;
                    }
                }
                ui.refresh_screens(&[STICK]);
            },
        );
    }

    fn offered_in(&self, s: &State) -> Vec<Disk> {
        s.disks.iter().filter(|d| !d.system && d.size >= MIN_STICK && (d.removable || s.show_fixed)).cloned().collect()
    }

    fn offered(&self) -> Vec<Disk> {
        self.offered_in(&self.st.borrow())
    }

    fn selected_disk(&self) -> Option<Disk> {
        let s = self.st.borrow();
        let id = s.selected.clone()?;
        s.disks.iter().find(|d| d.id == id).cloned()
    }

    fn start_write(self: &Rc<Self>) {
        let Some(sel) = self.selected_disk() else { return };
        {
            let mut s = self.st.borrow_mut();
            s.write = Some(Run::WaitingAdmin);
            s.recheck = None;
        }
        self.write_act.reset();
        self.refresh();
        // list the disks again right before writing: the disk must still be the one the user saw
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
                let problem = match &now {
                    None => Some(("The stick is no longer connected.", "Nothing was written. Plug it back in or choose another stick.")),
                    Some(d) if d.system => Some(("That disk is the one this PC runs from.", "Nothing was written. Choose another stick.")),
                    Some(d) if d.model != sel.model || d.size != sel.size => Some(("The stick changed since you chose it.", "Nothing was written. Choose the stick again.")),
                    _ => None,
                };
                if let Some(p) = problem {
                    let mut s = ui.st.borrow_mut();
                    s.recheck = Some(p.0.to_string());
                    s.write = Some(Run::Failed(UserFail::plain(p.0, p.1, Act::ChooseStick)));
                    drop(s);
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

    fn make_report(self: &Rc<Self>) {
        let zip = self.dirs.out.parent().map(|p| p.join("anathema-report.zip")).unwrap_or_else(|| "anathema-report.zip".into());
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
                {
                    let mut s = ui.st.borrow_mut();
                    s.report_running = false;
                    if o.code != 0 {
                        s.report_error = Some(ui.failure_text(&o));
                    }
                }
                ui.refresh();
            },
        );
    }

    // ------------------------------------------------------------ navigation

    fn account_problem(&self) -> (Option<&'static str>, Option<&'static str>) {
        let u = self.user.text();
        let up = if u.is_empty() {
            Some("Choose a user name.")
        } else if !(u.chars().next().is_some_and(|c| c.is_ascii_alphabetic()) && u.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')) {
            Some("Use letters, digits and _ only, starting with a letter.")
        } else {
            None
        };
        let (p, p2) = (self.pass.text(), self.pass2.text());
        let pp = if p.chars().count() < 4 {
            Some("The password needs at least 4 characters.")
        } else if p != p2 {
            Some("The two passwords are different.")
        } else {
            None
        };
        (up, pp)
    }

    fn account_changed(self: &Rc<Self>) {
        let (u, p) = self.account_problem();
        set_text(&self.user_problem, u.unwrap_or(" "), Face::Sys, 13.0, false, BLADE);
        set_text(&self.pass_problem, p.unwrap_or(" "), Face::Sys, 13.0, false, BLADE);
        self.refresh_nav();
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
            WELCOME => true,
            CHECK => s.skip_check || (!s.check_running && s.check_error.is_none() && !s.checks.is_empty() && !self.check_blocks_in(&s)),
            LICENSE => matches!(s.license, Some(Lic::Ready(_))),
            ACCOUNT => {
                let (u, p) = self.account_problem();
                u.is_none() && p.is_none() && (s.free.is_some_and(|f| f >= MIN_FREE) || self.done_esp_exists())
            }
            BUILD => s.run(false) == Run::Finished,
            STICK => s.selected.as_ref().is_some_and(|id| self.offered_in(&s).iter().any(|d| &d.id == id)),
            CONFIRM => {
                let sel = s.selected.as_ref().and_then(|id| s.disks.iter().find(|d| &d.id == id));
                s.backup && sel.is_some_and(|d| self.typed.text() == d.name())
            }
            WRITE => s.run(true) == Run::Finished,
            _ => true,
        }
    }

    pub fn go(self: &Rc<Self>, i: usize) {
        self.st.borrow_mut().screen = i;
        match i {
            CHECK | WELCOME => {
                self.ensure_check();
                if i == WELCOME {
                    self.check_for_update();
                }
            }
            LICENSE => {
                if !matches!(self.st.borrow().license, Some(Lic::Ready(_)) | Some(Lic::Loading)) {
                    self.load_license();
                }
            }
            ACCOUNT => {
                self.refresh_space();
                self.account_changed();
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
                if matches!(self.st.borrow().run(true), Run::Idle | Run::Failed(..) | Run::AdminRefused) {
                    self.start_write();
                }
            }
            _ => {}
        }
        self.refresh();
    }

    fn advance(self: &Rc<Self>) {
        match self.screen() {
            DONE => self.win.close(),
            i if i + 1 < TITLES.len() => self.go(i + 1),
            _ => {}
        }
    }

    fn go_back(self: &Rc<Self>) {
        let i = self.screen();
        if i > 0 && i != WRITE && i != DONE {
            self.go(i - 1);
        }
    }

    /// Cancelling a build is safe: finished steps are kept and running again resumes.
    fn confirm_cancel(self: &Rc<Self>) {
        let d = gtk::AlertDialog::builder().message("Stop building?").detail("Cancelled. Running it again resumes where it stopped.").buttons(["Keep building", "Stop and quit"]).cancel_button(0).default_button(0).build();
        d.choose(Some(&self.win), gtk::gio::Cancellable::NONE, |r| {
            if matches!(r, Ok(1)) {
                // the build runs in this process: leaving is the way to stop it
                std::process::exit(0);
            }
        });
    }

    // ------------------------------------------------------------ drawing the window

    fn refresh_screens(self: &Rc<Self>, screens: &[usize]) {
        if screens.contains(&self.screen()) {
            self.refresh();
        }
    }

    pub fn refresh(self: &Rc<Self>) {
        let cur = self.screen();
        // sidebar
        clear(&self.sidebar);
        let brand = hbox(8);
        brand.set_margin_bottom(18);
        brand.append(&pixel_mark(26));
        brand.append(&text("Anathema", Face::Sys, 17.0, true, INK));
        self.sidebar.append(&brand);
        for (i, t) in TITLES.iter().enumerate() {
            let row = hbox(10);
            row.set_margin_top(5);
            row.set_margin_bottom(5);
            row.append(&step_marker(if i == cur { 0 } else if i < cur { -1 } else { 1 }));
            let l = text(t, Face::Sys, 14.0, i == cur, if i > cur { INK3 } else { INK });
            l.set_wrap(false);
            row.append(&l);
            self.sidebar.append(&row);
        }
        // headline, right-anchored above the window
        clear(&self.head);
        self.head.append(&statement(STATEMENTS[cur], 48.0));
        set_text(&self.title, TITLES[cur], Face::Sys, 16.0, true, INK);
        // body: the persistent widgets are taken out of the old page before it is thrown away
        for e in [self.user.upcast_ref::<gtk::Widget>(), self.pass.upcast_ref(), self.pass2.upcast_ref(), self.typed.upcast_ref(), self.build_act.root.upcast_ref(), self.write_act.root.upcast_ref(), self.user_problem.upcast_ref(), self.pass_problem.upcast_ref()] {
            e.unparent();
        }
        clear(&self.body);
        let page = match cur {
            WELCOME => self.page_welcome(),
            CHECK => self.page_check(),
            LICENSE => self.page_license(),
            ACCOUNT => self.page_account(),
            BUILD => self.page_build(),
            STICK => self.page_stick(),
            CONFIRM => self.page_confirm(),
            WRITE => self.page_write(),
            _ => self.page_done(),
        };
        self.body.append(&page);
        GtkWindowExt::set_focus(&self.win, None::<&gtk::Widget>);
        self.refresh_nav();
    }

    pub fn refresh_nav(self: &Rc<Self>) {
        let (cur, build, write) = {
            let s = self.st.borrow();
            (s.screen, s.run(false), s.run(true))
        };
        let label = match cur {
            LICENSE => "Agree",
            CONFIRM => "Erase and write",
            DONE => "Finish",
            _ => "Next",
        };
        self.next.set_label(label);
        // only the license and erase screens have no default button: Return must never accept or erase
        let default = cur != LICENSE && cur != CONFIRM;
        if default {
            self.next.add_css_class("default-action")
        } else {
            self.next.remove_css_class("default-action")
        }
        self.win.set_default_widget(if default { Some(self.next.upcast_ref::<gtk::Widget>()) } else { None });
        self.back.set_visible(!matches!(cur, WELCOME | WRITE | DONE));
        self.back.set_sensitive(!(cur == BUILD && build == Run::Running));
        self.next.set_visible(cur != WRITE || write == Run::Finished);
        self.next.set_sensitive(self.can_advance());
        self.cancel.unparent();
        if cur == BUILD && build == Run::Running {
            self.foot_left.append(&self.cancel);
        }
        self.refresh_update();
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
        let (avail, later, working, opened) = {
            let u = self.upd.borrow();
            (u.available.is_some(), u.later, u.working, u.opened_page)
        };
        // held back while a build or a write runs; an update already under way keeps its message
        let show = update::show_banner(avail, later, self.busy()) || ((working || opened) && avail && !later);
        self.banner.set_visible(show);
        if !show {
            return;
        }
        clear(&self.banner);
        let msg = if working {
            "Updating\u{2026} Anathema will restart."
        } else if opened {
            "This update could not be installed here. The download page is open in your browser."
        } else {
            "A new version of Anathema is available."
        };
        let l = sys(msg, 14.0, true);
        l.set_hexpand(true);
        l.set_valign(gtk::Align::Center);
        self.banner.append(&l);
        if !working && !opened {
            let go = btn("Update", false);
            let u = self.clone();
            go.connect_clicked(move |_| u.start_update());
            self.banner.append(&go);
        }
        if !working {
            let later_b = btn("Later", false);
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
                Err(_) => open_page(&ui, &found.page),
            }
        });
    }

    pub fn shots_update(self: &Rc<Self>) {
        self.upd.borrow_mut().available = update::mock::checker().check();
        self.refresh_update();
    }

    // ------------------------------------------------------------ screens

    fn page(&self, rows: Vec<gtk::Widget>) -> gtk::Box {
        let b = vbox(12);
        for r in rows {
            b.append(&r);
        }
        b
    }

    fn page_welcome(&self) -> gtk::Box {
        let s = self.st.borrow();
        let list = vbox(5);
        for t in s.limitations.iter().map(|t| t.replace('`', "")) {
            let row = hbox(10);
            row.append(&square(6, true));
            row.append(&voice(&t, 20.0));
            list.append(&row);
        }
        let head = sys("What does not work yet", 14.0, true);
        head.set_margin_top(4);
        self.page(vec![voice(WELCOME_TEXT, 23.0).upcast(), head.upcast(), list.upcast()])
    }

    fn page_check(self: &Rc<Self>) -> gtk::Box {
        let s = self.st.borrow();
        let col = vbox(12);
        if s.check_running && s.checks.is_empty() {
            col.append(&sys("Checking this PC...", 15.0, false));
        }
        if let Some(e) = &s.check_error {
            col.append(&hazard(&[sys("The check could not run.", 14.0, true).upcast_ref(), voice(e, 18.0).upcast_ref()]));
            let again = btn("Run the check again", false);
            again.set_halign(gtk::Align::Start);
            let u = self.clone();
            again.connect_clicked(move |_| {
                u.st.borrow_mut().check_started = false;
                u.ensure_check();
            });
            col.append(&again);
        }
        let mut checks = s.checks.clone();
        checks.sort_by_key(|c| PART_ORDER.iter().position(|p| Some(*p) == c.get("item").and_then(|v| v.as_str())).unwrap_or(99));
        let rows = vbox(0);
        for c in &checks {
            rows.append(&self.part_row(c));
        }
        col.append(&rows);
        if self.check_blocks_in(&s) {
            col.append(&hazard(&[
                sys("This PC cannot run macOS 27 yet.", 14.0, true).upcast_ref(),
                voice("The processor or the firmware is not supported. You can still build the stick here for a different PC.", 18.0).upcast_ref(),
            ]));
        }
        let skip = checkbox(&text("I'm building the stick for a different PC", Face::Sys, 15.0, false, INK), s.skip_check);
        skip.set_margin_top(4);
        {
            let u = self.clone();
            skip.connect_toggled(move |c| {
                u.st.borrow_mut().skip_check = c.is_active();
                u.refresh_nav();
            });
        }
        col.append(&skip);
        if !checks.is_empty() {
            let row = hbox(12);
            let add = btn("Add my hardware", false);
            add.set_valign(gtk::Align::Center);
            let u = self.clone();
            add.connect_clicked(move |_| u.open_issue());
            row.append(&add);
            row.append(&voice2("Opens a GitHub issue in your browser with these parts filled in. Nothing is sent automatically, and you decide whether to post it.", 17.0));
            col.append(&row);
            col.append(&sys_dim("Verdicts come from the Anathema hardware database.", 12.0));
        }
        col.set_margin_end(10);
        let b = vbox(0);
        b.append(&scroll(&col));
        b
    }

    fn part_row(&self, c: &Value) -> gtk::Box {
        let item = c.get("item").and_then(|v| v.as_str()).unwrap_or("");
        let name = c.get("name").and_then(|v| v.as_str()).unwrap_or("");
        let detail = c.get("detail").and_then(|v| v.as_str()).unwrap_or("");
        let status = c.get("status").and_then(|v| v.as_str()).unwrap_or("unknown");
        // the chip comes from the hwdb verdict when the part has one, so chip and note can never disagree
        let mut tech = String::new();
        let (v, note) = match verdict::for_check(&self.compat, c) {
            Some(p) => {
                tech = format!("{}\n{}{}", p.id, p.kext.as_ref().map(|k| format!("{k}\n")).unwrap_or_default(), p.detail);
                verdict::display(&p)
            }
            None => (
                match status {
                    "supported" => Verdict::Works,
                    "partial" => Verdict::Partly,
                    "unsupported" => Verdict::NotYet,
                    _ => Verdict::Unknown,
                },
                detail.to_string(),
            ),
        };
        let row = hbox(12);
        row.set_margin_top(7);
        row.set_margin_bottom(7);
        let lab = sys_dim(part_title(item), 13.0);
        lab.set_size_request(92, -1);
        lab.set_valign(gtk::Align::Start);
        lab.set_margin_top(3);
        row.append(&lab);
        let mid = vbox(1);
        mid.set_hexpand(true);
        // the pci id is for the Details line, not for the person
        let shown = match name.rfind(" [") {
            Some(i) if name.ends_with(']') => &name[..i],
            _ => name,
        };
        mid.append(&voice(shown, 20.0));
        if !note.is_empty() {
            mid.append(&voice2(&note, 17.0));
        }
        if !tech.is_empty() || name != shown || !detail.is_empty() {
            let mut body = tech.clone();
            if name != shown {
                body = format!("{name}\n{body}");
            }
            if !detail.is_empty() && tech.is_empty() {
                body.push_str(detail);
            }
            mid.append(&details_box(body.trim()));
        }
        row.append(&mid);
        row.append(&chip(v));
        let outer = vbox(0);
        outer.append(&row);
        let rule = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        rule.add_css_class("rule");
        outer.append(&rule);
        outer
    }

    /// A failure as a hazard box with a Details disclosure and its one button.
    fn error_panel(self: &Rc<Self>, f: &UserFail, retry: impl Fn(&Rc<Ui>) + 'static) -> gtk::Box {
        let b = vbox(10);
        b.append(&hazard(&[sys(&f.message, 14.0, true).upcast_ref(), voice(&f.todo, 18.0).upcast_ref()]));
        if !f.details.is_empty() {
            b.append(&details_box(&f.details));
        }
        let go = btn(f.action.label(), true);
        go.set_halign(gtk::Align::Start);
        let (u, act) = (self.clone(), f.action);
        go.connect_clicked(move |_| match act {
            Act::TryAgain => retry(&u),
            Act::ChooseStick => {
                {
                    let mut s = u.st.borrow_mut();
                    s.write = None;
                    s.recheck = None;
                }
                u.write_act.reset();
                u.go(STICK);
            }
            Act::GoBack => u.go_back(),
        });
        b.append(&go);
        b
    }

    fn open_issue(&self) {
        let parts = self.st.borrow().verdicts.clone();
        let url = compat::issue_url(compat::REPO_URL, &MachineInfo::default(), &parts);
        gtk::UriLauncher::new(&url).launch(Some(&self.win), gtk::gio::Cancellable::NONE, |_| {});
    }

    fn page_license(self: &Rc<Self>) -> gtk::Box {
        let s = self.st.borrow();
        let b = vbox(12);
        match s.license.clone().unwrap_or(Lic::Idle) {
            Lic::Idle | Lic::Loading => b.append(&sys("Asking Apple for its license...", 15.0, false)),
            Lic::Failed(f) => b.append(&self.error_panel(&f, |u| u.load_license())),
            Lic::Ready(body) => {
                b.append(&voice("Apple's license for macOS. Read it, then press Agree if you accept it.", 19.0));
                let tv = gtk::TextView::builder().editable(false).cursor_visible(false).wrap_mode(gtk::WrapMode::Word).build();
                tv.set_left_margin(12);
                tv.set_right_margin(12);
                tv.set_top_margin(10);
                tv.set_bottom_margin(10);
                let buf = tv.buffer();
                buf.set_text(&body);
                let tag = buf.create_tag(Some("lic"), &[("family", &"EB Garamond"), ("size-points", &13.0f64), ("foreground", &"#3A3A3C")]);
                if let Some(tag) = tag {
                    buf.apply_tag(&tag, &buf.start_iter(), &buf.end_iter());
                }
                let sc = scroll(&tv);
                sc.add_css_class("licbox");
                b.append(&sc);
            }
        }
        b
    }

    fn page_account(self: &Rc<Self>) -> gtk::Box {
        let b = vbox(12);
        b.append(&voice("The installed system never logs in by itself. Choose the name and password you will use at its login window.", 20.0));
        let cols = hbox(16);
        let left = vbox(4);
        left.set_hexpand(true);
        left.append(&field("User name", &self.user));
        left.append(&self.user_problem);
        let right = vbox(4);
        right.set_hexpand(true);
        right.append(&field("Password", &self.pass));
        right.append(&field("Password again", &self.pass2));
        right.append(&self.pass_problem);
        cols.append(&left);
        cols.append(&right);
        b.append(&cols);
        b.append(&voice2("The password stays in this app's memory while the stick is built. It is never saved or logged.", 17.0));
        let free = self.st.borrow().free;
        if !self.space_ok() {
            let have = free.map(size_text).unwrap_or_else(|| "an unknown amount".into());
            b.append(&hazard(&[
                sys("Not enough free space", 14.0, true).upcast_ref(),
                voice(&format!("Building needs {} free on the disk that holds your Anathema folder. This PC has {have}.", size_text(MIN_FREE)), 18.0).upcast_ref(),
            ]));
            let again = btn("Check again", false);
            again.set_halign(gtk::Align::Start);
            let u = self.clone();
            again.connect_clicked(move |_| {
                u.refresh_space();
                u.refresh();
            });
            b.append(&again);
        } else if let Some(f) = free {
            b.append(&sys_dim(&format!("Free space: {}. That is enough.", size_text(f)), 13.0));
        }
        b
    }

    fn page_build(self: &Rc<Self>) -> gtk::Box {
        let b = vbox(12);
        let run = self.st.borrow().run(false);
        match &run {
            Run::Idle | Run::Running | Run::WaitingAdmin | Run::AdminRefused => {
                b.append(&voice("Downloading macOS from Apple and building the stick. This takes a while and needs about 40 GB.", 19.0));
                b.append(&voice2("You can leave this running. Keep this PC plugged in and awake.", 17.0));
            }
            Run::Finished => b.append(&voice("The stick is built. Next you choose where to write it.", 19.0)),
            Run::Failed(f) => b.append(&self.error_panel(f, |u| {
                u.st.borrow_mut().build = Some(Run::Idle);
                u.start_build();
            })),
        }
        b.append(&self.build_act.root);
        b.set_margin_end(10);
        let o = vbox(0);
        o.append(&scroll(&b));
        o
    }

    fn page_stick(self: &Rc<Self>) -> gtk::Box {
        let b = vbox(12);
        b.append(&voice("Choose the USB stick to write. Only removable disks of 32 GB or more are listed. The disk this PC runs from is never listed.", 19.0));
        let list = vbox(8);
        list.set_margin_end(10);
        let (loading, err, sel, show_fixed) = {
            let s = self.st.borrow();
            (s.disks_loading, s.disks_error.clone(), s.selected.clone(), s.show_fixed)
        };
        let offered = self.offered();
        if loading && offered.is_empty() {
            list.append(&sys("Looking for disks...", 15.0, false));
        }
        if let Some(e) = &err {
            list.append(&hazard(&[sys("The disks could not be listed.", 14.0, true).upcast_ref(), voice(e, 18.0).upcast_ref()]));
        }
        if !loading && offered.is_empty() && err.is_none() {
            list.append(&hazard(&[sys("No suitable stick found", 14.0, true).upcast_ref(), voice("Plug in a USB stick of 32 GB or more, then press Refresh.", 18.0).upcast_ref()]));
        }
        for d in &offered {
            let selected = sel.as_ref() == Some(&d.id);
            let row = hbox(12);
            row.append(&radio(selected));
            let info = vbox(3);
            let top = hbox(10);
            top.append(&sys(&d.name(), 16.0, true));
            top.append(&sys(&size_text(d.size), 15.0, false));
            top.append(&sys_dim(&format!("{}{}", d.bus.to_uppercase(), if d.removable { "" } else { ", fixed" }), 13.0));
            info.append(&top);
            info.append(&mono(&if d.volumes.is_empty() { "No volumes".to_string() } else { d.volumes.join(", ") }, 11.0));
            row.append(&info);
            let button = gtk::Button::new();
            button.set_child(Some(&row));
            button.add_css_class("diskrow");
            if selected {
                button.add_css_class("selected");
            }
            let (u, id) = (self.clone(), d.id.clone());
            button.connect_clicked(move |_| {
                u.st.borrow_mut().selected = Some(id.clone());
                u.refresh();
            });
            list.append(&button);
        }
        b.append(&scroll(&list));
        let foot = hbox(14);
        let fixed = checkbox(&text("Show fixed disks (advanced)", Face::Sys, 14.0, false, INK), show_fixed);
        {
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
        }
        let sp = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        sp.set_hexpand(true);
        let refresh = btn("Refresh", false);
        let u = self.clone();
        refresh.connect_clicked(move |_| u.load_disks());
        foot.append(&fixed);
        foot.append(&sp);
        foot.append(&refresh);
        b.append(&foot);
        b
    }

    fn page_confirm(self: &Rc<Self>) -> gtk::Box {
        let b = vbox(12);
        let Some(d) = self.selected_disk() else {
            b.append(&voice("No stick is chosen. Go back and choose one.", 20.0));
            return b;
        };
        let on_it = if d.volumes.is_empty() { "nothing we can read".to_string() } else { d.volumes.iter().map(|v| v.rsplit('/').next().unwrap_or(v).to_string()).collect::<Vec<_>>().join(", ") };
        b.append(&hazard(&[
            sys(&format!("This erases everything on {}.", d.name()), 17.0, true).upcast_ref(),
            voice(&format!("{}. On it now: {}.", size_text(d.size), on_it), 18.0).upcast_ref(),
        ]));
        b.append(&details_box(&format!("Disk: {}\n{} {}", d.id, d.partitions, if d.partitions == 1 { "partition" } else { "partitions" })));
        let tick = checkbox(&voice(ERASE_TICK, 19.0), self.st.borrow().backup);
        {
            let u = self.clone();
            tick.connect_toggled(move |c| {
                u.st.borrow_mut().backup = c.is_active();
                u.refresh_nav();
            });
        }
        b.append(&tick);
        b.append(&voice(&format!("Type {} to confirm that {} ({}) will be erased:", d.name(), d.name(), size_text(d.size)), 19.0));
        b.append(&field("Type the name here", &self.typed));
        b
    }

    fn page_write(self: &Rc<Self>) -> gtk::Box {
        let b = vbox(12);
        let run = self.st.borrow().run(true);
        match &run {
            Run::WaitingAdmin => {
                b.append(&sys("Waiting for administrator access...", 15.0, true));
                b.append(&voice("Your system asks for your password so the stick can be written. Only the write is given those rights.", 19.0));
            }
            Run::Running => b.append(&hazard(&[sys("Do not unplug the stick or quit the app.", 14.0, true).upcast_ref(), voice("The write cannot be cancelled once it has started.", 18.0).upcast_ref()])),
            Run::AdminRefused => {
                let f = failures::failure("admin", "", "", None, "");
                b.append(&self.error_panel(&f, |u| u.start_write()));
            }
            Run::Failed(f) => b.append(&self.error_panel(f, |u| u.start_write())),
            Run::Finished => b.append(&voice("The stick is written and checked. You can unplug it once you have read the next steps.", 20.0)),
            Run::Idle => {}
        }
        b.append(&self.write_act.root);
        b.set_margin_end(10);
        let o = vbox(0);
        o.append(&scroll(&b));
        o
    }

    fn page_done(self: &Rc<Self>) -> gtk::Box {
        let s = self.st.borrow();
        let col = vbox(12);
        col.append(&sys("Next steps", 14.0, true));
        let steps = if s.next_steps.is_empty() {
            let storage_unsupported = s.checks.iter().any(|c| c.get("item").and_then(|v| v.as_str()) == Some("storage") && c.get("status").and_then(|v| v.as_str()) == Some("unsupported"));
            fallback_steps(storage_unsupported)
        } else {
            s.next_steps.clone()
        };
        let list = vbox(10);
        for (i, t) in steps.iter().enumerate() {
            let row = hbox(12);
            let num = gtk::Box::new(gtk::Orientation::Vertical, 0);
            num.add_css_class("num");
            num.set_valign(gtk::Align::Start);
            let n = text(&(i + 1).to_string(), Face::Sys, 15.0, true, INK);
            n.set_halign(gtk::Align::Center);
            n.set_valign(gtk::Align::Center);
            n.set_vexpand(true);
            num.append(&n);
            row.append(&num);
            let l = voice(t, 20.0);
            l.set_hexpand(true);
            row.append(&l);
            list.append(&row);
        }
        col.append(&list);
        let row = hbox(12);
        let rep = btn("Make a report", false);
        rep.set_sensitive(!s.report_running);
        let u = self.clone();
        rep.connect_clicked(move |_| u.make_report());
        row.append(&rep);
        if let Some(p) = &s.report_path {
            let l = mono(p, 10.0);
            l.set_wrap(false);
            l.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
            l.set_valign(gtk::Align::Center);
            row.append(&l);
        } else if s.report_running {
            let l = sys_dim("Making the report...", 13.0);
            l.set_valign(gtk::Align::Center);
            row.append(&l);
        }
        col.append(&row);
        if let Some(e) = &s.report_error {
            col.append(&text(e, Face::Sys, 13.0, false, BLADE));
        }
        col.set_margin_end(10);
        let b = vbox(0);
        b.append(&scroll(&col));
        b
    }

    // ------------------------------------------------------------ for --shots

    pub fn window(&self) -> &gtk::ApplicationWindow {
        &self.win
    }

    /// A fresh run: all state and fields cleared, as if the app had just started.
    pub fn shots_reset(self: &Rc<Self>) {
        self.gen.set(self.gen.get() + 1);
        *self.st.borrow_mut() = State::default();
        *self.upd.borrow_mut() = Upd::default();
        self.banner.set_visible(false);
        self.user.set_text("");
        self.typed.set_text("");
        self.pass.set_text("");
        self.pass2.set_text("");
        self.build_act.reset();
        self.write_act.reset();
        self.go(WELCOME);
    }

    pub fn shots_account(&self) {
        self.user.set_text("aiyan");
        self.pass.set_text("hunter22");
        self.pass2.set_text("hunter22");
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

    pub fn delay(f: impl FnOnce() + 'static, ms: u64) {
        glib::timeout_add_local_once(Duration::from_millis(ms), f);
    }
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

/// Used when the core sends no `next` event.
fn fallback_steps(storage_unsupported: bool) -> Vec<String> {
    let sata = if storage_unsupported {
        "Switch the SATA mode to AHCI. This PC's storage controller is not supported in its current mode."
    } else {
        "SATA mode: AHCI. Intel RAID mode works as it is."
    };
    vec![
        "Restart the PC and open the firmware setup (Del or F2). Set UEFI boot, Secure Boot off and CSM off.".into(),
        sata.into(),
        "Open the boot menu (F12 on Dell and Lenovo, F11 on MSI and ASRock, F8 on ASUS, F9 on HP) and pick the stick.".into(),
        "If it fails: plug the stick back into this computer, make the report here, and post the zip in #hardware-reports on the Discord.".into(),
        "The install onto the internal disk happens from the booted stick, not in this app.".into(),
    ]
}
