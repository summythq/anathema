//! The part of the installer that does things: it owns the state, takes commands from the UI and runs each on
//! its own thread against the platform. Nothing here draws, and the UI never touches the machine directly.

use crate::core::{self, CoreEvent, Running};
use crate::eta::{self, Estimator};
use crate::model::*;
use crate::platform::{DriveError, JoinError, Platform, Target};
use sha2::{Digest, Sha256};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

pub enum Cmd {
    /// look for a working connection without asking anything
    NetAuto,
    NetDhcp(String),
    NetStatic(String, Ipv4),
    WifiScan,
    WifiJoin(WifiNet, String),
    FetchB43(bool),
    CheckApple,
    HwCheck,
    LicenceFetch,
    Disks,
    /// The user confirmed erasing this disk, having agreed to the licence with this digest.
    InstallStart { disk: Disk, licence_sha256: String, macos: Option<u64>, place: Place },
    /// The user confirmed erasing a drive that holds only an unfinished installation of ours.
    EraseUnfinished(Disk),
    /// look at what "Put my other system first" would do, do it (or undo it)
    BootPlan(Disk),
    BootMove(Disk, Option<Start>),
    /// look for other systems that will be there after installing to this place
    OtherLook(Disk, Place),
    /// which system should start when the PC is turned on
    StartChoice(Start),
    /// which of several systems the person uses: for the drive list (a place) or for changing it later
    OtherPick(Disk, Option<Place>, usize),
    /// restart, with macOS asked for this once
    StartMacos(Disk),
    InstallAccount(Account),
    /// after a failure: carry on from the stage that failed
    InstallRetry,
    InstallStop,
    Power { off: bool },
}

pub type Waker = Arc<dyn Fn() + Send + Sync>;

pub struct Shared {
    pub state: Mutex<State>,
    pub platform: Arc<dyn Platform>,
    wake: Waker,
    t0: Instant,
    account: Mutex<Option<Account>>,
    account_cv: Condvar,
    stop: AtomicBool,
    core: Running,
    target: Mutex<Option<Target>>,
    licence_sha: Mutex<String>,
    macos_size: Mutex<Option<u64>>,
    busy_net: AtomicBool,
    /// the newest network command that arrived while another one was under way; it runs when that one ends
    net_next: Mutex<Option<NetWork>>,
    /// the interfaces that were asked for an address since their link came up, without an answer
    net_tried: Mutex<std::collections::HashSet<String>>,
    busy_licence: AtomicBool,
    busy_hw: AtomicBool,
    busy_install: AtomicBool,
    kept: Mutex<KeptNow>,
    /// what must never be written anywhere: the account password, Wi-Fi keys
    secrets: Mutex<Vec<String>>,
}

/// The download that is kept on the drive for after a restart (`crate::kept`), while it is being made.
#[derive(Default)]
struct KeptNow {
    /// bytes there when this installation went on with an interrupted one
    before: u64,
    /// how often the note was written
    count: u64,
    /// bytes here and bytes in all, as the engine said last, and as the note says
    now: (u64, u64),
    noted: (u64, u64),
}

#[derive(Clone)]
pub struct Backend {
    pub sh: Arc<Shared>,
    tx: Sender<Cmd>,
}

impl Shared {
    pub fn now(&self) -> f64 {
        self.t0.elapsed().as_secs_f64()
    }
    /// Changes the state and lets the UI know.
    pub fn set<R>(&self, f: impl FnOnce(&mut State) -> R) -> R {
        let r = f(&mut self.state.lock().unwrap());
        (self.wake)();
        r
    }
    /// The time as the installation experiences it (see Platform::time_scale).
    pub fn work_time(&self) -> f64 {
        self.now() * self.platform.time_scale()
    }
    /// A password or key from now on: it is cut out of every log line and event, whoever writes it.
    pub fn secret(&self, s: &str) {
        if s.chars().count() >= 4 {
            let mut v = self.secrets.lock().unwrap();
            if !v.iter().any(|x| x == s) {
                v.push(s.to_string());
                // longest first, so a password that contains another is removed whole
                v.sort_by_key(|x| std::cmp::Reverse(x.len()));
            }
        }
    }
    pub fn scrub(&self, text: String) -> String {
        let v = self.secrets.lock().unwrap();
        if v.iter().any(|s| text.contains(s.as_str())) {
            v.iter().fold(text, |t, s| t.replace(s.as_str(), "[hidden]"))
        } else {
            text
        }
    }
    pub fn log(&self, level: &'static str, text: impl Into<String>) {
        let t = self.now();
        let text = self.scrub(text.into());
        eprintln!("[{t:8.2}] {level}: {text}");
        self.set(|s| s.log.push(t, Source::Installer, level, text));
    }
    fn core_log(&self, level: &'static str, text: impl Into<String>) {
        let t = self.now();
        let text = self.scrub(text.into());
        self.set(|s| s.log.push(t, Source::Core, level, text));
    }
    fn raw_event(&self, line: &str) {
        let line = &self.scrub(line.to_string());
        let mut s = self.state.lock().unwrap();
        if s.events.len() >= 4000 {
            s.events.pop_front();
        }
        let n = s.next_event;
        // the licence text is long and of no use to someone watching progress
        let line = if line.len() > 2000 { format!("{}…\"}}", &line[..line.char_indices().take_while(|(i, _)| *i < 300).last().map(|(i, c)| i + c.len_utf8()).unwrap_or(0)]) } else { line.to_string() };
        s.events.push_back((n, line));
        s.next_event += 1;
    }
}

impl Backend {
    pub fn new(platform: Arc<dyn Platform>, wake: Waker) -> Backend {
        let (tx, rx) = channel::<Cmd>();
        let sh = Arc::new(Shared {
            state: Mutex::new(State::default()),
            platform,
            wake,
            t0: Instant::now(),
            account: Mutex::new(None),
            account_cv: Condvar::new(),
            stop: AtomicBool::new(false),
            core: Running::default(),
            target: Mutex::new(None),
            licence_sha: Mutex::new(String::new()),
            macos_size: Mutex::new(None),
            busy_net: AtomicBool::new(false),
            net_next: Mutex::new(None),
            net_tried: Mutex::default(),
            busy_licence: AtomicBool::new(false),
            busy_hw: AtomicBool::new(false),
            busy_install: AtomicBool::new(false),
            kept: Mutex::default(),
            secrets: Mutex::new(vec![]),
        });
        let (ram, cpus, battery) = sh.platform.machine();
        let tr = sh.platform.translator();
        match &tr.problem {
            None => sh.log("info", format!("self-test: programs are translated with the {} backend (this m27aot has: {}); glue by {}; C compiler: {}", tr.backend, tr.available.join(", "), tr.glue, tr.clang.as_deref().unwrap_or("none, and none needed"))),
            Some(p) => sh.log("error", format!("self-test: the translator is not usable: {p}")),
        }
        let versions = sh.platform.versions();
        let vendor = sh.platform.vendor();
        sh.set(|s| s.vendor = vendor);
        let pack = sh.platform.wifi_pack();
        sh.log("info", format!("{}; kexts, loader and companion app from bundle {}; engine {} holds {}; installer {} ({}, {}); image {}", versions.line(), versions.bundle, versions.engine_commit, versions.engine_contains, versions.installer, versions.installer_commit, versions.built, if versions.image_id.is_empty() { "none" } else { &versions.image_id }));
        if versions.safe_mode {
            sh.log("warn", "started in safe mode (kernel arguments for PCs that do not come up with the usual ones)");
        }
        let media = sh.platform.media();
        if let Some(m) = &media {
            sh.log("info", format!("the USB drive this PC was started from has a copy of macOS ({}): no connection is needed", m.display()));
        }
        sh.set(|s| {
            s.media = media;
            s.hw.ram_mib = ram;
            s.hw.cpus = cpus;
            s.hw.on_battery = battery;
            (s.hw.cpu_family, s.hw.cpu_model) = sh.platform.cpu_id().unzip();
            s.translator = tr;
            s.versions = versions;
            // known from the first moment, whichever way the network comes up
            s.net.wifi.pack = pack;
        });
        let s2 = sh.clone();
        std::thread::Builder::new().name("director".into()).spawn(move || {
            for cmd in rx {
                let sh = s2.clone();
                // here and not in the thread: the login typed for this installation may already be the next command
                if matches!(cmd, Cmd::InstallStart { .. }) {
                    *sh.account.lock().unwrap() = None;
                }
                let name = match &cmd {
                    Cmd::InstallStart { .. } | Cmd::InstallRetry => "install",
                    _ => "worker",
                };
                let _ = std::thread::Builder::new().name(name.into()).spawn(move || run(&sh, cmd));
            }
        }).expect("thread");
        let s3 = sh.clone();
        std::thread::Builder::new().name("net-watch".into()).spawn(move || net_watch(&s3)).expect("thread");
        let s4 = sh.clone();
        std::thread::Builder::new().name("kernel-watch".into()).spawn(move || kernel_watch(&s4)).expect("thread");
        Backend { sh, tx }
    }

