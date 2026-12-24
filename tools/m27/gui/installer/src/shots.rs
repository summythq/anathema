//! Screenshots of every screen and state, made without a display: the UI runs against the simulated PC and the
//! fake core, and each scene is a list of what a person would do to get there.

use crate::app::{Dialog, NetView, Screen};
use crate::backend::{Backend, Cmd};
use crate::model::*;
use crate::platform::sim::{Scenario, Sim};
use crate::runner::Runner;
use std::sync::Arc;
use std::time::{Duration, Instant};

pub struct Stage {
    pub run: Runner,
    pub sim: Arc<Sim>,
}

impl std::ops::Deref for Stage {
    type Target = Runner;
    fn deref(&self) -> &Runner {
        &self.run
    }
}
impl std::ops::DerefMut for Stage {
    fn deref_mut(&mut self) -> &mut Runner {
        &mut self.run
    }
}

impl Stage {
    pub fn new(scenario: &str, width: usize, height: usize) -> Result<Stage, String> {
        let sim = Arc::new(Sim::new(Scenario::parse(scenario)?));
        let backend = Backend::new(sim.clone(), Arc::new(|| {}));
        Ok(Stage { run: Runner::new(backend, width, height), sim })
    }

    /// One frame, a second later: animations are at rest in every picture, and waits for quiet have passed.
    pub fn step(&mut self, events: Vec<egui::Event>) {
        self.run.time_skip += 1.0;
        self.run.frame(events, egui::Modifiers::default());
    }

    /// One frame, `dt` seconds later.
    pub fn step_dt(&mut self, events: Vec<egui::Event>, dt: f64) {
        self.run.time_skip += dt;
        self.run.frame(events, egui::Modifiers::default());
    }

    /// The control with this label, as the last frame drew it.
    pub fn widget(&self, label: &str) -> Option<crate::widgets::WidgetInfo> {
        self.app.last_widgets.iter().find(|w| w.label == label).cloned()
    }

    /// Clicks the middle of a control, as a mouse would: move, press, release. False if it is not there.
    pub fn click(&mut self, label: &str) -> bool {
        let Some(w) = self.widget(label) else { return false };
        let p = egui::pos2((w.x + w.w / 2.0) / self.ppp, (w.y + w.h / 2.0) / self.ppp);
        self.click_at(p, 0.05);
        true
    }

    pub fn click_at(&mut self, p: egui::Pos2, dt: f64) {
        let m = egui::Modifiers::default();
        self.step_dt(vec![egui::Event::PointerMoved(p)], dt);
        self.step_dt(vec![egui::Event::PointerButton { pos: p, button: egui::PointerButton::Primary, pressed: true, modifiers: m }], dt);
        self.step_dt(vec![egui::Event::PointerButton { pos: p, button: egui::PointerButton::Primary, pressed: false, modifiers: m }], dt);
        self.step_dt(vec![], dt);
    }

    pub fn key(&mut self, key: egui::Key, dt: f64) {
        let m = egui::Modifiers::default();
        self.step_dt(vec![egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: m }], dt);
        self.step_dt(vec![egui::Event::Key { key, physical_key: None, pressed: false, repeat: false, modifiers: m }], dt);
    }

    pub fn type_text(&mut self, text: &str) {
        self.step_dt(vec![egui::Event::Text(text.to_string())], 0.05);
    }

    /// Lets the backend and the animations settle.
    pub fn settle(&mut self) {
        for _ in 0..4 {
            self.step(vec![]);
        }
    }

    /// Waits until `cond` holds for the backend's state.
    pub fn wait(&mut self, what: &str, cond: impl Fn(&State) -> bool) -> Result<(), String> {
        let t = Instant::now();
        while !self.app.backend.state(&cond) {
            if t.elapsed() > Duration::from_secs(90) {
                return Err(format!("timed out waiting for {what}"));
            }
            std::thread::sleep(Duration::from_millis(20));
            self.step(vec![]);
        }
        self.settle();
        Ok(())
    }

    pub fn save(&mut self, dir: &str, name: &str) -> Result<(), String> {
        self.settle();
        let path = std::path::Path::new(dir).join(format!("{name}.png"));
        std::fs::write(&path, self.canvas.png()).map_err(|e| format!("{}: {e}", path.display()))
    }
}

fn size(s: &str) -> Result<(usize, usize), String> {
    let (w, h) = s.split_once('x').ok_or("size is WIDTHxHEIGHT")?;
    Ok((w.parse().map_err(|_| "bad width")?, h.parse().map_err(|_| "bad height")?))
}

