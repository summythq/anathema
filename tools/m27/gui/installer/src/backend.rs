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
    /// The person agreed to a look at this PC's parts for drivers.
    DriversList,
    DriversFetch(Vec<String>),
    LicenceFetch,
    Disks,
    /// The user confirmed erasing this disk, having agreed to the licence with this digest.
    InstallStart { disk: Disk, licence_sha256: String, macos: Option<u64>, place: Place, drivers: Vec<Added> },
    /// The user confirmed erasing a drive that holds only an unfinished installation of ours.
    EraseUnfinished(Disk),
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
    drivers: Mutex<Vec<Added>>,
    busy_drivers: AtomicBool,
    busy_net: AtomicBool,
    /// the newest network command that arrived while another one was under way; it runs when that one ends
    net_next: Mutex<Option<NetWork>>,
    busy_licence: AtomicBool,
    busy_hw: AtomicBool,
    busy_install: AtomicBool,
    /// what must never be written anywhere: the account password, Wi-Fi keys
    secrets: Mutex<Vec<String>>,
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
            drivers: Mutex::new(vec![]),
            busy_drivers: AtomicBool::new(false),
            busy_net: AtomicBool::new(false),
            net_next: Mutex::new(None),
            busy_licence: AtomicBool::new(false),
            busy_hw: AtomicBool::new(false),
            busy_install: AtomicBool::new(false),
            secrets: Mutex::new(vec![]),
        });
        let (ram, cpus, battery) = sh.platform.machine();
        let tr = sh.platform.translator();
        match &tr.problem {
            None => sh.log("info", format!("self-test: programs are translated with the {} backend (this m27aot has: {}); glue by {}; C compiler: {}", tr.backend, tr.available.join(", "), tr.glue, tr.clang.as_deref().unwrap_or("none, and none needed"))),
            Some(p) => sh.log("error", format!("self-test: the translator is not usable: {p}")),
        }
        let versions = sh.platform.versions();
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
        // shown as under way from this very frame on: no screen may read the outcome of an earlier one as this one's
        match &cmd {
            Cmd::DriversList => self.sh.set(|s| s.drivers.list = DriverList::Loading),
            Cmd::DriversFetch(_) => self.sh.set(|s| s.drivers.fetch = DriverFetch::Running { done: 0, total: 0 }),
            _ => {}
        }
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
        Cmd::DriversList => guarded(&sh.busy_drivers, || drivers_list(sh)),
        Cmd::DriversFetch(ids) => guarded(&sh.busy_drivers, || drivers_fetch(sh, ids)),
        Cmd::LicenceFetch => guarded(&sh.busy_licence, || licence_fetch(sh)),
        Cmd::Disks => {
            let d = sh.platform.disks();
            sh.set(|s| {
                s.disks = d;
                s.disks_loaded = true;
            });
        }
        Cmd::InstallStart { disk, licence_sha256, macos, place, drivers } => guarded(&sh.busy_install, || {
            *sh.drivers.lock().unwrap() = drivers;
            *sh.licence_sha.lock().unwrap() = licence_sha256;
            *sh.macos_size.lock().unwrap() = macos;
            sh.set(|s| s.install.place = place);
            install(sh, Some(disk));
        }),
        Cmd::EraseUnfinished(disk) => guarded(&sh.busy_install, || erase_unfinished(sh, disk)),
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
        s.net.ifaces.len() != ifs.len() || s.net.ifaces.iter().zip(&ifs).any(|(a, b)| a.name != b.name || a.carrier != b.carrier)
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
        s.net.apple = Reach::Unknown;
        s.net.problem = problem;
    });
}

fn online(sh: &Arc<Shared>, iface: &str, ip: Ipv4, manual: bool) {
    sh.log("info", format!("network: {iface} is up at {} (router {}, DNS {}){}", ip.address, ip.gateway, ip.dns, if manual { ", set by hand" } else { "" }));
    // one connection at a time: whatever was used before lets go of its address
    let before = sh.state.lock().unwrap().net.active.clone();
    if let Some(b) = before.filter(|b| b != iface) {
        sh.platform.release(&b);
    }
    sh.set(|s| {
        s.net.phase = NetPhase::Online;
        s.net.active = Some(iface.to_string());
        s.net.ip = ip;
        s.net.manual = manual;
        s.net.problem = None;
    });
    check_apple(sh);
}

