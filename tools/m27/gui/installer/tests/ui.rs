//! The installer driven the way a person drives it, against the simulated PC and the fake core: no screen, no
//! disk, no network. Each test starts from a fresh installer.

use anathema_installer::app::{Dialog, Screen};
use anathema_installer::backend::Cmd;
use anathema_installer::model::*;
use anathema_installer::shots::Stage;
use egui::Key;
use std::sync::atomic::Ordering;

const PASSWORD: &str = "Tr0ub4dor&3-zebra";

fn stage(scenario: &str) -> Stage {
    let mut st = Stage::new(scenario, 1280, 800).expect("scenario");
    st.app.backend.send(Cmd::NetAuto);
    st.settle();
    st
}

fn log_text(st: &Stage) -> String {
    st.app.backend.state(|s| s.log.lines.iter().map(|l| l.text.clone()).collect::<Vec<_>>().join("\n"))
}

/// Walks from the first screen to the disk screen by clicking, agreeing to the licence on the way.
fn to_disk_screen(st: &mut Stage) {
    st.wait("the network", |s| s.net.ready()).unwrap();
    assert!(st.click("Begin"));
    // a working cable needs no screen: the network step is passed over
    assert_eq!(st.app.screen, Screen::ThisPc);
    st.wait("the hardware check", |s| s.hw.done).unwrap();
    assert!(st.click("Next"));
    assert_eq!(st.app.screen, Screen::Licence);
    st.wait("the licence", |s| matches!(s.licence, Licence::Ready { .. })).unwrap();
    assert!(st.click("Agree"));
    assert_eq!(st.app.screen, Screen::Disk);
    st.wait("the disks", |s| s.disks_loaded).unwrap();
}

/// From the disk screen to the running installation.
fn confirm_and_fill_account(st: &mut Stage) {
    assert!(st.click("500 GB Samsung drive"));
    assert!(st.click("Install…"));
    assert!(matches!(st.app.dialog, Dialog::Erase(_)));
    // the question has to be on the screen for a moment before "erase" is taken
    st.step_dt(vec![], 2.5);
    assert!(st.click("Erase and install"));
    assert_eq!(st.app.screen, Screen::Account);
    assert!(st.click("Full name"));
    st.type_text("Ada Lovelace");
    assert!(st.click("Password"));
    st.type_text(PASSWORD);
    assert!(st.click("Repeat password"));
    st.type_text(PASSWORD);
    assert!(st.click("Install"));
    assert_eq!(st.app.screen, Screen::Install);
}

#[test]
fn a_whole_installation_by_clicking() {
    let mut st = stage("speed=900");
    to_disk_screen(&mut st);
    confirm_and_fill_account(&mut st);
    st.wait("the end", |s| s.install.phase != Phase::Running).unwrap();
    let i = st.app.backend.state(|s| s.install.clone());
    assert_eq!(i.phase, Phase::Done, "{:?}", i.failure);
    assert!(i.stages.iter().all(|s| s.state == StageState::Done));
    assert_eq!(i.user, "ada", "the account name follows the full name");
    assert_eq!(st.app.screen, Screen::Done);
    assert_eq!(st.sim.erased.load(Ordering::SeqCst), 1);
    let log = log_text(&st);
    assert!(log.contains("the licence was agreed to on the screen"), "{log}");
    assert!(log.contains("was confirmed on the screen"));
    // the licence digest shown is the one the download was bound to
    assert!(log.contains("--accept-license --license-sha256"));
    // translated with the fast backend: asked for by name, and confirmed by the core
    assert!(log.contains("--aot-backend cranelift"), "{log}");
    let tr = st.app.backend.state(|s| s.translator.clone());
    assert_eq!((tr.backend.as_str(), tr.confirmed, tr.problem), ("cranelift", true, None));
}

