//! The installer driven the way a person drives it, against the simulated PC and the fake core: no screen, no
//! disk, no network. Each test starts from a fresh installer.

use anathema_installer::app::{Dialog, Screen};
use anathema_installer::backend::Cmd;
use anathema_installer::model::*;
use anathema_installer::shots::Stage;
use egui::Key;
use std::sync::atomic::Ordering;

const PASSWORD: &str = "Tr0ub4dor&3-zebra";
/// The choice that costs everything on the drive: never made beforehand on a drive that holds anything.
const ERASE: &str = "Erase the whole drive and use all of it. Everything on it will be deleted.";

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

/// "Install…" on the drive screen. Choosing a drive starts a look for other systems on it, and until that ends the
/// button asks a different question, so a busy PC is waited for.
fn press_install(st: &mut Stage) {
    st.wait("the look for other systems", |s| !matches!(s.other, OtherSystem::Looking)).unwrap();
    assert!(st.click("Install…"));
}

/// From the disk screen to the running installation.
fn confirm_and_fill_account(st: &mut Stage) {
    assert!(st.click("500 GB Samsung drive"));
    assert!(st.click(ERASE));
    press_install(st);
    assert!(matches!(st.app.dialog, Dialog::Erase(_)));
    // the question has to be on the screen for a moment before "erase" is taken; the further frames are for a busy PC,
    // where the one right after the wait can still be without the question's buttons
    st.step_dt(vec![], 2.5);
    st.settle();
    assert!(st.click("Erase and install"));
    assert_eq!(st.app.screen, Screen::Region);
    assert!(st.click("Next"));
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
    assert!(st.click(ERASE));
    // no agreement: the way on is shut
    assert!(!st.widget("Install…").unwrap().enabled);
    st.click("Install…");
    assert_eq!(st.app.dialog, Dialog::None);
    assert_eq!(st.app.backend.state(|s| s.install.phase), Phase::Idle);
    assert_eq!(st.sim.erased.load(Ordering::SeqCst), 0);
}

#[test]
fn the_installer_stick_and_small_disks_cannot_be_chosen() {
    let mut st = tall_stage("speed=900");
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
    assert!(st.click(ERASE));
    press_install(&mut st);
    // between the choice and the confirmation the disk is replaced by another with the same name
    st.sim.swap_disk();
    st.step_dt(vec![], 2.5);
    st.settle();
    assert!(st.click("Erase and install"));
    st.wait("the refusal", |s| s.install.phase == Phase::Failed).unwrap();
    let f = st.app.backend.state(|s| s.install.failure.clone()).unwrap();
    assert!(!f.disk_erased);
    assert!(f.text.contains("Nothing was erased"), "{}", f.text);
    assert!(said_about_the_drive(&st).iter().all(|s| !s.contains("already") && !s.contains("no system")), "{:?}", said_about_the_drive(&st));
    assert_eq!(st.sim.erased.load(Ordering::SeqCst), 0);
}

/// Starts an installation on the first drive that fails while the drive is prepared.
fn failed_start(scenario: &str) -> Stage {
    let mut st = stage(scenario);
    to_disk_screen(&mut st);
    assert!(st.click("500 GB Samsung drive"));
    assert!(st.click(ERASE));
    press_install(&mut st);
    st.step_dt(vec![], 2.5);
    st.settle();
    assert!(st.click("Erase and install"));
    st.wait("the failure", |s| s.install.phase == Phase::Failed).unwrap();
    st
}

/// Everything the installer says about whether the drive was erased, on every screen that says it.
fn said_about_the_drive(st: &Stage) -> Vec<String> {
    let f = st.app.snap.install.failure.clone();
    let mut v = vec![st.app.failed_note().to_string(), st.app.stopped_note().to_string(), st.app.stop_question(), st.app.power_question().to_string(), anathema_installer::screens::failure_words(f.as_ref()).1];
    v.extend(f.map(|f| format!("{} {}", f.text, f.hint)));
    v
}

#[test]
fn a_drive_that_was_not_written_to_is_never_called_erased() {
    let mut st = failed_start("speed=900,prepare=early");
    assert_eq!(st.sim.erased.load(Ordering::SeqCst), 0);
    for round in ["failed", "stopped"] {
        assert!(!st.app.snap.install.failure.as_ref().unwrap().disk_erased);
        for s in said_about_the_drive(&st) {
            assert!(!s.contains("erased") && !s.contains("no system"), "{round}: {s}");
        }
        assert!(st.app.failed_note().starts_with("Nothing on the drive was changed") && st.app.stopped_note().starts_with("Nothing on the drive was changed"));
        assert_eq!(st.app.power_question(), "Nothing on this PC has been changed.");
        st.app.backend.send(Cmd::InstallStop);
        st.wait("the stop", |s| s.install.phase == Phase::Stopped).unwrap();
    }
}

#[test]
fn a_drive_that_may_have_been_written_to_is_never_called_untouched() {
    let untouched = |s: &str| s.contains("Nothing on") || s.contains("Nothing was") || s.contains("nothing on");
    let check = |st: &Stage, when: &str| {
        let f = st.app.snap.install.failure.clone().unwrap();
        assert!(f.disk_erased, "{when}: {f:?}");
        for s in said_about_the_drive(st) {
            assert!(!untouched(&s), "{when}: {s}");
        }
    };
    let mut st = failed_start("speed=900,prepare=late");
    assert_eq!(st.sim.erased.load(Ordering::SeqCst), 1);
    assert_eq!(st.app.snap.install.failure.as_ref().unwrap().hint, "The drive may already have been erased.");
    check(&st, "after the first attempt");
    // "Try again", and now the first look refuses the drive: that attempt writes nothing, but the one before it did
    st.sim.swap_disk();
    st.app.backend.send(Cmd::InstallRetry);
    st.wait("the refusal", |s| s.install.phase == Phase::Failed && s.install.failure.as_ref().is_some_and(|f| f.code == "prepare-check")).unwrap();
    assert_eq!(st.sim.erased.load(Ordering::SeqCst), 1);
    check(&st, "after the second attempt");
    st.app.backend.send(Cmd::InstallStop);
    st.wait("the stop", |s| s.install.phase == Phase::Stopped).unwrap();
    check(&st, "after the stop");
}