    pub fn send(&self, cmd: Cmd) {
        let _ = self.tx.send(cmd);
    }
    pub fn state<R>(&self, f: impl FnOnce(&State) -> R) -> R {
        f(&self.sh.state.lock().unwrap())
    }
    pub fn now(&self) -> f64 {
        self.sh.now()
    }
    pub fn log(&self, level: &'static str, text: impl Into<String>) {
        self.sh.log(level, text);
    }
    /// The person went on although "Check this PC" said macOS probably won't start: kept in the log and in the
    /// state (the debug port's report), with the processor's family and model, so that a beta report says so.
    pub fn continued_despite(&self, what: &str) {
        let cpu = self.state(|s| match (s.hw.cpu_family, s.hw.cpu_model) {
            (Some(f), Some(m)) => format!("processor family {f} model {m:#x}"),
            _ => "processor family and model unknown".to_string(),
        });
        let line = format!("{what} ({cpu})");
        self.sh.log("warn", format!("continued despite the warning on Check this PC: {line}"));
        self.sh.set(|s| {
            if !s.hw.continued_despite.contains(&line) {
                s.hw.continued_despite.push(line);
            }
        });
    }
}

fn run(sh: &Arc<Shared>, cmd: Cmd) {
    match cmd {
        Cmd::NetAuto => net_command(sh, NetWork::Auto),
        Cmd::NetDhcp(iface) => net_command(sh, NetWork::Dhcp(iface)),
        Cmd::NetStatic(iface, ip) => net_command(sh, NetWork::Static(iface, ip)),
        // also looks again for adapters that cannot work as they are (a cable having worked, nobody looked yet)
        Cmd::WifiScan => wifi_prepare(sh),
        Cmd::WifiJoin(net, password) => {
            sh.secret(&password);
            net_command(sh, NetWork::Join(net, password))
        }
        Cmd::FetchB43(legacy) => fetch_b43(sh, legacy),
        Cmd::CheckApple => check_apple(sh),
        Cmd::HwCheck => guarded(&sh.busy_hw, || hw_check(sh)),
        Cmd::LicenceFetch => guarded(&sh.busy_licence, || licence_fetch(sh)),
        Cmd::Disks => {
            let d = sh.platform.disks();
            // asked before the lists are shown: once a drive is chosen it may be erased, and the answer with it
            let zone = sh.platform.other_time_zone(&d);
            let kept = sh.platform.kept(&d);
            for (_, k) in &kept {
                sh.log("info", format!("an interrupted installation left its download on a drive here: {} bytes of {}", k.bytes, k.total));
            }
            if let Some(z) = &zone {
                sh.log("info", format!("another system on this PC is set to the time zone {z:?}"));
            }
            sh.set(|s| {
                if zone.is_some() {
                    s.other_zone = zone;
                }
                s.disks = d;
                s.kept = kept;
                s.disks_loaded = true;
            });
        }
        Cmd::InstallStart { disk, licence_sha256, macos, place } => guarded(&sh.busy_install, || {
            *sh.licence_sha.lock().unwrap() = licence_sha256;
            *sh.macos_size.lock().unwrap() = macos;
            sh.set(|s| s.install.place = place);
            install(sh, Some(disk));
        }),
        Cmd::EraseUnfinished(disk) => guarded(&sh.busy_install, || erase_unfinished(sh, disk)),
        Cmd::BootPlan(disk) => guarded(&sh.busy_install, || {
            sh.set(|s| s.boot_move = BootMove::Looking);
            sh.platform.pick_other(None);
            let r = sh.platform.boot_move_plan(&disk);
            if let Err(e) = &r {
                sh.log("warn", format!("put my other system first: {e}"));
            }
            sh.set(|s| s.boot_move = r.map(BootMove::Plan).unwrap_or_else(BootMove::Failed));
        }),
        Cmd::BootMove(disk, start) => guarded(&sh.busy_install, || {
            sh.set(|s| s.boot_move = BootMove::Working);
            sh.log("info", format!("changing which system starts first ({start:?}) on {} was confirmed on the screen", disk.model));
            let note = |t: &str| sh.log("info", t.to_string());
            let r = sh.platform.boot_move(&disk, start, &note);
            if let Err(e) = &r {
                sh.log("error", format!("changing which system starts first failed: {e}"));
            }
            save_log(sh, "boot-order");
            let disks = sh.platform.disks();
            sh.set(|s| {
                s.disks = disks;
                s.boot_changed = Some(r.is_ok() || s.boot_changed == Some(true));
                s.boot_move = r.map(BootMove::Done).unwrap_or_else(BootMove::Failed);
            });
        }),
        Cmd::OtherPick(disk, place, index) => {
            sh.platform.pick_other(Some(index));
            sh.log("info", format!("which system this PC uses was chosen: number {}", index + 1));
            match place {
                Some(place) => {
                    let found = sh.platform.other_system(&disk, &place);
                    sh.set(|s| s.other = found);
                }
                None => {
                    let r = sh.platform.boot_move_plan(&disk);
                    sh.set(|s| s.boot_move = r.map(BootMove::Plan).unwrap_or_else(BootMove::Failed));
                }
            }
        }
        Cmd::OtherLook(disk, place) => {
            sh.platform.pick_other(None);
            sh.set(|s| s.other = OtherSystem::Looking);
            let found = sh.platform.other_system(&disk, &place);
            sh.log("info", format!("other systems: {found:?}"));
            sh.set(|s| s.other = found);
        }
        Cmd::StartMacos(disk) => guarded(&sh.busy_install, || {
            let note = |t: &str| sh.log("info", t.to_string());
            match sh.platform.start_macos_once(&disk, &note) {
                Ok(()) => {
                    save_log(sh, "start-macos");
                    sh.platform.power(false);
                }
                Err(e) => {
                    sh.log("error", format!("starting macOS once: {e}"));
                    sh.set(|s| s.boot_move = BootMove::Failed(format!("macOS could not be asked for: {e}")));
                }
            }
        }),
        Cmd::StartChoice(start) => {
            sh.platform.choose_start(start);
            sh.log("info", format!("which system should start was chosen: {start:?}"));
            sh.set(|s| s.install.start = start);
        }
        Cmd::InstallRetry => guarded(&sh.busy_install, || install(sh, None)),
        Cmd::InstallAccount(a) => {
            sh.secret(&a.password);
            sh.set(|s| {
                s.install.user = a.user.clone();
                s.install.full_name = a.full_name.clone();
            });
            *sh.account.lock().unwrap() = Some(a);
            sh.account_cv.notify_all();
        }
        Cmd::InstallStop => {
            sh.stop.store(true, Ordering::SeqCst);
            sh.core.stop();
            sh.account_cv.notify_all();
            // nothing is running (a failure is on the screen): tear down here
            if !sh.busy_install.load(Ordering::SeqCst) {
                teardown(sh, false);
                sh.set(|s| s.install.phase = Phase::Stopped);
            }
        }
        Cmd::Power { off } => {
            sh.log("info", if off { "shutting down" } else { "restarting" });
            if sh.target.lock().unwrap().is_some() {
                teardown(sh, false);
            }
            if off {
                // like menu 0 of the text installer: whatever was logged goes onto the stick before the power goes
                save_log(sh, "poweroff");
            }
            sh.platform.power(off);
        }
    }
}

/// Runs `f` unless the same kind of work is already under way.
fn guarded(flag: &AtomicBool, f: impl FnOnce()) {
    if flag.swap(true, Ordering::SeqCst) {
        return;
    }
    f();
    flag.store(false, Ordering::SeqCst);
}

// ---- network ---------------------------------------------------------------------------------------------

fn refresh_ifaces(sh: &Shared) -> Vec<Iface> {
    let ifs = sh.platform.ifaces();
    let changed = {
        let s = sh.state.lock().unwrap();
        s.net.ifaces.len() != ifs.len() || s.net.ifaces.iter().zip(&ifs).any(|(a, b)| a.name != b.name || a.carrier != b.carrier || a.index != b.index)
    };
    if changed {
        let i2 = ifs.clone();
        sh.set(|s| s.net.ifaces = i2);
    }
    ifs
}

fn offline(sh: &Shared, problem: Option<String>) {
    if let Some(p) = &problem {
        sh.log("warn", format!("network: {p}"));
    }
    sh.set(|s| {
        s.net.phase = NetPhase::Offline;
        s.net.active = None;
        s.net.lost = None;
        s.net.apple = Reach::Unknown;
        s.net.problem = problem;
    });
}

fn online(sh: &Arc<Shared>, iface: &str, ip: Ipv4, manual: bool) {
    sh.log("info", format!("network: {iface} is up at {} (router {}, DNS {}){}", ip.address, ip.gateway, ip.dns, if manual { ", set by hand" } else { "" }));
    // one connection at a time: whatever was used before lets go of its address, and whatever is still being asked for
    // one stops, or its late answer would take over
    let ifaces = sh.platform.ifaces();
    for i in ifaces.iter().filter(|i| i.name != iface) {
        sh.platform.release(&i.name);
    }
    let used = ifaces.iter().find(|i| i.name == iface);
    let index = used.map_or(0, |i| i.index);
    let via = used.map(|i| match i.kind {
        IfKind::Wired => Lost::Cable,
        IfKind::Wifi => Lost::Wifi(sh.state.lock().unwrap().net.wifi.connected.clone()),
        IfKind::Tether if i.driver == "ipheth" => Lost::Iphone,
        IfKind::Tether => Lost::Phone,
    });
    sh.net_tried.lock().unwrap().clear();
    sh.set(|s| {
        s.net.phase = NetPhase::Online;
        s.net.active = Some(iface.to_string());
        s.net.active_index = index;
        s.net.via = via;
        s.net.lost = None;
        s.net.ip = ip;
        s.net.manual = manual;
        s.net.problem = None;
    });
    check_apple(sh);
}