#[test]
fn the_translation_backend_is_cranelift_and_is_reported() {
    use anathema_installer::debug::DebugShared;
    use anathema_installer::runner::Wake;
    let st = stage("speed=900");
    let tr = st.app.backend.state(|s| s.translator.clone());
    assert_eq!(tr.backend, "cranelift", "the start-up self-test must find and choose the fast backend");
    assert!(tr.available.iter().any(|b| b == "cranelift"));
    assert!(log_text(&st).contains("self-test: programs are translated with the cranelift backend"));
    let debug = DebugShared::detached(st.app.backend.clone(), Wake::new());
    let state = debug.request(serde_json::json!({"cmd": "state"}));
    assert_eq!(state["translator"]["backend"], "cranelift", "the debug port reports it");
}

#[test]
fn nothing_starts_without_the_licence_or_the_confirmation() {
    let mut st = stage("speed=900");
    st.wait("the network", |s| s.net.ready()).unwrap();
    st.app.go(Screen::Disk);
    st.wait("the disks", |s| s.disks_loaded).unwrap();
    assert!(st.click("500 GB Samsung drive"));
    // no agreement: the way on is shut
    assert!(!st.widget("Install…").unwrap().enabled);
    st.click("Install…");
    assert_eq!(st.app.dialog, Dialog::None);
    assert_eq!(st.app.backend.state(|s| s.install.phase), Phase::Idle);
    assert_eq!(st.sim.erased.load(Ordering::SeqCst), 0);
}

#[test]
fn the_installer_stick_and_small_disks_cannot_be_chosen() {
    let mut st = stage("speed=900");
    to_disk_screen(&mut st);
    for label in ["31 GB SanDisk USB drive", "60 GB Kingston drive"] {
        let w = st.widget(label).unwrap_or_else(|| panic!("{label} is listed, with its reason"));
        assert!(!w.enabled, "{label}");
        st.click(label);
        assert!(st.app.chosen_disk().is_none(), "{label} must not be selectable");
    }
    assert!(!st.widget("Install…").unwrap().enabled);
}

#[test]
fn a_swapped_disk_is_not_erased() {
    let mut st = stage("speed=900");
    to_disk_screen(&mut st);
    assert!(st.click("500 GB Samsung drive"));
    assert!(st.click("Install…"));
    // between the choice and the confirmation the disk is replaced by another with the same name
    st.sim.swap_disk();
    st.step_dt(vec![], 2.5);
    assert!(st.click("Erase and install"));
    st.wait("the refusal", |s| s.install.phase == Phase::Failed).unwrap();
    let f = st.app.backend.state(|s| s.install.failure.clone()).unwrap();
    assert!(!f.disk_erased);
    assert!(f.text.contains("Nothing was erased"), "{}", f.text);
    assert_eq!(st.sim.erased.load(Ordering::SeqCst), 0);
}

#[test]
fn a_hasty_answer_does_not_erase() {
    let mut st = stage("speed=900");
    to_disk_screen(&mut st);
    assert!(st.click("500 GB Samsung drive"));
    assert!(st.click("Install…"));
    // Enter, Space and a click on the red button, all within the first second
    for _ in 0..3 {
        st.key(Key::Enter, 0.05);
        st.key(Key::Space, 0.05);
        st.click("Erase and install");
    }
    assert_eq!(st.app.backend.state(|s| s.install.phase), Phase::Idle);
    assert_eq!(st.sim.erased.load(Ordering::SeqCst), 0);
    assert_ne!(st.app.screen, Screen::Account);
}

/// A tiny deterministic generator: the fuzz must be the same on every run.
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
    fn unit(&mut self) -> f64 {
        (self.next() % 1_000_000) as f64 / 1e6
    }
}

