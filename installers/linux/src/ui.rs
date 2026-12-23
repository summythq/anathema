//! The six screens (apps/shared/DESIGN.md, apps/shared/FLASHER.md): a step list on the left, the headline on the bare
//! desk above one window, the window's footer holding links and buttons. Everything that decides something lives in
//! controller.rs; this file draws `Flow` and passes the clicks on.

use crate::controller::{self, round_size, size_text, sold_size, Activity, Disk, Fail, Flow, Run, Stage, SEP};
use crate::widgets::*;
use gtk::glib;
use gtk::prelude::*;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

const TITLES: [&str; 6] = ["Welcome", "Get the installer", "Choose a USB drive", "Confirm", "Write & verify", "Done"];
const STATEMENTS: [&str; 6] = ["macOS 27, on a PC.", "Getting the installer.", "Choose a USB drive.", "This erases it.", "Writing the USB drive.", "Ready to boot."];

const FAQ_URL: &str = "https://github.com/summythq/anathema/blob/main/FAQ.md";
const GUIDE_URL: &str = "https://github.com/summythq/anathema/blob/main/docs/install.md";
const DOWNLOAD_URL: &str = "https://github.com/summythq/anathema/releases";
const APPLE_LICENSE_URL: &str = "https://www.apple.com/legal/sla/";

fn index(s: Stage) -> usize {
    match s {
        Stage::Welcome => 0,
        Stage::Fetching => 1,
        Stage::Choosing => 2,
        Stage::Confirming => 3,
        Stage::Writing => 4,
        Stage::Done => 5,
    }
}

// ---------------------------------------------------------------- the activity block (steps, bar, progress line)