/// One piece of network work asked for by the user or by the watch on the links.
enum NetWork {
    Auto,
    Dhcp(String),
    Static(String, Ipv4),
    Join(WifiNet, String),
    /// a link came up, or came back; the address set by hand, if it had one
    Back(String, Option<Ipv4>),
    /// an answer that arrived after the attempt somebody waited for
    Late(String, Ipv4),
}

/// Runs a network command; if another is under way (joining a Wi-Fi network takes seconds, longer with a wrong
/// password), keeps it and runs it when that one ends. Only the newest is kept: it is what the person wants now.
/// Before this, a command that arrived at such a moment was dropped without a word: choosing another network or
/// sending settings by hand during a join did nothing.
fn net_command(sh: &Arc<Shared>, work: NetWork) {
    *sh.net_next.lock().unwrap() = Some(work);
    net_run(sh);
}

/// Network work nobody asked for: never in place of something the person asked for a moment ago.
fn net_unasked(sh: &Arc<Shared>, work: NetWork) {
    sh.net_next.lock().unwrap().get_or_insert(work);
    net_run(sh);
}

fn net_run(sh: &Arc<Shared>) {
    let mut scan = false;
    loop {
        if sh.busy_net.swap(true, Ordering::SeqCst) {
            // whoever holds the guard looks at net_next when it is done
            break;
        }
        let next = sh.net_next.lock().unwrap().take();
        match next {
            Some(NetWork::Auto) => scan = net_auto(sh),
            Some(NetWork::Dhcp(iface)) => {
                if !net_dhcp(sh, &iface) {
                    offline(sh, Some("The network did not give this PC an address. If your network needs fixed settings, enter them by hand.".into()));
                }
            }
            Some(NetWork::Static(iface, ip)) => net_static(sh, &iface, ip),
            Some(NetWork::Join(net, password)) => wifi_join(sh, net, &password),
            Some(NetWork::Back(iface, fixed)) => net_back(sh, &iface, fixed),
            Some(NetWork::Late(iface, ip)) => {
                if sh.state.lock().unwrap().net.phase == NetPhase::Offline {
                    online(sh, &iface, ip, false);
                }
            }
            None => {}
        }
        sh.busy_net.store(false, Ordering::SeqCst);
        if sh.net_next.lock().unwrap().is_none() {
            break;
        }
    }
    if scan {
        // The look for Wi-Fi after a failed automatic attempt runs with the guard released and after anything that
        // was waiting: it takes seconds, and settings by hand or "try again" must be taken meanwhile.
        wifi_prepare(sh);
    }
}