/// Someone sits on the keyboard and a cat walks over the mouse for the whole installation. It must end exactly
/// as it would have: installed, nothing stopped, the PC not switched off.
#[test]
fn stray_input_during_an_installation_does_not_change_its_outcome() {
    let keys = [Key::Enter, Key::Space, Key::Escape, Key::Tab, Key::ArrowDown, Key::ArrowUp, Key::ArrowLeft, Key::ArrowRight, Key::Backspace, Key::Delete, Key::A, Key::Q, Key::Y, Key::N, Key::F1, Key::F4, Key::F12, Key::Home, Key::End, Key::PageDown];
    let mut dialogs_seen = 0;
    for seed in 1..=5u64 {
        let mut rng = Rng(0x9E37_79B9_7F4A_7C15 ^ seed.wrapping_mul(0x2545_F491_4F6C_DD1D));
        // slow enough that a busy machine (frames take longer, the fake core does not) still gets its input in
        let mut st = stage("speed=160");
        to_disk_screen(&mut st);
        confirm_and_fill_account(&mut st);
        let mut frames = 0u64;
        while st.app.backend.state(|s| s.install.phase) == Phase::Running {
            let mut events = vec![];
            for _ in 0..1 + rng.below(3) {
                let modifiers = egui::Modifiers { shift: rng.below(4) == 0, ctrl: rng.below(6) == 0, alt: rng.below(6) == 0, ..Default::default() };
                match rng.below(10) {
                    0..=4 => {
                        let key = keys[rng.below(keys.len() as u64) as usize];
                        // held keys repeat: half of the presses are repeats
                        events.push(egui::Event::Key { key, physical_key: None, pressed: true, repeat: rng.below(2) == 0, modifiers });
                        events.push(egui::Event::Key { key, physical_key: None, pressed: false, repeat: false, modifiers });
                    }
                    5 => events.push(egui::Event::Text(["x", " ", "yes", "\n", "stop"][rng.below(5) as usize].to_string())),
                    6 => events.push(egui::Event::MouseWheel { unit: egui::MouseWheelUnit::Point, delta: egui::vec2(0.0, rng.unit() as f32 * 400.0 - 200.0), phase: egui::TouchPhase::Move, modifiers }),
                    _ => {
                        // a click: half of them on a real control, the others anywhere
                        let ws = st.app.last_widgets.clone();
                        let p = if !ws.is_empty() && rng.below(2) == 0 {
                            let w = &ws[rng.below(ws.len() as u64) as usize];
                            egui::pos2((w.x + w.w / 2.0) / st.ppp, (w.y + w.h / 2.0) / st.ppp)
                        } else {
                            egui::pos2(rng.unit() as f32 * 1280.0 / st.ppp, rng.unit() as f32 * 800.0 / st.ppp)
                        };
                        events.push(egui::Event::PointerMoved(p));
                        events.push(egui::Event::PointerButton { pos: p, button: egui::PointerButton::Primary, pressed: true, modifiers });
                        events.push(egui::Event::PointerButton { pos: p, button: egui::PointerButton::Primary, pressed: false, modifiers });
                    }
                }
            }
            // never as long as the quiet a destructive answer needs
            let dt = 0.02 + rng.unit() * 1.4;
            st.step_dt(events, dt);
            if st.app.dialog != Dialog::None {
                dialogs_seen += 1;
            }
            frames += 1;
            std::thread::sleep(std::time::Duration::from_millis(1));
            assert!(frames < 200_000, "the installation never ended");
        }
        let i = st.app.backend.state(|s| s.install.clone());
        assert_eq!(i.phase, Phase::Done, "seed {seed}: {:?}", i.failure);
        assert!(i.stages.iter().all(|s| s.state == StageState::Done), "seed {seed}");
        assert_eq!(st.sim.power_request(), None, "seed {seed}: the PC was switched off or restarted");
        assert_eq!(st.sim.erased.load(Ordering::SeqCst), 1, "seed {seed}");
        assert!(!log_text(&st).contains("stopping the installation was confirmed"), "seed {seed}");
        assert!(frames > 30, "seed {seed}: the fuzz hardly ran ({frames} frames)");
    }
    assert!(dialogs_seen > 0, "the stray input never even opened a question: the test proves nothing");
}