#[test]
fn a_hasty_answer_does_not_erase() {
    let mut st = stage("speed=900");
    to_disk_screen(&mut st);
    assert!(st.click("500 GB Samsung drive"));
    assert!(st.click(ERASE));
    press_install(&mut st);
    // Enter, Space and a click on the red button, all within the first second
    for _ in 0..3 {
        st.key(Key::Enter, 0.05);
        st.key(Key::Space, 0.05);
        st.click("Erase and install");
    }
    assert_eq!(st.app.backend.state(|s| s.install.phase), Phase::Idle);
    assert_eq!(st.sim.erased.load(Ordering::SeqCst), 0);
    assert_ne!(st.app.screen, Screen::Region);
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

/// Opens "Stop installing?" and waits until its answer is taken. The question is longer once the drive has been written
/// to, and its buttons move down with it: it is opened after that, or on a busy PC "Stop" moves between the frame a
/// click is aimed by and the click, and the installation runs on.
fn open_stop_question(st: &mut Stage) {
    st.wait("the first write", |s| !s.written.is_empty()).unwrap();
    assert!(st.click("Stop installing"));
    assert_eq!(st.app.dialog, Dialog::Stop);
    st.step_dt(vec![], 2.5);
    st.settle();
}

#[test]
fn a_held_key_cannot_stop_the_installation_but_a_person_can() {
    let mut st = stage("speed=4");
    to_disk_screen(&mut st);
    confirm_and_fill_account(&mut st);
    open_stop_question(&mut st);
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
        open_stop_question(&mut st);
    }
    st.step_dt(vec![], 2.5);
    st.settle();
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
    assert!(st.click(ERASE));
    press_install(&mut st);
    st.step_dt(vec![], 2.5);
    st.settle();
    assert!(st.click("Erase and install"));
    assert!(st.click("Next"));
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

/// The router restarts: the link is back long before anything hands out addresses. The installer goes on asking and is
/// connected again without anybody touching it, by cable and by Wi-Fi.
#[test]
fn a_connection_that_was_lost_comes_back_by_itself() {
    for net in ["wired", "wifi"] {
        let mut st = stage(&format!("net={net},speed=900"));
        if net == "wifi" {
            st.wait("the scan", |s| s.net.phase == NetPhase::Offline && !s.net.wifi.nets.is_empty()).unwrap();
            assert!(st.click("Begin"));
            assert!(st.click("FRITZ!Box 7590 KL"));
            assert!(st.click("Password"));
            st.type_text("correct horse");
            assert!(st.click("Join"));
        }
        st.wait("the network", |s| s.net.ready()).unwrap();
        st.sim.no_link.store(true, Ordering::SeqCst);
        st.sim.no_answer.store(true, Ordering::SeqCst);
        st.wait("the loss", |s| s.net.phase == NetPhase::Offline).unwrap();
        st.sim.no_link.store(false, Ordering::SeqCst);
        st.wait("the attempt without an answer", |s| s.net.phase == NetPhase::Offline && s.net.problem.as_deref().is_some_and(|p| p.contains("keeps asking"))).unwrap();
        st.sim.no_answer.store(false, Ordering::SeqCst);
        st.wait("the late answer", |s| s.net.ready()).unwrap();
        if net == "wifi" {
            assert_eq!(st.app.backend.state(|s| s.net.wifi.connected.clone()).as_deref(), Some("FRITZ!Box 7590 KL"));
        }
        // a short drop, with an answer at once
        st.sim.no_link.store(true, Ordering::SeqCst);
        st.wait("the second loss", |s| s.net.phase == NetPhase::Offline).unwrap();
        st.sim.no_link.store(false, Ordering::SeqCst);
        st.wait("the connection", |s| s.net.ready()).unwrap();
    }
}

/// The drive could not be prepared and another one is chosen: the login typed for it is the one that is installed.
#[test]
fn a_login_typed_again_for_another_drive_is_the_one_that_counts() {
    let mut st = stage("speed=900,prepare=late");
    to_disk_screen(&mut st);
    confirm_and_fill_account(&mut st);
    st.wait("the failure", |s| s.install.phase == Phase::Failed).unwrap();
    st.sim.swap_disk();
    assert!(st.click("Try again"));
    st.wait("the drive to be refused", |s| s.install.failure.as_ref().is_some_and(|f| f.code == "prepare-check")).unwrap();
    assert!(st.click("Choose another drive"));
    st.wait("the stop", |s| s.install.phase == Phase::Stopped).unwrap();
    assert!(st.click("Look again"));
    st.settle();
    // the new list may come a moment later on a busy PC, and takes the choice away again when it does
    for _ in 0..100 {
        std::thread::sleep(std::time::Duration::from_millis(50));
        st.settle();
        if st.app.disk_choice.is_none() {
            st.click("500 GB Samsung drive");
        } else if st.app.chosen_place().is_none() {
            st.click(ERASE);
        } else if st.app.snap.other != anathema_installer::model::OtherSystem::Looking {
            break;
        }
    }
    press_install(&mut st);
    st.step_dt(vec![], 2.5);
    st.settle();
    assert!(st.click("Erase and install"));
    assert_eq!(st.app.screen, Screen::Region);
    assert!(st.click("Next"));
    assert_eq!(st.app.screen, Screen::Account);
    assert!(st.click("User name"));
    st.key(Key::End, 0.05);
    st.type_text("2");
    assert!(st.click("Install"));
    st.wait("the new login", |s| s.install.user == "ada2").unwrap();
}

/// The plug falls out in the middle of an installation, and is put back.
#[test]
fn a_laptop_that_loses_its_power_adapter_says_so_while_it_installs() {
    let mut st = stage("speed=20");
    to_disk_screen(&mut st);
    confirm_and_fill_account(&mut st);
    assert_eq!(st.app.screen, Screen::Install);
    st.sim.unplugged.store(true, Ordering::SeqCst);
    st.wait("the battery to be noticed", |s| s.hw.on_battery == Some(true)).unwrap();
    assert!(st.app.backend.state(|s| s.install.phase == Phase::Running));
    st.sim.unplugged.store(false, Ordering::SeqCst);
    st.wait("the power to be noticed", |s| s.hw.on_battery != Some(true)).unwrap();
}

/// The router is away for a while in the middle of the download: the installation waits, goes on by itself and finishes,
/// by cable and by Wi-Fi.
#[test]
fn a_download_outlasts_a_lost_connection_without_a_click() {
    for net in ["wired", "wifi"] {
        let mut st = stage(&format!("net={net},speed=100"));
        if net == "wifi" {
            st.wait("the scan", |s| s.net.phase == NetPhase::Offline && !s.net.wifi.nets.is_empty()).unwrap();
            assert!(st.click("Begin"));
            assert!(st.click("FRITZ!Box 7590 KL"));
            assert!(st.click("Password"));
            st.type_text("correct horse");
            assert!(st.click("Join"));
            st.wait("the network", |s| s.net.ready()).unwrap();
            st.app.go(Screen::Welcome);
        }
        to_disk_screen(&mut st);
        confirm_and_fill_account(&mut st);
        st.wait("the download", |s| s.install.stages.iter().any(|x| x.id == "download" && x.done > 0)).unwrap();
        st.sim.set_internet(false);
        st.sim.no_link.store(true, Ordering::SeqCst);
        let waiting = |s: &State| s.install.stages.iter().any(|x| x.id == "download" && x.note == anathema_installer::backend::NO_NET);
        st.wait("the wait", waiting).unwrap();
        // far longer than it asks a server that does not answer: 10 minutes are 6 seconds here
        st.wait("the loss to be seen", |s| s.net.phase == NetPhase::Offline).unwrap();
        std::thread::sleep(std::time::Duration::from_secs(8));
        st.settle();
        assert!(st.app.backend.state(waiting) && st.app.backend.state(|s| s.install.phase == Phase::Running));
        assert!(st.widget("Network settings").is_some());
        st.sim.set_internet(true);
        st.sim.no_link.store(false, Ordering::SeqCst);
        st.wait("the end", |s| s.install.phase != Phase::Running).unwrap();
        assert_eq!(st.app.backend.state(|s| s.install.phase), Phase::Done, "{:?}", st.app.backend.state(|s| s.install.failure.clone()));
        assert_eq!(st.sim.erased.load(Ordering::SeqCst), 1);
    }
}

/// The link is there, but nothing beyond the router answers: it asks for ten minutes and then says so, and the way to the
/// network page leads back.
#[test]
fn a_connection_without_an_answer_is_given_up_after_a_while() {
    let mut st = stage("speed=100");
    to_disk_screen(&mut st);
    confirm_and_fill_account(&mut st);
    st.wait("the download", |s| s.install.stages.iter().any(|x| x.id == "download" && x.done > 0)).unwrap();
    st.sim.set_internet(false);
    st.wait("the failure", |s| s.install.phase == Phase::Failed).unwrap();
    assert_eq!(st.app.backend.state(|s| s.install.failure.clone()).unwrap().code, "fetch");
    assert!(st.click("Network settings"));
    assert_eq!(st.app.screen, Screen::Network);
    assert!(st.click("Next"));
    assert_eq!(st.app.screen, Screen::Install);
    st.sim.set_internet(true);
    assert!(st.click("Try again"));
    // until the answer to the click is taken up, the installation still counts as failed
    st.wait("the end", |s| s.install.phase == Phase::Done).unwrap();
    assert_eq!(st.app.backend.state(|s| s.install.phase), Phase::Done);
}

/// Stopping works while it waits.
#[test]
fn an_installation_that_waits_for_the_network_can_be_stopped() {
    let mut st = stage("speed=100");
    to_disk_screen(&mut st);
    confirm_and_fill_account(&mut st);
    st.wait("the download", |s| s.install.stages.iter().any(|x| x.id == "download" && x.done > 0)).unwrap();
    st.sim.set_internet(false);
    st.sim.no_link.store(true, Ordering::SeqCst);
    st.wait("the loss", |s| s.net.phase == NetPhase::Offline).unwrap();
    st.app.backend.send(Cmd::InstallStop);
    st.wait("the stop", |s| s.install.phase == Phase::Stopped).unwrap();
}

/// Settings made by hand are used again when the cable is back, not thrown away for automatic ones.
#[test]
fn settings_by_hand_survive_a_lost_link() {
    let mut st = stage("net=nodhcp,speed=900");
    st.wait("the attempt", |s| s.net.phase == NetPhase::Offline).unwrap();
    assert!(st.click("Begin"));
    assert!(st.click("Settings by hand"));
    assert!(st.click("IP address"));
    st.type_text("10.20.0.57");
    assert!(st.click("Router"));
    st.type_text("10.20.0.1");
    assert!(st.click("Use these settings"));
    st.wait("the network", |s| s.net.ready()).unwrap();
    // the watch looks every two seconds
    std::thread::sleep(std::time::Duration::from_secs(3));
    st.sim.no_link.store(true, Ordering::SeqCst);
    st.wait("the loss", |s| s.net.phase == NetPhase::Offline).unwrap();
    st.sim.no_link.store(false, Ordering::SeqCst);
    st.wait("the network again", |s| s.net.ready()).unwrap();
    assert_eq!(st.app.backend.state(|s| (s.net.ip.address.clone(), s.net.manual)), ("10.20.0.57".to_string(), true));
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
/// ends when the core says so, and the installation finishes with every stage done. The kernel it makes beside the
/// extraction neither ends the unpacking nor opens the startup files, which come last.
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
        assert!(!(active.contains(&"boot") && active.len() > 1), "{active:?}");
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
    let (startup, saved) = (log.find("stage: Preparing the startup files"), log.find("stage done: Saving macOS to the drive"));
    assert!(matches!((saved, startup), (Some(v), Some(b)) if v < b), "the startup files were begun before the volume was written: {log}");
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

/// An Intel processor the macOS kernel has no entry for (12th generation and later): the installation would run to
/// its end, erase the drive, and macOS would then start nothing. The installer warns on "Check this PC" and makes the
/// safe choice the main button; it does not forbid going on.
#[test]
fn a_processor_the_kernel_does_not_know_gets_a_warning_and_a_safe_main_button() {
    let mut st = stage("newcpu");
    st.wait("the network", |s| s.net.ready()).unwrap();
    assert!(st.click("Begin"));
    assert_eq!(st.app.screen, Screen::ThisPc);
    st.wait("the hardware check", |s| s.hw.done).unwrap();
    st.settle();
    let warn = st.app.wont_start().expect("a warning for this processor");
    assert!(warn.why.starts_with("macOS most likely doesn’t start on this processor"), "{}", warn.why);
    assert!(warn.why.contains("i5-13400"), "the processor is named: {}", warn.why);
    // there is no plain "Next": the two buttons are the safe one and the deliberate one
    assert!(st.widget("Next").is_none());
    assert!(st.widget("Shut down").is_some() && st.widget("Try anyway").is_some());
    // looking at the warning changes nothing and records nothing
    st.settle();
    assert_eq!(st.app.screen, Screen::ThisPc);
    assert!(!st.app.tried_anyway);
    assert!(st.app.backend.state(|s| s.hw.continued_despite.is_empty()));
    assert!(!log_text(&st).contains("continued despite"));
}

/// "Try anyway" goes on, the log and the state say so with the processor's family and model, and the erase question
/// repeats the warning in one line.
#[test]
fn try_anyway_goes_on_is_recorded_and_the_erase_question_says_it_again() {
    let mut st = stage("newcpu");
    st.wait("the network", |s| s.net.ready()).unwrap();
    assert!(st.click("Begin"));
    st.wait("the hardware check", |s| s.hw.done).unwrap();
    st.settle();
    assert!(st.click("Try anyway"));
    assert_eq!(st.app.screen, Screen::Licence);
    assert!(st.app.tried_anyway);
    let log = log_text(&st);
    assert!(log.contains("continued despite the warning on Check this PC") && log.contains("i5-13400") && log.contains("family 6 model 0xbf"), "{log}");
    let kept = st.app.backend.state(|s| s.hw.continued_despite.clone());
    assert_eq!(kept.len(), 1);
    assert!(kept[0].contains("family 6 model 0xbf"), "{kept:?}");
    st.wait("the licence", |s| matches!(s.licence, Licence::Ready { .. })).unwrap();
    assert!(st.click("Agree"));
    assert_eq!(st.app.screen, Screen::Disk);
    st.wait("the disks", |s| s.disks_loaded).unwrap();
    // the warning is still what the erase question will say
    assert_eq!(st.app.wont_start().map(|w| w.short), Some("macOS most likely doesn’t start on this PC’s processor.".to_string()));
}

/// The sample PC (a Haswell Intel) sees no warning and the plain "Next".
#[test]
fn a_known_processor_sees_no_warning() {
    let mut st = stage("");
    st.wait("the network", |s| s.net.ready()).unwrap();
    assert!(st.click("Begin"));
    st.wait("the hardware check", |s| s.hw.done).unwrap();
    st.settle();
    assert!(st.app.wont_start().is_none());
    assert!(st.widget("Try anyway").is_none());
    assert!(st.click("Next"));
    assert_eq!(st.app.screen, Screen::Licence);
    assert!(st.app.backend.state(|s| s.hw.continued_despite.is_empty()));
}

#[test]
fn a_full_name_the_core_would_refuse_is_refused_on_the_account_screen() {
    let mut st = stage("speed=900");
    to_disk_screen(&mut st);
    assert!(st.click("500 GB Samsung drive"));
    assert!(st.click(ERASE));
    press_install(&mut st);
    st.step_dt(vec![], 2.5);
    st.settle();
    assert!(st.click("Erase and install"));
    assert_eq!(st.app.screen, Screen::Region);
    assert!(st.click("Next"));
    assert_eq!(st.app.screen, Screen::Account);
    assert!(st.click("Full name"));
    // a control character, as a paste could bring one in
    st.type_text("Ada\u{7}");
    assert!(st.click("Password"));
    st.type_text(PASSWORD);
    assert!(st.click("Repeat password"));
    st.type_text(PASSWORD);
    assert!(st.click("Install"));
    assert_eq!(st.app.screen, Screen::Account);
    // counted as the core counts, in characters and not bytes: 81 are one too many, 80 are taken
    assert!(st.click("Full name"));
    st.key(Key::End, 0.05);
    st.key(Key::Backspace, 0.05);
    st.type_text(&"é".repeat(78));
    assert!(st.click("Install"));
    assert_eq!(st.app.screen, Screen::Account);
    assert!(st.click("Full name"));
    st.key(Key::End, 0.05);
    st.key(Key::Backspace, 0.05);
    assert!(st.click("Install"));
    assert_eq!(st.app.screen, Screen::Install);
}

/// Apple's own names are taken in any spelling: the drive does not tell Shared from shared, and the core would stop at the
/// very end.
#[test]
fn a_user_name_macos_has_already_is_refused_on_the_account_screen() {
    let mut st = stage("speed=900");
    to_disk_screen(&mut st);
    confirm_and_fill_account_as(&mut st, "Shared");
    assert_eq!(st.app.screen, Screen::Account);
    assert!(st.click("User name"));
    st.key(Key::End, 0.05);
    st.type_text("1");
    assert!(st.click("Install"));
    assert_eq!(st.app.screen, Screen::Install);
}

fn confirm_and_fill_account_as(st: &mut Stage, user: &str) {
    assert!(st.click("500 GB Samsung drive"));
    assert!(st.click(ERASE));
    press_install(st);
    st.step_dt(vec![], 2.5);
    st.settle();
    assert!(st.click("Erase and install"));
    assert!(st.click("Next"));
    assert!(st.click("User name"));
    st.type_text(user);
    assert!(st.click("Full name"));
    st.type_text("Ada Lovelace");
    assert!(st.click("Password"));
    st.type_text(PASSWORD);
    assert!(st.click("Repeat password"));
    st.type_text(PASSWORD);
    assert!(st.click("Install"));
}

// ---- installing beside other systems, starting over, the log on the stick, a blank USB drive -------------------------

/// A taller window, for the scenarios that list more drives than fit in 800 pixels.
fn tall_stage(scenario: &str) -> Stage {
    let mut st = Stage::new(scenario, 1280, 1600).expect("scenario");
    st.app.backend.send(Cmd::NetAuto);
    st.settle();
    st
}

fn fill_account(st: &mut Stage) {
    assert_eq!(st.app.screen, Screen::Region);
    assert!(st.click("Next"));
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
fn free_space_next_to_windows_is_offered_and_installing_there_erases_nothing() {
    let mut st = stage("speed=900,room");
    to_disk_screen(&mut st);
    assert!(st.click("500 GB Samsung drive"));
    // keeping what is there is the default; erasing is a deliberate second choice
    let place = st.app.chosen_place();
    let Some(Place::Beside(region)) = place else { panic!("expected beside, got {place:?}") };
    assert!(region.gone.is_empty());
    assert!(region.size >= REGION_MIN);
    assert!(st.widget(ERASE).is_some());
    press_install(&mut st);
    let Dialog::Beside(d, r) = st.app.dialog.clone() else { panic!("{:?}", st.app.dialog) };
    assert_eq!((d.id.as_str(), r), ("nvme0n1", region));
    st.step_dt(vec![], 2.5);
    st.settle();
    assert!(st.click("Install next to it"));
    fill_account(&mut st);
    st.wait("the end", |s| s.install.phase != Phase::Running).unwrap();
    let i = st.app.backend.state(|s| s.install.clone());
    assert_eq!(i.phase, Phase::Done, "{:?}", i.failure);
    assert!(matches!(i.place, Place::Beside(_)));
    assert_eq!(st.sim.erased.load(Ordering::SeqCst), 0, "nothing was erased");
    assert_eq!(st.sim.beside.load(Ordering::SeqCst), 1);
    assert!(log_text(&st).contains("installing beside what is on"));
    // the firmware took our entry at the end of its boot order: the Done screen names it in the boot menu
    assert_eq!(i.boot_entry, Some(BootEntry::Listed { number: 4 }));
    assert_eq!(after_beside_text(i.boot_entry.as_ref()), "Everything else on the drive was left as it was. macOS starts now. Later, pick it in your PC’s boot menu (F12 on most PCs). After this, your PC may start macOS first. To keep your other system as the default, put it first in the BIOS boot order.");
}

#[test]
fn the_done_screen_says_what_the_firmware_really_took() {
    for (scenario, expect, never) in [
        ("speed=900,room,bootentry=once", "may be missing there", "Later, pick it in your PC’s boot menu."),
        ("speed=900,room,bootentry=none", "couldn’t tell this PC to open macOS", "macOS starts now"),
    ] {
        let mut st = stage(scenario);
        to_disk_screen(&mut st);
        assert!(st.click("500 GB Samsung drive"));
        press_install(&mut st);
        st.step_dt(vec![], 2.5);
        st.settle();
        assert!(st.click("Install next to it"));
        fill_account(&mut st);
        st.wait("the end", |s| s.install.phase != Phase::Running).unwrap();
        let i = st.app.backend.state(|s| s.install.clone());
        // a firmware that refuses our entry does not fail the installation
        assert_eq!(i.phase, Phase::Done, "{scenario}: {:?}", i.failure);
        let text = after_beside_text(i.boot_entry.as_ref());
        assert!(text.starts_with("Everything else on the drive was left as it was.") && text.contains(expect) && !text.contains(never), "{scenario}: {text}");
        assert!(text.ends_with(anathema_installer::model::AFTER_BESIDE) && !text.contains("always did"), "{scenario}: {text}");
    }
}

#[test]
fn a_place_that_is_gone_after_looking_again_is_never_turned_into_erasing_the_drive() {
    let mut st = stage("speed=900,room");
    to_disk_screen(&mut st);
    assert!(st.click("500 GB Samsung drive"));
    let Some(Place::Beside(region)) = st.app.chosen_place() else { panic!("expected beside") };
    assert!(region.gone.is_empty(), "free space, which costs nothing");
    // the free space that was chosen is not where it was any more (somebody used it, or the drive changed)
    st.app.place = Some(Place::Beside(Region { start: region.start + (1 << 30), ..region }));
    assert_eq!(st.app.chosen_place(), None);
    st.step_dt(vec![], 0.1);
    assert!(st.app.disk_choice.is_none() && st.app.place.is_none(), "the drive is no longer chosen");
    // and "Install…" opens no question at all, least of all the one that erases the whole drive
    st.click("Install…");
    assert!(matches!(st.app.dialog, Dialog::None), "{:?}", st.app.dialog);
}

/// The list on the screen changes the way "Look again" changes it.
fn change_disks(st: &mut Stage, f: impl Fn(&mut Vec<Disk>)) {
    st.app.backend.sh.set(|s| f(&mut s.disks));
    st.step_dt(vec![], 0.1);
}

#[test]
fn a_choice_does_not_survive_a_change_of_the_drive_it_was_made_for() {
    type Change = fn(&mut Vec<Disk>);
    let changes: [(&str, Change); 4] = [
        ("another drive under the same name", |d| d[0].serial = "OTHER".into()),
        ("a section more", |d| {
            let mut p = d[0].parts[3].clone();
            p.number = 9;
            d[0].parts.push(p);
        }),
        ("something in what looked different", |d| d[0].parts[2].fs = "BitLocker".into()),
        ("the drive is gone", |d| {
            d.remove(0);
        }),
    ];
    for (what, change) in changes {
        let mut st = stage("speed=900");
        to_disk_screen(&mut st);
        assert!(st.click("500 GB Samsung drive"));
        assert!(st.click(ERASE));
        assert_eq!(st.app.chosen_place(), Some(Place::Whole));
        change_disks(&mut st, |_| {});
        assert_eq!(st.app.chosen_place(), Some(Place::Whole), "the same list again changes nothing");
        change_disks(&mut st, change);
        assert_eq!((st.app.chosen_place(), st.app.disk_choice.clone()), (None, None), "{what}");
        st.click("Install…");
        assert!(matches!(st.app.dialog, Dialog::None), "{what}");
    }
    // with only one drive left the installer chooses the drive by itself, but not after a choice was dropped
    let mut st = stage("speed=900,room");
    st.wait("the network", |s| s.net.ready()).unwrap();
    to_disk_screen(&mut st);
    assert!(st.click("500 GB Samsung drive"));
    assert!(st.click(ERASE));
    change_disks(&mut st, |d| {
        d.truncate(1);
        d[0].serial = "OTHER".into();
    });
    st.step_dt(vec![], 0.1);
    assert_eq!((st.app.chosen_place(), st.app.disk_choice.clone()), (None, None), "never another place");
}

#[test]
fn erasing_is_never_chosen_beforehand_on_a_drive_that_holds_anything() {
    let mut seen = (0, 0, 0);
    for scenario in ["", "room", "reasons", "unfinished", "damaged", "unrecognised", "blankusb"] {
        let ids: Vec<String> = {
            let mut st = tall_stage(&format!("speed=900,{scenario}"));
            to_disk_screen(&mut st);
            st.app.snap.disks.iter().filter(|d| d.refusal.is_none() || !d.regions().is_empty()).map(|d| d.id.clone()).collect()
        };
        for id in ids {
            let mut st = tall_stage(&format!("speed=900,{scenario}"));
            to_disk_screen(&mut st);
            let d = st.app.snap.disks.iter().find(|d| d.id == id).cloned().unwrap();
            assert!(st.click(&d.friendly()), "{scenario} {id}");
            let install = st.widget("Install…").unwrap().enabled;
            match st.app.chosen_place() {
                Some(Place::Whole) => {
                    assert!(d.holds_nothing() && install, "{scenario} {id}");
                    seen.0 += 1;
                }
                Some(Place::Beside(r)) => {
                    assert!(r.gone.is_empty() && install, "{scenario} {id}");
                    seen.1 += 1;
                }
                Some(Place::Instead(_)) => panic!("{scenario} {id}: deleting is never chosen beforehand"),
                None => {
                    assert!(!install && st.app.place_missing().is_some(), "{scenario} {id}: shut, with the reason beside it");
                    st.click("Install…");
                    st.key(Key::Enter, 0.1);
                    assert!(matches!(st.app.dialog, Dialog::None), "{scenario} {id}");
                    assert!(st.click(ERASE), "{scenario} {id}: and it can be chosen");
                    assert_eq!((st.app.chosen_place(), st.app.place_missing()), (Some(Place::Whole), None));
                    seen.2 += 1;
                }
            }
        }
    }
    assert!(seen.0 >= 4 && seen.1 >= 1 && seen.2 >= 6, "every kind was there: {seen:?}");
}

/// Opens the screen on which sections are marked, for this drive.
fn to_sections(st: &mut Stage, id: &str) -> Disk {
    to_disk_screen(st);
    let d = st.app.snap.disks.iter().find(|d| d.id == id).cloned().unwrap();
    assert!(st.click(&d.friendly()));
    assert!(st.click("Choose partitions…"));
    assert!(!st.widget("Use this plan").unwrap().enabled, "nothing is marked beforehand");
    d
}

fn tick_with(st: &Stage, text: &str) -> String {
    st.app.last_widgets.iter().find(|w| w.kind == "tick" && w.label.contains(text)).map(|w| w.label.clone()).unwrap_or_else(|| panic!("no tick with {text:?}"))
}

#[test]
fn a_section_is_deleted_only_after_the_plan_the_question_and_the_word() {
    let mut st = tall_stage("speed=900,reasons");
    let d = to_sections(&mut st, "nvme0n1");
    // what the PC needs has no tick to press, only its reason
    for text in ["Start-up files (EFI)", "Reserved by Windows", "Windows recovery"] {
        let label = tick_with(&st, text);
        assert!(!st.widget(&label).unwrap().enabled && label.contains("Never touched"), "{label}");
        st.click(&label);
    }
    assert!(st.app.marked.is_empty());
    let locked = tick_with(&st, "BitLocker");
    assert!(locked.contains("we can’t see what’s in it"));
    assert!(st.click(&locked) && st.app.marked == [3]);
    assert!(st.click("Use this plan"));
    let Some(Place::Instead(region)) = st.app.chosen_place() else { panic!("{:?}", st.app.chosen_place()) };
    assert_eq!(region.gone, [3]);
    assert!(tick_with(&st, "Delete ").contains("Everything else on the drive stays as it is"));
    assert_eq!(*st.sim.deleted.lock().unwrap(), Vec::<u32>::new());
    assert!(st.click("Install…"));
    assert!(matches!(&st.app.dialog, Dialog::Replace(x, r) if **x == d && *r == region), "{:?}", st.app.dialog);
    // time alone, Return and half the word are not an answer
    st.step_dt(vec![], 3.0);
    for typed in ["", "delet", "e it"] {
        // Return leaves the field, as in every field
        assert!(st.click("Type “delete” to go on"));
        st.type_text(typed);
        st.key(Key::Enter, 0.1);
        assert!(!st.widget("Delete and install").unwrap().enabled, "{typed}");
        st.click("Delete and install");
        assert!(matches!(st.app.dialog, Dialog::Replace(..)));
    }
    assert!(st.click("Type “delete” to go on"));
    for _ in 0..3 {
        st.key(Key::Backspace, 0.1);
    }
    assert!(!st.widget("Delete and install").unwrap().enabled, "not in the first two seconds after the last key");
    st.step_dt(vec![], 2.5);
    assert!(st.widget("Delete and install").unwrap().enabled);
    // Return in the field still isn't
    st.key(Key::Enter, 0.1);
    assert!(matches!(st.app.dialog, Dialog::Replace(..)));
    st.step_dt(vec![], 2.5);
    assert!(st.click("Delete and install"));
    fill_account(&mut st);
    st.wait("the end", |s| s.install.phase != Phase::Running).unwrap();
    let i = st.app.backend.state(|s| s.install.clone());
    assert_eq!((i.phase, i.place), (Phase::Done, Place::Instead(region)), "{:?}", i.failure);
    assert_eq!(*st.sim.deleted.lock().unwrap(), [3]);
    assert_eq!(st.sim.erased.load(Ordering::SeqCst), 0);
    assert!(log_text(&st).contains("was confirmed on the screen by typing the word"));
}

#[test]
fn sections_that_do_not_touch_or_are_too_small_make_no_place() {
    let mut st = tall_stage("speed=900,room");
    to_disk_screen(&mut st);
    // [efi][root 60 GiB][home 30 GiB][stays][data 200 GiB]
    change_disks(&mut st, |d| {
        let mut p = d[1].parts[1].clone();
        let mut add = |number: u32, start: u64, size: u64, label: &str, kept: bool| {
            (p.number, p.start, p.size, p.label, p.reserved) = (number, start * GIB, size * GIB, label.into(), kept);
            p.clone()
        };
        let parts = [add(2, 1, 60, "root", false), add(3, 61, 30, "home", false), add(4, 91, 1, "boot", true), add(5, 92, 200, "data", false), add(6, 292, 600, "more", false)];
        d[1].parts.truncate(1);
        d[1].parts.extend(parts);
    });
    let d = st.app.snap.disks.iter().find(|d| d.id == "sda").cloned().unwrap();
    assert!(st.click(&d.friendly()) && st.click("Choose partitions…"));
    let press = |st: &mut Stage, name: &str| {
        let l = tick_with(st, name);
        assert!(st.click(&l));
        st.widget("Use this plan").unwrap().enabled
    };
    assert!(!press(&mut st, "Linux “root”"), "too small");
    assert!(!press(&mut st, "Linux “home”"), "both are still too small");
    assert!(!press(&mut st, "Linux “data”"), "boot stays between them");
    press(&mut st, "Linux “root”");
    assert!(press(&mut st, "Linux “home”"), "data alone is enough");
    // going back keeps nothing: no place was chosen
    assert!(st.click("Back"));
    assert_eq!((st.app.screen, st.app.chosen_place()), (Screen::Disk, None));
}

#[test]
fn a_list_that_changes_underneath_ends_the_plan_wherever_it_is() {
    for when in ["marking", "chosen", "asked", "confirmed"] {
        let mut st = tall_stage("speed=900");
        to_sections(&mut st, "nvme0n1");
        let windows = tick_with(&st, "Windows (C:)");
        assert!(st.click(&windows));
        // the same list again is no change
        change_disks(&mut st, |_| {});
        assert_eq!(st.app.marked, [3]);
        let change = |d: &mut Vec<Disk>| d[0].table_id += 1;
        if when != "marking" {
            assert!(st.click("Use this plan"));
        }
        if when == "asked" || when == "confirmed" {
            assert!(st.click("Install…"));
            st.type_text("delete");
            st.step_dt(vec![], 3.0);
        }
        if when == "confirmed" {
            // changed after the last frame: the platform looks again itself
            st.sim.swap_disk();
            assert!(st.click("Delete and install"));
            st.wait("the refusal", |s| s.install.phase == Phase::Failed).unwrap();
        } else {
            change_disks(&mut st, change);
            st.click("Use this plan");
            st.click("Delete and install");
            st.click("Install…");
            assert!(matches!(st.app.dialog, Dialog::None), "{when}: {:?}", st.app.dialog);
            assert_eq!((st.app.chosen_place(), st.app.disk_choice.clone()), (None, None), "{when}");
            assert_eq!(st.app.backend.state(|s| s.install.phase), Phase::Idle, "{when}");
        }
        assert!(st.sim.deleted.lock().unwrap().is_empty(), "{when}");
    }
}

/// Hundreds of clicks and keys at random, everywhere but in the field for the word: nothing is ever deleted or erased
/// that was not asked for in the way it has to be.
#[test]
fn no_run_of_clicks_and_keys_deletes_a_section() {
    let mut seed = 0x1234_5678_9ABC_DEFu64;
    let mut rnd = move |n: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed % n as u64) as usize
    };
    let mut asked = 0;
    for scenario in ["reasons", "room", ""] {
        let mut st = tall_stage(&format!("speed=900,{scenario}"));
        to_disk_screen(&mut st);
        for _ in 0..1500 {
            let names: Vec<String> = st.app.last_widgets.iter().filter(|w| w.enabled && !["Erase and install", "Install next to it", "Erase it", "Shut down", "Restart", "Back", "Anathema"].contains(&w.label.as_str()) && !w.label.starts_with("English")).map(|w| w.label.clone()).collect();
            match rnd(8) {
                0 => st.key([Key::Enter, Key::Space, Key::Tab, Key::Escape][rnd(4)], 0.3),
                1 => st.step_dt(vec![], 2.5),
                _ if !names.is_empty() => {
                    st.click(&names[rnd(names.len())]);
                }
                _ => {}
            }
            asked += matches!(st.app.dialog, Dialog::Replace(..)) as usize;
            if st.app.screen != Screen::Disk {
                break;
            }
        }
        assert!(st.sim.deleted.lock().unwrap().is_empty(), "{scenario}");
    }
    assert!(asked > 3, "the question was reached: {asked}");
}

fn on_page(st: &Stage) -> Vec<String> {
    st.app.last_widgets.iter().filter(|w| w.kind == "tick").map(|w| format!("{}{}", if w.enabled { "" } else { "- " }, w.label)).collect()
}

fn with_change(scenario: &str, f: impl Fn(&mut Vec<Disk>)) -> Stage {
    let mut st = tall_stage(scenario);
    to_disk_screen(&mut st);
    change_disks(&mut st, f);
    st
}

#[test]
fn the_page_of_a_drive_names_every_piece_and_offers_each_way() {
    let mut st = with_change("speed=900,room", |d| {
        let p = &mut d[0].parts[2];
        p.windows = true;
    });
    let d = st.app.snap.disks.iter().find(|d| d.id == "nvme0n1").cloned().unwrap();
    assert!(st.click(&d.friendly()) && st.click("Choose partitions…"));
    let all = on_page(&st);
    for (i, start) in ["- Start-up files (EFI), 105 MB. Needed", "- Reserved by Windows", "Windows (C:), 262 GB. Can be deleted", "Empty space, 236 GB. macOS can go here", "- Windows recovery", "The whole drive."].iter().enumerate() {
        assert!(all[i].starts_with(start), "{i}: {all:?}");
    }
    // the free space was chosen with the drive; one choice takes the other's place
    assert!(matches!(st.app.page_place(&d), Ok(Place::Beside(_))));
    let windows = tick_with(&st, "Windows (C:)");
    assert!(st.click(&windows));
    let Ok(Place::Instead(r)) = st.app.page_place(&d) else { panic!() };
    assert_eq!(r.gone, [3]);
    assert!(st.click("The whole drive. Everything on it is deleted."));
    assert!(st.app.marked.is_empty() && st.app.page_place(&d) == Ok(Place::Whole));
    let empty = tick_with(&st, "Empty space");
    assert!(st.click(&empty) && st.click("Use this plan"));
    assert!(matches!(st.app.chosen_place(), Some(Place::Beside(r)) if r.gone.is_empty()));
    // the whole drive still has its own question
    assert!(st.click("Choose partitions…") && st.click("The whole drive. Everything on it is deleted.") && st.click("Use this plan") && st.click("Install…"));
    assert!(matches!(st.app.dialog, Dialog::Erase(_)));
    assert!(st.sim.deleted.lock().unwrap().is_empty() && st.sim.erased.load(Ordering::SeqCst) == 0);
}

#[test]
fn the_size_is_typed_or_moved_and_stays_within_what_fits() {
    let mut st = with_change("speed=900,room", |_| {});
    let d = st.app.snap.disks.iter().find(|d| d.id == "nvme0n1").cloned().unwrap();
    assert!(st.click(&d.friendly()) && st.click("Choose partitions…") && st.click("Change"));
    assert!(st.click("macOS size"));
    let half = st.app.macos_size.unwrap();
    st.key(Key::ArrowRight, 0.1);
    assert_eq!(st.app.macos_size, Some(half + 1_000_000_000));
    st.key(Key::ArrowLeft, 0.1);
    assert_eq!(st.app.macos_size, Some(half));
    let clear = |st: &mut Stage| {
        assert!(st.click("Size in GB"));
        for _ in 0..4 {
            st.key(Key::Backspace, 0.1);
            st.key(Key::Delete, 0.1);
        }
    };
    for (typed, ok) in [("42", false), ("43", true), ("999", false), ("80", true)] {
        clear(&mut st);
        st.type_text(typed);
        st.settle();
        assert_eq!(st.widget("Done").unwrap().enabled, ok, "{typed}");
    }
    assert!(st.click("Done") && st.click("Use this plan"));
    let l = st.app.chosen_layout().unwrap();
    assert_eq!((l.macos, human_size(l.macos).as_str()), (80_000_000_000 / MIB * MIB, "80 GB"));
}

#[test]
fn a_drive_nothing_can_go_next_to_shows_its_pieces_and_the_reason() {
    let odd: [(&str, fn(&mut Disk), &str); 5] = [
        ("damaged", |d| d.table = GPT_ODD.into(), "damaged or unusual"),
        ("old", |d| d.table = "MBR".into(), "MBR"),
        ("twin", |d| d.twin = true, "same serial number"),
        ("usb", |d| d.bus = Bus::Usb, "inside the PC"),
        ("other", |d| d.bus = Bus::Mmc, "inside the PC"),
    ];
    for (name, change, why) in odd {
        let mut st = with_change("speed=900,room", |d| change(&mut d[0]));
        let d = st.app.snap.disks[0].clone();
        assert!(st.click(&d.friendly()) && st.click("Choose partitions…"), "{name}");
        let all = on_page(&st);
        assert!(all.len() >= 5 && all.iter().all(|l| l.starts_with("- ") || l.starts_with("The whole drive")), "{name}: {all:?}");
        assert!(anathema_installer::say::no_room(&d).unwrap().contains(why), "{name}");
        assert!(!st.widget("Use this plan").unwrap().enabled);
    }
    // one that can't be used at all isn't opened
    let mut st = with_change("speed=900,reasons", |_| {});
    let d = st.app.snap.disks.iter().find(|d| d.refusal == Some(Refusal::Sector(4096))).cloned().unwrap();
    st.click(&d.friendly());
    assert_eq!(st.app.chosen_disk(), None);
}

#[test]
fn an_installation_that_was_cut_off_while_deleting_says_so() {
    let mut st = with_change("speed=900", |d| {
        let p = &mut d[0].parts[2];
        (p.fs, p.label, p.given_up) = (String::new(), String::new(), true);
    });
    let d = st.app.snap.disks[0].clone();
    assert!(anathema_installer::say::cut_off(&d).unwrap().contains("Everything else on the drive is as it was"));
    assert!(st.click(&d.friendly()) && st.click("Choose partitions…"));
    let again = tick_with(&st, "Deleted, not finished");
    assert!(st.click(&again) && st.click("Use this plan") && st.click("Install…"));
    assert!(matches!(st.app.dialog, Dialog::Replace(..)), "it still asks for the word");
}

#[test]
fn a_sleeping_windows_keeps_what_it_may_use_from_being_deleted() {
    let how = "Start Windows, hold Shift, and choose Shut down. Then start this installer again.";
    // on the first drive a Windows sleeps; the second has a data partition of it
    let sleep = |d: &mut Vec<Disk>| {
        d[0].parts[2].asleep = true;
        d[1].asleep_elsewhere = true;
        (d[1].parts[1].fs, d[1].parts[1].label) = ("NTFS".into(), "Games".into());
    };
    let mut st = with_change("speed=900,room", sleep);
    let other = st.app.snap.disks.iter().find(|d| d.id == "sda").cloned().unwrap();
    assert!(st.click(&other.friendly()));
    let whole = tick_with(&st, "Erase the whole drive. Not possible yet");
    assert!(whole.contains(how) && !st.widget(&whole).unwrap().enabled);
    assert!(st.click("Choose partitions…"));
    let games = tick_with(&st, "Games");
    assert!(games.contains(how) && !st.widget(&games).unwrap().enabled, "{games}");
    st.app.marked = vec![2];
    st.settle();
    assert!(!st.widget("Use this plan").unwrap().enabled);
    // its own drive: the empty space can be used, with a word about it; the Windows itself can go
    assert!(st.click("Back"));
    let own = st.app.snap.disks.iter().find(|d| d.id == "nvme0n1").cloned().unwrap();
    assert!(st.click(&own.friendly()) && matches!(st.app.chosen_place(), Some(Place::Beside(_))));
    assert!(anathema_installer::say::sleeping(&st.app.snap.disks, &own, &[]).unwrap().contains(how));
    assert!(st.click("Install…") && matches!(st.app.dialog, Dialog::Beside(..)));
    assert_eq!(anathema_installer::say::sleeping(&st.app.snap.disks, &own, &[3]), None);
}

#[test]
fn a_drive_with_128_partitions_is_shown_and_scrolls() {
    let mut st = with_change("speed=900", |d| {
        let p = d[0].parts[2].clone();
        d[0].parts = (1..=128).map(|n| Part { number: n, start: n as u64 * 3 * GIB, size: 3 * GIB, label: format!("P{n}"), ..p.clone() }).collect();
    });
    let d = st.app.snap.disks[0].clone();
    assert!(st.click(&d.friendly()) && st.click("Choose partitions…"));
    assert_eq!(st.app.page_place(&d), Err(anathema_installer::offer::NoPlan::Nothing));
    st.app.marked = (1..=2).collect();
    assert!(st.app.page_place(&d).is_err());
}

#[test]
fn a_copy_of_the_drive_is_pointed_out() {
    let mut st = tall_stage("speed=900");
    to_disk_screen(&mut st);
    assert!(anathema_installer::say::copies(&st.app.snap.disks, &st.app.snap.disks[0]).is_none(), "drives without an id are not copies of each other");
    change_disks(&mut st, |d| {
        d[0].guid = "A".into();
        d[1].guid = "A".into();
        d[2].guid = "B".into();
    });
    let say = |st: &Stage, i: usize| anathema_installer::say::copies(&st.app.snap.disks, &st.app.snap.disks[i]);
    assert!(say(&st, 0).unwrap().contains("D1A7C4") && say(&st, 1).unwrap().contains("512345") && say(&st, 2).is_none(), "{:?}", say(&st, 0));
}

#[test]
fn an_empty_section_is_offered_but_not_chosen_beforehand() {
    let mut st = stage("speed=900");
    to_disk_screen(&mut st);
    change_disks(&mut st, |d| {
        let p = &mut d[0].parts[2];
        (p.fs, p.label, p.blank) = (String::new(), String::new(), true);
    });
    assert!(st.click("500 GB Samsung drive"));
    assert_eq!(st.app.chosen_place(), None);
    let label = st.app.last_widgets.iter().find(|w| w.label.contains("in the empty partition of")).map(|w| w.label.clone()).unwrap();
    assert!(st.click(&label));
    let Some(Place::Beside(r)) = st.app.chosen_place() else { panic!() };
    assert_eq!(r.gone, [3]);
}

#[test]
fn the_whole_drive_is_still_a_choice_and_asks_its_own_question() {
    let mut st = stage("speed=900,room");
    to_disk_screen(&mut st);
    assert!(st.click("500 GB Samsung drive"));
    assert!(st.click(ERASE));
    assert_eq!(st.app.chosen_place(), Some(Place::Whole));
    press_install(&mut st);
    assert!(matches!(st.app.dialog, Dialog::Erase(_)));
}

#[test]
fn a_drive_without_enough_free_space_is_only_offered_as_a_whole_drive() {
    let mut st = stage("speed=900");
    to_disk_screen(&mut st);
    assert!(st.click("500 GB Samsung drive"));
    assert_eq!(st.app.chosen_place(), None, "nothing is ticked");
    assert!(!st.widget("Install…").unwrap().enabled);
    // both ways are on the screen, so that nobody has to guess that the other one exists; only one can be taken
    let grey: Vec<String> = st.app.last_widgets.iter().filter(|w| w.label.starts_with("Put macOS next to Windows and keep everything. Not possible yet") && !w.enabled).map(|w| w.label.clone()).collect();
    assert_eq!(grey.len(), 1);
    st.click(&grey[0]);
    assert_eq!(st.app.chosen_place(), None, "a click on the grey line changes nothing");
    assert!(st.click(ERASE));
    press_install(&mut st);
    assert!(matches!(st.app.dialog, Dialog::Erase(_)));
}

#[test]
fn the_way_to_make_room_is_one_click_away_and_names_the_number() {
    let mut st = tall_stage("speed=900,reasons");
    to_disk_screen(&mut st);
    let windows = st.app.snap.disks.iter().find(|d| d.id == "nvme0n1").cloned().unwrap();
    assert!(st.click(&windows.friendly()));
    assert!(st.click("How to make room…"));
    let Dialog::Room(d) = st.app.dialog.clone() else { panic!("{:?}", st.app.dialog) };
    assert_eq!(d.id, "nvme0n1");
    let steps = anathema_installer::say::steps(&d);
    assert!(steps[0].0.contains("BitLocker"), "{steps:?}");
    assert!(st.click("Close"));
    assert!(matches!(st.app.dialog, Dialog::None));
    // every drive has something to say: a place next to what is there, the reason there is none, or nothing to keep
    for d in &st.app.snap.disks {
        assert!(!d.regions().is_empty() || anathema_installer::say::no_room(d).is_some() || d.parts.is_empty(), "{}", d.model);
    }
}

#[test]
fn an_unfinished_installation_can_be_erased_after_a_confirmation_and_nothing_else_is() {
    let mut st = tall_stage("speed=900,unfinished");
    to_disk_screen(&mut st);
    let unfinished: Vec<String> = st.app.snap.disks.iter().filter(|d| d.is_unfinished()).map(|d| d.id.clone()).collect();
    assert_eq!(unfinished, vec!["sdb"], "only the drive that holds nothing but our own partitions");
    assert!(st.click("Start over…"));
    let Dialog::StartOver(d) = st.app.dialog.clone() else { panic!("{:?}", st.app.dialog) };
    assert_eq!(d.id, "sdb");
    // the answer is not taken at once
    assert!(st.click("Erase it"));
    assert_eq!(st.sim.unfinished_erased.load(Ordering::SeqCst), 0, "a click straight after the question opens is not an answer");
    st.step_dt(vec![], 2.5);
    st.settle();
    assert!(st.click("Erase it"));
    st.wait("the erase", |s| matches!(s.start_over, StartOver::Done(_) | StartOver::Failed(..))).unwrap();
    assert_eq!(st.app.backend.state(|s| s.start_over.clone()), StartOver::Done("sdb".into()));
    assert_eq!(st.sim.unfinished_erased.load(Ordering::SeqCst), 1);
    assert_eq!(st.sim.erased.load(Ordering::SeqCst), 0, "no whole-drive erase happened");
    assert!(st.app.power_question().starts_with("What the installer already changed"), "{}", st.app.power_question());
    assert!(log_text(&st).contains("erasing the unfinished installation on"));
}

#[test]
fn a_finished_installation_with_a_damaged_boot_partition_is_not_called_unfinished() {
    let mut st = tall_stage("speed=900,damaged");
    to_disk_screen(&mut st);
    assert!(st.widget("Start over…").is_none());
    let d = st.app.snap.disks.iter().find(|d| d.id == "sdb").cloned().unwrap();
    assert!(d.looks_damaged() && !d.is_unfinished(), "the card says so (screen 20i)");
    // erasing the whole drive is still possible, and the question says that somebody's macOS goes
    let lost = anathema_installer::screens::what_is_lost(&d).join(" ");
    assert!(lost.contains("macOS, and everything stored in it") && !lost.contains("never finished"), "{lost}");
}

#[test]
fn a_drive_with_unrecognised_data_is_not_called_empty_and_can_still_be_erased_after_the_question() {
    use anathema_installer::screens::{contents, what_is_lost, UNRECOGNISED};
    let of = |scenario: &str| {
        let mut st = tall_stage(scenario);
        to_disk_screen(&mut st);
        let d = st.app.snap.disks.iter().find(|d| d.id == "sdb").cloned().unwrap();
        (st, d)
    };
    let (_, empty) = of("speed=900");
    assert_eq!(contents(&empty), "Empty");
    assert!(what_is_lost(&empty).is_empty());
    let (mut st, d) = of("speed=900,unrecognised");
    assert_eq!(contents(&d), UNRECOGNISED);
    assert!(what_is_lost(&d)[0].contains("may be encrypted"));
    assert!(st.click(&d.friendly()));
    assert_eq!(st.app.chosen_place(), None);
    assert!(st.click(ERASE));
    st.step_dt(vec![], 0.1);
    press_install(&mut st);
    assert!(matches!(st.app.dialog, Dialog::Erase(_)), "{:?}", st.app.dialog);
}

#[test]
fn only_a_blank_usb_drive_is_a_target_and_the_installer_stick_never() {
    let mut st = tall_stage("speed=900,blankusb");
    to_disk_screen(&mut st);
    let by = |id: &str| st.app.snap.disks.iter().find(|d| d.id == id).cloned().unwrap();
    assert_eq!(by("sde").refusal, None, "an empty USB drive is allowed");
    assert_eq!(by("sdd").refusal, Some(Refusal::BootMedium), "the stick the installer started from never is");
    assert!(st.click("128 GB Kingston USB drive"));
    assert_eq!(st.app.chosen_place(), Some(Place::Whole));
    press_install(&mut st);
    assert!(matches!(st.app.dialog, Dialog::Erase(_)));
}

#[test]
fn the_log_is_copied_to_the_stick_when_it_ends_and_has_no_password_in_it() {
    let mut st = stage("speed=900");
    to_disk_screen(&mut st);
    confirm_and_fill_account(&mut st);
    st.wait("the end", |s| s.install.phase != Phase::Running).unwrap();
    st.wait("the copy", |s| s.install.log_copy.is_some()).unwrap();
    let saved = st.sim.saved_logs.lock().unwrap().clone();
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0].0, "done");
    assert!(saved[0].1.contains("installation finished"), "the log of the whole installation");
    assert!(!saved[0].1.contains(PASSWORD), "no password in it");
    let i = st.app.backend.state(|s| s.install.clone());
    assert!(matches!(i.log_copy, Some(Ok(ref name)) if name.ends_with("-done.log")), "{:?}", i.log_copy);
}