/// The silent attempt: a cable and automatic addressing. Only when that fails does the wizard have work.
/// True when it ended without a connection.
fn net_auto(sh: &Arc<Shared>) -> bool {
    sh.set(|s| {
        s.net.phase = NetPhase::Auto;
        s.net.problem = None;
    });
    let cabled = |i: &Iface| i.kind != IfKind::Wifi;
    for i in refresh_ifaces(sh).iter().filter(|i| cabled(i)) {
        sh.platform.link_up(&i.name);
    }
    // a link takes a few seconds to negotiate after the interface comes up
    let t = Instant::now();
    let mut linked: Vec<Iface>;
    loop {
        linked = refresh_ifaces(sh).into_iter().filter(|i| cabled(i) && i.carrier).collect();
        if !linked.is_empty() || t.elapsed() > Duration::from_secs(5) {
            break;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    if linked.is_empty() {
        sh.log("info", "network: no cable is plugged in");
        offline(sh, None);
        return true;
    }
    for i in &linked {
        if net_dhcp(sh, &i.name) {
            return false;
        }
    }
    offline(sh, Some("A cable is plugged in, but the network did not give this PC an address.".into()));
    true
}

fn net_dhcp(sh: &Arc<Shared>, iface: &str) -> bool {
    sh.set(|s| s.net.phase = NetPhase::Connecting(iface.to_string()));
    sh.platform.link_up(iface);
    match sh.platform.dhcp(iface, Duration::from_secs(14)) {
        Ok(ip) => {
            online(sh, iface, ip, false);
            true
        }
        Err(e) => {
            sh.log("warn", format!("network: no address on {iface}: {e}"));
            sh.net_tried.lock().unwrap().insert(iface.to_string());
            false
        }
    }
}

fn net_static(sh: &Arc<Shared>, iface: &str, ip: Ipv4) {
    sh.set(|s| s.net.phase = NetPhase::Connecting(iface.to_string()));
    sh.platform.link_up(iface);
    match sh.platform.apply_static(iface, &ip) {
        Ok(()) => online(sh, iface, ip, true),
        Err(e) => {
            sh.log("warn", format!("network settings: {e}"));
            offline(sh, Some("Those settings didn’t work. Check the numbers and try again.".into()))
        }
    }
}

fn check_apple(sh: &Arc<Shared>) {
    sh.set(|s| s.net.apple = Reach::Checking);
    let mut r = sh.platform.reach_apple();
    if r == Reach::Ok || r == Reach::Clock {
        // a PC whose clock is years off cannot verify Apple's servers; fix it without asking
        if sh.platform.sync_clock() {
            sh.log("info", "the clock was set from the network");
            r = sh.platform.reach_apple();
        }
    }
    sh.log(if r == Reach::Ok { "info" } else { "warn" }, format!("network: Apple's servers: {r:?}"));
    let ok = r == Reach::Ok;
    sh.set(|s| s.net.apple = r);
    if ok {
        // nothing is waited for twice: the licence and the hardware check are fetched as soon as they can be
        let (lic, hw) = { let s = sh.state.lock().unwrap(); (matches!(s.licence, Licence::Idle | Licence::Failed(_)), !s.hw.done) };
        if lic {
            let sh = sh.clone();
            std::thread::spawn(move || guarded(&sh.busy_licence, || licence_fetch(&sh)));
        }
        if hw {
            let sh = sh.clone();
            std::thread::spawn(move || guarded(&sh.busy_hw, || hw_check(&sh)));
        }
    }
}

fn wifi_prepare(sh: &Arc<Shared>) {
    let gaps = sh.platform.wifi_gaps();
    let iface = sh.platform.ifaces().into_iter().find(|i| i.kind == IfKind::Wifi).map(|i| i.name);
    let have = iface.is_some();
    let pack = sh.platform.wifi_pack();
    if pack == WifiPack::Missing {
        sh.log("warn", "wifi: the firmware pack was not found on the installer's USB drive; most Wi-Fi adapters cannot start without it");
    }
    sh.set(|s| {
        s.net.wifi.gaps = gaps;
        s.net.wifi.iface = iface;
        s.net.wifi.pack = pack;
    });
    if have {
        wifi_scan(sh);
    }
}

fn wifi_scan(sh: &Arc<Shared>) {
    let iface = { sh.state.lock().unwrap().net.wifi.iface.clone() };
    let iface = match iface {
        Some(i) => i,
        None => match sh.platform.ifaces().into_iter().find(|i| i.kind == IfKind::Wifi) {
            Some(i) => {
                let n = i.name.clone();
                sh.set(|s| s.net.wifi.iface = Some(n));
                i.name
            }
            None => return,
        },
    };
    if sh.set(|s| std::mem::replace(&mut s.net.wifi.scanning, true)) {
        return;
    }
    let r = sh.platform.wifi_scan(&iface);
    if let Err(e) = &r {
        sh.log("warn", format!("wifi: looking for networks failed: {e}"));
    }
    sh.set(|s| {
        s.net.wifi.scanning = false;
        s.net.wifi.scanned = true;
        match r {
            Ok(mut nets) => {
                // strongest first, one entry per name
                nets.sort_by(|a, b| b.signal.cmp(&a.signal));
                let mut seen = std::collections::HashSet::new();
                nets.retain(|n| !n.ssid.is_empty() && seen.insert(n.ssid.clone()));
                s.net.wifi.nets = nets;
            }
            Err(_) => s.net.wifi.error = Some("Couldn’t look for Wi-Fi networks. Try again, or use a cable.".into()),
        }
    });
}

fn wifi_join(sh: &Arc<Shared>, net: WifiNet, password: &str) {
    let Some(iface) = sh.state.lock().unwrap().net.wifi.iface.clone() else { return };
    sh.set(|s| {
        s.net.wifi.joining = Some(net.ssid.clone());
        s.net.wifi.error = None;
    });
    sh.log("info", format!("wifi: joining \"{}\"", net.ssid));
    let r = sh.platform.wifi_join(&iface, &net, password);
    match r {
        Ok(()) => {
            sh.set(|s| s.net.wifi.connected = Some(net.ssid.clone()));
            let ok = net_dhcp(sh, &iface);
            sh.set(|s| {
                s.net.wifi.joining = None;
                if !ok {
                    s.net.wifi.error = Some(format!("Joined \"{}\", but the network did not give this PC an address.", net.ssid));
                    s.net.phase = NetPhase::Offline;
                }
            });
        }
        Err(e) => {
            let text = match e {
                JoinError::WrongPassword => "That password did not work. Check it and try again.".to_string(),
                JoinError::NotFound => format!("\"{}\" is no longer in range.", net.ssid),
                JoinError::Timeout => format!("\"{}\" did not answer in time. Try again, or move closer to the router.", net.ssid),
                JoinError::Other(t) => {
                    sh.log("warn", format!("wifi: joining failed: {t}"));
                    format!("Couldn’t join \"{}\". Check the password and try again, or use a cable.", net.ssid)
                }
            };
            sh.log("warn", format!("wifi: {text}"));
            sh.set(|s| {
                s.net.wifi.joining = None;
                s.net.wifi.error = Some(text);
            });
        }
    }
}

fn fetch_b43(sh: &Arc<Shared>, legacy: bool) {
    if sh.set(|s| s.net.wifi.fetching.replace("Starting".into()).is_some()) {
        return;
    }
    let note = |t: &str| {
        sh.log("info", format!("b43 firmware: {t}"));
        sh.set(|s| s.net.wifi.fetching = Some(t.to_string()));
    };
    let r = sh.platform.fetch_b43_firmware(legacy, &note);
    sh.set(|s| {
        s.net.wifi.fetching = None;
        if r.is_err() {
            s.net.wifi.error = Some("The Wi-Fi files couldn’t be downloaded. Check the cable or phone connection and try again.".into());
        }
    });
    if let Err(e) = &r {
        sh.log("warn", format!("b43 firmware: {e}"));
    }
    if r.is_ok() {
        sh.log("info", "b43 firmware: installed, the driver was reloaded");
        wifi_prepare(sh);
    }
}

/// What the kernel says about heat, hardware faults, the power button and going down goes into the installer's own
/// log as it happens (the whole kernel log is there for the asking: `logs --source kernel`).
fn kernel_watch(sh: &Arc<Shared>) {
    const WORDS: [&str; 16] = ["thermal", "temperature", "critical", "throttl", "machine check", "mce:", "hardware error", "power button", "shutting down", "going down", "poweroff", "out of memory", "i/o error", "blk_update_request", "ata bus error", "ext4-fs error"];
    let mut next = 0;
    loop {
        for note in sh.platform.notes() {
            sh.log("info", note);
        }
        // the power adapter comes and goes while the installer runs
        let battery = sh.platform.machine().2;
        if battery != sh.state.lock().unwrap().hw.on_battery {
            sh.log(if battery == Some(true) { "warn" } else { "info" }, if battery == Some(true) { "this PC runs on its battery now" } else { "this PC has power from the wall again" });
            sh.set(|s| s.hw.on_battery = battery);
        }
        let (lines, n) = sh.platform.kernel_log(next);
        // what was said before the installer started is history: only what is new is passed on
        let first = next == 0;
        next = n;
        if !first {
            for l in lines {
                let low = l.to_lowercase();
                if WORDS.iter().any(|w| low.contains(w)) {
                    let t = sh.now();
                    let text = sh.scrub(format!("kernel: {}", l.trim()));
                    sh.set(|s| s.log.push(t, Source::Kernel, "warn", text));
                }
            }
        }
        std::thread::sleep(Duration::from_secs(2));
    }
}

/// Follows cables being plugged in and pulled out and a Wi-Fi network going and coming back, so the user never has to
/// press "try again" for that. A router that restarts brings the link back long before it hands out addresses: after the
/// one attempt somebody waits for, the question stays open, and an answer that comes later is taken then.
fn net_watch(sh: &Arc<Shared>) {
    // settings by hand are used again when their link comes back
    let mut by_hand: Option<(String, Ipv4)> = None;
    loop {
        std::thread::sleep(Duration::from_secs(2));
        // An adapter or a phone that was plugged in just now is switched off, and one that is off shows no link. (Before
        // this, a phone that was unplugged and plugged in again was never seen again.) An iPhone's is told to ask the
        // phone for one only while it is on.
        for i in refresh_ifaces(sh).iter().filter(|i| i.kind != IfKind::Wifi && !i.up) {
            sh.log("info", format!("network: {} appeared ({})", i.name, i.driver));
            sh.platform.link_up(&i.name);
        }
        let ifs = refresh_ifaces(sh);
        let (phase, active, index, ip, manual, wifi_known, had_phone) = { let s = sh.state.lock().unwrap(); (s.net.phase.clone(), s.net.active.clone(), s.net.active_index, s.net.ip.clone(), s.net.manual, s.net.wifi.iface.is_some(), s.net.phone) };
        let phone = sh.platform.phone();
        if phone != had_phone {
            sh.set(|s| s.net.phone = phone);
        }
        // a Wi-Fi adapter that appears later (a USB one plugged in, a driver that took its time) is scanned at once
        if phase == NetPhase::Offline && !wifi_known && ifs.iter().any(|i| i.kind == IfKind::Wifi) {
            sh.log("info", "network: a Wi-Fi adapter appeared");
            let sh = sh.clone();
            std::thread::spawn(move || wifi_prepare(&sh));
        }
        // a link that went away gets a new attempt when it is back
        let linked = |n: &str| ifs.iter().any(|i| i.name == n && i.carrier);
        sh.net_tried.lock().unwrap().retain(|n| linked(n));
        match phase {
            NetPhase::Offline if !sh.busy_net.load(Ordering::SeqCst) => {
                let up: Vec<String> = ifs.iter().filter(|i| i.carrier).map(|i| i.name.clone()).collect();
                let new = { let tried = sh.net_tried.lock().unwrap(); up.iter().find(|n| !tried.contains(*n)).cloned() };
                let work = match new {
                    Some(name) => {
                        let fixed = by_hand.clone().filter(|(n, _)| *n == name).map(|(_, ip)| ip);
                        Some(NetWork::Back(name, fixed))
                    }
                    None => up.into_iter().find_map(|n| sh.platform.lease(&n).map(|ip| NetWork::Late(n, ip))),
                };
                if let Some(work) = work {
                    let sh = sh.clone();
                    std::thread::spawn(move || net_unasked(&sh, work));
                }
            }
            NetPhase::Online => {
                if let Some(a) = &active {
                    by_hand = manual.then(|| (a.clone(), ip));
                }
                // unplugged and plugged in again between two looks, it has the same name and is another interface
                let same = active.as_ref().and_then(|a| ifs.iter().find(|i| &i.name == a)).filter(|i| i.index == index);
                if same.is_none_or(|i| !i.carrier) && active.is_some() && !sh.busy_net.load(Ordering::SeqCst) {
                    if let Some(a) = active.as_ref().filter(|_| same.is_none()) {
                        // what still asks for an address there would take the connection over if the name came back
                        sh.platform.release(a);
                    }
                    offline(sh, Some("The network connection was lost.".into()));
                    sh.set(|s| s.net.lost = s.net.via.clone());
                }
            }
            _ => {}
        }
    }
}

/// A cable was plugged in, or a connection that was lost has its link again.
fn net_back(sh: &Arc<Shared>, iface: &str, fixed: Option<Ipv4>) {
    sh.log("info", format!("network: {iface} has a link"));
    // one attempt for each time the link comes up, however it ends
    sh.net_tried.lock().unwrap().insert(iface.to_string());
    if let Some(ip) = fixed {
        return net_static(sh, iface, ip);
    }
    if !net_dhcp(sh, iface) {
        offline(sh, Some("This PC has a link to the network, but no address yet. It keeps asking. If you just restarted your router, wait a moment.".into()));
    }
}

// ---- this PC, the licence ------------------------------------------------------------------------------------

/// Intel family 6 models of the 12th to 14th generation Core processors: Alder Lake (0x97, 0x9a) and Raptor Lake
/// (0xb7, 0xba, 0xbf).
const STOPS_STARTING: [u32; 5] = [0x97, 0x9a, 0xb7, 0xba, 0xbf];
/// Low-power Pentium, Celeron and Atom: Bonnell and Saltwell (0x1c, 0x26, 0x27, 0x35, 0x36), Silvermont (0x37, 0x4a,
/// 0x4d), Airmont (0x4c, 0x5a), Goldmont (0x5c, 0x5f, 0x7a), Tremont (0x86, 0x96, 0x9c, Lakefield's 0x8a) and Gracemont
/// alone (0xbe, the N100). A Pentium N3710 (0x4c) stopped right after the loader handed over; the others are its kin.
const LOW_POWER: [u32; 18] = [0x1c, 0x26, 0x27, 0x35, 0x36, 0x37, 0x4a, 0x4d, 0x4c, 0x5a, 0x5c, 0x5f, 0x7a, 0x86, 0x96, 0x9c, 0x8a, 0xbe];

/// Whether macOS most likely doesn't start on this Intel processor, by family and model.
fn most_likely_stops((family, model): (u32, u32)) -> bool {
    family == 6 && (STOPS_STARTING.contains(&model) || LOW_POWER.contains(&model))
}

fn hw_check(sh: &Arc<Shared>) {
    sh.set(|s| {
        s.hw.running = true;
        s.hw.error = None;
    });
    let cmd = sh.platform.core();
    let mut items = vec![];
    let mut limits = vec![];
    let r = core::run(&cmd, &["check".into()], None, &Running::default(), &|l| sh.raw_event(l), &mut |e| match e {
        CoreEvent::Check { item, name, status, detail } => items.push(CheckItem {
            item,
            name,
            status: match status.as_str() {
                "supported" => Support::Supported,
                "partial" => Support::Partial,
                "unsupported" => Support::Unsupported,
                _ => Support::Unknown,
            },
            detail,
        }),
        CoreEvent::Limitation { text } => limits.push(text),
        CoreEvent::Error { text, .. } => sh.core_log("error", text),
        CoreEvent::Text(t) => sh.core_log("info", t),
        _ => {}
    });
    // the core marks every Intel model the macOS kernel has no entry for. The loader presents those as an older one, and
    // only the 12th to 14th generation and the low-power ones are known to stop all the same; the others are simply untried
    let id = sh.platform.cpu_id();
    for i in &mut items {
        if i.item == "cpu" && i.status == Support::Unsupported && i.detail.contains("kernel does not know") && !id.is_some_and(most_likely_stops) {
            i.status = Support::Unknown;
        }
    }
    let error = match r {
        Ok(0) => None,
        Ok(c) => Some(format!("the hardware check stopped (exit {c})")),
        Err(e) => Some(e),
    };
    sh.log("info", format!("hardware check: {} items, {} known limitations", items.len(), limits.len()));
    sh.set(|s| {
        s.hw.running = false;
        s.hw.resize_bar = sh.platform.resize_bar_on();
        s.hw.laptop = sh.platform.laptop();
        s.hw.done = error.is_none();
        s.hw.items = items;
        s.hw.limitations = limits;
        s.hw.error = error;
    });
}

fn licence_fetch(sh: &Arc<Shared>) {
    sh.set(|s| s.licence = Licence::Loading);
    let cmd = sh.platform.core();
    let cache = sh.platform.temp_dir().join("licence-preview");
    let _ = std::fs::remove_dir_all(&cache);
    let mut got = None;
    let mut error = None;
    let mut args = vec!["fetch".to_string(), "--cache".into(), cache.display().to_string()];
    args.extend(media_args(sh));
    let r = core::run(&cmd, &args, None, &Running::default(), &|l| sh.raw_event(l), &mut |e| match e {
        CoreEvent::License { sha256, text } => got = Some((sha256, text)),
        CoreEvent::Error { code, text, hint } if code != "license" => error = Some(if hint.is_empty() { text } else { format!("{text} ({hint})") }),
        CoreEvent::Log { text, .. } | CoreEvent::Text(text) => sh.core_log("info", text),
        _ => {}
    });
    let _ = std::fs::remove_dir_all(&cache);
    let lic = match (r, got) {
        // exit 3 is the core saying "here is the licence, nothing was downloaded"
        (Ok(3), Some((sha, text))) => {
            let digest: String = Sha256::digest(text.as_bytes()).iter().map(|b| format!("{b:02x}")).collect();
            if digest != sha.to_lowercase() || text.trim().is_empty() {
                Licence::Failed("The licence that arrived does not match its checksum.".into())
            } else {
                sh.log("info", format!("licence: {} characters, sha256 {sha}", text.chars().count()));
                Licence::Ready { text: text.into(), sha256: digest }
            }
        }
        (Ok(c), _) => Licence::Failed(error.unwrap_or_else(|| format!("Apple's licence could not be fetched (exit {c})."))),
        (Err(e), _) => Licence::Failed(e),
    };
    if let Licence::Failed(e) = &lic {
        sh.log("error", format!("licence: {e}"));
    }
    sh.set(|s| s.licence = lic);
}

/// `fetch --media` when the installer's USB drive has a copy of macOS.
fn media_args(sh: &Shared) -> Vec<String> {
    let media = sh.state.lock().unwrap().media.clone();
    media.map(|m| vec!["--media".to_string(), m.display().to_string()]).unwrap_or_default()
}

// ---- the installation ------------------------------------------------------------------------------------

struct Run<'a> {
    sh: &'a Arc<Shared>,
    est: Mutex<Estimator>,
    last_error: Mutex<Option<(String, String, String)>>,
    /// when each stage began: a stage that is over before the ticker's first tick still gets its time
    started: Mutex<Vec<Option<f64>>>,
    /// the latest (done, total, unit) of each part of each stage
    parts: Mutex<std::collections::HashMap<usize, std::collections::HashMap<String, (u64, u64, String)>>>,
}

impl Run<'_> {
    fn index(id: &str) -> usize {
        eta::STAGES.iter().position(|s| s.id == id).expect("stage id")
    }
    fn begin(&self, id: &str) {
        let i = Self::index(id);
        let title = self.sh.state.lock().unwrap().install.stages[i].title;
        self.sh.log("info", format!("stage: {title}"));
        self.sh.set(|s| {
            let st = &mut s.install.stages[i];
            if st.state != StageState::Active {
                st.state = StageState::Active;
                st.done = 0;
                st.total = 0;
                st.rate = None;
                self.started.lock().unwrap()[i] = Some(self.sh.work_time());
            }
        });
    }
    fn end(&self, id: &str) {
        let i = Self::index(id);
        let secs = self.sh.set(|s| {
            let st = &mut s.install.stages[i];
            if st.state != StageState::Active {
                return None;
            }
            st.state = StageState::Done;
            if st.total > 0 {
                st.done = st.total;
            }
            if st.secs == 0.0 {
                st.secs = self.started.lock().unwrap()[i].map(|t| self.sh.work_time() - t).unwrap_or(0.0).max(0.0);
            }
            Some(st.secs)
        });
        if let Some(secs) = secs {
            self.est.lock().unwrap().finished(i, secs);
            self.sh.log("info", format!("stage done: {} in {}", eta::STAGES[i].title, exact_duration(secs)));
        }
    }
    /// Progress of one part of a stage. A newer core reports several parts of a step side by side ("extract/system",
    /// "extract/rosetta"; "aot" in programs and "aot/code" in bytes of code): the stage shows their sum, in bytes
    /// when any part counts bytes (bytes follow the work; a count of programs does not, the big ones come first).
    fn part_progress(&self, id: &str, part: &str, done: u64, total: u64, unit: &str) {
        // translated ahead of the step itself and counted again by it: not added twice
        if part == "aot/early" || part == "aot-early" {
            return;
        }
        let (done, total, unit) = {
            let mut parts = self.parts.lock().unwrap();
            let stage = parts.entry(Self::index(id)).or_default();
            stage.insert(part.to_string(), (done, total, unit.to_string()));
            let unit = if stage.values().any(|p| p.2 == "bytes") { "bytes".to_string() } else { unit.to_string() };
            let (d, t) = stage.values().filter(|p| p.2 == unit).fold((0u64, 0u64), |a, p| (a.0 + p.0.min(p.1), a.1 + p.1));
            (d, t, unit)
        };
        self.progress(id, done, total, &unit);
    }
    fn progress(&self, id: &str, done: u64, total: u64, unit: &str) {
        let i = Self::index(id);
        self.est.lock().unwrap().sample(i, self.sh.work_time(), done);
        self.sh.set(|s| {
            let st = &mut s.install.stages[i];
            st.done = done;
            st.total = total;
            if st.unit != unit {
                st.unit = unit.to_string();
            }
        });
    }
    /// Runs one command of the core, turning its steps into stages. `first` is the stage it starts in.
    fn core(&self, args: Vec<String>, stdin: Option<&str>, first: &'static str) -> Result<(), ()> {
        let cmd = self.sh.platform.core();
        self.sh.log("info", format!("core: {} {}", cmd.program.file_name().unwrap_or_default().to_string_lossy(), args.join(" ")));
        // The stages that are running. An older core says only when a step begins, so a step ends the one before
        // it. A newer core says when each ends (`step_end`) and runs steps side by side: there a stage ends only
        // when the core says so, and several can be active at once. Such a core is known by the time in its first
        // step already: it starts the kernel beside the extraction, before any step has ended.
        let mut open: Vec<&'static str> = vec![first];
        let mut current: &'static str = first;
        let mut explicit = false;
        let fetching = args[0] == "fetch";
        let downloading = fresh_stages(self.sh.state.lock().unwrap().media.is_some())[Self::index("download")].title;
        self.begin(current);
        let r = core::run(&cmd, &args, stdin, &self.sh.core, &|l| self.sh.raw_event(l), &mut |e| match e {
            CoreEvent::Step { id, title, timed } => {
                explicit |= timed;
                if id == "kept" || id == "download" {
                    let title = if id == "kept" { CHECKING } else { downloading };
                    let i = Self::index("download");
                    // what was looked at is not what is downloaded: until the download's own count comes there is none
                    // (a full bar and "Finishing this step" stood there with half of the download to go)
                    let checked = self.sh.set(|s| {
                        let st = &mut s.install.stages[i];
                        let checked = std::mem::replace(&mut st.title, title) == CHECKING && title != CHECKING;
                        if checked {
                            (st.done, st.total) = (0, 0);
                        }
                        checked
                    });
                    if checked {
                        self.est.lock().unwrap().recount(i);
                    }
                }
                self.sh.core_log("info", format!("== {title}"));
                // the kernel made beside another step is not a stage of its own: the startup files come last
                let beside = explicit && id == "kernel" && !open.is_empty();
                if let Some(stage) = eta::stage_of_step(&id).filter(|_| !beside) {
                    if !open.contains(&stage) {
                        if !explicit {
                            for st in open.drain(..) {
                                self.end(st);
                            }
                        }
                        open.push(stage);
                        self.begin(stage);
                    }
                    current = stage;
                }
            }
            CoreEvent::StepEnd { id, skipped, .. } => {
                explicit = true;
                if let Some(stage) = eta::stage_of_step(&id).filter(|_| eta::closes_stage(&id)) {
                    if skipped {
                        self.sh.core_log("info", format!("{id}: kept from an earlier run"));
                    }
                    if !open.contains(&stage) {
                        // a step that was skipped may never have been announced
                        self.begin(stage);
                    }
                    open.retain(|s| *s != stage);
                    self.end(stage);
                    if current == stage {
                        current = open.last().copied().unwrap_or(stage);
                    }
                }
            }
            CoreEvent::Progress { step, done, total, unit } => {
                let stage = step.as_deref().and_then(eta::stage_of_step).unwrap_or(current);
                if step.as_deref() == Some("kernel") && !open.contains(&stage) {
                    return;
                }
                if fetching && current == "download" && matches!(step.as_deref(), None | Some("download")) {
                    self.sh.kept.lock().unwrap().now = (done, total);
                }
                match step.as_deref() {
                    // looked at, not downloaded: a count of its own, which the download's then takes the place of
                    Some("kept") => self.progress(stage, done, total, &unit),
                    Some(part) => self.part_progress(stage, part, done, total, &unit),
                    None => self.progress(stage, done, total, &unit),
                }
            }
            CoreEvent::Log { level, text } => self.sh.core_log(if level == "warn" { "warn" } else { "info" }, text),
            CoreEvent::Text(t) => self.sh.core_log("info", t),
            CoreEvent::Error { code, text, hint } => {
                self.sh.core_log("error", format!("{text} ({hint})"));
                *self.last_error.lock().unwrap() = Some((code, text, hint));
            }
            CoreEvent::Translator { backend, glue } => {
                self.sh.core_log("info", format!("translator: {backend} backend, glue by {glue}"));
                self.sh.set(|s| {
                    s.translator.confirmed = backend == s.translator.backend;
                    if !s.translator.confirmed {
                        s.translator.problem = Some(format!("the core translates with the {backend} backend, not {}", s.translator.backend));
                    }
                });
                if backend != "cranelift" {
                    // hours instead of minutes: stop rather than crawl
                    self.sh.core.stop();
                    *self.last_error.lock().unwrap() = Some(("translator".into(), format!("the build was about to translate with the slow \"{backend}\" backend"), "this installer image is faulty: report it".into()));
                }
            }
            _ => {}
        });
        match r {
            Ok(0) => {
                for st in open {
                    self.end(st);
                }
                Ok(())
            }
            Ok(code) => {
                let mut le = self.last_error.lock().unwrap();
                if le.is_none() {
                    *le = Some(("core".into(), format!("anathema-core {} stopped with exit code {code}", args[0]), String::new()));
                }
                Err(())
            }
            Err(e) => {
                *self.last_error.lock().unwrap() = Some(("core".into(), e, String::new()));
                Err(())
            }
        }
    }
}