#[test]
fn a_held_key_cannot_stop_the_installation_but_a_person_can() {
    let mut st = stage("speed=20");
    to_disk_screen(&mut st);
    confirm_and_fill_account(&mut st);
    assert!(st.click("Stop installing"));
    assert_eq!(st.app.dialog, Dialog::Stop);
    // the safe answer has the focus; Tab moves to "Stop", then Enter is leaned on for ten seconds
    st.key(Key::Tab, 0.1);
    let m = egui::Modifiers::default();
    st.step_dt(vec![egui::Event::Key { key: Key::Enter, physical_key: None, pressed: true, repeat: false, modifiers: m }], 0.1);
    for _ in 0..100 {
        st.step_dt(vec![egui::Event::Key { key: Key::Enter, physical_key: None, pressed: true, repeat: true, modifiers: m }], 0.1);
    }
    assert_eq!(st.app.backend.state(|s| s.install.phase), Phase::Running);
    assert!(!log_text(&st).contains("stopping the installation was confirmed"));
    // a person: opens the question, reads it, and answers
    if st.app.dialog == Dialog::None {
        assert!(st.click("Stop installing"));
    }
    st.step_dt(vec![], 2.5);
    assert!(st.click("Stop"), "after two quiet seconds the answer is taken");
    st.wait("the stop", |s| s.install.phase == Phase::Stopped).unwrap();
}

#[test]
fn passwords_never_reach_logs_events_or_the_debug_port() {
    use anathema_installer::debug::DebugShared;
    use anathema_installer::runner::Wake;
    let wifi_key = "wifi-key-0123456789";
    let mut st = stage("net=wifi,speed=900,leak");
    st.wait("the scan", |s| s.net.phase == NetPhase::Offline && !s.net.wifi.nets.is_empty()).unwrap();
    let debug = DebugShared::detached(st.app.backend.clone(), Wake::new());
    st.run.debug = Some(debug.clone());
    // a Wi-Fi password that is wrong, then the right one
    let net = st.app.backend.state(|s| s.net.wifi.nets[2].clone());
    st.app.backend.send(Cmd::WifiJoin(net.clone(), wifi_key.into()));
    st.wait("the refusal", |s| s.net.wifi.error.is_some()).unwrap();
    st.app.backend.send(Cmd::WifiJoin(net, "correct horse".into()));
    st.wait("the network", |s| s.net.ready()).unwrap();
    to_disk_screen_from_welcome(&mut st);
    confirm_and_fill_account(&mut st);
    st.wait("the end", |s| s.install.phase != Phase::Running).unwrap();
    assert_eq!(st.app.backend.state(|s| s.install.phase), Phase::Done);

    let mut everything = log_text(&st);
    everything += &st.app.backend.state(|s| s.events.iter().map(|(_, e)| e.clone()).collect::<Vec<_>>().join("\n"));
    for cmd in ["state", "ui", "events", "logs", "sys", "hello"] {
        everything += &debug.request(serde_json::json!({"cmd": cmd})).to_string();
    }
    // typing through the port is not echoed back
    everything += &debug.request(serde_json::json!({"cmd": "input", "events": [{"type": "text", "text": PASSWORD}]})).to_string();
    for secret in [PASSWORD, wifi_key, "correct horse"] {
        assert!(!everything.contains(secret), "{secret:?} leaked");
    }
    // the misbehaving core did print the password three times: each was cut out
    assert!(everything.matches("[hidden]").count() >= 3, "the leak scenario did not run");
}

fn to_disk_screen_from_welcome(st: &mut Stage) {
    assert!(st.click("Begin"));
    if st.app.screen == Screen::Network {
        assert!(st.click("Next"));
    }
    st.wait("the hardware check", |s| s.hw.done).unwrap();
    assert!(st.click("Next"));
    st.wait("the licence", |s| matches!(s.licence, Licence::Ready { .. })).unwrap();
    assert!(st.click("Agree"));
    st.wait("the disks", |s| s.disks_loaded).unwrap();
}