#[test]
fn a_stopped_installation_also_leaves_its_log_on_the_stick() {
    let mut st = stage("speed=4");
    to_disk_screen(&mut st);
    confirm_and_fill_account(&mut st);
    open_stop_question(&mut st);
    assert!(st.click("Stop"));
    st.wait("the stop", |s| s.install.phase == Phase::Stopped).unwrap();
    assert!(st.app.stopped_note().starts_with("The drive was erased") && st.app.power_question().starts_with("The drive was erased"));
    st.wait("the copy", |s| s.install.log_copy.is_some()).unwrap();
    let saved = st.sim.saved_logs.lock().unwrap().clone();
    assert_eq!(saved.iter().map(|s| s.0.as_str()).collect::<Vec<_>>(), vec!["stopped"]);
    assert!(!saved[0].1.contains(PASSWORD));
}

#[test]
fn a_pc_without_a_stick_finishes_all_the_same() {
    let mut st = stage("speed=900,nostick");
    to_disk_screen(&mut st);
    confirm_and_fill_account(&mut st);
    st.wait("the end", |s| s.install.phase != Phase::Running).unwrap();
    st.wait("the copy attempt", |s| s.install.log_copy.is_some()).unwrap();
    let i = st.app.backend.state(|s| s.install.clone());
    assert_eq!(i.phase, Phase::Done);
    assert!(matches!(i.log_copy, Some(Err(_))));
    assert!(log_text(&st).contains("the log could not be copied to the installer's USB drive"));
}