/// One piece of network work asked for by the user or by a cable being plugged in.
enum NetWork {
    Auto,
    Dhcp(String),
    Static(String, Ipv4),
    Join(WifiNet, String),
}

/// Runs a network command; if another is under way (joining a Wi-Fi network takes seconds, longer with a wrong
/// password), keeps it and runs it when that one ends. Only the newest is kept: it is what the person wants now.
/// Before this, a command that arrived at such a moment was dropped without a word: choosing another network or
/// sending settings by hand during a join did nothing.
fn net_command(sh: &Arc<Shared>, work: NetWork) {
    *sh.net_next.lock().unwrap() = Some(work);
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
            false
        }
    }
}

fn net_static(sh: &Arc<Shared>, iface: &str, ip: Ipv4) {
    sh.set(|s| s.net.phase = NetPhase::Connecting(iface.to_string()));
    sh.platform.link_up(iface);
    match sh.platform.apply_static(iface, &ip) {
        Ok(()) => online(sh, iface, ip, true),
        Err(e) => offline(sh, Some(format!("Those settings could not be used: {e}."))),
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
            Err(e) => s.net.wifi.error = Some(format!("Looking for Wi-Fi networks failed: {e}.")),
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
                    s.net.wifi.connected = None;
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
                JoinError::Other(t) => format!("Could not join \"{}\": {t}.", net.ssid),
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
        if let Err(e) = &r {
            s.net.wifi.error = Some(format!("The firmware could not be fetched: {e}."));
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

/// Follows cables being plugged in and pulled out, so the user never has to press "try again" for that.
/// What the kernel says about heat, hardware faults, the power button and going down goes into the installer's own
/// log as it happens (the whole kernel log is there for the asking: `logs --source kernel`).
fn kernel_watch(sh: &Arc<Shared>) {
    const WORDS: [&str; 16] = ["thermal", "temperature", "critical", "throttl", "machine check", "mce:", "hardware error", "power button", "shutting down", "going down", "poweroff", "out of memory", "i/o error", "blk_update_request", "ata bus error", "ext4-fs error"];
    let mut next = 0;
    loop {
        for note in sh.platform.notes() {
            sh.log("info", note);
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

fn net_watch(sh: &Arc<Shared>) {
    let mut had_link = false;
    loop {
        std::thread::sleep(Duration::from_secs(2));
        let ifs = refresh_ifaces(sh);
        let link = ifs.iter().any(|i| i.kind != IfKind::Wifi && i.carrier);
        let (phase, active, wifi_known) = { let s = sh.state.lock().unwrap(); (s.net.phase.clone(), s.net.active.clone(), s.net.wifi.iface.is_some()) };
        // a Wi-Fi adapter that appears later (a USB one plugged in, a driver that took its time) is scanned at once
        if phase == NetPhase::Offline && !wifi_known && ifs.iter().any(|i| i.kind == IfKind::Wifi) {
            sh.log("info", "network: a Wi-Fi adapter appeared");
            let sh = sh.clone();
            std::thread::spawn(move || wifi_prepare(&sh));
        }
        match phase {
            NetPhase::Offline if link && !had_link => {
                sh.log("info", "network: a cable was plugged in");
                let sh = sh.clone();
                // never in place of something the person asked for a moment ago
                if !sh.busy_net.load(Ordering::SeqCst) {
                    std::thread::spawn(move || net_command(&sh, NetWork::Auto));
                }
            }
            NetPhase::Online => {
                let gone = active.as_ref().is_some_and(|a| !ifs.iter().any(|i| &i.name == a && i.carrier));
                if gone && !sh.busy_net.load(Ordering::SeqCst) {
                    offline(sh, Some("The network connection was lost.".into()));
                }
            }
            _ => {}
        }
        had_link = link;
    }
}

// ---- this PC, the licence ------------------------------------------------------------------------------------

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
    let error = match r {
        Ok(0) => None,
        Ok(c) => Some(format!("the hardware check stopped (exit {c})")),
        Err(e) => Some(e),
    };
    sh.log("info", format!("hardware check: {} items, {} known limitations", items.len(), limits.len()));
    sh.set(|s| {
        s.hw.running = false;
        s.hw.done = error.is_none();
        s.hw.items = items;
        s.hw.limitations = limits;
        s.hw.error = error;
    });
}

/// Where the drivers are fetched to: in RAM, because they are fetched before any drive is touched.
fn drivers_cache(sh: &Shared) -> std::path::PathBuf {
    sh.platform.temp_dir().join("drivers")
}

fn drivers_list(sh: &Arc<Shared>) {
    sh.log("info", "drivers: the person agreed to a check of this PC's parts");
    let cmd = sh.platform.core();
    let args = ["drivers".to_string(), "list".into(), "--cache".into(), drivers_cache(sh).display().to_string()];
    let mut parts = vec![];
    let mut complete = false;
    let mut error = None;
    let r = core::run(&cmd, &args, None, &Running::default(), &|l| sh.raw_event(l), &mut |e| match e {
        CoreEvent::Driver(d) => parts.push(d),
        CoreEvent::DriversEnd => complete = true,
        CoreEvent::Error { code, text, .. } => {
            sh.core_log("error", text.clone());
            error = Some((code, text));
        }
        CoreEvent::Log { text, .. } | CoreEvent::Text(text) => sh.core_log("info", text),
        _ => {}
    });
    let list = match (r, error) {
        (Ok(0), _) if complete => DriverList::Ready(parts),
        (_, Some((code, text))) if code.starts_with("drivers") => DriverList::Failed(code, text),
        // a core from before these commands answers with its usage text, which has no drivers in it
        (Ok(c), Some((_, text))) if c != 0 && text.contains("usage: anathema-core") && !text.contains("drivers list") => DriverList::Unsupported,
        // anything else is this core failing: said as such, and it can be tried again
        (Ok(c), error) => DriverList::Failed("drivers".into(), error.map_or_else(|| format!("the list of drivers stopped early (exit {c})"), |(_, text)| text)),
        (Err(e), _) => DriverList::Failed("drivers".into(), e),
    };
    match &list {
        DriverList::Ready(v) => {
            let of = |state| v.iter().filter(|d| d.state == state).count();
            let add: Vec<String> = v.iter().filter(|d| d.state == DriverState::Add).filter_map(|d| d.id.as_ref().map(|id| format!("{id} (tested: {})", match d.tested { Some(Tested::Pc) => "pc", Some(Tested::Vm) => "vm", None => "no" }))).collect();
            sh.log("info", format!("drivers: listed {} parts, {} included, {} without a driver; can be added: {}", v.len(), of(DriverState::Included), of(DriverState::None), if add.is_empty() { "none".to_string() } else { add.join(", ") }));
        }
        DriverList::Failed(code, text) => sh.log("warn", format!("drivers: no list ({code}): {text}")),
        DriverList::Unsupported => sh.log("info", "drivers: this core has no drivers commands, so there is no drivers step"),
        _ => {}
    }
    sh.set(|s| {
        s.drivers.seq += 1;
        s.drivers.list = list;
    });
}

fn drivers_fetch(sh: &Arc<Shared>, ids: Vec<String>) {
    sh.log("info", format!("drivers: fetching {}", ids.join(", ")));
    let cmd = sh.platform.core();
    let args = ["drivers".to_string(), "fetch".into(), "--select".into(), ids.join(","), "--cache".into(), drivers_cache(sh).display().to_string()];
    let mut fetched = vec![];
    let mut brought = vec![];
    let mut error = None;
    let r = core::run(&cmd, &args, None, &Running::default(), &|l| sh.raw_event(l), &mut |e| match e {
        CoreEvent::Progress { done, total, .. } => sh.set(|s| s.drivers.fetch = DriverFetch::Running { done, total }),
        CoreEvent::DriversFetched { ids, drivers } => (fetched, brought) = (ids, drivers),
        CoreEvent::Error { code, text, .. } => {
            sh.core_log("error", text.clone());
            error = Some((code, text));
        }
        CoreEvent::Log { text, .. } | CoreEvent::Text(text) => sh.core_log("info", text),
        _ => {}
    });
    let all = ids.iter().all(|i| fetched.contains(i));
    let outcome = match (r, error) {
        (Ok(0), _) if all => DriverFetch::Idle,
        (_, Some((code, text))) => DriverFetch::Failed(code, text),
        (Ok(c), _) => DriverFetch::Failed("drivers".into(), format!("not every driver arrived (exit {c})")),
        (Err(e), _) => DriverFetch::Failed("drivers".into(), e),
    };
    match &outcome {
        DriverFetch::Failed(code, text) => sh.log("warn", format!("drivers: not fetched ({code}): {text}")),
        _ => sh.log("info", format!("drivers: fetched {}", fetched.join(", "))),
    }
    sh.set(|s| {
        if outcome == DriverFetch::Idle {
            s.drivers.fetched_for = ids;
            s.drivers.fetched = fetched;
            s.drivers.brought = brought;
        }
        s.drivers.fetch = outcome;
    });
}

fn copy_tree(from: &std::path::Path, to: &std::path::Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for e in std::fs::read_dir(from)? {
        let e = e?;
        let dst = to.join(e.file_name());
        if e.file_type()?.is_dir() {
            copy_tree(&e.path(), &dst)?;
        } else {
            std::fs::copy(e.path(), dst)?;
        }
    }
    Ok(())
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
        self.begin(current);
        let r = core::run(&cmd, &args, stdin, &self.sh.core, &|l| self.sh.raw_event(l), &mut |e| match e {
            CoreEvent::Step { id, title, timed } => {
                explicit |= timed;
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
                match step.as_deref() {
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
            CoreEvent::DriversSkipped { ids, reason } => {
                self.sh.log("warn", format!("drivers: not added: {}: {reason}", ids.join(", ")));
                self.sh.set(|s| {
                    let (skipped, kept): (Vec<Added>, Vec<Added>) = std::mem::take(&mut s.install.drivers).into_iter().partition(|d| ids.contains(&d.id));
                    s.install.drivers = kept;
                    s.install.drivers_skipped.extend(skipped);
                });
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

fn fresh_stages(from_drive: bool) -> Vec<Stage> {
    let title = |s: &eta::Spec| if from_drive && s.id == "download" { "Copying macOS from the USB drive…" } else { s.title };
    eta::STAGES.iter().map(|s| Stage { id: s.id, title: title(s), state: StageState::Pending, done: 0, total: 0, unit: String::new(), rate: None, secs: 0.0, left: 0.0, note: String::new() }).collect()
}

/// `disk` is Some for a new installation and None to carry on after a failure.
fn install(sh: &Arc<Shared>, disk: Option<Disk>) {
    sh.stop.store(false, Ordering::SeqCst);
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
        i.drivers = sh.drivers.lock().unwrap().clone();
        i.drivers_skipped.clear();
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
        let same = now.iter().find(|d| d.id == disk.id).is_some_and(|d| {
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
        let layout = match &place {
            Place::Whole => layout_with(disk.size, macos),
            Place::Beside(r) => layout_beside(r.size, macos),
        }
        .ok_or_else(|| fail("prepare-check", "The drive is too small for the size that was chosen.".into(), ""))?;
        sh.log("info", format!("layout: macOS {}, build area {}", human_size(layout.macos), human_size(layout.scratch)));
        let t = writing(sh, disk, || sh.platform.prepare_target(disk, layout, &place, &note)).map_err(|e| {
            let written = sh.state.lock().unwrap().written.contains(&disk.key());
            fail("prepare", format!("The drive could not be prepared: {}.", e.text), if written { "The drive may already have been erased." } else { "" })
        })?;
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
    run.core(fetch, None, "download").map_err(|()| "download".to_string())?;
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
    let mut build = vec!["build".to_string(), "--cache".into(), cache.clone(), "--out".into(), out.display().to_string()];
    // what was fetched into RAM before the drive was touched goes where the build looks for it
    let drivers: Vec<String> = sh.drivers.lock().unwrap().iter().map(|d| d.id.clone()).collect();
    if !drivers.is_empty() {
        copy_tree(&drivers_cache(sh), std::path::Path::new(&cache)).map_err(|e| fail("build", format!("The drivers could not be copied to the drive: {e}."), ""))?;
        sh.log("info", format!("drivers: macOS is built with {}", drivers.join(", ")));
        build.extend(["--drivers".to_string(), drivers.join(",")]);
    }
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
    run.core(build, Some(&account.password), "unpack").map_err(|()| {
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
    sh.set(|s| s.install.boot_entry = entry);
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

fn ticker(run: &Run, done: &AtomicBool) {
    let sh = run.sh;
    let mut last = Instant::now();
    let mut n = 0u32;
    let mut cooling = crate::cooling::Cooling::default();
    let mut no_speed_control = false;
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
                sh.log("info", format!("status: {:.0} % ({stage}); {}; memory in use {} MiB", frac * 100.0, sensors.line(), sh.platform.mem_used_mib()));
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
