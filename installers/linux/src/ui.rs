//! The nine screens: welcome, check, license, account, build, pick disk, confirm, write, done
//! (docs/installer-spec.md "Flow", apps/shared/CONTRACT.md "Safety rules").

use crate::backend::{self, Dirs, Job, Msg, Outcome};
use crate::verdict;
use anathema_hwdb::{compat, Compat, MachineInfo, PartVerdict};
use gtk::glib;
use gtk::prelude::*;
use serde_json::Value;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

const SCREENS: [(&str, &str); 9] = [
    ("welcome", "Anathema"),
    ("check", "Check this PC"),
    ("license", "Apple's license"),
    ("account", "Your account"),
    ("build", "Download and build"),
    ("disk", "Choose the stick"),
    ("confirm", "Erase warning"),
    ("write", "Write and verify"),
    ("done", "Next steps"),
];
const W: usize = 0;
const CHECK: usize = 1;
const LICENSE: usize = 2;
const ACCOUNT: usize = 3;
const BUILD: usize = 4;
const DISK: usize = 5;
const CONFIRM: usize = 6;
const WRITE: usize = 7;
const DONE: usize = 8;

/// A "32 GB" stick is at least this many bytes (decimal).
const MIN_STICK: u64 = 30_500_000_000;
/// A fresh build needs about this much free space.
const MIN_FREE: u64 = 40_000_000_000;

#[derive(Clone, Debug)]
struct Disk {
    id: String,
    model: String,
    size: u64,
    bus: String,
    removable: bool,
    system: bool,
    volumes: Vec<String>,
}

impl Disk {
    fn from_event(v: &Value) -> Option<Disk> {
        Some(Disk {
            id: v.get("id")?.as_str()?.to_string(),
            model: v.get("model").and_then(|x| x.as_str()).unwrap_or("").to_string(),
            size: v.get("size").and_then(|x| x.as_u64()).unwrap_or(0),
            bus: v.get("bus").and_then(|x| x.as_str()).unwrap_or("").to_string(),
            removable: v.get("removable").and_then(|x| x.as_bool()).unwrap_or(false),
            system: v.get("system").and_then(|x| x.as_bool()).unwrap_or(true),
            volumes: v.get("volumes").and_then(|x| x.as_array()).map(|a| a.iter().filter_map(|s| s.as_str().map(String::from)).collect()).unwrap_or_default(),
        })
    }

    /// What the user must type to confirm: the model, or the id when the model is empty.
    fn name(&self) -> String {
        if self.model.trim().is_empty() { self.id.clone() } else { self.model.trim().to_string() }
    }
}

fn gb(bytes: u64) -> String {
    format!("{:.1} GB", bytes as f64 / 1e9)
}

#[derive(Default)]
struct State {
    limitations: Vec<String>,
    checks: Vec<Value>,
    verdicts: Vec<PartVerdict>,
    check_done: bool,
    skip_check: bool,
    license: Option<String>,
    user: String,
    password: String,
    build_started: bool,
    built: bool,
    disks: Vec<Disk>,
    advanced: bool,
    selected: Option<Disk>,
    backup: bool,
    typed: String,
    writing: bool,
    wrote: bool,
    next_steps: Vec<String>,
    error: Option<(String, String)>,
    cur: usize,
    shots: bool,
}

struct Widgets {
    title: gtk::Label,
    back: gtk::Button,
    next: gtk::Button,
    stack: gtk::Stack,
    // welcome
    limits: gtk::Box,
    // check
    check_rows: gtk::Box,
    check_note: gtk::Label,
    skip: gtk::CheckButton,
    add_hw: gtk::Button,
    // license
    license: gtk::TextView,
    // account
    user: gtk::Entry,
    pass: gtk::PasswordEntry,
    pass2: gtk::PasswordEntry,
    account_note: gtk::Label,
    // build
    step: gtk::Label,
    bar: gtk::ProgressBar,
    count: gtk::Label,
    log: gtk::TextView,
    build_err: gtk::Label,
    // disk
    disk_list: gtk::ListBox,
    advanced: gtk::Switch,
    disk_note: gtk::Label,
    // confirm
    confirm_box: gtk::Box,
    backup: gtk::CheckButton,
    typed: gtk::Entry,
    type_prompt: gtk::Label,
    // write
    write_step: gtk::Label,
    write_bar: gtk::ProgressBar,
    write_err: gtk::Label,
    // done
    steps: gtk::Box,
    report_note: gtk::Label,
}

pub struct Ui {
    win: gtk::ApplicationWindow,
    w: Widgets,
    st: RefCell<State>,
    dirs: Dirs,
    mock: bool,
    compat: Compat,
    generation: Cell<u32>,
}

// ---------------------------------------------------------------- small builders

fn label(text: &str, classes: &[&str]) -> gtk::Label {
    gtk::Label::builder().label(text).xalign(0.0).wrap(true).css_classes(classes.iter().map(|s| s.to_string()).collect::<Vec<_>>()).build()
}

fn vbox(spacing: i32) -> gtk::Box {
    gtk::Box::new(gtk::Orientation::Vertical, spacing)
}

fn hbox(spacing: i32) -> gtk::Box {
    gtk::Box::new(gtk::Orientation::Horizontal, spacing)
}