#[test]
fn a_shown_password_is_still_hidden_from_the_debug_port() {
    use anathema_installer::render::encode_png;
    let mut st = stage("speed=4");
    to_disk_screen(&mut st);
    assert!(st.click("500 GB Samsung drive"));
    assert!(st.click("Install…"));
    st.step_dt(vec![], 2.5);
    assert!(st.click("Erase and install"));
    assert!(st.click("Password"));
    st.type_text(PASSWORD);
    // the user chooses to see what they type: on their screen it shows
    assert!(st.click("Show the passwords"));
    st.settle();
    let fields: Vec<_> = st.app.last_widgets.iter().filter(|w| w.kind == "password").cloned().collect();
    assert_eq!(fields.len(), 2, "both password fields are known as such, shown or not");
    let masks: Vec<(usize, usize, usize, usize)> = fields.iter().map(|w| (w.x as usize, w.y as usize, w.w.ceil() as usize, w.h.ceil() as usize)).collect();
    let png = encode_png(st.canvas.width, st.canvas.height, &st.canvas.pixels, &masks);
    let dec = png::Decoder::new(std::io::Cursor::new(&png));
    let mut reader = dec.read_info().unwrap();
    let mut buf = vec![0u8; reader.output_buffer_size().unwrap()];
    reader.next_frame(&mut buf).unwrap();
    for (x, y, w, h) in masks {
        for yy in y..y + h {
            for xx in x..x + w {
                let p = &buf[(yy * st.canvas.width + xx) * 3..][..3];
                assert!(p == [0x30, 0x30, 0x34] || p == [0x24, 0x24, 0x28], "a pixel of a password field got through at {xx},{yy}: {p:?}");
            }
        }
    }
    // and on the real canvas the field is not blank: there was something to hide
    let (x, y, w, h) = (fields[0].x as usize, fields[0].y as usize, fields[0].w as usize, fields[0].h as usize);
    let lit = (y..y + h).flat_map(|yy| (x..x + w).map(move |xx| (xx, yy))).filter(|&(xx, yy)| st.canvas.pixels[yy * st.canvas.width + xx][1] > 0xc0).count();
    assert!(lit > 50, "the shown password should be drawn on the PC's own screen");
}

#[test]
fn the_network_wizard_appears_only_when_the_cable_fails() {
    // a cable that works: never asked
    let mut st = stage("net=wired,speed=900");
    st.wait("the network", |s| s.net.ready()).unwrap();
    assert!(st.click("Begin"));
    assert_eq!(st.app.screen, Screen::ThisPc);
    // no cable: the wizard, with the Wi-Fi networks already found
    let mut st = stage("net=wifi,speed=900");
    st.wait("the scan", |s| s.net.phase == NetPhase::Offline && !s.net.wifi.nets.is_empty()).unwrap();
    assert!(st.click("Begin"));
    assert_eq!(st.app.screen, Screen::Network);
    assert!(!st.widget("Next").unwrap().enabled);
    assert!(st.click("FRITZ!Box 7590 KL"));
    assert!(st.click("Password"));
    st.type_text("correct horse");
    assert!(st.click("Join"));
    st.wait("the network", |s| s.net.ready()).unwrap();
    st.settle();
    assert!(st.widget("Next").unwrap().enabled);
    // manual settings, with a mistake first
    let mut st = stage("net=nodhcp,speed=900");
    st.wait("the attempt", |s| s.net.phase == NetPhase::Offline).unwrap();
    assert!(st.click("Begin"));
    assert!(st.click("Settings by hand"));
    assert!(st.click("IP address"));
    st.type_text("10.20.0.57");
    assert!(st.click("Router"));
    st.type_text("10.20.0");
    assert!(st.click("Use these settings"));
    assert_eq!(st.app.backend.state(|s| s.net.phase.clone()), NetPhase::Offline, "a router address with three numbers is not sent");
    // the mistake is pointed out under the field; the user goes back to it
    assert!(st.click("Router"));
    st.key(Key::End, 0.05);
    st.type_text(".1");
    assert!(st.click("Use these settings"));
    st.wait("the network", |s| s.net.ready()).unwrap();
    assert_eq!(st.app.backend.state(|s| s.net.ip.dns.clone()), "10.20.0.1", "an empty DNS field means the router");
}