/// The connection is there, but Apple does not answer: asked again this often, for this long.
const ASK_AGAIN: Duration = Duration::from_secs(30);
const GIVE_UP: Duration = Duration::from_secs(600);
/// `Stage::note` while a stage waits for the internet connection.
pub const NO_NET: &str = "waiting for the internet connection";
/// `Install::step_time` while a download has not moved for half a minute.
pub const STANDS_STILL: &str = "Waiting for the download. The time will show when it moves again.";

impl Run<'_> {
    /// `core`, and when it ends because the network went away, again as soon as that is back. The core keeps what it
    /// finished. Without any connection this waits for as long as it takes: whoever left the PC alone wants it done.
    fn core_patiently(&self, args: Vec<String>, stdin: Option<&str>, first: &'static str) -> Result<(), ()> {
        let mut unanswered: Option<Instant> = None;
        let mut furthest = 0;
        loop {
            if self.core(args.clone(), stdin, first).is_ok() {
                return Ok(());
            }
            let code = self.last_error.lock().unwrap().as_ref().map(|e| e.0.clone());
            if code.as_deref() != Some("fetch") || self.sh.stop.load(Ordering::SeqCst) {
                return Err(());
            }
            // it got further than ever before: the time for giving up starts afresh
            let (at, done) = self.sh.state.lock().unwrap().install.stages.iter().enumerate().find(|(_, s)| s.state == StageState::Active).map_or((0, 0), |(i, s)| (i, s.done));
            if done > furthest {
                (furthest, unanswered) = (done, None);
            }
            self.sh.log("warn", "the network does not answer; what is done is kept, and it goes on by itself");
            self.sh.set(|s| s.install.stages[at].note = NO_NET.into());
            let again = self.network_back(&mut unanswered);
            self.sh.set(|s| s.install.stages[at].note.clear());
            if !again {
                return Err(());
            }
            *self.last_error.lock().unwrap() = None;
            self.sh.log("info", "trying the network again");
        }
    }

    /// Waits for the moment to try again. False: stopped, or there was a connection all the time and no answer.
    fn network_back(&self, unanswered: &mut Option<Instant>) -> bool {
        let real = |d: Duration| d.div_f64(self.sh.platform.time_scale().max(1.0));
        let asked = Instant::now();
        let mut away = false;
        loop {
            if self.sh.stop.load(Ordering::SeqCst) {
                return false;
            }
            if self.sh.state.lock().unwrap().net.phase != NetPhase::Online {
                away = true;
                *unanswered = None;
            } else if away {
                return true;
            } else if unanswered.get_or_insert(asked).elapsed() >= real(GIVE_UP) {
                return false;
            } else if asked.elapsed() >= real(ASK_AGAIN) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

/// The download stage's title while the engine looks at what an interrupted installation left.
pub const CHECKING: &str = "Checking what is already here…";

fn fresh_stages(from_drive: bool) -> Vec<Stage> {
    let title = |s: &eta::Spec| if from_drive && s.id == "download" { "Copying macOS from the USB drive…" } else { s.title };
    eta::STAGES.iter().map(|s| Stage { id: s.id, title: title(s), state: StageState::Pending, done: 0, total: 0, unit: String::new(), rate: None, secs: 0.0, left: 0.0, note: String::new() }).collect()
}

/// `disk` is Some for a new installation and None to carry on after a failure.
fn install(sh: &Arc<Shared>, disk: Option<Disk>) {
    sh.stop.store(false, Ordering::SeqCst);
    sh.core.begin();
    let resume = disk.is_none() && sh.target.lock().unwrap().is_some();
    let Some(disk) = disk.or_else(|| sh.state.lock().unwrap().install.disk.clone()) else { return };
    let (_, cpus, _) = sh.platform.machine();
    sh.set(|s| {
        let from_drive = s.media.is_some();
        let i = &mut s.install;
        if resume {
            for st in i.stages.iter_mut().filter(|st| st.state == StageState::Failed) {
                st.state = StageState::Pending;
            }
        } else {
            i.stages = fresh_stages(from_drive);
            i.elapsed = 0.0;
            i.fraction = 0.0;
        }
        i.phase = Phase::Running;
        i.failure = None;
        i.disk = Some(disk.clone());
        i.waiting_for_account = false;
    });
    let run = Run { sh, est: Mutex::new(Estimator::new(cpus)), last_error: Mutex::new(None), started: Mutex::new(vec![None; eta::STAGES.len()]), parts: Mutex::new(Default::default()) };
    let done = AtomicBool::new(false);
    let result = std::thread::scope(|scope| {
        scope.spawn(|| ticker(&run, &done));
        scope.spawn(|| keep_log(sh, &done));
        let r = install_steps(&run, &disk, resume);
        done.store(true, Ordering::SeqCst);
        r
    });
    match result {
        Ok(()) => {
            let (secs, ram, scratch) = sh.set(|s| {
                s.install.phase = Phase::Done;
                s.install.fraction = 1.0;
                s.install.eta = Some(0.0);
                (s.install.elapsed, s.install.peak_ram_mib, s.install.peak_scratch_mib)
            });
            sh.log("info", format!("installation finished in {}; peak RAM in use {ram} MiB, peak build area {:.1} GiB", exact_duration(secs), scratch as f64 / 1024.0));
            save_log(sh, "done");
        }
        Err(stage) if sh.stop.load(Ordering::SeqCst) => {
            sh.log("warn", format!("installation stopped by the user during \"{stage}\""));
            teardown(sh, false);
            sh.set(|s| s.install.phase = Phase::Stopped);
            save_log(sh, "stopped");
        }
        Err(stage) => {
            let (code, text, hint) = run.last_error.lock().unwrap().take().unwrap_or_else(|| ("unknown".into(), "the installation stopped".into(), String::new()));
            sh.log("error", format!("installation failed in \"{stage}\": {text}"));
            sh.set(|s| {
                let erased = s.written.contains(&disk.key());
                for st in s.install.stages.iter_mut().filter(|st| st.state == StageState::Active) {
                    st.state = StageState::Failed;
                }
                s.install.phase = Phase::Failed;
                s.install.waiting_for_account = false;
                s.install.failure = Some(Failure { stage, code, text, hint, disk_erased: erased });
            });
            save_log(sh, "stopped");
        }
    }
}

/// Does something that may write to `disk`, and keeps the list of drives that may have been written to (`State::written`)
/// right: the drive is in it from before the first write, also should this never come back.
fn writing<T>(sh: &Arc<Shared>, disk: &Disk, f: impl FnOnce() -> Result<T, DriveError>) -> Result<T, DriveError> {
    let earlier = sh.set(|s| {
        let earlier = s.written.contains(&disk.key());
        if !earlier {
            s.written.push(disk.key());
        }
        earlier
    });
    let r = f();
    if !earlier && r.as_ref().is_err_and(|e| !e.written) {
        sh.set(|s| s.written.retain(|k| *k != disk.key()));
    }
    r
}

fn install_steps(run: &Run, disk: &Disk, resume: bool) -> Result<(), String> {
    let sh = run.sh;
    let stopped = || sh.stop.load(Ordering::SeqCst);
    let fail = |stage: &str, text: String, hint: &str| -> String {
        *run.last_error.lock().unwrap() = Some((stage.to_string(), text, hint.to_string()));
        stage.to_string()
    };
    let note = |t: &str| sh.log("info", t.to_string());

    // 1. the disk. It is looked at again here, at the last moment: it must still be the one that was chosen.
    let target = if resume {
        sh.target.lock().unwrap().clone().unwrap()
    } else {
        run.begin("prepare");
        let now = sh.platform.disks();
        let place = sh.state.lock().unwrap().install.place.clone();
        // going on with an interrupted installation: what the screen offered for this drive, and it must still be so
        let again = crate::kept::on(&sh.state.lock().unwrap().kept, disk).filter(|k| k.place == place).cloned();
        let same = now.iter().find(|d| d.id == disk.id).is_some_and(|d| {
            if again.is_some() {
                return d.same_as(disk) && d.refusal.is_none();
            }
            d.same_as(disk)
                && match &place {
                    Place::Whole => d.refusal.is_none(),
                    Place::Beside(r) => d.beside_refusal().is_none() && d.regions().contains(r),
                }
        });
        if !same {
            // "Try again" after an attempt that got as far as writing ends here too: the drive is not what it was then
            let erased = if sh.state.lock().unwrap().written.contains(&disk.key()) { "An earlier attempt may already have erased it." } else { "Nothing was erased." };
            return Err(fail("prepare-check", format!("The {} ({}) is not the one that was chosen any more: it was removed, replaced or changed. {erased}", disk.friendly(), disk.model), "Choose the drive again."));
        }
        let macos = *sh.macos_size.lock().unwrap();
        let layout = match (&again, &place) {
            (Some(k), _) => Some(k.layout()),
            (None, Place::Whole) => layout_with(disk.size, macos),
            (None, Place::Beside(r)) => layout_beside(r.size, macos),
        }
        .ok_or_else(|| fail("prepare-check", "The drive is too small for the size that was chosen.".into(), ""))?;
        sh.log("info", format!("layout: macOS {}, build area {}", human_size(layout.macos), human_size(layout.scratch)));
        let prepare = || match &again {
            Some(k) => sh.platform.prepare_again(disk, k, &note),
            None => sh.platform.prepare_target(disk, layout, &place, &note),
        };
        let t = writing(sh, disk, prepare).map_err(|e| {
            let written = sh.state.lock().unwrap().written.contains(&disk.key());
            fail("prepare", format!("The drive could not be prepared: {}.", e.text), if written { "The drive may already have been erased." } else { "" })
        })?;
        *sh.kept.lock().unwrap() = KeptNow { before: again.as_ref().map_or(0, |k| k.bytes), count: again.as_ref().map_or(0, |k| k.count), ..Default::default() };
        sh.set(|s| s.install.kept = t.kept.is_some() && s.media.is_none());
        *sh.target.lock().unwrap() = Some(t.clone());
        run.end("prepare");
        t
    };
    if stopped() {
        return Err("prepare".into());
    }
    let cache = target.work.join("cache").display().to_string();
    let out = target.work.join("out");

    // 2. the download starts now, while the account is still being typed
    let sha = sh.licence_sha.lock().unwrap().clone();
    let mut fetch = vec!["fetch".to_string(), "--cache".into(), cache.clone(), "--accept-license".into(), "--license-sha256".into(), sha];
    fetch.extend(media_args(sh));
    // (a copy of macOS on the USB drive is there after a restart as well)
    if let Some(k) = target.kept.as_ref().filter(|_| sh.state.lock().unwrap().media.is_none()) {
        fetch.extend(["--kept".to_string(), k.display().to_string(), "--kept-bytes".into(), sh.kept.lock().unwrap().before.to_string()]);
    }
    run.core_patiently(fetch, None, "download").map_err(|()| "download".to_string())?;
    if stopped() {
        return Err("download".into());
    }

    // 3. the account
    let account = {
        let mut a = sh.account.lock().unwrap();
        if a.is_none() {
            sh.set(|s| s.install.waiting_for_account = true);
            sh.log("info", "macOS is here; waiting for the account details");
        }
        while a.is_none() && !stopped() {
            a = sh.account_cv.wait_timeout(a, Duration::from_millis(500)).unwrap().0;
        }
        sh.set(|s| s.install.waiting_for_account = false);
        match a.clone() {
            Some(a) => a,
            None => return Err("account".into()),
        }
    };

    // 4. the build
    let (_, cpus, _) = sh.platform.machine();
    // as many jobs as the PC has threads, unless whoever started it set fewer (anathema.jobs=N: a cooler, slower run)
    let jobs = match sh.platform.jobs_limit() {
        Some(limit) if limit < cpus.max(2) => {
            sh.log("warn", format!("the build runs {limit} jobs instead of {} (anathema.jobs)", cpus.max(2)));
            limit
        }
        _ => cpus.max(2),
    };
    let cmd = sh.platform.core();
    let mut build = vec!["build".to_string(), "--cache".into(), cache, "--out".into(), out.display().to_string()];
    if let Some(a) = &cmd.assets {
        build.extend(["--assets".to_string(), a.display().to_string()]);
    }
    // the fast backend, asked for by name: the core's default is the same, but a default can change under us
    let tr = sh.state.lock().unwrap().translator.clone();
    if let Some(p) = &tr.problem {
        return Err(fail("translate", format!("This installer cannot translate macOS: {p}."), "The installer image is faulty: report it."));
    }
    build.extend(["--aot-backend".to_string(), tr.backend.clone()]);
    // The volume goes straight onto its partition: no image in the build area (27 GB less of it), no copy
    // afterwards. The core sizes the container from the partition and reads samples back itself.
    match sh.platform.volume_target(&target).map_err(|e| fail("build", e, "The drive was removed or replaced during the installation. Connect it again and start over."))? {
        Some(dev) => build.extend(["--target".to_string(), dev.display().to_string()]),
        None => build.extend(["--size".to_string(), target.layout.macos.to_string()]),
    }
    build.extend(["--installed".to_string(), "--aot".into(), "all".into(), "--jobs".into(), jobs.to_string(), "--user".into(), account.user.clone(), "--password-stdin".into()]);
    if !cmd.build_flags.is_empty() {
        sh.log("warn", format!("test image: the core is run with {}", cmd.build_flags.join(" ")));
        build.extend(cmd.build_flags.iter().cloned());
    }
    if !account.full_name.is_empty() {
        build.extend(["--full-name".to_string(), account.full_name.clone()]);
    }
    if !account.keyboard.is_empty() {
        build.extend(["--keyboard".to_string(), account.keyboard.clone()]);
    }
    for (flag, value) in [("--timezone", &account.region.zone), ("--region", &account.region.country), ("--language", &account.region.language)] {
        if !value.is_empty() {
            build.extend([flag.to_string(), value.clone()]);
        }
    }
    run.core_patiently(build, Some(&account.password), "unpack").map_err(|()| {
        sh.state.lock().unwrap().install.stages.iter().find(|s| s.state == StageState::Active).map(|s| s.id.to_string()).unwrap_or_else(|| "build".into())
    })?;
    if stopped() {
        return Err("build".into());
    }

    // 5. onto the disk
    run.begin("write");
    sh.platform.write_system(&target, &out, &|done, total| run.progress("write", done, total, "bytes"), &note).map_err(|e| fail("write", format!("Writing macOS to the drive failed: {e}."), "The drive may be faulty."))?;
    teardown_ok(sh, &target).map_err(|e| fail("write", format!("The drive could not be finished: {e}."), ""))?;
    run.end("write");
    Ok(())
}

/// Copies the log onto the installer's USB drive, once an installation ended (done, stopped or failed) or the PC is
/// switched off. The text is what the log screen shows: every password was cut out of it as it was written.
fn save_log(sh: &Arc<Shared>, reason: &str) {
    let text = {
        let s = sh.state.lock().unwrap();
        let raw: String = s.log.lines.iter().map(|l| format!("{:9.1} {:9} {:5} {}\n", l.t, format!("{:?}", l.source), l.level, l.text)).collect();
        let serials: Vec<String> = s.disks.iter().map(|d| d.serial.clone()).chain(s.install.disk.iter().map(|d| d.serial.clone())).collect();
        let ssids: Vec<String> = s.net.wifi.nets.iter().map(|n| n.ssid.clone()).chain(s.net.wifi.connected.clone()).chain(s.net.wifi.joining.clone()).collect();
        mask_log(&raw, &serials, &ssids, &{
            let mut v = vec![s.install.user.clone(), s.install.full_name.clone()];
            v.extend(s.install.full_name.split_whitespace().map(|w| w.to_string()));
            v
        })
    };
    let r = sh.platform.save_log(reason, &text);
    match &r {
        Ok(name) => sh.log("info", format!("a copy of this log was saved to the installer's USB drive as logs/{name}")),
        Err(e) => sh.log("warn", format!("the log could not be copied to the installer's USB drive: {e}")),
    }
    if reason != "poweroff" {
        sh.set(|s| s.install.log_copy = Some(r));
    }
}

/// Menu 9 of the text installer, as a command: erase a drive that holds only an unfinished installation of ours.
fn erase_unfinished(sh: &Arc<Shared>, disk: Disk) {
    sh.set(|s| s.start_over = StartOver::Running(disk.id.clone()));
    sh.log("info", format!("erasing the unfinished installation on {} ({}) was confirmed on the screen", disk.model, human_size(disk.size)));
    let note = |t: &str| sh.log("info", t.to_string());
    match writing(sh, &disk, || sh.platform.erase_unfinished(&disk, &note)).map_err(|e| e.text) {
        Ok(()) => {
            let d = sh.platform.disks();
            sh.set(|s| {
                s.disks = d;
                s.kept.retain(|(key, _)| *key != disk.key());
                s.start_over = StartOver::Done(disk.id.clone());
            });
        }
        Err(e) => {
            sh.log("error", format!("erasing the unfinished installation failed: {e}"));
            let d = sh.platform.disks();
            sh.set(|s| {
                s.disks = d;
                s.start_over = StartOver::Failed(disk.id.clone(), e);
            });
        }
    }
}

fn teardown_ok(sh: &Arc<Shared>, target: &Target) -> Result<(), String> {
    let note = |t: &str| sh.log("info", t.to_string());
    let r = sh.platform.finish_target(target, true, &note);
    let entry = sh.platform.boot_entry();
    let outcome = sh.platform.outcome();
    sh.set(|s| { s.install.boot_entry = entry; s.install.outcome = outcome; });
    *sh.target.lock().unwrap() = None;
    r
}

/// Lets go of the disk after a stop or a failure the user gave up on: the build area is destroyed, the disk
/// stays erased and unbootable.
fn teardown(sh: &Arc<Shared>, ok: bool) {
    let Some(t) = sh.target.lock().unwrap().take() else { return };
    let note = |t: &str| sh.log("info", t.to_string());
    if let Err(e) = sh.platform.finish_target(&t, ok, &note) {
        sh.log("warn", format!("cleaning up the disk: {e}"));
    }
}

/// Writes the log onto the target drive as the installation goes (the boot partition: readable without a key), a few
/// seconds behind and flushed each time, with the kernel's own log beside it. A PC that switches itself off in the
/// middle leaves both there, up to its last seconds; the next start of the installer can read them.
fn keep_log(sh: &Arc<Shared>, done: &AtomicBool) {
    use std::io::Write;
    let (mut next, mut knext) = (0u64, 0u64);
    let mut files: Option<(std::fs::File, std::fs::File)> = None;
    let mut said = false;
    loop {
        let last = done.load(Ordering::SeqCst);
        note_kept(sh);
        if files.is_none() {
            let dir = sh.target.lock().unwrap().as_ref().and_then(|t| sh.platform.log_dir(t));
            if let Some(dir) = dir {
                let open = |n: &str| std::fs::OpenOptions::new().create(true).append(true).open(dir.join(n));
                if let (Ok(a), Ok(b)) = (open("installer.log"), open("kernel.log")) {
                    files = Some((a, b));
                    if !said {
                        said = true;
                        sh.log("info", "the log of this installation is also kept on the drive itself, in the boot partition's anathema-install-log folder");
                    }
                }
            }
        }
        if let Some((log, klog)) = files.as_mut() {
            let lines: Vec<String> = sh.state.lock().unwrap().log.lines.iter().filter(|l| l.seq >= next).map(|l| format!("{:9.1} {:9} {:5} {}\n", l.t, format!("{:?}", l.source), l.level, l.text)).collect();
            next = sh.state.lock().unwrap().log.next;
            let (klines, kn) = sh.platform.kernel_log(knext);
            knext = kn;
            let ok = log.write_all(lines.concat().as_bytes()).and_then(|_| log.sync_all()).and_then(|_| klog.write_all((klines.join("\n") + if klines.is_empty() { "" } else { "\n" }).as_bytes())).and_then(|_| klog.sync_all());
            if ok.is_err() {
                // the partition went away under us (the installation is being finished or given up): stop quietly
                files = None;
            }
        }
        if last {
            break;
        }
        for _ in 0..20 {
            if done.load(Ordering::SeqCst) {
                break;
            }
            std::thread::sleep(Duration::from_millis(250));
        }
    }
}

/// Writes on the drive how much of the download is there, when that changed.
fn note_kept(sh: &Arc<Shared>) {
    let Some(t) = sh.target.lock().unwrap().clone().filter(|t| t.kept.is_some()) else { return };
    let mut k = sh.kept.lock().unwrap();
    if k.now == k.noted || k.now.0 == 0 {
        return;
    }
    k.count += 1;
    match sh.platform.note_kept(&t, k.count, k.now.0, k.now.1) {
        Ok(()) => k.noted = k.now,
        Err(e) => {
            // said once for each number of bytes, and the download goes on
            k.noted = k.now;
            drop(k);
            sh.log("warn", format!("how much is downloaded could not be noted on the drive: {e}"));
        }
    }
}

fn ticker(run: &Run, done: &AtomicBool) {
    let sh = run.sh;
    let mut last = Instant::now();
    let mut n = 0u32;
    let mut cooling = crate::cooling::Cooling::default();
    let mut no_speed_control = false;
    let mut calm = eta::Calm::default();
    while !done.load(Ordering::SeqCst) {
        std::thread::sleep(Duration::from_millis(250));
        let dt = last.elapsed().as_secs_f64() * sh.platform.time_scale();
        last = Instant::now();
        n += 1;
        // memory and the build area are sampled every two seconds
        let peaks = (n % 8 == 0).then(|| {
            let scratch = sh.target.lock().unwrap().as_ref().map(|t| sh.platform.scratch_used(t) / MIB).unwrap_or(0);
            (sh.platform.mem_used_mib(), scratch)
        });
        // heat: looked at every two seconds, acted on before the PC would act itself
        if n % 8 == 0 {
            let sensors = sh.platform.sensors();
            let tight = sensors.tightest().map(|(room, r)| (room, r.clone()));
            let before = cooling;
            let mut changed = cooling.step(tight.as_ref().map(|t| t.0), sh.now());
            if cooling.speed != before.speed && (no_speed_control || !sh.platform.set_speed(cooling.speed)) {
                // a PC whose processor cannot be told to run slower: nothing is claimed that is not done, and the
                // pause near the limit is what protects it
                if !no_speed_control {
                    no_speed_control = true;
                    sh.log("warn", format!("cooling: {}; this PC gives no control over its processor's speed, so the work is paused when it gets close to its limit and nothing is done before", sensors.line()));
                }
                cooling.speed = 100;
                changed = cooling.paused != before.paused;
            }
            if changed {
                if cooling.paused != before.paused {
                    sh.core.pause(cooling.paused);
                }
                let what = match (cooling.paused, cooling.speed) {
                    (true, _) => "the work is paused until it has cooled".to_string(),
                    (false, 100) => "back to full speed".to_string(),
                    (false, p) => format!("the processor is held to {p} % of its speed"),
                };
                // a pause, and the first step down, are things to notice; the steps after it are routine
                let notable = cooling.paused != before.paused || (!before.active() && cooling.active());
                sh.log(if notable { "warn" } else { "info" }, format!("cooling: {}; {what}", sensors.line()));
            }
            sh.set(|s| {
                s.install.cooling = cooling;
                s.install.hottest = tight.map(|t| t.1);
            });
            // a line every thirty seconds, so the log shows what the PC was doing right up to its end
            if n % 120 == 0 {
                let (stage, frac) = sh.set(|s| (s.install.active().map(|st| format!("{} {}/{} {}", st.id, st.done, st.total, st.unit)).unwrap_or_else(|| "between stages".into()), s.install.fraction));
                let area = sh.target.lock().unwrap().as_ref().map_or(0, |t| sh.platform.scratch_used(t) / MIB);
                sh.log("info", format!("status: {:.0} % ({stage}); {}; memory in use {} MiB, build area {area} MiB", frac * 100.0, sensors.line(), sh.platform.mem_used_mib()));
            }
        }
        let now = sh.work_time();
        let mut est = run.est.lock().unwrap();
        sh.set(|s| {
            let i = &mut s.install;
            if i.waiting_for_account {
                return; // the clock does not run against the user while they type
            }
            i.elapsed += dt;
            for st in i.stages.iter_mut().filter(|st| st.state == StageState::Active) {
                st.secs += dt;
            }
            let copying = i.stages.iter().any(|st| st.id == "download" && st.title.starts_with("Copying"));
            i.step_time = i.stages.iter().position(|st| st.state == StageState::Active).and_then(|k| {
                let st = &i.stages[k];
                match calm.see(k, now, st.done, st.total, st.id == "download") {
                    eta::StepTime::Unknown => None,
                    eta::StepTime::Left(words) => Some(format!("{} left in this step", words)),
                    eta::StepTime::Waiting if copying => Some("Waiting for the USB drive. The time will show when it moves again.".into()),
                    eta::StepTime::Waiting => Some(STANDS_STILL.into()),
                }
            });
            let (left, rough, fraction) = est.update(&mut i.stages, now);
            i.eta = Some(left);
            i.eta_rough = rough;
            i.fraction = fraction;
            if let Some((ram, scratch)) = peaks {
                i.peak_ram_mib = i.peak_ram_mib.max(ram);
                i.peak_scratch_mib = i.peak_scratch_mib.max(scratch);
            }
        });
    }
    // whatever was held back is let go: the PC is its owner's again
    if cooling.paused {
        sh.core.pause(false);
    }
    if cooling.speed < 100 {
        let _ = sh.platform.set_speed(100);
    }
    sh.set(|s| s.install.cooling = crate::cooling::Cooling::default());
}

#[cfg(test)]
mod tests {
    use super::most_likely_stops;

    #[test]
    fn low_power_and_12th_to_14th_generation_processors_get_the_warning() {
        // Pentium N3710 (the reported one), Celeron N3350, N4020, N5105, an Atom Z3735F, the N100, i5-12400, i5-1340P
        for m in [0x4c, 0x5c, 0x7a, 0x9c, 0x37, 0xbe, 0x97, 0xba] {
            assert!(most_likely_stops((6, m)), "{m:#x}");
        }
        // the kernel's own list, and models nobody has told us about (11th generation, Broadwell-E)
        for m in [0x3c, 0x8e, 0x9e, 0xa5, 0x8c, 0xa7, 0x4f] {
            assert!(!most_likely_stops((6, m)), "{m:#x}");
        }
        assert!(!most_likely_stops((25, 0x4c)), "another family's model with the same number");
    }
}