/// `class` is one of works / partial / untested / notyet; `text` is what the chip says.
fn chip(class: &str, text: &str) -> gtk::Label {
    let l = gtk::Label::builder().label(text).css_classes(["chip".to_string(), class.to_string()]).valign(gtk::Align::Start).build();
    l.set_width_chars(10);
    l
}

/// Apple Garamond was ITC Garamond condensed to 80%: the line is set at 125% size and squeezed back to 80% width,
/// which Pango cannot do on its own, so the headline is drawn with a cairo scale.
fn statement(text: &str) -> gtk::DrawingArea {
    const SQUEEZE: f64 = 0.8;
    const SIZE_PX: f64 = 40.0 * 1.25;
    let area = gtk::DrawingArea::new();
    area.set_halign(gtk::Align::Start);
    let text = text.to_string();
    let layout_for = {
        let text = text.clone();
        move |w: &gtk::DrawingArea| {
            let l = w.create_pango_layout(Some(&text));
            let mut fd = gtk::pango::FontDescription::from_string("EB Garamond 500");
            fd.set_absolute_size(SIZE_PX * gtk::pango::SCALE as f64);
            l.set_font_description(Some(&fd));
            l
        }
    };
    let probe = layout_for(&area);
    let (pw, ph) = probe.pixel_size();
    area.set_content_width((pw as f64 * SQUEEZE).ceil() as i32 + 2);
    area.set_content_height(ph + 4);
    area.set_draw_func(move |w, cr, _, _| {
        let l = layout_for(w);
        cr.scale(SQUEEZE, 1.0);
        cr.set_source_rgb(0.067, 0.067, 0.067);
        cr.move_to(0.0, 0.0);
        pangocairo::functions::show_layout(cr, &l);
    });
    area
}

fn page(children: &[&gtk::Widget]) -> gtk::Box {
    let b = vbox(10);
    b.add_css_class("win-body");
    for c in children {
        b.append(*c);
    }
    b
}

fn scroller(child: &impl IsA<gtk::Widget>, min_h: i32) -> gtk::ScrolledWindow {
    gtk::ScrolledWindow::builder().child(child).min_content_height(min_h).vexpand(true).hscrollbar_policy(gtk::PolicyType::Never).overlay_scrolling(false).build()
}

fn log_view() -> gtk::TextView {
    let t = gtk::TextView::builder().editable(false).cursor_visible(false).wrap_mode(gtk::WrapMode::WordChar).monospace(true).build();
    t.add_css_class("mono");
    t.set_left_margin(8);
    t.set_right_margin(8);
    t
}

fn append_text(v: &gtk::TextView, line: &str) {
    let b = v.buffer();
    let mut end = b.end_iter();
    b.insert(&mut end, line);
    b.insert(&mut end, "\n");
    let mark = b.create_mark(None, &b.end_iter(), false);
    v.scroll_mark_onscreen(&mark);
    b.delete_mark(&mark);
}

fn clear_children(b: &gtk::Box) {
    while let Some(c) = b.first_child() {
        b.remove(&c);
    }
}

fn fmt_progress(done: u64, total: u64, unit: &str) -> String {
    match unit {
        "bytes" => format!("{} of {}", gb(done), gb(total)),
        u => format!("{done} of {total} {u}"),
    }
}

// ---------------------------------------------------------------- construction