pub fn run(dir: &str, sz: &str, only: Option<&str>) -> Result<usize, String> {
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let (w, h) = size(sz)?;
    let mut n = 0;
    let mut shot = |name: &str, scenario: &str, f: &dyn Fn(&mut Stage) -> Result<(), String>| -> Result<(), String> {
        if only.is_some_and(|o| !name.contains(o)) {
            return Ok(());
        }
        let mut st = Stage::new(scenario, w, h)?;
        st.app.backend.send(Cmd::NetAuto);
        st.settle();
        f(&mut st)?;
        st.save(dir, name)?;
        n += 1;
        eprintln!("  {name}");
        Ok(())
    };
    let online = |st: &mut Stage| st.wait("the network", |s| s.net.ready());
    let offline = |st: &mut Stage| st.wait("the network attempt", |s| s.net.phase == NetPhase::Offline && !s.net.wifi.scanning);
    let agree = |st: &mut Stage| -> Result<(), String> {
        st.wait("the licence", |s| matches!(s.licence, Licence::Ready { .. }))?;
        st.app.agreed_sha256 = st.app.backend.state(|s| match &s.licence {
            Licence::Ready { sha256, .. } => Some(sha256.clone()),
            _ => None,
        });
        Ok(())
    };
    let start_install = |st: &mut Stage, account: bool| -> Result<(), String> {
        online(st)?;
        agree(st)?;
        st.app.backend.send(Cmd::Disks);
        st.wait("the disks", |s| s.disks_loaded)?;
        let disk = st.app.backend.state(|s| s.disks[0].clone());
        let sha = st.app.agreed_sha256.clone().unwrap();
        st.app.backend.send(Cmd::InstallStart { disk, licence_sha256: sha, macos: None, place: Place::Whole });
        st.app.full_name = "Ada Lovelace".into();
        st.app.user = "ada".into();
        if account {
            st.app.backend.send(Cmd::InstallAccount(Account { full_name: "Ada Lovelace".into(), user: "ada".into(), password: "analytical".into(), keyboard: "gb".into(), region: crate::region::guess("gb", None) }));
        }
        Ok(())
    };

    shot("01-welcome", "", &|st| online(st))?;
    shot("01b-welcome-limitations", "", &|st| {
        online(st)?;
        st.wait("the hardware check", |s| s.hw.done)?;
        st.app.dialog = Dialog::Limits;
        Ok(())
    })?;
    shot("01c-about", "", &|st| {
        online(st)?;
        st.app.dialog = Dialog::About;
        Ok(())
    })?;
    shot("02-welcome-keyboard", "", &|st| {
        online(st)?;
        st.app.dialog = Dialog::Keyboard;
        st.app.kb_filter = "ger".into();
        st.app.layout_id = "de".into();
        Ok(())
    })?;
    shot("03-network-connecting", "net=wired,speed=1", &|st| {
        st.app.go(Screen::Network);
        Ok(())
    })?;
    shot("04-network-connected", "", &|st| {
        online(st)?;
        st.app.go(Screen::Network);
        Ok(())
    })?;
    shot("05-network-wizard-wifi", "net=wifi", &|st| {
        offline(st)?;
        st.app.go(Screen::Network);
        Ok(())
    })?;
    shot("06-network-wifi-password", "net=wifi", &|st| {
        offline(st)?;
        st.app.go(Screen::Network);
        let net = st.app.backend.state(|s| s.net.wifi.nets[0].clone());
        st.app.net_view = NetView::Password(net);
        st.app.wifi_password = "correct horse".into();
        Ok(())
    })?;
    shot("07-network-wifi-wrong-password", "net=wifi", &|st| {
        offline(st)?;
        st.app.go(Screen::Network);
        let net = st.app.backend.state(|s| s.net.wifi.nets[2].clone());
        st.app.backend.send(Cmd::WifiJoin(net.clone(), "not the password".into()));
        st.app.net_view = NetView::Password(net);
        st.app.wifi_password = "not the password".into();
        st.wait("the join to fail", |s| s.net.wifi.error.is_some())
    })?;
    shot("08-network-no-address", "net=nodhcp", &|st| {
        offline(st)?;
        st.app.go(Screen::Network);
        Ok(())
    })?;
    shot("09-network-manual", "net=nodhcp", &|st| {
        offline(st)?;
        st.app.go(Screen::Network);
        st.app.net_view = NetView::Manual;
        st.app.manual = Ipv4 { address: "10.20.0.57".into(), mask: "255.255.255.0".into(), gateway: "10.20.0.1".into(), dns: "10.20.0.999".into() };
        st.app.manual_iface = "enp3s0".into();
        st.app.manual_tried = true;
        Ok(())
    })?;
    shot("10-network-apple-blocked", "net=blocked", &|st| {
        st.wait("the check", |s| s.net.apple == Reach::Blocked)?;
        st.app.go(Screen::Network);
        Ok(())
    })?;
    shot("11-network-b43", "net=b43", &|st| {
        offline(st)?;
        st.app.go(Screen::Network);
        Ok(())
    })?;
    shot("12-network-wl-only", "net=wl", &|st| {
        offline(st)?;
        st.app.go(Screen::Network);
        Ok(())
    })?;
    shot("13-network-nothing", "net=none", &|st| {
        offline(st)?;
        st.app.go(Screen::Network);
        Ok(())
    })?;
    shot("13c-network-no-wifi-pack", "net=none,nopack", &|st| {
        offline(st)?;
        st.app.go(Screen::Network);
        Ok(())
    })?;
    shot("13b-network-iphone", "net=iphone", &|st| {
        offline(st)?;
        st.app.go(Screen::Network);
        Ok(())
    })?;
    shot("14-this-pc", "", &|st| {
        online(st)?;
        st.wait("the hardware check", |s| s.hw.done)?;
        st.app.go(Screen::ThisPc);
        Ok(())
    })?;
    shot("14b-this-pc-details", "", &|st| {
        online(st)?;
        st.wait("the hardware check", |s| s.hw.done)?;
        st.app.go(Screen::ThisPc);
        st.app.open_details.insert("part-5".into());
        Ok(())
    })?;
    shot("15-this-pc-weak", "weak,battery", &|st| {
        online(st)?;
        st.wait("the hardware check", |s| s.hw.done)?;
        st.app.go(Screen::ThisPc);
        Ok(())
    })?;
    shot("15b-this-pc-new-intel", "newcpu", &|st| {
        online(st)?;
        st.wait("the hardware check", |s| s.hw.done)?;
        st.app.go(Screen::ThisPc);
        Ok(())
    })?;
    shot("16-licence", "", &|st| {
        online(st)?;
        st.wait("the licence", |s| matches!(s.licence, Licence::Ready { .. }))?;
        st.app.go(Screen::Licence);
        Ok(())
    })?;
    shot("17-licence-disagree", "", &|st| {
        online(st)?;
        st.wait("the licence", |s| matches!(s.licence, Licence::Ready { .. }))?;
        st.app.go(Screen::Licence);
        st.app.dialog = Dialog::Disagree;
        Ok(())
    })?;
    shot("18-licence-failed", "fail=catalog", &|st| {
        online(st)?;
        st.wait("the licence to fail", |s| matches!(s.licence, Licence::Failed(_)))?;
        st.app.go(Screen::Licence);
        Ok(())
    })?;
    shot("19-disk", "", &|st| {
        online(st)?;
        agree(st)?;
        st.app.go(Screen::Disk);
        st.wait("the disks", |s| s.disks_loaded)?;
        let d = st.app.backend.state(|s| s.disks[0].clone());
        st.app.choose_disk(&d);
        Ok(())
    })?;
    shot("20-disk-erase-confirm", "", &|st| {
        online(st)?;
        agree(st)?;
        st.app.go(Screen::Disk);
        st.wait("the disks", |s| s.disks_loaded)?;
        let d = st.app.backend.state(|s| s.disks[0].clone());
        st.app.choose_disk(&d);
        st.app.choose_place(&d, Some(Place::Whole));
        st.app.dialog = Dialog::Erase(Box::new(d));
        Ok(())
    })?;
    shot("20b-disk-size", "", &|st| {
        online(st)?;
        agree(st)?;
        st.app.go(Screen::Disk);
        st.wait("the disks", |s| s.disks_loaded)?;
        let d = st.app.backend.state(|s| s.disks[0].clone());
        st.app.choose_disk(&d);
        st.app.choose_place(&d, Some(Place::Whole));
        st.app.macos_size = Some(300_000_000_000);
        st.app.size_text = "300".into();
        st.app.dialog = Dialog::Size;
        Ok(())
    })?;
    shot("21-disk-none-usable", "disks=none", &|st| {
        online(st)?;
        agree(st)?;
        st.app.go(Screen::Disk);
        st.wait("the disks", |s| s.disks_loaded)
    })?;
    shot("21b-region", "speed=4,zone=W. Europe Standard Time", &|st| {
        start_install(st, false)?;
        st.app.screen = Screen::Region;
        st.app.layout_id = "de".into();
        st.wait("the download to show", |s| s.install.stages.get(1).is_some_and(|d| d.total > 0 && d.done > d.total / 4))
    })?;
    shot("21c-region-time-zone", "speed=4", &|st| {
        start_install(st, false)?;
        st.app.screen = Screen::Region;
        st.settle();
        st.click("Change the time zone");
        Ok(())
    })?;
    shot("22-account", "speed=4", &|st| {
        start_install(st, false)?;
        st.app.screen = Screen::Account;
        st.app.password = "analytical".into();
        st.app.password2 = "analytical".into();
        st.wait("the download to show", |s| s.install.stages.get(1).is_some_and(|d| d.total > 0 && d.done > d.total / 4))
    })?;
    shot("22b-account-other-keys", "speed=4", &|st| {
        start_install(st, false)?;
        st.app.screen = Screen::Account;
        st.app.layout_id = "de".into();
        st.app.password = "a<b>c^".into();
        st.app.password2 = "a<b>c^".into();
        st.wait("the download to show", |s| s.install.stages.get(1).is_some_and(|d| d.total > 0 && d.done > d.total / 4))
    })?;
    shot("23-account-errors", "speed=4", &|st| {
        start_install(st, false)?;
        st.app.screen = Screen::Account;
        st.app.full_name = String::new();
        st.app.user = "Ada L".into();
        st.app.user_edited = true;
        st.app.password = "abc".into();
        st.app.password2 = "abd".into();
        st.app.account_tried = true;
        st.wait("the download to show", |s| s.install.stages.get(1).is_some_and(|d| d.total > 0))
    })?;
    shot("24-install-download", "speed=4", &|st| {
        start_install(st, true)?;
        st.app.screen = Screen::Install;
        st.wait("the download", |s| s.install.stages.get(1).is_some_and(|d| d.total > 0 && d.done > d.total / 3 && d.rate.is_some()))
    })?;
    shot("25-install-translate", "speed=30", &|st| {
        start_install(st, true)?;
        st.app.screen = Screen::Install;
        st.wait("the translation", |s| s.install.stages.get(3).is_some_and(|d| d.state == StageState::Active && d.done > 380))
    })?;
    shot("25b-install-cooling", "speed=30,hot", &|st| {
        start_install(st, true)?;
        st.app.screen = Screen::Install;
        st.wait("the cooling", |s| s.install.cooling.active() && s.install.stages.get(1).is_some_and(|d| d.done > 0))
    })?;
    shot("25c-install-no-internet", "speed=30", &|st| {
        start_install(st, true)?;
        st.app.screen = Screen::Install;
        st.wait("the download", |s| s.install.stages.get(1).is_some_and(|d| d.total > 0 && d.done > d.total / 3))?;
        st.sim.set_internet(false);
        st.wait("the wait", |s| s.install.stages.get(1).is_some_and(|d| d.note == crate::backend::NO_NET))
    })?;
    shot("26-install-details", "speed=30", &|st| {
        start_install(st, true)?;
        st.app.screen = Screen::Install;
        st.app.details = true;
        st.wait("the assembly", |s| s.install.stages.get(4).is_some_and(|d| d.state == StageState::Active && d.done > 0))
    })?;
    shot("27-install-stop-confirm", "speed=30", &|st| {
        start_install(st, true)?;
        st.app.screen = Screen::Install;
        st.wait("the unpacking", |s| s.install.stages.get(2).is_some_and(|d| d.state == StageState::Active))?;
        st.app.dialog = Dialog::Stop;
        Ok(())
    })?;
    shot("28-install-failed", "speed=60,fail=aot", &|st| {
        start_install(st, true)?;
        st.app.screen = Screen::Install;
        st.wait("the failure", |s| s.install.phase == Phase::Failed)
    })?;
    shot("28b-install-failed-details", "speed=60,fail=aot", &|st| {
        start_install(st, true)?;
        st.app.screen = Screen::Install;
        st.app.details = true;
        st.wait("the failure", |s| s.install.phase == Phase::Failed)
    })?;
    shot("28c-shut-down-while-installing", "speed=30", &|st| {
        start_install(st, true)?;
        st.app.screen = Screen::Install;
        st.wait("the unpacking", |s| s.install.stages.get(2).is_some_and(|d| d.state == StageState::Active))?;
        st.app.dialog = Dialog::Power;
        Ok(())
    })?;
    shot("29-install-download-failed", "speed=60,fail=download", &|st| {
        start_install(st, true)?;
        st.app.screen = Screen::Install;
        st.wait("the failure", |s| s.install.phase == Phase::Failed)
    })?;
    shot("30-done", "speed=400", &|st| {
        start_install(st, true)?;
        st.app.screen = Screen::Install;
        st.wait("the hardware check", |s| s.hw.done)?;
        st.wait("the end", |s| s.install.phase == Phase::Done)
    })?;
    // installing beside other systems, starting over, a blank USB drive
    let pick = |st: &mut Stage, id: &str| -> Result<Disk, String> {
        online(st)?;
        agree(st)?;
        st.app.go(Screen::Disk);
        st.wait("the disks", |s| s.disks_loaded)?;
        let d = st.app.backend.state(|s| s.disks.iter().find(|d| d.id == id).cloned()).ok_or("no such drive")?;
        st.app.choose_disk(&d);
        Ok(d)
    };
    shot("20c-disk-beside", "room", &|st| pick(st, "nvme0n1").map(|_| ()))?;
    shot("20d-disk-beside-confirm", "room", &|st| {
        let d = pick(st, "nvme0n1")?;
        let r = d.regions().remove(0);
        st.app.dialog = Dialog::Beside(Box::new(d), r);
        Ok(())
    })?;
    // why a drive or a part of it isn't offered, and how to make room
    shot("20l-disk-no-room", "", &|st| pick(st, "nvme0n1").map(|_| ()))?;
    shot("20m-disk-reasons", "reasons", &|st| pick(st, "sda").map(|_| ()))?;
    for (name, scenario, id) in [("20n-room-windows", "", "nvme0n1"), ("20o-room-bitlocker", "reasons", "nvme0n1"), ("20p-room-linux", "reasons", "sda"), ("20q-room-old-table", "reasons", "sdb"), ("20s-room-whats-there", "room", "nvme0n1")] {
        shot(name, scenario, &|st| {
            pick(st, id)?;
            let d = st.app.backend.state(|s| s.disks.iter().find(|d| d.id == id).cloned()).ok_or("no such drive")?;
            st.app.dialog = Dialog::Room(Box::new(d));
            Ok(())
        })?;
    }
    // deleting sections to make room
    let mark = |st: &mut Stage, id: &str, marks: &[u32], copy: bool| -> Result<(Disk, Region), String> {
        if copy {
            st.app.backend.sh.set(|s| s.disks.iter_mut().take(2).for_each(|d| d.guid = "A".into()));
        }
        let d = pick(st, id)?;
        st.app.open_sections(&d);
        st.app.marked = marks.to_vec();
        let r = crate::offer::plan(&d, marks);
        Ok((d, r.unwrap_or(Region { start: 0, size: 0, gone: vec![] })))
    };
    // the page of a drive: what was chosen with the drive (its empty space), then Windows instead, the whole drive, a drive
    // whose table can't be used, one that was cut off, and the size
    for (name, id) in [("20ta-page-empty-space", "a"), ("20tb-page-windows", "b"), ("20tc-page-whole", "c"), ("20td-page-damaged", "d"), ("20te-page-cut-off", "e"), ("20tf-page-size", "f")] {
        shot(name, "room", &|st| {
            online(st)?;
            agree(st)?;
            st.app.go(Screen::Disk);
            st.wait("the disks", |s| s.disks_loaded)?;
            st.app.backend.sh.set(|s| match id {
                "d" => s.disks[0].table = GPT_ODD.into(),
                "e" => {
                    let p = &mut s.disks[0].parts[2];
                    (p.fs, p.label, p.windows, p.given_up) = (String::new(), String::new(), false, true);
                }
                _ => {}
            });
            let d = pick(st, "nvme0n1")?;
            st.app.open_sections(&d);
            match id {
                "b" => (st.app.marked, st.app.page_choice) = (vec![3], None),
                "c" => st.app.page_choice = Some(Place::Whole),
                "f" => {
                    st.app.macos_size = Some(120_000_000_000);
                    st.app.size_text = "120".into();
                    st.app.dialog = Dialog::Size;
                }
                _ => {}
            }
            Ok(())
        })?;
    }
    shot("20t-sections", "reasons", &|st| mark(st, "sda", &[], false).map(|_| ()))?;
    shot("20u-sections-plan", "reasons", &|st| mark(st, "sda", &[3], false).map(|_| ()))?;
    shot("20v-sections-apart", "reasons", &|st| mark(st, "nvme0n1", &[3], false).map(|_| ()))?;
    for (name, scenario, id, n) in [("20w-sections-chosen", "reasons", "sda", 3), ("20x-sections-confirm", "reasons", "sda", 3), ("20y-sections-confirm-locked", "reasons", "nvme0n1", 3)] {
        shot(name, scenario, &|st| {
            let (d, r) = mark(st, id, &[n], false)?;
            st.app.sections = None;
            st.app.choose_place(&d, Some(Place::Instead(r.clone())));
            if name != "20w-sections-chosen" {
                st.app.confirm_word = "delete".into();
                st.app.dialog = Dialog::Replace(Box::new(d), r);
            }
            Ok(())
        })?;
    }
    shot("20e-disk-unfinished", "unfinished", &|st| pick(st, "sdb").map(|_| ()))?;
    shot("20f-start-over-confirm", "unfinished", &|st| {
        let d = pick(st, "sdb")?;
        st.app.dialog = Dialog::StartOver(Box::new(d));
        Ok(())
    })?;
    shot("20g-start-over-done", "unfinished,speed=900", &|st| {
        let d = pick(st, "sdb")?;
        st.app.dialog = Dialog::StartOver(Box::new(d.clone()));
        st.app.start_over_asked = true;
        st.app.backend.sh.set(|s| s.start_over = StartOver::Running(d.id.clone()));
        st.app.backend.send(Cmd::EraseUnfinished(d));
        st.wait("the erase", |s| matches!(s.start_over, StartOver::Done(_)))
    })?;
    shot("20i-disk-damaged", "damaged", &|st| pick(st, "sdb").map(|_| ()))?;
    shot("20j-disk-unrecognised", "unrecognised", &|st| pick(st, "sdb").map(|_| ()))?;
    shot("20k-disk-unrecognised-confirm", "unrecognised", &|st| {
        let d = pick(st, "sdb")?;
        st.app.dialog = Dialog::Erase(Box::new(d));
        Ok(())
    })?;
    shot("20h-disk-usb", "blankusb", &|st| pick(st, "sde").map(|_| ()))?;
    // which system starts first: before installing, after it, and changed later
    shot("31-which-system", "other", &|st| {
        let d = pick(st, "nvme0n1")?;
        st.settle();
        st.app.dialog = Dialog::Which(Box::new(d));
        Ok(())
    })?;
    shot("31b-erase-with-other", "other", &|st| {
        let d = pick(st, "nvme0n1")?;
        st.settle();
        st.app.dialog = Dialog::Erase(Box::new(d));
        Ok(())
    })?;
    shot("32-change-start", "other", &|st| {
        let d = pick(st, "nvme0n1")?;
        st.app.backend.send(Cmd::BootPlan(d.clone()));
        st.wait("the plan", |s| matches!(s.boot_move, crate::model::BootMove::Plan(_)))?;
        st.app.dialog = Dialog::PutFirst(Box::new(d));
        Ok(())
    })?;
    shot("33-done-other", "speed=400,other", &|st| {
        start_install(st, true)?;
        st.app.screen = Screen::Install;
        st.wait("the hardware check", |s| s.hw.done)?;
        st.wait("the end", |s| s.install.phase == Phase::Done)
    })?;
    shot("30b-done-beside", "speed=400,room", &|st| {
        let d = pick(st, "nvme0n1")?;
        let sha = st.app.agreed_sha256.clone().unwrap();
        let r = d.regions().remove(0);
        st.app.backend.send(Cmd::InstallStart { disk: d, licence_sha256: sha, macos: None, place: Place::Beside(r) });
        st.app.full_name = "Ada Lovelace".into();
        st.app.user = "ada".into();
        st.app.backend.send(Cmd::InstallAccount(Account { full_name: "Ada Lovelace".into(), user: "ada".into(), password: "analytical".into(), keyboard: "gb".into(), region: crate::region::guess("gb", None) }));
        st.app.screen = Screen::Install;
        st.wait("the end", |s| s.install.phase == Phase::Done)?;
        st.wait("the copy of the log", |s| s.install.log_copy.is_some())
    })?;
    Ok(n)
}