/// Settings by hand are taken while the installer is still looking for Wi-Fi networks. (They were dropped without a
/// word: the scan that follows a failed automatic attempt held the network guard for as long as it ran.)
#[test]
fn settings_by_hand_work_while_wifi_is_still_being_scanned() {
    let mut st = stage("net=nodhcp,speed=900,slowscan");
    st.wait("the attempt", |s| s.net.phase == NetPhase::Offline).unwrap();
    st.wait("the scan to begin", |s| s.net.wifi.scanning).unwrap();
    assert!(st.click("Begin"));
    assert!(st.click("Settings by hand"));
    assert!(st.click("IP address"));
    st.type_text("10.20.0.57");
    assert!(st.click("Router"));
    st.type_text("10.20.0.1");
    assert!(st.app.backend.state(|s| s.net.wifi.scanning), "the scan is still running when the settings are sent");
    assert!(st.click("Use these settings"));
    st.wait("the network", |s| s.net.ready()).unwrap();
    assert_eq!(st.app.backend.state(|s| s.net.ip.address.clone()), "10.20.0.57");
}

/// Settings by hand sent while the installer is still joining a Wi-Fi network are used when that attempt ends.
/// (They were dropped without a word: the join held the network guard and nothing waited for it. The list and the
/// Join button are switched off during a join, "Settings by hand" is not.)
#[test]
fn settings_by_hand_sent_during_a_wifi_join_are_used_next() {
    let mut st = stage("net=nodhcp,speed=900,slowjoin");
    st.wait("the attempt", |s| s.net.phase == NetPhase::Offline && !s.net.wifi.nets.is_empty()).unwrap();
    assert!(st.click("Begin"));
    assert!(st.click("FRITZ!Box 7590 KL"));
    assert!(st.click("Password"));
    // a wrong password: the join takes its time before it is refused
    st.type_text("not the password");
    assert!(st.click("Join"));
    st.wait("the join to begin", |s| s.net.wifi.joining.is_some()).unwrap();
    assert!(!st.widget("Join").unwrap().enabled, "a second Join cannot be sent during a join");
    // the person gives up on Wi-Fi and enters the cable's settings
    assert!(st.click("Back"));
    assert!(st.click("Settings by hand"));
    assert!(st.click("IP address"));
    st.type_text("10.20.0.57");
    assert!(st.click("Router"));
    st.type_text("10.20.0.1");
    assert!(st.app.backend.state(|s| s.net.wifi.joining.is_some()), "the join is still under way when the settings are sent");
    assert!(st.click("Use these settings"));
    st.wait("the network", |s| s.net.ready()).unwrap();
    assert_eq!(st.app.backend.state(|s| s.net.ip.address.clone()), "10.20.0.57");
}