pub fn build(app: &gtk::Application, mock: bool, shots: Option<String>) {
    let win = gtk::ApplicationWindow::builder().application(app).title("Anathema").default_width(880).default_height(820).build();
    win.add_css_class("anathema");

    let title = label("", &["win-title"]);
    title.set_wrap(false);
    let back = gtk::Button::with_label("Back");
    let next = gtk::Button::with_label("Next");
    let stack = gtk::Stack::builder().vexpand(true).hexpand(true).build();

    // 1 welcome
    let limits = vbox(4);
    let needs = vbox(4);
    for t in ["A USB stick of 32 GB or more. It is erased completely.", "About 40 GB free on this computer for the build.", "An internet connection: macOS comes from Apple's servers."] {
        needs.append(&label(&format!("·  {t}"), &[]));
    }
    let welcome = page(&[
        statement("Boot macOS 27 on a regular PC.").upcast_ref(),
        label("Anathema boots macOS 27 on a regular PC. This app downloads macOS from Apple, builds an installer stick and writes it. It is early research software.", &["sub"]).upcast_ref(),
        label("What you need", &["step-title"]).upcast_ref(),
        needs.upcast_ref(),
        label("What does not work yet", &["step-title"]).upcast_ref(),
        limits.upcast_ref(),
    ]);
    stack.add_named(&welcome, Some("welcome"));

    // 2 check
    let check_rows = vbox(6);
    let check_note = label("", &["dim"]);
    let skip = gtk::CheckButton::with_label("I'm building the stick for a different PC (skip this check)");
    let add_hw = gtk::Button::with_label("Add my hardware");
    add_hw.set_halign(gtk::Align::Start);
    let check = page(&[statement("What this PC can do.").upcast_ref(), scroller(&check_rows, 300).upcast_ref(), check_note.upcast_ref(), add_hw.upcast_ref(), skip.upcast_ref()]);
    stack.add_named(&check, Some("check"));

    // 3 license
    let license = log_view();
    license.remove_css_class("mono");
    license.set_monospace(false);
    let lic = page(&[
        statement("Apple's software license.").upcast_ref(),
        label("macOS comes from Apple's servers. Read the license, then press Agree. There is no default.", &["sub"]).upcast_ref(),
        scroller(&license, 300).upcast_ref(),
    ]);
    stack.add_named(&lic, Some("license"));

    // 4 account
    let user = gtk::Entry::builder().placeholder_text("Account name").build();
    let pass = gtk::PasswordEntry::builder().placeholder_text("Password").show_peek_icon(true).build();
    let pass2 = gtk::PasswordEntry::builder().placeholder_text("Password again").show_peek_icon(true).build();
    let account_note = label("", &["dim"]);
    let account = page(&[
        statement("Who logs in.").upcast_ref(),
        label("The installed system never logs in by itself. Pick the name and password you will type at its login window.", &["sub"]).upcast_ref(),
        user.upcast_ref(),
        pass.upcast_ref(),
        pass2.upcast_ref(),
        account_note.upcast_ref(),
    ]);
    stack.add_named(&account, Some("account"));

    // 5 build
    let step = label("", &["step-title"]);
    let bar = gtk::ProgressBar::new();
    let count = label("", &["dim"]);
    let log = log_view();
    let build_err = label("", &["warn-box"]);
    build_err.set_visible(false);
    let build_page = page(&[statement("Downloading and building.").upcast_ref(), step.upcast_ref(), bar.upcast_ref(), count.upcast_ref(), build_err.upcast_ref(), scroller(&log, 160).upcast_ref()]);
    stack.add_named(&build_page, Some("build"));

    // 6 disk
    let disk_list = gtk::ListBox::new();
    disk_list.set_selection_mode(gtk::SelectionMode::Single);
    let advanced = gtk::Switch::new();
    advanced.set_valign(gtk::Align::Center);
    let adv_row = hbox(10);
    adv_row.append(&advanced);
    adv_row.append(&label("Show fixed disks (advanced)", &[]));
    let disk_note = label("", &["dim"]);
    let disk_page = page(&[
        statement("Which stick?").upcast_ref(),
        label("Only removable disks of 32 GB or more are listed. The disk this system runs from is never offered.", &["sub"]).upcast_ref(),
        scroller(&disk_list, 200).upcast_ref(),
        adv_row.upcast_ref(),
        disk_note.upcast_ref(),
    ]);
    stack.add_named(&disk_page, Some("disk"));

    // 7 confirm
    let confirm_box = vbox(6);
    let backup = gtk::CheckButton::with_label("Writing ERASES the disk I choose. Everything on it (files, other systems, and all its partitions) is permanently lost. I have a backup.");
    let typed = gtk::Entry::new();
    let type_prompt = label("", &[]);
    let warn = label("Warning: this erases the selected disk completely. Everything on it is lost.", &["warn-title"]);
    let confirm = page(&[warn.upcast_ref(), confirm_box.upcast_ref(), backup.upcast_ref(), type_prompt.upcast_ref(), typed.upcast_ref()]);
    stack.add_named(&confirm, Some("confirm"));

    // 8 write
    let write_step = label("", &["step-title"]);
    let write_bar = gtk::ProgressBar::new();
    let write_err = label("", &["warn-box"]);
    write_err.set_visible(false);
    let write_page = page(&[
        statement("Writing the stick.").upcast_ref(),
        write_step.upcast_ref(),
        write_bar.upcast_ref(),
        label("This cannot be cancelled once it has started. Keep the stick plugged in.", &["dim"]).upcast_ref(),
        write_err.upcast_ref(),
    ]);
    stack.add_named(&write_page, Some("write"));

    // 9 done
    let steps = vbox(8);
    let report_note = label("", &["dim"]);
    let report = gtk::Button::with_label("Make a report");
    report.set_halign(gtk::Align::Start);
    let done = page(&[statement("The stick is ready.").upcast_ref(), label("Log in with the name and password you chose.", &["sub"]).upcast_ref(), steps.upcast_ref(), report.upcast_ref(), report_note.upcast_ref()]);
    stack.add_named(&done, Some("done"));

    // the window: a white window with a title strip on the grey desk
    let footer = hbox(10);
    footer.add_css_class("footer");
    footer.set_halign(gtk::Align::End);
    footer.append(&back);
    footer.append(&next);
    let window_box = vbox(0);
    window_box.add_css_class("win");
    let title_bar = hbox(0);
    title_bar.add_css_class("win-title-bar");
    title.set_halign(gtk::Align::Center);
    title.set_hexpand(true);
    title.set_xalign(0.5);
    title_bar.append(&title);
    window_box.append(&title_bar);
    window_box.append(&stack);
    let desk = vbox(0);
    desk.add_css_class("desk");
    desk.append(&window_box);
    desk.append(&footer);
    window_box.set_vexpand(true);
    win.set_child(Some(&desk));

    let ui = Rc::new(Ui {
        win: win.clone(),
        w: Widgets {
            title, back, next, stack, limits, check_rows, check_note, skip, add_hw, license, user, pass, pass2, account_note, step, bar, count, log, build_err, disk_list, advanced, disk_note,
            confirm_box, backup, typed, type_prompt, write_step, write_bar, write_err, steps, report_note,
        },
        st: RefCell::new(State { shots: shots.is_some(), ..Default::default() }),
        dirs: Dirs::linux(),
        mock,
        compat: verdict::load(),
        generation: Cell::new(0),
    });
    wire(&ui, &report);
    ui.go(W);
    ui.start_check();
    win.present();
    if let Some(dir) = shots {
        crate::shots::run(ui.clone(), dir);
    }
}