struct ActView {
    root: gtk::Box,
    title: gtk::Label,
    bar: Bar,
    ptext: gtk::Label,
    steps: gtk::Box,
    logs: gtk::Box,
    open: Rc<Cell<bool>>,
    said: Cell<usize>,
    log_count: Cell<usize>,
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
        ActView { root, title, bar, ptext, steps, logs, open: Rc::new(Cell::new(false)), said: Cell::new(0), log_count: Cell::new(usize::MAX) }
    }

    /// Draws `a`. `idle_title` is the line before the first step arrives.
    fn render(&self, a: &Activity, idle_title: &str) {
        let title = a.title().unwrap_or(idle_title);
        set_text(&self.title, title, Face::Voice, V_STATE, false, INK);
        self.bar.set(a.fraction);
        let mut line = a.progress_line();
        if line.is_none() && reduce_motion() {
            line = Some("Working\u{2026}".into());
        }
        self.ptext.set_visible(line.is_some());
        set_text(&self.ptext, line.as_deref().unwrap_or(""), Face::Sys, SYS_LABEL, false, MUTED);
        clear(&self.steps);
        for (t, done) in &a.steps {
            let row = hbox(8);
            row.append(&square(8, *done));
            row.append(&text(t, Face::Sys, SYS_LABEL, false, if *done { MUTED } else { INK }));
            name_it(&row, &format!("{t}, {}", if *done { "done" } else { "in progress" }));
            self.steps.append(&row);
        }
        if a.logs.len() != self.log_count.get() {
            self.log_count.set(a.logs.len());
            clear(&self.logs);
            if !a.logs.is_empty() {
                self.logs.append(&details_open(&a.logs.join("\n"), Some(a.logs.len()), self.open.clone()));
            }
        }
        if a.steps.len() != self.said.get() {
            self.said.set(a.steps.len());
            self.root.announce(title, gtk::AccessibleAnnouncementPriority::Medium);
        }
    }

    fn reset(&self) {
        self.said.set(0);
        self.log_count.set(usize::MAX);
        self.open.set(false);
        self.bar.set_failed(false);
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
    scrim: gtk::Box,
    back: gtk::Button,
    next: gtk::Button,
    typed: gtk::Entry,
    fetch_view: ActView,
    write_view: ActView,
    copy_view: ActView,
    /// kept across redraws so it keeps the keyboard focus
    mac_check: gtk::CheckButton,
    flow: RefCell<Flow>,
    err_focus: RefCell<Option<gtk::Widget>>,
    err_key: RefCell<String>,
    err_seen: Cell<bool>,
    focus_err: Cell<bool>,
    last_screen: Cell<Option<usize>>,
    /// what the page on screen was built from: while it stays the same only the progress is redrawn
    page_key: RefCell<String>,
    inhibit: Cell<u32>,
    dialog: Rc<RefCell<Option<gtk::Window>>>,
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

/// A window under 610 high. The height given is the desk's, which leaves out its 26 of margins; 0 is not laid out yet.
fn is_short(desk_height: i32) -> bool {
    desk_height > 0 && desk_height + 26 < 610
}

/// The body text of a screen: capped width, `voice-body`.
fn body_text(s: &str) -> gtk::Widget {
    clamped(&voice2(s, V_BODY)).upcast()
}

fn note(warning: bool, s: &str) -> gtk::Widget {
    notice(warning, &notice_text(None, s).iter().collect::<Vec<_>>()).upcast()
}

/// A page body. When it does not fit, the scroll bar stays on screen and a fade covers the bottom edge while there is
/// more below.
fn scroll(child: &impl IsA<gtk::Widget>) -> gtk::Widget {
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
    adj.connect_changed(show);
    // a focused control further down must not scroll a fresh page away from its top
    glib::idle_add_local_once(move || adj.set_value(0.0));
    let o = gtk::Overlay::new();
    o.set_child(Some(&sc));
    o.add_overlay(&fade);
    o.set_vexpand(true);
    o.upcast()
}

fn open_link(win: &gtk::ApplicationWindow, url: &str) {
    // only github.com pages and Apple's license are opened from the app
    let ok = url == APPLE_LICENSE_URL || url.strip_prefix("https://").map(|r| r.split('/').next().unwrap_or("")).is_some_and(|h| h == "github.com");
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

pub fn build(app: &gtk::Application) {
    let win = gtk::ApplicationWindow::builder().application(app).title("Anathema USB Installer").build();
    win.add_css_class("anathema");
    let hc = high_contrast_wanted();
    set_high_contrast(hc);
    if hc {
        win.add_css_class("hc");
    }
    let head = gtk::Label::builder().accessible_role(gtk::AccessibleRole::Heading).build();
    head.update_property(&[gtk::accessible::Property::Level(1)]);
    let (tx, rx) = async_channel::unbounded();
    let flow = Flow::new(controller::find_helper().ok(), controller::cache_dir(), tx);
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
        scrim: vbox(0),
        back: btn("Back", Kind::Plain),
        next: btn("Next", Kind::Primary),
        typed: gtk::Entry::new(),
        fetch_view: ActView::new("Download progress"),
        write_view: ActView::new("Write progress"),
        copy_view: ActView::new("macOS download progress"),
        mac_check: gtk::CheckButton::new(),
        flow: RefCell::new(flow),
        err_focus: RefCell::new(None),
        err_key: RefCell::new(String::new()),
        err_seen: Cell::new(false),
        focus_err: Cell::new(false),
        last_screen: Cell::new(None),
        page_key: RefCell::new(String::new()),
        inhibit: Cell::new(0),
        dialog: Rc::new(RefCell::new(None)),
    });
    ui.layout();
    ui.wire();
    ui.refresh();
    // what the helper says arrives here, on the main loop
    {
        let u = ui.clone();
        glib::spawn_future_local(async move {
            while let Ok(m) = rx.recv().await {
                u.flow.borrow_mut().on_msg(m);
                u.changed();
            }
        });
    }
    // the drive list looks again every 2 seconds while it is on screen
    {
        let weak = Rc::downgrade(&ui);
        glib::timeout_add_local(Duration::from_secs(2), move || {
            let Some(u) = weak.upgrade() else { return glib::ControlFlow::Break };
            if u.flow.borrow().stage == Stage::Choosing {
                u.flow.borrow_mut().start_disks();
            }
            glib::ControlFlow::Continue
        });
    }
    win.present();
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

        // size dependent parts: the sidebar width and the headline size
        let ui = self.clone();
        let key = Cell::new((0, 0, 0usize));
        self.win.add_tick_callback(move |_, _| {
            let (dw, dh) = (ui.desk.width(), ui.desk.height());
            let k = (dw, dh, index(ui.flow.borrow().stage));
            if key.get() != k {
                let was = key.replace(k);
                ui.sidebar.set_size_request(if dw + 59 >= 875 { 208 } else { 176 }, -1);
                ui.fit_headline();
                if k.2 == 3 && is_short(was.1) != is_short(dh) {
                    ui.refresh();
                }
            }
            glib::ControlFlow::Continue
        });
    }

    fn fit_headline(&self) {
        let s = STATEMENTS[index(self.flow.borrow().stage)];
        let avail = (self.desk.width() - self.sidebar.width() - 24 - 4 - 59).max(200);
        let mut px = if is_short(self.desk.height()) { V_HEADLINE_SMALL } else { V_HEADLINE };
        if px == V_HEADLINE {
            let l = self.head.create_pango_layout(Some(s));
            l.set_attributes(Some(&attrs(Face::Voice, px, false, INK)));
            if l.pixel_size().0 > avail {
                px = V_HEADLINE_SMALL;
            }
        }
        set_text(&self.head, s, Face::Voice, px, false, INK);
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
        self.typed.set_placeholder_text(Some("Name and end of serial number"));
        self.typed.add_css_class("pfield");
        {
            let u = self.clone();
            self.typed.connect_changed(move |_| u.refresh_nav());
        }
        {
            let u = self.clone();
            self.win.connect_close_request(move |_| {
                if u.flow.borrow().writing() {
                    u.dlg_keep_writing();
                    return glib::Propagation::Stop;
                }
                // a download that is closed over carries on from where it was next time
                u.flow.borrow().cancel_fetch();
                u.flow.borrow_mut().cancel_copy();
                glib::Propagation::Proceed
            });
        }
        {
            let label = voice("Also put macOS on this drive", V_BODY);
            self.mac_check.add_css_class("tick");
            self.mac_check.set_child(Some(&label));
            name_it(&self.mac_check, "Also put macOS on this drive");
            let u = self.clone();
            self.mac_check.connect_toggled(move |c| {
                // redraws set it to what the flow already says
                if u.flow.borrow().wants_macos == c.is_active() {
                    return;
                }
                u.flow.borrow_mut().set_wants_macos(c.is_active());
                u.refresh();
                c.grab_focus();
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
        if self.back.is_visible() && self.back.is_sensitive() {
            self.go_back();
        }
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
            vec![body_text("Closing now would leave it half written, and it won\u{2019}t start up. Keep this window open until it finishes.")],
            vec![dlg_button("Keep writing", Kind::Primary, || {})],
            true,
        );
    }

    fn dlg_licenses(self: &Rc<Self>) {
        let tv = gtk::TextView::builder().editable(false).cursor_visible(false).wrap_mode(gtk::WrapMode::WordChar).accepts_tab(false).build();
        tv.add_css_class("notices");
        tv.buffer().set_text(&crate::licenses::text());
        name_it(&tv, "Licenses");
        let sc = gtk::ScrolledWindow::builder().child(&tv).hscrollbar_policy(gtk::PolicyType::Never).vscrollbar_policy(gtk::PolicyType::Always).overlay_scrolling(false).build();
        sc.add_css_class("licbox");
        sc.set_size_request(640, 320);
        let lead = body_text("Anathema and the open source software it includes.");
        self.show_dialog("Licenses", vec![lead, sc.upcast()], vec![dlg_button("Close", Kind::Primary, || {})], false);
    }

    // ------------------------------------------------------------ actions

    fn advance(self: &Rc<Self>) {
        let stage = self.flow.borrow().stage;
        match stage {
            Stage::Welcome => self.flow.borrow_mut().begin(),
            Stage::Fetching => self.flow.borrow_mut().go_choose(),
            Stage::Choosing => {
                self.copy_view.reset();
                self.flow.borrow_mut().go_confirm()
            }
            Stage::Confirming => {
                let typed = self.typed.text().to_string();
                if self.flow.borrow_mut().confirm_write(&typed).is_ok() {
                    self.write_view.reset();
                }
            }
            Stage::Writing => {}
            Stage::Done => {
                self.win.close();
                return;
            }
        }
        self.after_action();
    }

    fn go_back(self: &Rc<Self>) {
        self.flow.borrow_mut().back();
        self.after_action();
    }

    /// The person did something: draw the new screen.
    fn after_action(self: &Rc<Self>) {
        if self.flow.borrow().stage == Stage::Confirming {
            self.typed.set_text("");
        }
        self.refresh();
    }

    /// The helper said something: redraw all, or just the progress when the page is the same.
    fn changed(self: &Rc<Self>) {
        let key = self.key();
        if *self.page_key.borrow() == key {
            let f = self.flow.borrow();
            match f.stage {
                Stage::Fetching => self.fetch_view.render(&f.fetch_act, "Getting ready\u{2026}"),
                Stage::Writing => self.write_view.render(&f.write_act, "Waiting for administrator access\u{2026}"),
                Stage::Choosing if f.copy_run == Run::Running => self.copy_view.render(&f.copy_act, "Getting ready\u{2026}"),
                _ => {}
            }
        } else {
            self.refresh();
        }
    }

    /// Everything the page on screen is built from, except the progress.
    fn key(&self) -> String {
        let f = self.flow.borrow();
        let drives: Vec<String> = f.drives.iter().chain(&f.alike).map(|d| format!("{}|{}|{}|{}|{}|{}", d.id, d.model, d.size, d.identity, d.why, d.contents().unwrap_or_default())).collect();
        let started = f.write_act.steps.is_empty();
        let mac = format!("{:?}{}{:?}", f.macos, f.wants_macos, f.copy_run);
        format!("{:?}|{:?}|{:?}|{}|{}|{:?}|{}|{:?}|{}|{mac}", f.stage, f.fetch_run, f.write_run, started, f.picked.is_some(), f.picked, f.notice.is_some(), f.drives_error, drives.join(";") + &f.drives_loaded.to_string())
    }

    fn busy(&self) -> bool {
        self.flow.borrow().busy()
    }

    /// Keep the PC awake while downloading and writing (DESIGN.md 9.3).
    fn update_inhibit(&self) {
        let want = self.busy();
        let Some(app) = self.win.application() else { return };
        if want && self.inhibit.get() == 0 {
            let c = app.inhibit(Some(&self.win), gtk::ApplicationInhibitFlags::IDLE | gtk::ApplicationInhibitFlags::SUSPEND, Some("Anathema is working on your USB drive"));
            self.inhibit.set(c);
        } else if !want && self.inhibit.get() != 0 {
            app.uninhibit(self.inhibit.get());
            self.inhibit.set(0);
        }
    }

    // ------------------------------------------------------------ pages

    /// A screen's body: padding 24 / 20, 12 between blocks, scrolls when it does not fit.
    fn page(&self, rows: Vec<gtk::Widget>) -> gtk::Widget {
        self.page_with(rows, 12, 20)
    }

    fn page_with(&self, rows: Vec<gtk::Widget>, gap: i32, pad: i32) -> gtk::Widget {
        let b = vbox(gap);
        b.set_margin_start(24);
        b.set_margin_end(24);
        b.set_margin_top(pad);
        b.set_margin_bottom(pad);
        for r in rows {
            b.append(&r);
        }
        scroll(&b)
    }

    /// A failure: warning notice, one primary button, an optional plain one, then Details (DESIGN.md 5.10).
    fn error_panel(self: &Rc<Self>, f: &Fail, primary: (&str, Box<dyn Fn(&Rc<Ui>)>), other: Option<(&str, Box<dyn Fn(&Rc<Ui>)>)>) -> gtk::Box {
        self.err_seen.set(true);
        let key = format!("{}:{}", index(self.flow.borrow().stage), f.text);
        if *self.err_key.borrow() != key {
            *self.err_key.borrow_mut() = key;
            self.focus_err.set(true);
        }
        let b = vbox(12);
        let n = notice(true, &notice_text(Some(&f.text), &f.hint).iter().collect::<Vec<_>>());
        n.update_property(&[gtk::accessible::Property::Label(&format!("{} {}", f.text, f.hint))]);
        b.append(&n);
        let row = hbox(12);
        let go = btn(primary.0, Kind::Primary);
        go.set_halign(gtk::Align::Start);
        let (u, act) = (self.clone(), primary.1);
        go.connect_clicked(move |_| {
            act(&u);
            u.after_action();
        });
        row.append(&go);
        *self.err_focus.borrow_mut() = Some(go.upcast());
        if let Some((label, act)) = other {
            let e = btn(label, Kind::Plain);
            let u = self.clone();
            e.connect_clicked(move |_| {
                act(&u);
                u.after_action();
            });
            row.append(&e);
        }
        b.append(&row);
        if !f.details.is_empty() {
            b.append(&details(&f.details, None));
        }
        b
    }

    fn page_welcome(self: &Rc<Self>) -> gtk::Widget {
        let (found, notice_text) = {
            let f = self.flow.borrow();
            (f.helper_found(), f.notice.clone())
        };
        let col = vbox(12);
        col.set_hexpand(true);
        col.append(&clamped(&voice("Make an installer USB.", V_LEAD)));
        col.append(&clamped(&voice2("This puts the Anathema installer on a USB drive. Start another PC from that drive and it downloads and sets up macOS there.", V_TITLE)));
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
            "A USB drive of 2 GB or bigger. Back it up first. Writing erases everything on it.",
            "An administrator account. Your system asks you to approve this once, when the drive is written.",
            "An internet connection. The installer is about 150 MB.",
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
        if let Some(n) = notice_text {
            rows.push(note(false, &n));
        }
        if found {
            rows.push(note(true, "Early research software. Graphics, Wi-Fi and sound are limited. It needs an Intel 4th to 10th generation processor. AMD Ryzen is experimental. Intel 11th generation and newer do not work yet."));
        } else {
            rows.push(note(true, "A part of this app is missing. Download the installer again."));
            let l = link("Open the download page");
            let u = self.clone();
            l.connect_clicked(move |_| open_link(&u.win, DOWNLOAD_URL));
            rows.push(l.upcast());
        }
        let links = hbox(16);
        let faq = link("Project FAQ");
        let u = self.clone();
        faq.connect_clicked(move |_| open_link(&u.win, FAQ_URL));
        links.append(&faq);
        let lic = link("Licenses");
        let u = self.clone();
        lic.connect_clicked(move |_| u.dlg_licenses());
        links.append(&lic);
        rows.push(links.upcast());
        self.page(rows)
    }

    fn page_fetch(self: &Rc<Self>) -> gtk::Widget {
        let (run, size, act) = {
            let f = self.flow.borrow();
            (f.fetch_run.clone(), f.image_size(), f.fetch_act.clone())
        };
        let mut rows: Vec<gtk::Widget> = Vec::new();
        match &run {
            Run::Failed(f) => {
                rows.push(self.error_panel(f, ("Try again", Box::new(|u| u.flow.borrow_mut().start_fetch())), None).upcast());
                self.fetch_view.bar.set_failed(true);
                self.fetch_view.render(&act, "Getting ready\u{2026}");
                rows.push(self.fetch_view.root.clone().upcast());
            }
            Run::Finished => {
                let sizes = size.map(|b| format!("{SEP}{}", size_text(b))).unwrap_or_default();
                rows.push(voice(&format!("Installer ready{sizes}"), V_STATE).upcast());
                rows.push(Bar::finished("Download progress").upcast());
                rows.push(body_text("Next, choose the USB drive to write it to."));
            }
            _ => {
                self.fetch_view.reset();
                self.fetch_view.render(&act, "Getting ready\u{2026}");
                rows.push(self.fetch_view.root.clone().upcast());
                rows.push(body_text("Keep this PC awake and connected. You can plug in your USB drive now. Nothing is written to it during this step."));
                rows.push(clamped(&voice_muted("The installer is about 150 MB. If this stops, it carries on from where it was.", V_SMALL)).upcast());
            }
        }
        self.page(rows)
    }

    /// The box that puts macOS on the drive too, and what it means. Off until ticked.
    fn macos_option(self: &Rc<Self>, m: controller::MacOs, wanted: bool) -> gtk::Widget {
        let b = vbox(2);
        self.mac_check.set_active(wanted);
        b.append(&self.mac_check);
        let link = format!("<a href=\"{APPLE_LICENSE_URL}\">Apple\u{2019}s software license.</a>");
        let note = voice_muted("", V_SMALL);
        note.set_markup(&format!("Downloads about {} more now. The PC you install on then doesn\u{2019}t have to download macOS. Needs a drive of {} or more. By adding it you agree to {link}", round_size(m.download), sold_size(m.drive)));
        note.add_css_class("macnote");
        let u = self.clone();
        note.connect_activate_link(move |_, url| {
            open_link(&u.win, url);
            glib::Propagation::Stop
        });
        let c = clamped(&note);
        c.set_margin_start(34);
        b.append(&c);
        b.upcast()
    }

    /// The copy of macOS on its way, after a drive was chosen.
    fn page_copy(self: &Rc<Self>) -> gtk::Widget {
        let (run, drive, act) = {
            let f = self.flow.borrow();
            (f.copy_run.clone(), f.picked_disk().cloned(), f.copy_act.clone())
        };
        let mut rows: Vec<gtk::Widget> = Vec::new();
        if let Some(d) = &drive {
            rows.push(sys(&format!("{}{SEP}{}", d.name(), d.location()), SYS_BODY, true).upcast());
        }
        if let Run::Failed(f) = &run {
            rows.push(self.error_panel(f, ("Try again", Box::new(|u| {
                u.copy_view.reset();
                u.flow.borrow_mut().start_copy();
            })), Some(("Cancel", Box::new(|u| u.flow.borrow_mut().cancel_copy())))).upcast());
            self.copy_view.bar.set_failed(true);
        }
        self.copy_view.render(&act, "Getting ready\u{2026}");
        rows.push(self.copy_view.root.clone().upcast());
        if run == Run::Running {
            rows.push(clamped(&voice_muted("The download picks up where it stopped if you cancel.", V_SMALL)).upcast());
        }
        self.page(rows)
    }

    fn page_choose(self: &Rc<Self>) -> gtk::Widget {
        if self.flow.borrow().copy_run != Run::Idle {
            return self.page_copy();
        }
        let (macos, wanted) = {
            let f = self.flow.borrow();
            (f.macos, f.wants_macos)
        };
        let (drives, alike, loaded, err, picked, notice_text) = {
            let f = self.flow.borrow();
            (f.drives.clone(), f.alike.clone(), f.drives_loaded, f.drives_error.clone(), f.picked.clone(), f.notice.clone())
        };
        let mut rows: Vec<gtk::Widget> = vec![clamped(&voice("Choose the USB drive for the installer. You don't need to format or partition it first. Nothing is erased until you confirm.", V_TITLE)).upcast()];
        if let Some(n) = notice_text {
            rows.push(note(true, &n));
        }
        if let Some(m) = macos {
            rows.push(self.macos_option(m, wanted));
        }
        if !loaded && err.is_none() {
            rows.push(voice("Looking for USB drives\u{2026}", V_ITEM).upcast());
            rows.push(Bar::new("Looking for USB drives").area.upcast());
        }
        if let Some(f) = &err {
            rows.push(self.error_panel(f, ("Try again", Box::new(|u| u.flow.borrow_mut().start_disks())), None).upcast());
        }
        if loaded && drives.is_empty() && alike.is_empty() && err.is_none() {
            rows.push(note(false, "No USB drive found. Plug one in (2 GB or bigger). If it is plugged in, try another port. It does not need to be formatted."));
        }
        let cards = vbox(8);
        let about = |d: &controller::Disk| {
            let mut meta = format!("{}{SEP}{}{SEP}{}", size_text(d.size), d.location(), d.serial_text());
            if let Some(contents) = d.contents() {
                meta.push_str(SEP);
                meta.push_str(&contents);
            }
            meta
        };
        for d in &drives {
            let selected = picked.as_ref() == Some(&d.id);
            let meta = about(d);
            let u = self.clone();
            let id = d.id.clone();
            let reason = macos.filter(|_| self.flow.borrow().too_small(d)).map(|m| format!("Use a drive of {} or larger to hold macOS too.", sold_size(m.drive)));
            let available = reason.is_none();
            let status = if !available { "Unavailable" } else if selected { "Selected" } else { "Select" };
            let card = drive_card(&CardInfo { name: &d.name(), meta: &meta, reason: reason.as_deref(), selected, available, status }, move || {
                u.flow.borrow_mut().pick(&id);
                u.refresh();
            });
            cards.append(&card);
        }
        for d in &alike {
            cards.append(&drive_card(&CardInfo { name: &d.name(), meta: &about(d), reason: Some(&d.why), selected: false, available: false, status: "Unavailable" }, || {}));
        }
        rows.push(cards.upcast());
        rows.push(clamped(&voice_muted("Drives inside this computer are never offered.", V_SMALL)).upcast());
        self.page(rows)
    }

    fn page_confirm(self: &Rc<Self>) -> gtk::Widget {
        let Some(d) = self.flow.borrow().confirming.clone() else {
            return self.page(vec![body_text("No USB drive is chosen. Go back and choose one.")]);
        };
        // the partition sentence brings its own full stop
        let on_it = d.contents().unwrap_or_else(|| "nothing we can read".to_string());
        let stop = if on_it.ends_with('.') { "" } else { "." };
        // In a short window the size sits beside the name, so the drive name field stays above the footer.
        let short = is_short(self.desk.height());
        let heading = if short { hbox(16) } else { vbox(12) };
        let name = clamped(&voice(&d.name(), V_STATE));
        let size = sys(&format!("{}{SEP}{}{SEP}{}", size_text(d.size), d.location(), d.serial_text()), SYS_BODY, true);
        if short {
            name.set_valign(gtk::Align::Baseline);
            size.set_valign(gtk::Align::Baseline);
        }
        heading.append(&name);
        heading.append(&size);
        let mut rows: Vec<gtk::Widget> = vec![
            note(true, "This erases the whole drive. Everything on it is lost."),
            heading.upcast(),
            clamped(&voice2(&format!("On it now: {on_it}{stop}"), V_SMALL)).upcast(),
            hairline().upcast(),
        ];
        let prompt = format!("Type {} to confirm you want to erase this {} drive.", d.confirm, size_text(d.size));
        rows.push(clamped(&voice2(&prompt, V_BODY)).upcast());
        self.typed.unparent();
        name_it(&self.typed, &prompt);
        rows.push(self.typed.clone().upcast());
        rows.push(clamped(&voice_muted("Type it exactly, including capitals and spaces.", V_SMALL)).upcast());
        rows.push(clamped(&voice_muted("Your system will ask you to approve this. You can\u{2019}t cancel once writing starts.", V_SMALL)).upcast());
        let (gap, pad) = if short { (8, 10) } else { (12, 20) };
        self.page_with(rows, gap, pad)
    }

    fn page_write(self: &Rc<Self>) -> gtk::Widget {
        let (run, drive, act) = {
            let f = self.flow.borrow();
            (f.write_run.clone(), f.confirming.clone(), f.write_act.clone())
        };
        let mut rows: Vec<gtk::Widget> = Vec::new();
        if let Some(d) = &drive {
            rows.push(sys(&format!("{}{SEP}{}", d.name(), d.location()), SYS_BODY, true).upcast());
        }
        let warning = note(true, "Keep the USB drive connected and the PC awake until checking finishes. You can\u{2019}t cancel a write once it has started.");
        match &run {
            Run::Running | Run::Idle | Run::Finished => {
                if act.steps.is_empty() {
                    rows.push(voice("Waiting for administrator access\u{2026}", V_STATE).upcast());
                    rows.push(body_text("Your system asks for your approval so the USB drive can be written. Only the write is given that access."));
                } else {
                    self.write_view.render(&act, "");
                    rows.push(self.write_view.root.clone().upcast());
                }
                rows.push(warning);
            }
            Run::Declined => {
                let f = Fail { text: "Administrator access is needed to write the drive. Nothing was written.".into(), hint: "Try again and approve the prompt when your system asks.".into(), ..Default::default() };
                rows.push(self.error_panel(&f, ("Try again", Box::new(|u| u.flow.borrow_mut().retry_write())), Some(("Choose another USB drive", Box::new(|u| u.flow.borrow_mut().choose_another())))).upcast());
            }
            Run::Failed(f) => {
                rows.push(self.error_panel(f, ("Confirm again", Box::new(|u| u.flow.borrow_mut().confirm_again())), Some(("Choose another USB drive", Box::new(|u| u.flow.borrow_mut().choose_another())))).upcast());
            }
        }
        self.page(rows)
    }

    fn page_done(self: &Rc<Self>) -> gtk::Widget {
        let (name, steps) = {
            let f = self.flow.borrow();
            (f.confirming.as_ref().map(Disk::name).unwrap_or_else(|| "The USB drive".into()), f.next_steps.clone())
        };
        let mut rows: Vec<gtk::Widget> = vec![
            clamped(&voice(&format!("{name} is written and checked."), V_STATE)).upcast(),
            clamped(&voice2("You can unplug it now. Use the boot menu of the PC you want to set up to start from it.", V_TITLE)).upcast(),
            hairline().upcast(),
        ];
        if !steps.is_empty() {
            rows.push(numbered_steps(&steps).upcast());
        }
        rows.push(note(false, "The drive was checked, but we haven\u{2019}t tested booting on your hardware yet."));
        self.page(rows)
    }

    // ------------------------------------------------------------ drawing the window

    pub fn refresh(self: &Rc<Self>) {
        let cur = index(self.flow.borrow().stage);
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
            name_it(&row, &format!("Step {} of {}, {t}, {state}", i + 1, TITLES.len()));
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
        set_text(&self.title, TITLES[cur], Face::Sys, SYS_CAPTION, true, INK);
        self.fit_headline();

        // body: the persistent widgets are taken out of the old page before it is thrown away
        for e in [self.typed.upcast_ref::<gtk::Widget>(), self.fetch_view.root.upcast_ref(), self.write_view.root.upcast_ref(), self.copy_view.root.upcast_ref(), self.mac_check.upcast_ref()] {
            e.unparent();
        }
        self.err_seen.set(false);
        *self.err_focus.borrow_mut() = None;
        clear(&self.body);
        let stage = self.flow.borrow().stage;
        let page = match stage {
            Stage::Welcome => self.page_welcome(),
            Stage::Fetching => self.page_fetch(),
            Stage::Choosing => self.page_choose(),
            Stage::Confirming => self.page_confirm(),
            Stage::Writing => self.page_write(),
            Stage::Done => self.page_done(),
        };
        self.body.append(&page);
        *self.page_key.borrow_mut() = self.key();
        if !self.err_seen.get() {
            self.err_key.borrow_mut().clear();
        }
        self.refresh_nav();
        self.update_inhibit();
        // a new screen: the headline takes focus so a screen reader reads it, and the first Tab reaches the first control
        if self.last_screen.get() != Some(cur) {
            self.last_screen.set(Some(cur));
            GtkWindowExt::set_focus(&self.win, Some(&self.head));
        } else if GtkWindowExt::focus(&self.win).is_none() {
            GtkWindowExt::set_focus(&self.win, Some(&self.head));
        }
        if self.focus_err.replace(false) {
            if let Some(w) = self.err_focus.borrow().clone() {
                w.grab_focus();
            }
        }
    }

    fn refresh_nav(self: &Rc<Self>) {
        let (stage, fetch, picked, confirming, found, copy) = {
            let f = self.flow.borrow();
            (f.stage, f.fetch_run.clone(), f.picked_disk().is_some(), f.confirming.clone(), f.helper_found(), f.copy_run.clone())
        };
        let copying = stage == Stage::Choosing && copy != Run::Idle;
        let (label, kind, can) = match stage {
            Stage::Welcome => ("Begin", Kind::Primary, found),
            Stage::Fetching => ("Choose a USB drive", Kind::Primary, fetch == Run::Finished),
            Stage::Choosing => ("Next", Kind::Primary, picked),
            Stage::Confirming => ("Erase and write", Kind::Danger, confirming.as_ref().is_some_and(|d| controller::name_matches(&self.typed.text(), d))),
            Stage::Writing => ("Next", Kind::Primary, false),
            Stage::Done => ("Finish", Kind::Primary, true),
        };
        self.next.set_label(label);
        set_kind(&self.next, kind);
        // the erase screen has no default button: Return must never erase
        self.win.set_default_widget(if stage == Stage::Confirming { None } else { Some(self.next.upcast_ref::<gtk::Widget>()) });
        self.back.set_visible(matches!(stage, Stage::Choosing | Stage::Confirming) && !copying);
        self.next.set_visible(!copying && !(stage == Stage::Writing) && !(stage == Stage::Fetching && matches!(fetch, Run::Failed(_))));
        self.next.set_sensitive(can);

        // links on the left
        clear(&self.foot_left);
        let add = |l: gtk::Button, f: Box<dyn Fn(&Rc<Ui>) + 'static>| {
            let u = self.clone();
            l.connect_clicked(move |_| f(&u));
            self.foot_left.append(&l);
        };
        match stage {
            Stage::Fetching if fetch == Run::Running => add(link("Cancel"), Box::new(|u| {
                u.flow.borrow().cancel_fetch();
            })),
            Stage::Choosing if copy == Run::Running => add(link("Cancel"), Box::new(|u| u.flow.borrow_mut().cancel_copy())),
            Stage::Choosing if copying => {}
            Stage::Choosing => add(link("Look again"), Box::new(|u| u.flow.borrow_mut().start_disks())),
            Stage::Done => add(link("Installation guide"), Box::new(|u| open_link(&u.win, GUIDE_URL))),
            _ => {}
        }
    }
}