/// The menu bar names the debug port only when the boot parameter opened it, and names the kind of connection.
#[test]
fn the_debug_note_is_there_only_when_the_parameter_opened_the_port() {
    let bar = |st: &Stage| st.app.last_widgets.iter().find(|w| w.kind == "status").map(|w| w.label.clone()).expect("the menu bar's status");
    let mut st = stage("net=wired");
    st.wait("the connection check", |s| s.net.phase == NetPhase::Online && s.net.apple == Reach::Ok).unwrap();
    st.step(vec![]);
    assert!(st.debug.is_none() && st.app.debug_note.is_none());
    assert!(!bar(&st).contains("Remote help"), "{}", bar(&st));
    assert!(bar(&st).ends_with("Connected by Ethernet"), "{}", bar(&st));

    // a parameter without a token opens nothing and says nothing
    let wake = anathema_installer::runner::Wake::new();
    let backend = st.app.backend.clone();
    anathema_installer::debug::start_from_param(Some("127.0.0.1:0"), &backend, &wake, &mut st);
    st.step(vec![]);
    assert!(st.debug.is_none() && !bar(&st).contains("Remote help"), "{}", bar(&st));

    // with a token it opens, the bar says so, and the token is not in it
    anathema_installer::debug::start_from_param(Some("127.0.0.1:0,s3cret-token"), &backend, &wake, &mut st);
    st.step(vec![]);
    assert!(st.debug.is_some());
    assert!(bar(&st).starts_with("Remote help is on"), "{}", bar(&st));
    assert!(!bar(&st).contains("s3cret"), "{}", bar(&st));

    let mut wifi = stage("net=wifi");
    wifi.wait("the network wizard", |s| s.net.phase != NetPhase::Auto).unwrap();
    wifi.step(vec![]);
    assert!(!bar(&wifi).contains("Ethernet"), "{}", bar(&wifi));
}

/// A newer core ends its steps itself and runs some side by side: two stages are active at once for a while, each
/// ends when the core says so, and the installation finishes with every stage done.
#[test]
fn steps_that_run_side_by_side_are_followed() {
    let mut st = stage("speed=200,sidebyside");
    to_disk_screen(&mut st);
    confirm_and_fill_account(&mut st);
    let mut both = false;
    let mut frames = 0u32;
    while st.app.backend.state(|s| s.install.phase) == Phase::Running {
        st.step_dt(vec![], 0.05);
        let active: Vec<&str> = st.app.backend.state(|s| s.install.stages.iter().filter(|x| x.state == StageState::Active).map(|x| x.id).collect());
        both |= active.contains(&"translate") && active.contains(&"assemble");
        // a stage behind the running ones is never left open
        assert!(!(active.contains(&"download") && active.contains(&"translate")), "{active:?}");
        frames += 1;
        std::thread::sleep(std::time::Duration::from_millis(1));
        assert!(frames < 200_000, "the installation never ended");
    }
    let i = st.app.backend.state(|s| s.install.clone());
    assert_eq!(i.phase, Phase::Done, "{:?}", i.failure);
    assert!(i.stages.iter().all(|s| s.state == StageState::Done));
    // seen on a frame, or (on a busy machine the frames are few) told by the log: the next stage began before the
    // translation was reported done
    let log = log_text(&st);
    let (begun, done) = (log.find("stage: Putting the system together"), log.find("stage done: Preparing macOS for this PC"));
    assert!(both || matches!((begun, done), (Some(b), Some(d)) if b < d), "translating and putting together never ran at the same time");
}

/// A PC that runs hot is slowed down by the installer itself, told so in plain words, and given back at full speed.
#[test]
fn a_hot_pc_is_slowed_and_the_user_is_told() {
    let mut st = stage("speed=200,hot");
    to_disk_screen(&mut st);
    confirm_and_fill_account(&mut st);
    let (mut slowed, mut told) = (false, false);
    let mut frames = 0u32;
    while st.app.backend.state(|s| s.install.phase) == Phase::Running {
        st.step_dt(vec![], 0.05);
        let c = st.app.backend.state(|s| s.install.cooling);
        if c.active() {
            slowed = true;
            assert!(st.sim.speed.load(Ordering::SeqCst) < 100 || c.paused, "the processor was not actually held back: {c:?}");
            told |= st.app.screen == Screen::Install && log_text(&st).contains("cooling:");
        }
        frames += 1;
        std::thread::sleep(std::time::Duration::from_millis(2));
        assert!(frames < 200_000, "the installation never ended");
    }
    let i = st.app.backend.state(|s| s.install.clone());
    assert_eq!(i.phase, Phase::Done, "{:?}", i.failure);
    assert!(slowed && told, "slowed {slowed}, told {told}");
    assert_eq!(st.sim.speed.load(Ordering::SeqCst), 100, "the PC was not given back at full speed");
    assert!(!i.cooling.active());
}