fn wire(ui: &Rc<Ui>, report: &gtk::Button) {
    let w = &ui.w;
    { let u = ui.clone(); w.next.connect_clicked(move |_| u.next()); }
    { let u = ui.clone(); w.back.connect_clicked(move |_| u.back()); }
    { let u = ui.clone(); w.skip.connect_toggled(move |c| { u.st.borrow_mut().skip_check = c.is_active(); u.refresh_nav(); }); }
    { let u = ui.clone(); w.add_hw.connect_clicked(move |_| u.open_issue()); }
    for e in [w.user.clone().upcast::<gtk::Editable>(), w.pass.clone().upcast(), w.pass2.clone().upcast()] {
        let u = ui.clone();
        e.connect_changed(move |_| u.account_changed());
    }
    { let u = ui.clone(); w.advanced.connect_active_notify(move |s| { u.st.borrow_mut().advanced = s.is_active(); u.fill_disks(); }); }
    {
        let u = ui.clone();
        w.disk_list.connect_row_selected(move |_, row| {
            let sel = row.and_then(|r| {
                let idx = r.index() as usize;
                u.visible_disks().get(idx).cloned()
            });
            u.st.borrow_mut().selected = sel;
            u.refresh_nav();
        });
    }
    { let u = ui.clone(); w.backup.connect_toggled(move |c| { u.st.borrow_mut().backup = c.is_active(); u.refresh_nav(); }); }
    { let u = ui.clone(); w.typed.connect_changed(move |e| { u.st.borrow_mut().typed = e.text().to_string(); u.refresh_nav(); }); }
    { let u = ui.clone(); report.connect_clicked(move |_| u.make_report()); }
    {
        let u = ui.clone();
        ui.win.connect_close_request(move |_| {
            if u.st.borrow().writing {
                let d = gtk::AlertDialog::builder().message("The stick is being written").detail("Closing now would leave it half written and useless. Wait for it to finish.").buttons(["Keep waiting"]).build();
                d.choose(Some(&u.win), gtk::gio::Cancellable::NONE, |_| {});
                glib::Propagation::Stop
            } else {
                glib::Propagation::Proceed
            }
        });
    }
}

// ---------------------------------------------------------------- navigation and jobs

impl Ui {
    fn cur(&self) -> usize {
        self.st.borrow().cur
    }

    pub fn go(self: &Rc<Self>, i: usize) {
        self.st.borrow_mut().cur = i;
        self.w.stack.set_visible_child_name(SCREENS[i].0);
        self.w.title.set_label(&format!("{}  ·  {} of {}", SCREENS[i].1, i + 1, SCREENS.len()));
        self.refresh_nav();
        match i {
            LICENSE => self.start_license(),
            BUILD => self.start_build(),
            DISK => self.start_disks(),
            CONFIRM => self.fill_confirm(),
            WRITE => self.start_write(),
            DONE => self.fill_done(),
            _ => {}
        }
    }

    fn next(self: &Rc<Self>) {
        match self.cur() {
            ACCOUNT => {
                let mut s = self.st.borrow_mut();
                s.user = self.w.user.text().to_string();
                s.password = self.w.pass.text().to_string();
            }
            CONFIRM => {
                self.go(WRITE);
                return;
            }
            DONE => {
                self.win.close();
                return;
            }
            _ => {}
        }
        let n = self.cur() + 1;
        if n < SCREENS.len() {
            self.go(n);
        }
    }

    fn back(self: &Rc<Self>) {
        match self.cur() {
            BUILD => self.confirm_cancel(),
            i if i > 0 => {
                if i == DISK {
                    // the build is finished: back goes to the account step only if nothing is built yet
                    self.go(if self.st.borrow().built { DISK } else { BUILD - 1 });
                } else {
                    self.go(i - 1);
                }
            }
            _ => {}
        }
    }

    /// Cancelling a build is safe: finished steps are kept and running again resumes.
    fn confirm_cancel(self: &Rc<Self>) {
        let d = gtk::AlertDialog::builder().message("Stop building?").detail("Finished steps are kept. Run the installer again to resume.").buttons(["Keep building", "Stop and quit"]).cancel_button(0).default_button(0).build();
        let u = self.clone();
        d.choose(Some(&self.win), gtk::gio::Cancellable::NONE, move |r| {
            if matches!(r, Ok(1)) {
                u.win.application().map(|a| a.quit());
                // the build runs in this process: leaving is the way to stop it
                std::process::exit(0);
            }
        });
    }