/// Somebody who presses the button slowly, or a PC that takes a second to draw a picture: it is a press all the same.
#[test]
fn a_button_held_down_for_a_while_is_still_pressed() {
    let mut st = stage("speed=900");
    to_disk_screen(&mut st);
    assert!(st.click("500 GB Samsung drive"));
    assert!(st.click(ERASE));
    press_install(&mut st);
    st.step_dt(vec![], 2.5);
    st.settle();
    let w = st.widget("Erase and install").unwrap();
    let p = egui::pos2((w.x + w.w / 2.0) / st.ppp, (w.y + w.h / 2.0) / st.ppp);
    st.click_at(p, 1.5);
    assert_eq!(st.app.screen, Screen::Region);
}

/// The line about the download changes its words while somebody fills in the fields under it. A field that moves away from
/// under the mouse sends the password into another one.
#[test]
fn the_login_fields_stay_where_they_are_while_the_download_goes_on() {
    for (scenario, w, h) in [("speed=300", 1280, 800), ("speed=300", 1024, 768), ("media,speed=300", 1280, 800), ("media,speed=300", 1024, 768)] {
        let mut st = Stage::new(scenario, w, h).expect("scenario");
        st.app.backend.send(Cmd::NetAuto);
        st.settle();
        to_disk_screen(&mut st);
        assert!(st.click("500 GB Samsung drive"));
        assert!(st.click(ERASE));
        press_install(&mut st);
        st.step_dt(vec![], 2.5);
        st.settle();
        assert!(st.click("Erase and install"));
        assert!(st.click("Next"));
        let at = |st: &Stage| st.widget("Password").map(|w| (w.x, w.y)).expect("the password field");
        let (first, mut looks) = (at(&st), 0);
        let done = |s: &State| s.install.stages.iter().any(|s| s.id == "download" && s.state == StageState::Done);
        while !st.app.backend.state(done) {
            assert_ne!(st.app.backend.state(|s| s.install.phase), Phase::Failed);
            st.step_dt(vec![], 0.05);
            assert_eq!(at(&st), first, "{scenario} {w}x{h}: moved after {looks} pictures");
            looks += 1;
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        st.settle();
        assert_eq!(at(&st), first, "{scenario} {w}x{h}: moved at the end");
    }
}

/// The USB drive has a copy of macOS: a PC with no network at all installs from it.
#[test]
fn a_copy_on_the_usb_drive_installs_without_a_network() {
    let mut st = stage("net=none,media,speed=900");
    st.wait("the network attempt", |s| s.net.phase == NetPhase::Offline && !s.net.wifi.scanning).unwrap();
    assert!(st.click("Begin"));
    assert_eq!(st.app.screen, Screen::Network);
    assert!(st.widget(anathema_installer::screens::OFFLINE_OK).is_some());
    assert_eq!(st.app.headline(), "Internet is optional.");
    assert!(st.widget("Next").unwrap().enabled);
    assert!(st.click("Next"));
    st.wait("the hardware check", |s| s.hw.done).unwrap();
    assert!(st.click("Next"));
    st.wait("the licence", |s| matches!(s.licence, Licence::Ready { .. })).unwrap();
    assert!(st.click("Agree"));
    st.wait("the disks", |s| s.disks_loaded).unwrap();
    // the drive it started from is still no target
    assert!(st.app.backend.state(|s| s.disks.iter().any(|d| d.refusal == Some(Refusal::BootMedium))));
    confirm_and_fill_account(&mut st);
    st.wait("the end", |s| s.install.phase != Phase::Running).unwrap();
    let i = st.app.backend.state(|s| s.install.clone());
    assert_eq!(i.phase, Phase::Done, "{:?}", i.failure);
    let log = log_text(&st);
    // both fetches were given the drive: the licence preview and the installation's
    assert_eq!(log.matches("fake core: taking macOS from /dev/sim-usb").count(), 2, "{log}");
    assert!(log.contains("--accept-license --license-sha256") && log.contains("--media /dev/sim-usb"), "{log}");
    assert!(log.contains("stage: Copying macOS from the USB drive…"), "{log}");
    assert_eq!(i.stages.iter().find(|s| s.id == "download").unwrap().title, "Copying macOS from the USB drive…");
}

#[test]
fn without_a_copy_the_network_is_still_needed() {
    let mut st = stage("net=none,speed=900");
    st.wait("the network attempt", |s| s.net.phase == NetPhase::Offline && !s.net.wifi.scanning).unwrap();
    assert!(st.click("Begin"));
    assert_eq!(st.app.screen, Screen::Network);
    assert!(st.widget(anathema_installer::screens::OFFLINE_OK).is_none());
    assert_eq!(st.app.headline(), "Get online.");
    assert!(!st.widget("Next").unwrap().enabled);
}

/// With a connection the network screen is passed over as ever, and the drive is used all the same.
#[test]
fn a_connected_pc_still_copies_from_the_drive() {
    let mut st = stage("media,speed=900");
    to_disk_screen(&mut st);
    confirm_and_fill_account(&mut st);
    st.wait("the end", |s| s.install.phase != Phase::Running).unwrap();
    assert_eq!(st.app.backend.state(|s| s.install.phase), Phase::Done);
    assert!(log_text(&st).contains("--media /dev/sim-usb"));
}

/// The core's plain failure says nothing about the network: without one, "try again" alone would go round in circles.
#[test]
fn an_unexplained_failure_without_a_network_asks_for_one() {
    use anathema_installer::screens::offline_retry;
    let f = |code: &str| Failure { code: code.into(), ..Default::default() };
    assert!(offline_retry(Some(&f("failed"))).unwrap().contains("Ethernet"));
    assert!(offline_retry(Some(&f("space"))).is_none());
    assert!(offline_retry(Some(&f("media"))).is_none(), "that one says it already");
}
/// The answers of a question must not move under the pointer: they are where they will be from the second frame on.
#[test]
fn the_answers_of_a_question_stand_still() {
    for (scenario, erase, answer) in [("speed=900", true, "Erase and install"), ("speed=900,room", false, "Install next to it")] {
        for (w, h) in [(1280, 800), (1024, 600)] {
            let mut st = Stage::new(scenario, w, h).expect("scenario");
            st.app.backend.send(Cmd::NetAuto);
            st.settle();
            to_disk_screen(&mut st);
            let d = st.app.snap.disks[0].clone();
            // on the small screen the choices are further down than a click reaches
            st.app.disk_choice = Some(d.id.clone());
            st.app.place_on = Some(d.clone());
            st.app.place = Some(if erase { Place::Whole } else { Place::Beside(d.regions().remove(0)) });
            st.settle();
            assert!(st.click("Install…"), "{answer} {w}x{h}");
            let at = |st: &Stage| st.widget(answer).map(|x| (x.x, x.y)).unwrap();
            let first = at(&st);
            for _ in 0..6 {
                st.step_dt(vec![], 0.1);
                assert_eq!(at(&st), first, "{answer} {w}x{h}");
            }
            assert!(first.1 + 44.0 < h as f32, "{answer} is on the screen at {w}x{h}");
        }
    }
}

/// B7: the partitions were made, then the installation failed. "Try again" finds the place taken by them: nothing about
/// an erased drive, and the way on.
#[test]
fn trying_again_beside_another_system_says_what_is_so() {
    use anathema_installer::gpt::{NAME_BUILD, NAME_ESP, NAME_MACOS};
    use anathema_installer::screens::failure_words;
    let mut st = tall_stage("speed=900,room,prepare=late");
    to_disk_screen(&mut st);
    let d = st.app.snap.disks.iter().find(|d| d.id == "nvme0n1").cloned().unwrap();
    assert!(st.click(&d.friendly()) && st.click("Install…"));
    st.step_dt(vec![], 2.5);
    assert!(st.click("Install next to it"));
    st.wait("the failure", |s| s.install.phase == Phase::Failed).unwrap();
    let r = d.regions().remove(0);
    let ours = |number, start, size, kind: &str, name: &str, fs: &str| Part { number, start, size, kind: kind.into(), name: name.into(), fs: fs.into(), label: String::new(), reserved: false, windows: false, ..d.parts[2].clone() };
    *st.sim.made.lock().unwrap() = vec![ours(5, r.start, GIB, "Linux filesystem", NAME_ESP, "FAT32"), ours(6, r.start + GIB, 90 * GIB, "Linux filesystem", NAME_MACOS, ""), ours(7, r.start + 91 * GIB, r.size - 91 * GIB, "Encrypted Linux", NAME_BUILD, "")];
    st.app.backend.send(Cmd::InstallRetry);
    st.wait("the second failure", |s| s.install.phase == Phase::Failed && s.install.failure.as_ref().is_some_and(|f| f.code.starts_with("prepare-"))).unwrap();
    let f = st.app.backend.state(|s| s.install.failure.clone());
    let (title, text, button, _) = failure_words(f.as_ref());
    assert!(!format!("{title} {text}").contains("erased") && text.contains("Start over") && button == "Choose the drive again", "{title} {text}");
    st.app.screen = Screen::Install;
    st.settle();
    assert!(st.click("Choose the drive again"));
    st.wait("the disks", |s| s.disks.iter().any(|d| d.stopped_beside())).unwrap();
    st.settle();
    assert!(st.widget("Start over…").is_some());
}

/// B6: what the writer refuses isn't offered. (That the list and the writer judge a table alike is tested in target.rs.)
#[test]
fn a_table_the_writer_refuses_is_not_offered() {
    let mut st = with_change("speed=900,room", |d| d[0].table = GPT_ODD.into());
    let d = st.app.snap.disks[0].clone();
    assert!(d.regions().is_empty() && st.click(&d.friendly()));
    assert_eq!(st.app.chosen_place(), None);
}

/// With another system in the PC the person says which one starts, before the last confirmation, and the Done screen
/// says what the PC kept of it.
#[test]
fn another_system_is_named_and_the_person_chooses_which_one_starts() {
    for (pick_mac, never) in [(false, "starts when you turn on this PC. For Windows"), (true, "as before")] {
        let mut st = stage("speed=900,room,other");
        to_disk_screen(&mut st);
        assert!(st.click("500 GB Samsung drive"));
        st.wait("the look for other systems", |s| matches!(s.other, anathema_installer::model::OtherSystem::Named { .. })).unwrap();
        st.settle();
        press_install(&mut st);
        assert!(matches!(st.app.dialog, Dialog::Which(_)), "{:?}", st.app.dialog);
        assert_eq!(st.app.start_choice, anathema_installer::model::Start::Other, "keeping what starts today is preselected");
        if pick_mac {
            assert!(st.click("macOS. Pick Windows on Samsung SSD 870 in the boot menu when you want it."));
        }
        assert!(st.click("Continue"));
        assert!(matches!(st.app.dialog, Dialog::Beside(..)), "{:?}", st.app.dialog);
        st.step_dt(vec![], 2.5);
        st.settle();
        assert!(st.click("Install next to it"));
        fill_account(&mut st);
        st.wait("the end", |s| s.install.phase != Phase::Running).unwrap();
        let i = st.app.backend.state(|s| s.install.clone());
        let o = i.outcome.expect("an outcome");
        assert_eq!(o.asked == anathema_installer::model::Start::MacOs, pick_mac);
        let first = anathema_installer::model::installed_other_first(&o, "HP");
        assert_eq!(first.is_some(), !pick_mac, "its own words only where the other system still starts first");
        let said = first.unwrap_or_else(|| anathema_installer::model::start_text(&o, "HP"));
        assert!(said.contains("press Esc, then F9") && !said.contains(never), "{said}");
        if !pick_mac {
            assert!(said.starts_with("When you restart, this PC starts Windows on Samsung SSD 870, as before. To start macOS: turn on the PC, press Esc, then F9, choose Anathema, and then choose macOS before the five seconds are over."), "{said}");
        }
        assert_eq!(said.contains("If your PC starts Windows on Samsung SSD 870 anyway"), pick_mac, "only with macOS first: {said}");
    }
}

#[test]
fn a_copy_of_the_chosen_drive_is_pointed_out() {
    use anathema_installer::say::copies;
    let mut st = stage("speed=900");
    to_disk_screen(&mut st);
    let all = st.app.snap.disks.clone();
    assert!(all.iter().all(|d| copies(&all, d).is_none()), "drives without an id are not copies of each other");
    st.app.backend.sh.set(|s| s.disks.iter_mut().take(2).for_each(|d| d.guid = "A".into()));
    st.settle();
    let all = st.app.snap.disks.clone();
    assert!(copies(&all, &all[0]).unwrap().contains("D1A7C4") && copies(&all, &all[1]).unwrap().contains("512345") && copies(&all, &all[2]).is_none());
}

/// Deleting beside another system: the person says which one starts, then gets the question with the word, and it says
/// what starts afterwards.
#[test]
fn deleting_beside_another_system_asks_which_starts_and_then_for_the_word() {
    let mut st = tall_stage("speed=900,reasons,other");
    to_sections(&mut st, "nvme0n1");
    let locked = tick_with(&st, "BitLocker");
    assert!(st.click(&locked) && st.click("Use this plan"));
    st.wait("the look for other systems", |s| matches!(s.other, anathema_installer::model::OtherSystem::Named { .. })).unwrap();
    st.settle();
    assert!(st.click("Install…"));
    assert!(matches!(st.app.dialog, Dialog::Which(_)), "{:?}", st.app.dialog);
    assert!(st.click("Continue"));
    assert!(matches!(st.app.dialog, Dialog::Replace(..)), "{:?}", st.app.dialog);
    st.step_dt(vec![], 2.5);
    assert!(!st.widget("Delete and install").unwrap().enabled, "the word is still asked for");
    assert!(st.click("Type “delete” to go on"));
    st.type_text("delete");
    st.step_dt(vec![], 2.5);
    assert!(st.click("Delete and install"));
    assert_eq!(st.app.screen, Screen::Region);
}

/// From the disk screen to the region page.
fn to_region_page(st: &mut Stage) {
    to_disk_screen(st);
    assert!(st.click("500 GB Samsung drive"));
    assert!(st.click(ERASE));
    press_install(st);
    st.step_dt(vec![], 2.5);
    assert!(st.click("Erase and install"));
    assert_eq!(st.app.screen, Screen::Region);
}

fn finish_login(st: &mut Stage) {
    assert!(st.click("Full name"));
    st.type_text("Ada Lovelace");
    assert!(st.click("Password"));
    st.type_text(PASSWORD);
    assert!(st.click("Repeat password"));
    st.type_text(PASSWORD);
    assert!(st.click("Install"));
}

#[test]
fn a_person_can_simply_go_on_and_the_guess_reaches_the_engine() {
    let mut st = stage("speed=900");
    to_region_page(&mut st);
    for said in ["Time zone: New York, United States", "Region: United States", "Language: English"] {
        assert!(st.widget(said).is_some(), "{said}");
    }
    // Return is enough
    st.key(Key::Enter, 0.05);
    assert_eq!(st.app.screen, Screen::Account);
    finish_login(&mut st);
    st.wait("the end", |s| s.install.phase != Phase::Running).unwrap();
    let log = log_text(&st);
    assert!(log.contains("--timezone America/New_York --region US --language en"), "{log}");
}

#[test]
fn the_zone_of_the_other_system_is_the_first_guess() {
    let mut st = stage("speed=900,zone=W. Europe Standard Time");
    to_region_page(&mut st);
    assert!(st.widget("Time zone: Berlin, Germany").is_some());
    assert!(st.widget("Region: Germany").is_some());
    // the keyboard is still the U.S. one, so the language is English
    assert!(st.widget("Language: English").is_some());
}

#[test]
fn zone_region_and_language_are_searched_and_chosen_by_keyboard() {
    let mut st = stage("speed=900");
    to_region_page(&mut st);
    for (link, typed, said) in [
        ("Change the time zone", "sydney", "Time zone: Sydney, Australia"),
        ("Change the region", "united king", "Region: United Kingdom"),
        ("Change the language", "deutsch", "Language: German (Deutsch)"),
    ] {
        assert!(st.click(link), "{link}");
        st.settle();
        st.type_text(typed);
        st.key(Key::Enter, 0.05);
        st.settle();
        assert_eq!(st.app.dialog, Dialog::None, "{link}");
        assert_eq!(st.app.screen, Screen::Region, "Return in the list does not leave the page");
        assert!(st.widget(said).is_some(), "{said}");
    }
    // a row is clicked too, and Escape changes nothing
    assert!(st.click("Change the time zone"));
    st.settle();
    st.type_text("tokyo");
    assert!(st.click("Tokyo, Japan"));
    assert!(st.widget("Time zone: Tokyo, Japan").is_some());
    assert!(st.click("Change the time zone"));
    st.settle();
    st.key(Key::Escape, 0.05);
    assert!(st.widget("Time zone: Tokyo, Japan").is_some());
    // the region that was chosen stays when the zone changes
    assert!(st.widget("Region: United Kingdom").is_some());
    assert!(st.click("Next"));
    assert!(st.click("Back"));
    assert_eq!(st.app.screen, Screen::Region);
    assert!(st.click("Next"));
    finish_login(&mut st);
    st.wait("the end", |s| s.install.phase != Phase::Running).unwrap();
    assert!(log_text(&st).contains("--timezone Asia/Tokyo --region GB --language de"), "{}", log_text(&st));
}

#[test]
fn a_zone_chosen_by_hand_takes_the_region_with_it() {
    let mut st = stage("speed=900");
    to_region_page(&mut st);
    assert!(st.click("Change the time zone"));
    st.settle();
    st.type_text("paris");
    st.key(Key::Enter, 0.05);
    st.settle();
    assert!(st.widget("Region: France").is_some());
}

#[test]
fn the_list_is_walked_with_the_arrow_keys() {
    let mut st = stage("speed=900");
    to_region_page(&mut st);
    assert!(st.click("Change the region"));
    st.settle();
    st.type_text("united");
    // "United Arab Emirates", then the one below it
    st.key(Key::ArrowDown, 0.05);
    st.key(Key::Enter, 0.05);
    st.settle();
    assert!(st.widget("Region: United Kingdom").is_some());
    // opened again with nothing typed, the arrows start at what is chosen
    assert!(st.click("Change the region"));
    st.settle();
    st.key(Key::ArrowDown, 0.05);
    st.key(Key::Enter, 0.05);
    st.settle();
    assert!(st.widget("Region: United States").is_some());
}

/// People with macOS make a new stick to update it: nothing on that drive is chosen for them to erase, it is said what
/// installing does, and changing what starts first is a button right there.
#[test]
fn a_drive_with_macos_says_so_and_erasing_it_is_never_chosen_for_the_person() {
    let mut st = stage("speed=900,installed");
    to_disk_screen(&mut st);
    st.settle();
    assert!(st.widget(anathema_installer::screens::HAS_MACOS).is_some());
    let button = st.widget("Change which system starts first…").expect("the button");
    assert_eq!(button.kind, "button");
    assert!(st.click("2 TB Western Digital drive"));
    st.settle();
    assert_eq!(st.app.chosen_place(), None, "erasing is not chosen by itself");
    assert!(!st.widget("Install…").unwrap().enabled);
    assert!(st.click("Change which system starts first…"));
    assert!(matches!(st.app.dialog, Dialog::PutFirst(_)));
}

#[test]
fn a_drive_without_macos_says_nothing_about_one() {
    let mut st = stage("speed=900");
    to_disk_screen(&mut st);
    st.settle();
    assert!(st.widget(anathema_installer::screens::HAS_MACOS).is_none());
}