    fn account_valid(&self) -> Result<(), String> {
        let u = self.w.user.text();
        let p = self.w.pass.text();
        let p2 = self.w.pass2.text();
        let mut chars = u.chars();
        let ok_name = chars.next().is_some_and(|c| c.is_ascii_alphabetic()) && u.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
        if u.is_empty() {
            return Err("Pick an account name.".into());
        }
        if !ok_name {
            return Err("The name uses ASCII letters, digits or _, and starts with a letter.".into());
        }
        if p.chars().count() < 4 {
            return Err("The password needs at least 4 characters.".into());
        }
        if p != p2 {
            return Err("The two passwords differ.".into());
        }
        Ok(())
    }

    fn account_changed(&self) {
        let r = self.account_valid();
        self.w.account_note.set_label(&r.err().unwrap_or_default());
        self.refresh_nav();
    }

    fn check_blocked(&self) -> bool {
        let s = self.st.borrow();
        if s.skip_check {
            return false;
        }
        s.checks.iter().any(|c| {
            let item = c.get("item").and_then(|v| v.as_str()).unwrap_or("");
            let status = c.get("status").and_then(|v| v.as_str()).unwrap_or("");
            (item == "cpu" || item == "firmware") && status == "unsupported"
        })
    }

    pub fn refresh_nav(&self) {
        let (cur, s_built, selected, backup, typed, writing, wrote, check_done) = {
            let s = self.st.borrow();
            (s.cur, s.built, s.selected.clone(), s.backup, s.typed.clone(), s.writing, s.wrote, s.check_done)
        };
        let (back, next) = (&self.w.back, &self.w.next);
        back.set_visible(!matches!(cur, W | WRITE | DONE));
        back.set_label(if cur == BUILD { "Cancel" } else { "Back" });
        next.set_visible(true);
        next.set_label(match cur {
            W => "Check this PC",
            LICENSE => "Agree",
            BUILD => "Next",
            CONFIRM => "Erase and write",
            WRITE => "Writing...",
            DONE => "Close",
            _ => "Next",
        });
        for c in ["default-action", "danger"] {
            next.remove_css_class(c);
        }
        let sensitive = match cur {
            CHECK => check_done && !self.check_blocked(),
            LICENSE => self.st.borrow().license.is_some(),
            ACCOUNT => self.account_valid().is_ok(),
            BUILD => s_built,
            DISK => selected.is_some(),
            CONFIRM => backup && selected.as_ref().is_some_and(|d| typed == d.name()),
            WRITE => false,
            DONE => wrote || self.st.borrow().shots,
            _ => true,
        };
        next.set_sensitive(sensitive && !(cur == WRITE && writing));
        match cur {
            // Return must never accept the license or start an erase
            LICENSE => {}
            CONFIRM => next.add_css_class("danger"),
            _ => next.add_css_class("default-action"),
        }
        self.win.set_default_widget(if matches!(cur, LICENSE | CONFIRM) { None::<&gtk::Widget> } else { Some(next.upcast_ref()) });
    }

    /// Runs `job` off the UI thread and calls back on it. A newer job of the same screen makes older callbacks stale.
    fn run(self: &Rc<Self>, job: Job, on_event: impl Fn(&Rc<Ui>, &Value) + 'static, on_done: impl Fn(&Rc<Ui>, Outcome) + 'static) {
        let (tx, rx) = async_channel::unbounded();
        backend::spawn(job, self.dirs.clone(), self.mock, tx);
        let ui = self.clone();
        glib::spawn_future_local(async move {
            while let Ok(m) = rx.recv().await {
                match m {
                    Msg::Event(v) => on_event(&ui, &v),
                    Msg::Finished(o) => {
                        on_done(&ui, o);
                        break;
                    }
                }
            }
        });
    }

    fn event_error(&self, v: &Value) -> Option<(String, String)> {
        (v.get("event")?.as_str()? == "error").then(|| (v.get("text").and_then(|x| x.as_str()).unwrap_or("").to_string(), v.get("hint").and_then(|x| x.as_str()).unwrap_or("").to_string()))
    }

    fn failure_text(&self, o: &Outcome) -> String {
        let s = self.st.borrow();
        match &s.error {
            Some((t, h)) if !h.is_empty() => format!("{t}\n{h}"),
            Some((t, _)) => t.clone(),
            None if !o.detail.is_empty() => o.detail.clone(),
            None => format!("The core stopped with exit code {}.", o.code),
        }
    }

    // ------------------------------------------------------------ welcome and check

    pub fn start_check(self: &Rc<Self>) {
        self.run(
            Job::Check,
            |ui, v| match v.get("event").and_then(|e| e.as_str()) {
                Some("limitation") => {
                    if let Some(t) = v.get("text").and_then(|x| x.as_str()) {
                        ui.st.borrow_mut().limitations.push(t.to_string());
                        ui.w.limits.append(&label(&format!("·  {t}"), &[]));
                    }
                }
                Some("check") => ui.add_check(v),
                _ => {}
            },
            |ui, o| {
                ui.st.borrow_mut().check_done = true;
                if o.code != 0 {
                    ui.w.check_note.set_label(&format!("The check did not finish ({}). You can skip it.", o.detail));
                }
                ui.refresh_nav();
            },
        );
    }

    fn add_check(&self, v: &Value) {
        let status = v.get("status").and_then(|x| x.as_str()).unwrap_or("unknown");
        let name = v.get("name").and_then(|x| x.as_str()).unwrap_or("");
        let detail = v.get("detail").and_then(|x| x.as_str()).unwrap_or("");
        let item = v.get("item").and_then(|x| x.as_str()).unwrap_or("");
        let row = hbox(12);
        // the chip always comes from the hwdb verdict when the part has one, so the two can never disagree;
        // parts hwdb does not cover (cpu, memory, firmware...) keep the core's own status
        let pv = verdict::for_check(&self.compat, v);
        let (class, chip_text, note) = match &pv {
            Some(p) => {
                let (c, n) = verdict::display(p);
                (c, chip_label(c), short(&n))
            }
            None => {
                let c = match status {
                    "supported" => "works",
                    "partial" => "partial",
                    "unsupported" => "notyet",
                    _ => "untested",
                };
                (c, chip_label(c), detail.to_string())
            }
        };
        row.append(&chip(class, chip_text));
        let text = vbox(1);
        text.set_hexpand(true);
        text.append(&label(&format!("{}  ·  {}", item_title(item), name), &[]));
        if !note.is_empty() {
            text.append(&label(&note, &["dim"]));
        }
        if let Some(k) = pv.as_ref().and_then(|p| p.kext.clone()) {
            text.append(&label(&k, &["mono", "dim"]));
        }
        if let Some(pv) = pv {
            self.st.borrow_mut().verdicts.push(pv);
        }
        row.append(&text);
        self.w.check_rows.append(&row);
        self.st.borrow_mut().checks.push(v.clone());
        let blocked = self.check_blocked();
        self.w.check_note.set_label(if blocked { "This PC cannot run macOS 27 (cpu or firmware). Tick the box below if the stick is for another PC." } else { "" });
        if blocked {
            self.w.check_note.add_css_class("warn-title");
        } else {
            self.w.check_note.remove_css_class("warn-title");
        }
    }

    fn open_issue(&self) {
        let parts = self.st.borrow().verdicts.clone();
        let url = compat::issue_url(compat::REPO_URL, &MachineInfo::default(), &parts);
        gtk::UriLauncher::new(&url).launch(Some(&self.win), gtk::gio::Cancellable::NONE, |_| {});
    }

    // ------------------------------------------------------------ license

    fn start_license(self: &Rc<Self>) {
        if self.st.borrow().license.is_some() {
            return;
        }
        self.run(
            Job::Fetch { accept: false },
            |ui, v| {
                if v.get("event").and_then(|e| e.as_str()) == Some("license") {
                    let text = v.get("text").and_then(|x| x.as_str()).unwrap_or("").to_string();
                    ui.w.license.buffer().set_text(&text);
                    ui.st.borrow_mut().license = Some(text);
                    ui.refresh_nav();
                }
            },
            |ui, o| {
                // exit code 3 with the license shown is the expected outcome here
                if o.code != 0 && o.code != 3 && ui.st.borrow().license.is_none() {
                    ui.w.license.buffer().set_text(&format!("Could not fetch Apple's license: {}\nCheck the internet connection and go back and forward again.", ui.failure_text(&o)));
                }
            },
        );
    }

    // ------------------------------------------------------------ build

    fn free_space(&self) -> Option<u64> {
        std::fs::create_dir_all(&self.dirs.out).ok()?;
        let out = std::process::Command::new("df").args(["--output=avail", "-B1"]).arg(&self.dirs.out).output().ok()?;
        String::from_utf8_lossy(&out.stdout).lines().nth(1)?.trim().parse().ok()
    }

    fn start_build(self: &Rc<Self>) {
        {
            let mut s = self.st.borrow_mut();
            if s.build_started {
                return;
            }
            s.build_started = true;
            s.error = None;
        }
        self.w.build_err.set_visible(false);
        // a stick already built skips the space check
        let have_esp = self.dirs.out.join(".done").join("esp").exists();
        if !self.mock && !have_esp {
            if let Some(free) = self.free_space() {
                if free < MIN_FREE {
                    self.build_failed(&format!("Only {} is free where the stick is built. A fresh build needs about 40 GB.", gb(free)));
                    return;
                }
            }
        }
        let (user, password) = {
            let s = self.st.borrow();
            (s.user.clone(), s.password.clone())
        };
        self.w.step.set_label("Starting");
        self.w.bar.set_fraction(0.0);
        let gen = self.generation.get() + 1;
        self.generation.set(gen);
        self.run(
            Job::Fetch { accept: true },
            |ui, v| ui.build_event(v),
            move |ui, o| {
                if o.code != 0 {
                    let t = ui.failure_text(&o);
                    ui.build_failed(&t);
                    return;
                }
                ui.run(Job::Build { user: user.clone(), password: password.clone() }, |ui, v| ui.build_event(v), |ui, o| {
                    if o.code == 0 {
                        ui.st.borrow_mut().built = true;
                        ui.w.step.set_label("Done");
                        ui.w.bar.set_fraction(1.0);
                        ui.refresh_nav();
                    } else {
                        let t = ui.failure_text(&o);
                        ui.build_failed(&t);
                    }
                });
            },
        );
    }

    fn build_failed(&self, text: &str) {
        self.st.borrow_mut().build_started = false;
        self.w.build_err.set_label(&format!("{text}\nGo back and forward to try again, or make a report from the last screen of a stick."));
        self.w.build_err.set_visible(true);
    }

    fn build_event(&self, v: &Value) {
        match v.get("event").and_then(|e| e.as_str()) {
            Some("step") => {
                self.w.step.set_label(v.get("title").and_then(|x| x.as_str()).unwrap_or(""));
                self.w.bar.set_fraction(0.0);
                self.w.count.set_label("");
            }
            Some("progress") => {
                let (d, t) = (v.get("done").and_then(|x| x.as_u64()).unwrap_or(0), v.get("total").and_then(|x| x.as_u64()).unwrap_or(0));
                if t > 0 {
                    self.w.bar.set_fraction((d as f64 / t as f64).min(1.0));
                    self.w.count.set_label(&fmt_progress(d, t, v.get("unit").and_then(|x| x.as_str()).unwrap_or("")));
                }
            }
            Some("log") => append_text(&self.w.log, v.get("text").and_then(|x| x.as_str()).unwrap_or("")),
            Some("warn") => append_text(&self.w.log, &format!("warning: {}", v.get("text").and_then(|x| x.as_str()).unwrap_or(""))),
            Some("error") => {
                self.st.borrow_mut().error = self.event_error(v);
            }
            _ => {}
        }
    }

    // ------------------------------------------------------------ disks

    fn start_disks(self: &Rc<Self>) {
        self.st.borrow_mut().disks.clear();
        self.w.disk_note.set_label("Looking for disks...");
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
                if o.code != 0 {
                    ui.w.disk_note.set_label(&format!("Could not list the disks: {}", ui.failure_text(&o)));
                }
                ui.fill_disks();
            },
        );
    }

    /// Offered: not the running system, 32 GB or more, removable unless the advanced switch is on.
    fn visible_disks(&self) -> Vec<Disk> {
        let s = self.st.borrow();
        s.disks.iter().filter(|d| !d.system && d.size >= MIN_STICK && (d.removable || s.advanced)).cloned().collect()
    }

    fn fill_disks(&self) {
        while let Some(r) = self.w.disk_list.first_child() {
            self.w.disk_list.remove(&r);
        }
        self.st.borrow_mut().selected = None;
        let list = self.visible_disks();
        for d in &list {
            let row = hbox(12);
            let text = vbox(1);
            text.set_hexpand(true);
            text.append(&label(&format!("{}  ·  {}", d.name(), gb(d.size)), &[]));
            let vols = if d.volumes.is_empty() { "no volumes".to_string() } else { d.volumes.join(", ") };
            text.append(&label(&format!("{}  ·  {}  ·  {}", d.id, d.bus, vols), &["mono", "dim"]));
            row.append(&text);
            if !d.removable {
                row.append(&chip("partial", "fixed disk"));
            }
            self.w.disk_list.append(&row);
        }
        if list.is_empty() {
            self.w.disk_note.set_label("No stick found. Plug in a USB stick of 32 GB or more, then go back and forward again.");
        } else {
            self.w.disk_note.set_label("");
        }
        self.refresh_nav();
    }

    // ------------------------------------------------------------ confirm

    fn fill_confirm(&self) {
        clear_children(&self.w.confirm_box);
        self.w.backup.set_active(false);
        self.w.typed.set_text("");
        let Some(d) = self.st.borrow().selected.clone() else { return };
        self.w.confirm_box.append(&label(&format!("{}  ·  {}  ·  {}", d.name(), gb(d.size), d.id), &[]));
        let vols = if d.volumes.is_empty() { "No volumes".to_string() } else { format!("Volumes: {}", d.volumes.join(", ")) };
        self.w.confirm_box.append(&label(&vols, &["sub"]));
        self.w.type_prompt.set_label(&format!("Type {} to confirm that {} ({}) will be erased:", d.name(), d.name(), gb(d.size)));
        self.refresh_nav();
    }

    // ------------------------------------------------------------ write

    fn start_write(self: &Rc<Self>) {
        let Some(sel) = self.st.borrow().selected.clone() else { return };
        {
            let mut s = self.st.borrow_mut();
            s.writing = true;
            s.error = None;
        }
        self.w.write_err.set_visible(false);
        self.w.write_step.set_label("Checking the disk again");
        self.w.write_bar.set_fraction(0.0);
        self.refresh_nav();
        // re-list right before writing: the disk must still be the one the user saw
        let found: Rc<RefCell<Option<Disk>>> = Rc::new(RefCell::new(None));
        let f2 = found.clone();
        let want = sel.clone();
        self.run(
            Job::Disks,
            move |_, v| {
                if v.get("event").and_then(|e| e.as_str()) == Some("disk") {
                    if let Some(d) = Disk::from_event(v) {
                        if d.id == want.id {
                            *f2.borrow_mut() = Some(d);
                        }
                    }
                }
            },
            move |ui, _| {
                let now = found.borrow().clone();
                match now {
                    Some(d) if !d.system && d.model == sel.model && d.size == sel.size => {
                        let allow_fixed = !d.removable;
                        ui.run(Job::WriteStick { disk: d.id.clone(), allow_fixed }, |ui, v| ui.write_event(v), |ui, o| ui.write_done(o));
                    }
                    _ => ui.write_failed("The disk changed or went away since you chose it. Nothing was written."),
                }
            },
        );
    }

    fn write_event(&self, v: &Value) {
        match v.get("event").and_then(|e| e.as_str()) {
            Some("step") => {
                self.w.write_step.set_label(v.get("title").and_then(|x| x.as_str()).unwrap_or(""));
                self.w.write_bar.set_fraction(0.0);
            }
            Some("progress") => {
                let (d, t) = (v.get("done").and_then(|x| x.as_u64()).unwrap_or(0), v.get("total").and_then(|x| x.as_u64()).unwrap_or(0));
                if t > 0 {
                    self.w.write_bar.set_fraction((d as f64 / t as f64).min(1.0));
                }
            }
            Some("next") => {
                let steps = v.get("steps").and_then(|x| x.as_array()).map(|a| a.iter().filter_map(|s| s.as_str().map(String::from)).collect()).unwrap_or_default();
                self.st.borrow_mut().next_steps = steps;
            }
            Some("error") => self.st.borrow_mut().error = self.event_error(v),
            _ => {}
        }
    }

    fn write_done(self: &Rc<Self>, o: Outcome) {
        self.st.borrow_mut().writing = false;
        if o.code == 0 {
            self.st.borrow_mut().wrote = true;
            self.go(DONE);
        } else {
            let t = self.failure_text(&o);
            let is_admin = self.st.borrow().error.as_ref().is_some_and(|(t, _)| t.contains("Administrator"));
            self.write_failed(&if is_admin { "Administrator access is needed to write the stick.".to_string() } else { t });
        }
    }

    fn write_failed(&self, text: &str) {
        self.st.borrow_mut().writing = false;
        self.w.write_err.set_label(&format!("{text}\nThe stick may be half written. Go back to choose a disk and try again."));
        self.w.write_err.set_visible(true);
        self.w.back.set_visible(true);
        self.w.back.set_label("Back");
        self.refresh_nav();
    }

    // ------------------------------------------------------------ done

    fn fill_done(&self) {
        clear_children(&self.w.steps);
        let (steps, user) = {
            let s = self.st.borrow();
            (if s.next_steps.is_empty() { crate::mock::next_steps() } else { s.next_steps.clone() }, s.user.clone())
        };
        for (i, t) in steps.iter().enumerate() {
            self.w.steps.append(&label(&format!("{}.  {}", i + 1, t), &[]));
        }
        if !user.is_empty() {
            self.w.steps.append(&label(&format!("Log in as {user} with the password you chose."), &["sub"]));
        }
        self.refresh_nav();
    }

    fn make_report(self: &Rc<Self>) {
        let zip = self.dirs.out.parent().map(|p| p.join("anathema-report.zip")).unwrap_or_else(|| "anathema-report.zip".into());
        self.w.report_note.set_label("Making the report...");
        self.run(
            Job::Report { zip },
            |ui, v| {
                if v.get("event").and_then(|e| e.as_str()) == Some("report") {
                    ui.w.report_note.set_label(&format!("Report saved: {}. Post it in #hardware-reports on the Discord.", v.get("path").and_then(|x| x.as_str()).unwrap_or("")));
                }
            },
            |ui, o| {
                if o.code != 0 {
                    ui.w.report_note.set_label(&format!("The report failed: {}", ui.failure_text(&o)));
                }
            },
        );
    }

    pub fn window(&self) -> &gtk::ApplicationWindow {
        &self.win
    }

    // ------------------------------------------------------------ for --shots

    /// before the screen opens: state its start-up work reads
    pub fn shots_pre(self: &Rc<Self>, screen: usize) {
        if screen == BUILD {
            let mut s = self.st.borrow_mut();
            s.user = "aiyan".into();
            s.password = "correct horse".into();
        }
    }

    pub fn shots_prepare(self: &Rc<Self>, screen: usize) {
        match screen {
            ACCOUNT => {
                self.w.user.set_text("aiyan");
                self.w.pass.set_text("correct horse");
                self.w.pass2.set_text("correct horse");
            }
            DISK => self.st.borrow_mut().built = true,
            CONFIRM => {
                let first = self.visible_disks().first().cloned();
                self.st.borrow_mut().selected = first;
                self.fill_confirm();
                self.w.backup.set_active(true);
                let n = self.st.borrow().selected.as_ref().map(|d| d.name()).unwrap_or_default();
                self.w.typed.set_text(&n);
            }
            _ => {}
        }
    }

    pub fn shots_select_first_disk(&self) {
        if let Some(row) = self.w.disk_list.row_at_index(0) {
            self.w.disk_list.select_row(Some(&row));
        }
    }

    pub fn shots_force_done(self: &Rc<Self>) {
        self.st.borrow_mut().wrote = true;
        self.go(DONE);
    }

    pub fn delay(f: impl FnOnce() + 'static, ms: u64) {
        glib::timeout_add_local_once(Duration::from_millis(ms), f);
    }
}

fn chip_label(class: &str) -> &'static str {
    match class {
        "works" => "works",
        "partial" => "partial",
        "untested" => "untested",
        _ => "not yet",
    }
}

fn item_title(item: &str) -> &'static str {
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

/// First sentence of a note, so the check rows stay short.
fn short(note: &str) -> String {
    let n = note.split(';').next().unwrap_or(note);
    if n.chars().count() > 140 { format!("{}...", n.chars().take(137).collect::<String>()) } else { n.to_string() }
}
