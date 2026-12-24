//! The screens, in the order the user meets them. Each says one thing and asks for at most one decision.
//! Everything people read is set in Piazzolla, headlines in Garamond (theme.rs); wording
//! follows apps/shared/DESIGN.md sections 6 and 7 wherever it has the words ("drive", never "disk" or "stick").

use crate::app::{bullet, Act, App, Dialog, Foot, NetView, Screen};
use crate::backend::Cmd;
use crate::model::*;
use crate::theme::*;
use crate::widgets::{self as w, Btn, Field, Mark, Tone};
use crate::app::Pick;
use crate::region::{self, RegionChoice};
use egui::{pos2, vec2, Align, Layout, Rect, Sense, Stroke, StrokeKind, Ui};

/// The separator of compound lines: two spaces, a slash, two spaces.
const SEP: &str = "  /  ";

impl App {
    pub fn headline(&self) -> &'static str {
        match self.screen {
            Screen::Welcome => "macOS 27, on a PC.",
            Screen::Network if self.snap.media.is_some() && !self.snap.net.ready() => "Internet is optional.",
            Screen::Network => "Get online.",
            Screen::ThisPc => "Will it run here?",
            Screen::Licence => "Apple’s terms.",
            Screen::Disk => "Choose a drive.",
            Screen::Region => "Where are you?",
            Screen::Account => "Choose a login.",
            Screen::Install => match self.snap.install.phase {
                Phase::Failed => "It stopped.",
                Phase::Stopped => "Stopped.",
                _ => "Installing macOS.",
            },
            Screen::Done => "Ready to start.",
        }
    }

    pub(crate) fn foot(&self) -> Foot {
        let s = &self.snap;
        match self.screen {
            Screen::Welcome => Foot::default().link("Known limitations", Act::Limits).button(Btn::Primary, "Begin", true, Act::Next),
            Screen::Network => match &self.net_view {
                NetView::Manual => Foot::default().back(true).button(Btn::Primary, "Use these settings", true, Act::NetApplyManual),
                NetView::Password(net) => {
                    let ok = self.wifi_password.chars().count() >= if net.security == WifiSecurity::Wep { 5 } else { 8 };
                    Foot::default().back(true).button(Btn::Primary, "Join", ok && s.net.wifi.joining.is_none(), Act::NetJoin)
                }
                NetView::Hidden => {
                    let ok = !self.hidden_ssid.trim().is_empty() && (self.wifi_password.is_empty() || self.wifi_password.chars().count() >= 8);
                    Foot::default().back(true).button(Btn::Primary, "Join", ok && s.net.wifi.joining.is_none(), Act::NetJoin)
                }
                NetView::Main => Foot::default().back(true).button(Btn::Primary, "Next", s.net.ready() || s.media.is_some(), Act::Next),
            },
            // a PC macOS probably won't start on: the safe choice is the main button, going on is the deliberate one
            Screen::ThisPc if s.hw.done && !self.tried_anyway && self.wont_start().is_some() => {
                Foot::default().back(true).button(Btn::Plain, "Try anyway", true, Act::TryAnyway).button(Btn::Primary, "Shut down", true, Act::PowerOff)
            }
            // a check that could not be made is no reason to stop either: the screen says "you can still go on"
            Screen::ThisPc => Foot::default().back(true).button(Btn::Primary, "Next", s.hw.done || s.hw.error.is_some(), Act::Next),
            // Agree has no ring and is not the default: Return never accepts (6.3)
            Screen::Licence => {
                let ready = matches!(s.licence, Licence::Ready { .. });
                Foot::default().back(true).button(Btn::Plain, "Disagree", ready, Act::Disagree).button(Btn::Plain, "Agree", ready, Act::Agree)
            }
            Screen::Disk => Foot::default().link("Look again", Act::Rescan).back(true).button(Btn::Primary, "Install…", self.chosen_disk().is_some() && self.agreed_sha256.is_some(), Act::AskErase),
            Screen::Region => Foot::default().button(Btn::Primary, "Next", true, Act::Next),
            Screen::Account => Foot::default().back(true).button(Btn::Primary, "Install", true, Act::SubmitAccount),
            Screen::Install => match s.install.phase {
                Phase::Failed => {
                    let f = failure_words(s.install.failure.as_ref());
                    match f.3 {
                        Act::ChooseAgain => Foot::default().button(Btn::Primary, f.2, true, Act::ChooseAgain),
                        _ => Foot::default().button(Btn::Plain, "Give up", true, Act::AskStop).button(Btn::Primary, f.2, true, Act::Retry),
                    }
                }
                Phase::Stopped => Foot::default().button(Btn::Primary, "Shut down", true, Act::PowerOff),
                _ => Foot::default().button(Btn::Plain, "Stop installing", true, Act::AskStop),
            },
            Screen::Done => Foot::default().button(Btn::Plain, "Shut down", true, Act::PowerOff).button(Btn::Primary, "Restart", true, Act::Restart),
        }
    }

    pub(crate) fn body(&mut self, ui: &mut Ui) {
        match self.screen {
            Screen::Welcome => self.welcome(ui),
            Screen::Network => self.network(ui),
            Screen::ThisPc => self.this_pc(ui),
            Screen::Licence => self.licence(ui),
            Screen::Disk => self.disk(ui),
            Screen::Region => self.region_page(ui),
            Screen::Account => self.account(ui),
            Screen::Install => self.install(ui),
            Screen::Done => self.done(ui),
        }
    }

    // ---- welcome (6.1) -------------------------------------------------------------------------------------
    fn welcome(&mut self, ui: &mut Ui) {
        let typical = crate::eta::IN_ALL;
        let art = w::welcome_art();
        let size = art.size(ui, 2.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = S16;
            let text_w = ui.available_width() - 155.0 - S16;
            ui.allocate_ui_with_layout(vec2(text_w, 0.0), Layout::top_down(Align::Min), |ui| {
                ui.spacing_mut().item_spacing.y = S8;
                w::text(ui, Type::Lead, INK, "Install macOS on this PC.");
                let how = if self.snap.media.is_some() { format!("Anathema copies {MACOS} from this USB drive") } else { format!("Anathema downloads {MACOS} from Apple") };
                w::text(ui, Type::Title, INK2, format!("{how} and rebuilds it to run on this PC’s hardware."));
            });
            let (r, _) = ui.allocate_exact_size(vec2(155.0, size.y.max(112.0)), Sense::hover());
            art.paint(ui, pos2(r.center().x - size.x / 2.0, r.center().y - size.y / 2.0), 2.0);
        });
        // the one thing this screen asks: it sits near the top, where it is seen at every screen size
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = S8;
            w::text_nowrap(ui, Type::SysLabel, MUTED, "Keyboard layout");
            w::text_nowrap(ui, Type::SysLabelBold, INK, crate::keymap::find(&self.layout_id).map(|l| l.name).unwrap_or("English (US)"));
            ui.add_space(S4);
            if w::link(ui, "Change").clicked() {
                self.kb_filter.clear();
                self.dialog = Dialog::Keyboard;
            }
        });
        w::rule(ui);
        w::text_nowrap(ui, Type::SysHeading, INK, "Before you begin");
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = S8;
            bullet(ui, &format!("One internal drive of {} GB or more, which is erased. You choose which one. Nothing is changed until you confirm.", smallest_drive_gb()));
            if self.snap.media.is_some() {
                bullet(ui, "No internet connection is needed: this USB drive has a copy of macOS. Keep it plugged in until that has been copied.");
            } else {
                bullet(ui, "An internet connection. An Ethernet cable is best. Wi-Fi and a phone’s USB tethering work too. The download is about 10 GB.");
            }
            bullet(ui, &format!("{}. A few questions first, then it works on its own.", upper_first(typical)));
        });
        w::notice(ui, Tone::Warn, "", "Early research software. Animations and games may be slow. Wi-Fi and sound are limited. On some PCs macOS won’t start.", |_| {});
    }

    pub(crate) fn keyboard_dialog(&mut self, ctx: &egui::Context, escape: bool) {
        let mut close = escape;
        w::modal(ctx, "keyboard", "Keyboard layout", 500.0, |ui| {
            w::para(ui, Type::Small, INK2, "Choose the layout printed on your keys. The installer uses it at once, and macOS starts with the same layout or the one most like it.");
            let r = Field::new("Search").hint("for example German").width(452.0).no_line().show(ui, &mut self.kb_filter);
            if self.take_focus("Search") {
                r.request_focus();
            }
            let filter = self.kb_filter.to_lowercase();
            let (list, _) = ui.allocate_exact_size(vec2(ui.available_width(), 204.0), Sense::hover());
            let list = w::snap_rect(ui, list);
            ui.painter().rect_stroke(list, 0, Stroke::new(w::px(ui, 1.0), INK), StrokeKind::Inside);
            let mut lui = w::area(ui, list.shrink(w::px(ui, 1.0)), Layout::top_down(Align::Min));
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(&mut lui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                let hit = |name: &str| name.to_lowercase().split(|c: char| !c.is_alphanumeric()).any(|word| word.starts_with(&filter));
                let mut any = false;
                for l in crate::keymap::layouts().iter().filter(|l| filter.is_empty() || hit(l.name) || l.id.starts_with(&filter)) {
                    any = true;
                    let selected = l.id == self.layout_id;
                    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::click());
                    if selected || resp.hovered() || resp.has_focus() {
                        ui.painter().rect_filled(rect, 0, PALE);
                    }
                    ui.painter().text(pos2(rect.min.x + S12, rect.center().y - 1.0), egui::Align2::LEFT_CENTER, l.name, font(if selected { Type::SysBodyBold } else { Type::SysBody }), INK);
                    if selected {
                        ui.painter().text(pos2(rect.max.x - S16, rect.center().y - 1.0), egui::Align2::RIGHT_CENTER, "Selected", font(Type::SysLabelBold), INK);
                    }
                    if resp.clicked() {
                        self.layout_id = l.id.to_string();
                        self.layout_dirty = true;
                    }
                }
                if !any {
                    ui.add_space(S24);
                    ui.vertical_centered(|ui| w::text(ui, Type::Small, INK2, "No layout with that name."));
                }
            });
            Field::new("Try it").hint("type here to check your keys: @ # / ? \" ' z y").width(452.0).no_line().show(ui, &mut self.kb_test);
            ui.add_space(S4);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if w::button(ui, Btn::Primary, "Done", true).clicked() {
                    close = true;
                }
            });
        });
        if close {
            self.kb_test.clear();
            self.dialog = Dialog::None;
        }
    }

    // ---- network -----------------------------------------------------------------------------------------
    fn network(&mut self, ui: &mut Ui) {
        match self.net_view.clone() {
            NetView::Manual => return self.network_manual(ui),
            NetView::Password(net) => return self.network_password(ui, net),
            NetView::Hidden => return self.network_hidden(ui),
            NetView::Main => {}
        }
        let n = self.snap.net.clone();
        let media = self.snap.media.is_some();
        if media && !n.ready() {
            let said = w::para(ui, Type::Title, INK, OFFLINE_OK);
            w::status(ui, OFFLINE_OK, said.rect);
        }
        match (&n.phase, &n.apple) {
            (NetPhase::Auto, _) => return w::waiting(ui, "Looking for a connection…", "The network cable is tried first. This takes a few seconds."),
            (NetPhase::Connecting(_), _) => return w::waiting(ui, "Connecting…", "Asking the network for an address. This takes a few seconds."),
            (NetPhase::Online, Reach::Unknown | Reach::Checking) => return w::waiting(ui, "Connected. Checking Apple’s servers…", "Making sure macOS can be downloaded from here."),
            (NetPhase::Online, Reach::Ok) => {
                let how = match (n.active_kind(), n.connection_words()) {
                    (Some(IfKind::Wifi), _) => format!("This PC is on the Wi-Fi network “{}”", n.wifi.connected.clone().unwrap_or_default()),
                    (Some(IfKind::Tether), "via iPhone tethering") => "This PC uses an iPhone’s connection, shared over USB".to_string(),
                    (Some(IfKind::Tether), "via Android tethering") => "This PC uses an Android phone’s connection, shared over USB".to_string(),
                    (Some(IfKind::Tether), _) => "This PC uses a tethered device’s connection, shared over USB".to_string(),
                    _ => "This PC is connected by Ethernet".to_string(),
                };
                w::text(ui, Type::State, INK, "Connected.");
                w::para(ui, Type::Title, INK2, format!("{how}, and Apple’s servers can be reached."));
                w::text_nowrap(ui, Type::SysLabel, MUTED, format!("Address {}{SEP}{}", n.ip.address, if n.manual { "set by hand" } else { "given by the network" }));
                if !self.net_change {
                    if w::link(ui, "Use a different connection").clicked() {
                        self.net_change = true;
                        self.backend.send(Cmd::WifiScan);
                    }
                    return;
                }
            }
            (NetPhase::Online, bad) => {
                let (title, body) = match bad {
                    Reach::Dns => ("This PC is on the network, but can’t look up names.", "The network gave an address but no working name server, so Apple’s servers can’t be found. If your network needs fixed settings, enter them by hand."),
                    Reach::Blocked => ("This PC is on the network, but Apple’s servers don’t answer.", "Something between here and Apple is in the way: a firewall, or a network that wants you to sign in on a web page first, as hotels and guest networks do. Try another network, or a phone’s USB tethering."),
                    Reach::Clock => ("Apple’s servers can’t be verified.", "This usually means the PC’s clock is far off, and it could not be set from the network. Set the date in the PC’s setup screen (BIOS) and start again."),
                    _ => ("Apple’s servers can’t be reached.", "The connection works only in part. Try again, or use another network."),
                };
                w::notice(ui, Tone::Warn, title, body, |_| {});
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = S12;
                    if w::button(ui, Btn::Plain, "Try again", true).clicked() {
                        self.backend.send(Cmd::CheckApple);
                    }
                    if w::link(ui, "Enter settings by hand").clicked() {
                        self.open_manual();
                    }
                });
            }
            (NetPhase::Offline, _) => {
                match &n.problem {
                    _ if n.missing_words(false).is_some() => {
                        let (title, text) = n.missing_words(false).unwrap_or_default();
                        w::notice(ui, Tone::Warn, title, &text, |_| {});
                    }
                    Some(p) => {
                        w::notice(ui, Tone::Warn, "Not connected yet.", p, |_| {});
                    }
                    None if media => {}
                    None => {
                        w::para(ui, Type::Title, INK, "macOS is downloaded from Apple, so this PC needs a connection. Plug in an Ethernet cable, or choose a Wi-Fi network.");
                    }
                }
            }
        }

        // ---- the ways to connect
        w::rule(ui);
        w::text_nowrap(ui, Type::SysHeading, INK, "Ethernet");
        let wired: Vec<&Iface> = n.ifaces.iter().filter(|i| i.kind != IfKind::Wifi).collect();
        let linked = wired.iter().any(|i| i.carrier);
        let line = if wired.is_empty() {
            "No wired network adapter was found. A USB network adapter works, and so does a phone with USB tethering switched on."
        } else if linked {
            "A cable is plugged in. If your network hands out addresses it is used by itself. Otherwise enter the settings by hand."
        } else {
            "No cable is plugged in. Plug one in and it is used at once. A phone with USB tethering switched on counts as a cable."
        };
        w::para(ui, Type::Body, INK2, line);
        // an iPhone on the USB cable that is not sharing yet: it waits for an answer on its own screen
        if n.phase != NetPhase::Offline && wired.iter().any(|i| i.driver == "ipheth" && !i.carrier) {
            w::notice(ui, Tone::Note, "An iPhone is connected by USB.", "Unlock it and tap Trust on its screen, then switch on Personal Hotspot in its Settings. Its connection is used as soon as it shares it.", |_| {});
        }
        if !wired.is_empty() {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = S12;
                if linked && w::button(ui, Btn::Plain, "Try again", true).clicked() {
                    self.backend.send(Cmd::NetAuto);
                }
                if w::button(ui, Btn::Plain, "Settings by hand", true).clicked() {
                    self.open_manual();
                }
            });
        }

        w::rule(ui);
        w::text_nowrap(ui, Type::SysHeading, INK, "Wi-Fi");
        for gap in &n.wifi.gaps {
            self.wifi_gap(ui, gap, &n);
        }
        if let Some(e) = &n.wifi.error {
            w::notice(ui, Tone::Warn, "", e, |_| {});
        }
        if n.wifi.iface.is_none() {
            // why there is no Wi-Fi, when the reason is the installer's own and not the PC's
            match n.wifi.pack {
                WifiPack::Missing => w::notice(ui, Tone::Note, "Wi-Fi can’t be used from this USB drive.", "The files most Wi-Fi adapters need to start are missing from it: it may not have been written completely. Use an Ethernet cable or a phone’s USB tethering, or make the USB drive again.", |_| {}),
                WifiPack::NotCarried => {
                    w::para(ui, Type::Body, INK2, "Wi-Fi isn’t available when the installer is started over the network. It is on the USB version.");
                }
                WifiPack::Present if n.wifi.gaps.is_empty() => {
                    w::para(ui, Type::Body, INK2, "No Wi-Fi adapter was found in this PC.");
                }
                WifiPack::Present => {}
            }
            return;
        }
        if n.wifi.nets.is_empty() {
            if n.wifi.scanning || !n.wifi.scanned {
                w::waiting(ui, "Looking for Wi-Fi networks…", "This takes a few seconds.");
            } else {
                w::notice(ui, Tone::Note, "", "No Wi-Fi networks in range. Move closer to the router, or choose Look again.", |_| {});
                if w::link(ui, "Look again").clicked() {
                    self.backend.send(Cmd::WifiScan);
                }
            }
            return;
        }
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = S8;
            for net in &n.wifi.nets {
                let usable = net.security != WifiSecurity::Enterprise && n.wifi.joining.is_none();
                let joining = n.wifi.joining.as_deref() == Some(&net.ssid);
                let connected = n.wifi.connected.as_deref() == Some(&net.ssid) && n.active_kind() == Some(IfKind::Wifi);
                let (r, _) = w::card(ui, ("wifi", &net.ssid), &net.ssid, connected, usable, |ui| {
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = S12;
                        w::signal_bars(ui, net.signal);
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 0.0;
                            w::text_nowrap(ui, Type::Title, if usable || connected || joining { INK } else { MUTED }, &net.ssid);
                            let kind = match net.security {
                                WifiSecurity::Open => "No password",
                                WifiSecurity::Enterprise => "Needs a company sign-in, which this installer can’t do",
                                _ => "Password needed",
                            };
                            w::text_nowrap(ui, Type::SysLabel, if net.security == WifiSecurity::Enterprise { MUTED } else { INK2 }, kind);
                        });
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let word = if joining { "Joining…" } else if connected { "Connected" } else if net.security == WifiSecurity::Enterprise { "Unavailable" } else { "Join" };
                            w::text_nowrap(ui, Type::SysBodyBold, if usable || connected || joining { INK } else { MUTED }, word);
                        });
                    });
                });
                if r.clicked() {
                    if net.security == WifiSecurity::Open {
                        self.backend.send(Cmd::WifiJoin(net.clone(), String::new()));
                    } else {
                        self.wifi_password.clear();
                        self.net_view = NetView::Password(net.clone());
                        self.focus_request = Some("Password");
                    }
                }
            }
        });
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = S16;
            if w::link_styled(ui, "Look again", true, !n.wifi.scanning).clicked() {
                self.backend.send(Cmd::WifiScan);
            }
            if w::link(ui, "Other network…").clicked() {
                self.hidden_ssid.clear();
                self.wifi_password.clear();
                self.net_view = NetView::Hidden;
                self.focus_request = Some("Network name");
            }
        });
    }

    fn wifi_gap(&mut self, ui: &mut Ui, gap: &WifiGap, n: &NetState) {
        match gap {
            WifiGap::NeedsB43Firmware { chip, legacy } => {
                let online = n.ready();
                let body = if online {
                    format!("The Wi-Fi chip in this PC ({chip}) needs firmware we’re not allowed to include. It can be fetched from its maker’s driver package now, over the connection you have.")
                } else {
                    format!("The Wi-Fi chip in this PC ({chip}) needs firmware we’re not allowed to include. Connect an Ethernet cable, or tether a phone by USB, and we’ll fetch it for you.")
                };
                w::notice(ui, Tone::Note, "This Wi-Fi chip needs a download first.", &body, |_| {});
                match &n.wifi.fetching {
                    Some(what) => w::waiting(ui, &format!("{what}…"), "This takes a minute or so."),
                    None => {
                        if w::button(ui, Btn::Plain, "Fetch the firmware", online).clicked() {
                            self.backend.send(Cmd::FetchB43(*legacy));
                        }
                    }
                }
            }
            WifiGap::NoDriver { chip } => {
                w::notice(ui, Tone::Note, "This Wi-Fi chip can’t be used here.", &format!("The Wi-Fi chip in this PC ({chip}) only works with its maker’s own closed driver, which we may not include. Connect an Ethernet cable, or tether a phone by USB."), |_| {});
            }
            WifiGap::MissingFirmware { chip } => {
                w::notice(ui, Tone::Note, "This Wi-Fi chip can’t be used here.", &format!("The firmware for the Wi-Fi chip in this PC ({chip}) is not on this installer. Connect an Ethernet cable, or tether a phone by USB."), |_| {});
            }
        }
    }

    fn open_manual(&mut self) {
        let n = &self.snap.net;
        self.manual_iface = n.active.clone().or_else(|| n.ifaces.iter().find(|i| i.kind != IfKind::Wifi && i.carrier).map(|i| i.name.clone())).or_else(|| n.ifaces.first().map(|i| i.name.clone())).unwrap_or_default();
        if self.manual.address.is_empty() && !n.ip.address.is_empty() {
            self.manual = n.ip.clone();
        }
        self.manual_tried = false;
        self.net_view = NetView::Manual;
        self.focus_request = Some("IP address");
    }

    fn manual_errors(&self) -> [Option<&'static str>; 4] {
        let ip = |s: &str| s.trim().parse::<std::net::Ipv4Addr>().is_ok();
        let m = &self.manual;
        let mask_ok = match m.mask.trim().parse::<std::net::Ipv4Addr>() {
            Ok(a) => {
                let b = u32::from(a);
                b != 0 && b.leading_ones() + b.trailing_zeros() == 32
            }
            Err(_) => m.mask.trim().trim_start_matches('/').parse::<u8>().is_ok_and(|p| (1..=32).contains(&p)),
        };
        [
            (!ip(&m.address)).then_some("Four numbers with dots, such as 192.168.1.50."),
            (!mask_ok).then_some("Such as 255.255.255.0."),
            (!ip(&m.gateway)).then_some("Your router’s address, such as 192.168.1.1."),
            (!m.dns.trim().is_empty() && !m.dns.split([',', ' ']).filter(|s| !s.is_empty()).all(ip)).then_some("An address such as 1.1.1.1, or leave it empty."),
        ]
    }

    fn network_manual(&mut self, ui: &mut Ui) {
        w::para(ui, Type::Title, INK, "Enter the settings your network needs.");
        w::para(ui, Type::Body, INK2, "This is for networks that don’t hand out addresses by themselves. Whoever runs the network, or the router’s settings page, has these numbers.");
        let ifaces: Vec<Iface> = self.snap.net.ifaces.clone();
        if ifaces.len() > 1 {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = S16;
                w::text_nowrap(ui, Type::SysLabel, MUTED, "Use");
                for i in &ifaces {
                    let label = match i.kind {
                        IfKind::Wifi => "Wi-Fi",
                        IfKind::Tether => "Phone",
                        IfKind::Wired => "Ethernet",
                    };
                    let mut on = self.manual_iface == i.name;
                    if w::tick(ui, &mut on, label).clicked() {
                        self.manual_iface = i.name.clone();
                    }
                }
            });
        }
        let e = if self.manual_tried { self.manual_errors() } else { [None; 4] };
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = S4;
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = S16;
                let r = Field::new("IP address").hint("192.168.1.50").error(e[0]).width(300.0).show(ui, &mut self.manual.address);
                if self.take_focus("IP address") {
                    r.request_focus();
                }
                Field::new("Subnet mask").hint("255.255.255.0").error(e[1]).width(300.0).show(ui, &mut self.manual.mask);
            });
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = S16;
                Field::new("Router").hint("192.168.1.1").error(e[2]).width(300.0).show(ui, &mut self.manual.gateway);
                Field::new("DNS server").hint("empty: ask the router").error(e[3]).width(300.0).show(ui, &mut self.manual.dns);
            });
        });
    }

    pub(crate) fn apply_manual(&mut self) {
        self.manual_tried = true;
        if self.manual_errors().iter().any(Option::is_some) {
            return;
        }
        let mut ip = self.manual.clone();
        for f in [&mut ip.address, &mut ip.mask, &mut ip.gateway, &mut ip.dns] {
            *f = f.trim().to_string();
        }
        if ip.dns.is_empty() {
            ip.dns = ip.gateway.clone();
        }
        self.backend.send(Cmd::NetStatic(self.manual_iface.clone(), ip));
        self.net_view = NetView::Main;
        self.net_change = false;
    }

    pub(crate) fn join_wifi(&mut self) {
        match self.net_view.clone() {
            NetView::Password(net) => self.backend.send(Cmd::WifiJoin(net, self.wifi_password.clone())),
            NetView::Hidden => {
                let net = WifiNet { ssid: self.hidden_ssid.trim().to_string(), signal: 0, security: if self.wifi_password.is_empty() { WifiSecurity::Open } else { WifiSecurity::Psk } };
                self.backend.send(Cmd::WifiJoin(net, self.wifi_password.clone()));
            }
            _ => {}
        }
    }

    fn network_password(&mut self, ui: &mut Ui, net: WifiNet) {
        let n = self.snap.net.wifi.clone();
        w::text(ui, Type::Item, INK, format!("Join “{}”.", net.ssid));
        w::para(ui, Type::Body, INK2, "Enter the Wi-Fi password, as printed on the router or set by whoever runs the network.");
        let r = Field::new("Password").password(!self.wifi_show).error(n.error.as_deref()).width(360.0).show(ui, &mut self.wifi_password);
        // after a password that did not work, typing goes into the field again without a click
        let failed = self.wifi_was_joining && n.joining.is_none() && n.error.is_some();
        self.wifi_was_joining = n.joining.is_some();
        if self.take_focus("Password") || failed {
            r.request_focus();
        }
        w::tick(ui, &mut self.wifi_show, "Show the password");
        if n.joining.is_some() {
            w::waiting(ui, "Joining the network…", "This takes a few seconds.");
        }
        // joined: back to the overview, which now shows the connection
        if self.snap.net.wifi.connected.as_deref() == Some(&net.ssid) && self.snap.net.phase == NetPhase::Online {
            self.wifi_password.clear();
            self.net_view = NetView::Main;
            self.net_change = false;
        }
    }

    fn network_hidden(&mut self, ui: &mut Ui) {
        w::text(ui, Type::Item, INK, "Join a network that hides its name.");
        w::para(ui, Type::Body, INK2, "Type the name exactly, capitals included. Leave the password empty for a network without one.");
        let r = Field::new("Network name").width(360.0).no_line().show(ui, &mut self.hidden_ssid);
        if self.take_focus("Network name") {
            r.request_focus();
        }
        Field::new("Password").password(!self.wifi_show).error(self.snap.net.wifi.error.as_deref()).width(360.0).show(ui, &mut self.wifi_password);
        w::tick(ui, &mut self.wifi_show, "Show the password");
        if self.snap.net.wifi.joining.is_some() {
            w::waiting(ui, "Joining the network…", "This takes a few seconds.");
        }
        if self.snap.net.wifi.connected.as_deref() == Some(self.hidden_ssid.trim()) && self.snap.net.phase == NetPhase::Online {
            self.net_view = NetView::Main;
            self.net_change = false;
        }
    }

    // ---- check this PC (6.2) ---------------------------------------------------------------------------------
    /// Why macOS will probably not start on this PC, if the check says so. This warns and does not stop: it is a beta,
    /// and people may try a PC we have no hope for once they have been told plainly. What does stop an installation
    /// is only what makes the installation itself impossible (no drive that can take it, no connection, no licence).
    pub fn wont_start(&self) -> Option<WontStart> {
        let hw = &self.snap.hw;
        hw.items.iter().find(|i| matches!(i.item.as_str(), "cpu" | "firmware") && i.status == Support::Unsupported).map(|i| match i.item.as_str() {
            // the shared table's verdict for an Intel model the macOS kernel has no entry for
            "cpu" if i.detail.contains("kernel does not know") => WontStart {
                why: format!("macOS most likely doesn’t start on this processor ({}). The installation will probably finish all the same.", processor_name(&i.name)),
                short: "macOS most likely doesn’t start on this PC’s processor.".into(),
                record: format!("{}: {}", i.name, i.detail),
            },
            "cpu" => WontStart {
                why: format!("macOS can’t run on this PC’s processor ({}). The installation may finish, but macOS won’t start. There is nothing to change in the PC for that; another PC may work.", processor_name(&i.name)),
                short: "macOS won’t start on this PC’s processor.".into(),
                record: format!("{}: {}", i.name, i.detail),
            },
            _ => WontStart {
                why: "This PC was started the old way (BIOS or “legacy” mode), and macOS needs UEFI. Choose UEFI in the PC’s setup screen, then start the installer again. If you go on as it is, macOS won’t start until that is changed.".into(),
                short: "macOS won’t start while this PC is in BIOS (“legacy”) mode.".into(),
                record: format!("firmware: {}", i.name),
            },
        })
    }

    fn this_pc(&mut self, ui: &mut Ui) {
        let hw = self.snap.hw.clone();
        if hw.running || (!hw.done && hw.error.is_none()) {
            return w::waiting(ui, "Looking at this PC’s parts…", "This takes a few seconds.");
        }
        if let Some(e) = &hw.error {
            w::notice(ui, Tone::Warn, "We couldn’t look at this PC’s parts.", "Try again. Nothing has been changed. If it keeps happening you can still go on: the check only tells you what to expect.", |_| {});
            if w::button(ui, Btn::Plain, "Try again", true).clicked() {
                self.backend.send(Cmd::HwCheck);
            }
            let mut open = self.open_details.contains("hw-error");
            w::details(ui, "Details", &mut open);
            if open {
                self.open_details.insert("hw-error".into());
                mono_box(ui, e, 80.0);
            } else {
                self.open_details.remove("hw-error");
            }
            return;
        }
        let mut rows: Vec<Row> = hw.items.iter().map(describe).collect();
        // a part Anathema has no driver for, and somebody made one
        for (row, item) in rows.iter_mut().zip(&hw.items) {
            if let Some(d) = driver_for(item, &self.snap.drivers) {
                row.detail = format!("{} {}", row.detail, driver_line(d));
            }
        }
        let bad: Vec<&str> = {
            let mut v: Vec<&str> = rows.iter().filter(|r| r.status == Support::Unsupported).map(|r| r.short).collect();
            v.dedup();
            v
        };
        if let Some(warn) = self.wont_start() {
            w::notice(ui, Tone::Warn, "macOS probably won’t start on this PC.", &format!("{} Nothing has been changed so far. If you go on, the drive you choose later is erased.", warn.why), |_| {});
        } else if hw.items.iter().any(|i| i.item == "cpu" && i.status != Support::Supported) {
            let missing = if bad.is_empty() { String::new() } else { format!(" {} won’t work yet.", upper_first(&join_and(&bad))) };
            w::para(ui, Type::Title, INK, format!("We don’t know whether macOS will run on this PC.{missing} Nothing has been changed yet."));
        } else if bad.is_empty() {
            w::para(ui, Type::Title, INK, "macOS should run on this PC. Nothing has been changed yet.");
        } else {
            w::para(ui, Type::Title, INK, format!("macOS should run on this PC. {} won’t work yet. Nothing has been changed so far.", upper_first(&join_and(&bad))));
        }
        if hw.on_battery == Some(true) {
            w::notice(ui, Tone::Warn, "", "This PC is running on its battery. Plug in the power adapter: installing keeps the processor busy for a long while.", |_| {});
        }
        if hw.ram_mib > 0 && hw.ram_mib < 7_000 {
            w::notice(ui, Tone::Note, "", &format!("This PC has {:.0} GB of memory. Installing works but takes longer, and macOS itself will feel slow with less than 8 GB.", (hw.ram_mib as f64 / 1024.0).round()), |_| {});
        }
        // what has stopped real PCs, said before the list of parts
        if hw.resize_bar {
            told(ui, Tone::Note, "Resize BAR is on.", "Anathema is made to start macOS with it on. If macOS stops while starting, turning it off in the PC’s setup screen (BIOS) is the first thing to try. It may also be called Re-Size BAR or Smart Access Memory.");
        }
        told(ui, Tone::Note, "", SCREENS_TIP);
        if hw.laptop {
            told(ui, Tone::Note, "", LAPTOP_TIP);
        }
        // rows of parts: a hairline above each; label, what it is and how it fares, the verdict as a chip
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = S8;
            for (k, r) in rows.iter().enumerate() {
                w::rule(ui);
                let width = ui.available_width();
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    let (lab, _) = ui.allocate_exact_size(vec2(104.0, leading(Type::Title)), Sense::hover());
                    ui.painter().text(pos2(lab.min.x, lab.center().y), egui::Align2::LEFT_CENTER, r.label, font(Type::SysLabelBold), MUTED);
                    ui.allocate_ui_with_layout(vec2(width - 104.0 - 102.0, 0.0), Layout::top_down(Align::Min), |ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        w::text(ui, Type::Title, INK, &r.name);
                        if !r.detail.is_empty() {
                            w::text(ui, Type::Small, INK2, &r.detail);
                        }
                        if !r.technical.is_empty() {
                            let key = format!("part-{k}");
                            let mut open = self.open_details.contains(&key);
                            w::details(ui, "Details", &mut open);
                            if open {
                                self.open_details.insert(key);
                                mono_box(ui, &r.technical, 0.0);
                            } else {
                                self.open_details.remove(&key);
                            }
                        }
                    });
                    ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                        match r.chip {
                            Some(word) => w::chip_as(ui, r.status, word),
                            None => w::chip(ui, r.status),
                        };
                    });
                });
            }
        });
    }

    // ---- license (6.3) ---------------------------------------------------------------------------------------
    fn licence(&mut self, ui: &mut Ui) {
        match self.snap.licence.clone() {
            Licence::Idle | Licence::Loading => w::waiting(ui, "Getting Apple’s license…", "This takes a few seconds."),
            Licence::Failed(e) => {
                let next = if self.snap.media.is_some() { "Try again. If it keeps failing, connect this PC to the internet." } else { "Check your internet connection, then try again." };
                w::notice(ui, Tone::Warn, "Apple’s license couldn’t be checked.", next, |_| {});
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = S12;
                    if w::button(ui, Btn::Plain, "Try again", true).clicked() {
                        self.backend.send(Cmd::LicenceFetch);
                    }
                    if w::link(ui, "Network settings").clicked() {
                        self.go(Screen::Network);
                    }
                });
                let mut open = self.open_details.contains("licence");
                w::details(ui, "Details", &mut open);
                if open {
                    self.open_details.insert("licence".into());
                    mono_box(ui, &format!("Code: license\n{e}"), 0.0);
                } else {
                    self.open_details.remove("licence");
                }
            }
            Licence::Ready { text, .. } => {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = S12;
                    w::text_nowrap(ui, Type::SysBodyBold, INK, MACOS);
                    w::text_nowrap(ui, Type::Mono, MUTED, BUILD);
                });
                w::para(ui, Type::Title, INK, "Read Apple’s terms before continuing. Choose Agree only if you accept them.");
                // the box takes what is left of the window, so the page itself never scrolls around it
                let note_h = leading(Type::Small) + S12;
                let h = (self.body_bottom - ui.cursor().min.y - note_h - S12 - S20 - S4).max(160.0);
                let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::hover());
                let rect = w::snap_rect(ui, rect);
                ui.painter().rect(rect, 0, PAPER, Stroke::new(w::px(ui, 1.0), INK), StrokeKind::Inside);
                let mut lui = w::area(ui, rect.shrink(w::px(ui, 1.0)), Layout::top_down(Align::Min));
                let out = egui::ScrollArea::vertical().id_salt("licence-text").auto_shrink([false, false]).scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysVisible).show(&mut lui, |ui| {
                    egui::Frame::NONE.inner_margin(egui::Margin::same(14)).show(ui, |ui| {
                        ui.set_width((ui.available_width() - 8.0).min(TEXT_W));
                        ui.spacing_mut().item_spacing.y = S8;
                        for para in text.split('\n').map(str::trim).filter(|p| !p.is_empty()) {
                            w::text(ui, Type::Small, INK2, para);
                        }
                    });
                });
                // the keyboard reads it too
                let (down, up, page_down, page_up, home, end) = ui.input(|i| (i.key_pressed(egui::Key::ArrowDown), i.key_pressed(egui::Key::ArrowUp), i.key_pressed(egui::Key::PageDown) || i.key_pressed(egui::Key::Space), i.key_pressed(egui::Key::PageUp), i.key_pressed(egui::Key::Home), i.key_pressed(egui::Key::End)));
                let mut st = out.state;
                let max = (out.content_size.y - out.inner_rect.height()).max(0.0);
                let page = out.inner_rect.height() - 40.0;
                let before = st.offset.y;
                st.offset.y += if down { 60.0 } else if up { -60.0 } else if page_down { page } else if page_up { -page } else { 0.0 };
                if home {
                    st.offset.y = 0.0;
                }
                if end {
                    st.offset.y = max;
                }
                st.offset.y = st.offset.y.clamp(0.0, max);
                if st.offset.y != before && self.dialog == Dialog::None && self.prev_focus_is_none() {
                    st.store(ui.ctx(), out.id);
                    ui.ctx().request_repaint();
                }
                w::text(ui, Type::Small, INK2, "macOS isn’t downloaded, and nothing on this PC’s drives is changed, until you choose a drive and confirm.");
            }
        }
    }

    fn prev_focus_is_none(&self) -> bool {
        !self.last_widgets.iter().any(|w| w.focused && w.kind != "button")
    }

    // ---- choose a drive (6.6, 5.11) --------------------------------------------------------------------------
    fn disk(&mut self, ui: &mut Ui) {
        if !self.snap.disks_loaded {
            return w::waiting(ui, "Looking for drives…", "This takes a few seconds.");
        }
        let disks = self.snap.disks.clone();
        let offered = |d: &Disk| d.refusal.is_none() || !d.regions().is_empty();
        let usable = disks.iter().filter(|d| offered(d)).count();
        if disks.is_empty() {
            w::notice(ui, Tone::Note, "No drives found.", "This PC shows no internal drive. If it has one, its storage may be set to RAID in the PC’s setup screen (BIOS): switch that to AHCI and start again, or choose Look again.", |_| {});
            return;
        }
        w::para(ui, Type::Title, INK, format!("Choose where macOS goes: a whole drive of {} or more, which is erased, or {} of free space on a drive that has another system, which keeps everything else. Nothing changes until you confirm.", human_size(DISK_MIN), human_size(REGION_MIN)));
        if usable == 1 && self.disk_choice.is_none() {
            // with one candidate there is nothing to choose; installing still takes the confirmation
            if let Some(d) = disks.iter().find(|d| offered(d)) {
                self.choose_disk(d);
            }
        }
        // after "Look again" the places can be different: a choice whose place is gone is dropped, never turned into
        // another place or into erasing the whole drive
        self.sync_place();
        self.look_for_others();
        let layout_now = self.chosen_layout();
        let place_now = self.chosen_place();
        let mut new_beside = self.beside;
        let mut picked: Option<Disk> = None;
        let mut start_over: Option<Disk> = None;
        let mut put_first: Option<Disk> = None;
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = S8;
            for d in &disks {
                let ok = offered(d);
                let selected = self.disk_choice.as_deref() == Some(&d.id) && ok;
                let regions = d.regions();
                let name = drive_name(&disks, d);
                let (r, _) = w::card(ui, ("disk", &d.id), &name, selected, ok, |ui| {
                    ui.spacing_mut().item_spacing.y = S4;
                    ui.horizontal(|ui| {
                        let word = if !ok { "Unavailable" } else if selected { "Selected" } else { "Select" };
                        // room for the word at the right: a long name wraps before it reaches the word
                        let word_width = ui.painter().layout_no_wrap(word.to_owned(), font(Type::SysBodyBold), INK).size().x;
                        let room = ui.available_width() - word_width - S24;
                        ui.vertical(|ui| {
                            ui.set_max_width(room);
                            ui.spacing_mut().item_spacing.y = 0.0;
                            // what a person calls it first; the model as the maker wrote it in the small print
                            w::text(ui, Type::Item, if ok { INK } else { MUTED }, d.friendly());
                            let small = format!("{}{SEP}{}{SEP}{}", d.model, bus_name(d), contents(d));
                            let tone = if ok { INK2 } else { MUTED };
                            // on the smallest screens one line, cut: wrapped, the card's middle falls under the fold
                            if room < WRAP_FROM {
                                w::text_nowrap(ui, Type::SysLabel, tone, small);
                            } else {
                                w::text(ui, Type::SysLabel, tone, small);
                            }
                        });
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            w::text_nowrap(ui, Type::SysBodyBold, if ok { INK } else { MUTED }, word);
                        });
                    });
                    // on a line of its own, so that a narrow screen never cuts it off
                    if name != d.friendly() {
                        w::text(ui, Type::SysBodyBold, if ok { INK } else { MUTED }, format!("Serial number ending {}", serial_end(&disks, d)));
                    }
                    if let Some(why) = d.refusal.as_ref().filter(|_| !ok) {
                        w::text(ui, Type::Small, MUTED, refusal_text(why));
                    } else {
                        if d.looks_damaged() {
                            w::text(ui, Type::Small, INK2, LOOKS_DAMAGED);
                        }
                        disk_map(ui, d, selected);
                        if let (true, Some(l)) = (selected, layout_now) {
                            let left = match &place_now {
                                Place::Beside(reg) => Some(reg.size - l.esp - l.macos),
                                // erasing: no word of free room, which reads as if what is there stayed
                                Place::Whole => (!erasing_destroys(d)).then(|| d.size - l.esp - l.macos),
                            };
                            let left = left.map(|b| format!("{SEP}free {}", human_size(b))).unwrap_or_default();
                            w::text_nowrap(ui, Type::SysLabel, INK2, format!("After installing: macOS {}{left}", human_size(l.macos)));
                        }
                        if selected && d.bus == Bus::Usb {
                            w::text(ui, Type::Small, INK2, "This is a USB drive. Keep it plugged in until the installation is done. Afterwards, start the PC from it through the boot menu (F12 on most PCs).");
                        }
                    }
                });
                if r.clicked() && ok && self.disk_choice.as_deref() != Some(&d.id) {
                    picked = Some(d.clone());
                }
                // what a card cannot hold, because a card is one big button: the choices under the chosen drive
                if let Some(note) = copy_note(&disks, d).filter(|_| selected) {
                    w::notice(ui, Tone::Note, "There are two of this drive.", &note, |_| {});
                }
                if selected && !regions.is_empty() {
                    ui.horizontal(|ui| {
                        ui.add_space(S12);
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = S4;
                            w::text(ui, Type::Small, INK2, "How to install on this drive:");
                            for (i, reg) in regions.iter().enumerate() {
                                let mut on = new_beside == Some(i);
                                let label = if reg.partition.is_some() {
                                    format!("Use the empty section of {}. Everything else on the drive stays as it is.", human_size(reg.size))
                                } else {
                                    format!("Use {} of free space. Everything on the drive stays as it is.", human_size(reg.size))
                                };
                                if w::tick(ui, &mut on, &label).clicked() {
                                    new_beside = Some(i);
                                }
                            }
                            if d.refusal.is_none() {
                                let mut on = new_beside.is_none();
                                if w::tick(ui, &mut on, "Erase the whole drive and use all of it. Everything on it is deleted.").clicked() {
                                    new_beside = None;
                                }
                            }
                        });
                    });
                }
                let mut offered_above = false;
                let mut start_over_button = |ui: &mut Ui| {
                    offered_above = can_start_over(d);
                    if offered_above && w::button(ui, Btn::Plain, "Start over…", true).clicked() {
                        start_over = Some(d.clone());
                    }
                };
                if selected && place_now == Place::Whole && erasing_destroys(d) {
                    let (title, body) = erase_warning(d);
                    let rect = ui.scope(|ui| w::notice(ui, Tone::Warn, &title, &body, &mut start_over_button)).response.rect;
                    // once, when it first stands there: on a small screen it would be under the fold, and "Install…" is
                    // not. After that the page is the person's to scroll
                    if self.warned_for.as_ref() != Some(&d.key()) {
                        self.warned_for = Some(d.key());
                        ui.scroll_to_rect(rect, None);
                    }
                } else if selected && d.unfinished_parts().is_some() && can_start_over(d) {
                    w::notice(ui, Tone::Note, "", "The unfinished installation stays on the drive. “Start over…” removes it first.", &mut start_over_button);
                }
                if !offered_above && can_start_over(d) && w::link(ui, "Start over…").clicked() {
                    start_over = Some(d.clone());
                }
                // an installation that is there already: which system the PC starts can be changed without installing
                if d.loader && d.systems.iter().any(|s| s == "macOS (Anathema)") && w::link(ui, "Change which system starts first…").clicked() {
                    put_first = Some(d.clone());
                }
            }
        });
        if new_beside != self.beside {
            self.beside = new_beside;
            self.beside_region = None;
        }
        if let Some(d) = picked {
            self.choose_disk(&d);
        }
        if let Some(d) = start_over {
            self.start_over_asked = false;
            self.dialog = Dialog::StartOver(Box::new(d));
        }
        if let Some(d) = put_first {
            self.start_choice = Start::Other;
            self.backend.sh.set(|s| s.boot_move = BootMove::Looking);
            self.backend.send(Cmd::BootPlan(d.clone()));
            self.dialog = Dialog::PutFirst(Box::new(d));
        }
        match (self.chosen_disk(), self.chosen_layout(), self.chosen_place()) {
            (Some(_), Some(l), place) => {
                // one line and a way to change it: not a question of its own
                let (total, room) = match &place {
                    Place::Beside(r) => (r.size, macos_room_beside(r.size)),
                    Place::Whole => (self.chosen_disk().map(|d| d.size).unwrap_or(0), self.chosen_disk().and_then(|d| macos_room(d.size))),
                };
                let free = total - l.esp - l.macos;
                let all = Some(l.macos) == room;
                let beside = matches!(place, Place::Beside(_));
                let erases = !beside && self.chosen_disk().is_some_and(|d| erasing_destroys(&d));
                let where_ = if beside { "the free space" } else { "this drive" };
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = S8;
                    let said = if all {
                        format!("macOS gets {}, as much as fits in {where_}.", human_size(l.macos))
                    } else if erases {
                        format!("macOS gets {} of {where_}.", human_size(l.macos))
                    } else {
                        format!("macOS gets {} of {where_}, and {} stays free.", human_size(l.macos), human_size(free))
                    };
                    w::text(ui, Type::Small, INK2, said);
                    if w::link(ui, "Change").clicked() {
                        self.size_text = format!("{:.0}", l.macos as f64 / 1e9);
                        self.dialog = Dialog::Size;
                    }
                });
                w::para(ui, Type::Small, INK2, "The installer’s own USB drive is never offered.")
            }
            _ => w::para(ui, Type::Small, INK2, "The installer’s own USB drive is never offered. The list updates when you choose Look again."),
        };
    }

    /// How much of the drive macOS gets: recommended, as much as fits, or a size of one's own.
    pub(crate) fn size_dialog(&mut self, ctx: &egui::Context, escape: bool) {
        let Some(d) = self.chosen_disk() else {
            self.dialog = Dialog::None;
            return;
        };
        let Some((room, def)) = self.macos_limits() else { return };
        let gb = |b: u64| (b as f64 / 1e9).floor() as u64;
        let (min_gb, max_gb) = ((MACOS_MIN as f64 / 1e9).ceil() as u64, gb(room));
        let custom = !matches!(self.macos_size, None | Some(u64::MAX));
        let typed: Option<u64> = self.size_text.trim().parse::<u64>().ok().filter(|v| (min_gb..=max_gb).contains(v));
        let mut close = escape;
        w::modal(ctx, "size", "macOS size", 520.0, |ui| {
            let rest = if self.chosen_place() == Place::Whole && erasing_destroys(&d) { "The drive is erased first, and what macOS doesn’t get is left empty." } else { "What is left stays free for another system or for later." };
            w::para(ui, Type::Body, INK2, format!("Choose how much of your {} macOS gets. {rest}", drive_name(&self.snap.disks, &d)));
            let mut on = self.macos_size.is_none();
            if w::tick(ui, &mut on, &format!("Recommended: {}", human_size(def))).clicked() {
                self.macos_size = None;
            }
            let mut on = self.macos_size == Some(u64::MAX);
            if w::tick(ui, &mut on, &format!("As much as fits: {}", human_size(room))).clicked() {
                self.macos_size = Some(u64::MAX);
            }
            let mut on = custom;
            if w::tick(ui, &mut on, "Another size").clicked() {
                self.macos_size = Some(typed.map(|v| v * 1_000_000_000).unwrap_or(def));
                self.focus_request = Some("Size in GB");
            }
            if custom {
                let problem = format!("Between {min_gb} and {max_gb} GB.");
                let r = Field::new("Size in GB").width(160.0).error(typed.is_none().then_some(problem.as_str())).show(ui, &mut self.size_text);
                if self.take_focus("Size in GB") {
                    r.request_focus();
                }
                if let Some(v) = typed {
                    self.macos_size = Some(v * 1_000_000_000);
                }
            }
            w::para(ui, Type::Small, INK2, format!("macOS needs at least {min_gb} GB. The last {} of the drive is working space while installing, so macOS cannot have it; it is free again afterwards.", human_size(SCRATCH_SIZE)));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let r = w::button(ui, Btn::Primary, "Done", !custom || typed.is_some());
                if self.take_focus("Done") {
                    r.request_focus();
                }
                if r.clicked() {
                    close = true;
                }
            });
        });
        if close {
            if custom && typed.is_none() {
                self.macos_size = None;
            }
            self.dialog = Dialog::None;
        }
    }

    /// What the download does while questions are answered.
    fn download_line(&self, ui: &mut Ui) {
        // the download is already running: say so, quietly. The line is there from the first picture on and as tall as its
        // longest wording needs, so the fields under it never move away from under a click
        let i = &self.snap.install;
        let media = self.snap.media.is_some();
        let running = |detail: &str| {
            if media {
                format!("macOS is being copied from the USB drive in the meantime: {detail}. Keep the drive plugged in.")
            } else {
                format!("macOS is downloading in the meantime: {detail}.")
            }
        };
        let failed = format!("The {} has stopped. Finish here: the next screen says what happened.", if media { "copy" } else { "download" });
        let done = format!("macOS has been {}. Installing carries on as soon as you are done here.", if media { "copied from the USB drive" } else { "downloaded" });
        let before = if media {
            "The drive is being prepared, and macOS is copied from the USB drive in the meantime. Keep the USB drive plugged in.".to_string()
        } else {
            "The drive is being prepared, and the download starts in the meantime.".to_string()
        };
        let st = i.stages.iter().find(|s| s.id == "download");
        let line = match (st.map(|s| s.state), i.phase) {
            (_, Phase::Failed) => failed.clone(),
            (Some(StageState::Done), _) => done.clone(),
            (Some(StageState::Active), _) if st.is_some_and(|s| s.total > 0) => running(&stage_detail(st.unwrap())),
            _ => before.clone(),
        };
        w::notice_reserved(ui, &line, &[&failed, &done, &before, &running(&format!("000.0 GB of 000.0 GB{SEP}000.0 MB/s"))]);
    }

    // ---- region ----------------------------------------------------------------------------------------------
    /// What the page shows and what is sent: what was chosen by hand, and the guess for the rest.
    pub fn region(&self) -> RegionChoice {
        let guess = region::guess(&self.layout_id, self.snap.other_zone.as_deref());
        let zone = self.zone_chosen.map_or(guess.zone, str::to_string);
        // a zone chosen by hand takes the region with it, until a region is chosen too
        let of_zone = self.zone_chosen.and_then(region::country_of);
        let country = self.country_chosen.or(of_zone).map_or(guess.country, str::to_string);
        let language = self.language_chosen.map_or(guess.language, str::to_string);
        RegionChoice { zone, country, language }
    }

    fn region_page(&mut self, ui: &mut Ui) {
        self.download_line(ui);
        w::para(ui, Type::Title, INK, "Set the clock, units and language of the installed Mac.");
        w::para(ui, Type::Body, INK2, "We filled these in for you. Change what is wrong, then choose Next. You can also change them later in System Settings.");
        let r = self.region();
        let rows = [
            (Pick::Zone, "Time zone", region::zone_name(&r.zone), "Change the time zone", None),
            (Pick::Country, "Region", region::country_name(&r.country).to_string(), "Change the region", Some(region::units_line(&r.country))),
            (Pick::Language, "Language", region::language_name(&r.language).to_string(), "Change the language", (r.language != "en").then(|| "This installer stays in English.".to_string())),
        ];
        for (what, label, value, change, note) in rows {
            w::rule(ui);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = S12;
                let (at, _) = ui.allocate_exact_size(vec2(96.0, 28.0), Sense::hover());
                ui.painter().text(egui::pos2(at.min.x, at.center().y - 1.0), egui::Align2::LEFT_CENTER, label, font(Type::SysLabel), MUTED);
                let said = w::text_nowrap(ui, Type::SysBodyBold, INK, &value);
                w::status(ui, &format!("{label}: {value}"), said.rect);
                ui.add_space(S8);
                if w::link(ui, change).clicked() {
                    self.pick_filter.clear();
                    self.pick_at = None;
                    self.dialog = Dialog::Pick(what);
                }
            });
            // under the value it belongs to
            if let Some(note) = note {
                ui.horizontal(|ui| {
                    ui.add_space(96.0 + S12);
                    w::para(ui, Type::Small, INK2, note);
                });
            }
        }
    }

    pub(crate) fn pick_dialog(&mut self, ctx: &egui::Context, what: Pick, escape: bool) {
        let mut close = escape;
        let now = self.region();
        let (title, hint, current, all, none) = match what {
            Pick::Zone => ("Time zone", "a city near you, or your country", now.zone, region::zones(), "Nothing with that name. Try your country."),
            Pick::Country => ("Region", "your country", now.country, region::countries(), "No region with that name."),
            Pick::Language => ("Language", "for example Deutsch", now.language, region::languages(), "No language with that name."),
        };
        w::modal(ctx, "pick", title, 500.0, |ui| {
            let before = self.pick_filter.clone();
            let r = Field::new("Search").hint(hint).width(452.0).no_line().show(ui, &mut self.pick_filter);
            if self.take_focus("Search") {
                r.request_focus();
            }
            if self.pick_filter != before {
                self.pick_at = None;
            }
            let found: Vec<_> = all.iter().filter(|e| region::matches(e, &self.pick_filter)).collect();
            // the arrows walk the list from what is chosen, Return takes the row they are on (else the first that
            // fits what was typed)
            let start = if self.pick_filter.is_empty() { found.iter().position(|e| e.id == current).unwrap_or(0) } else { 0 };
            let (down, up, enter) = ui.input(|i| (i.key_pressed(egui::Key::ArrowDown), i.key_pressed(egui::Key::ArrowUp), i.key_pressed(egui::Key::Enter)));
            let moved = down || up;
            if moved && !found.is_empty() {
                let from = self.pick_at.unwrap_or(start) as isize;
                self.pick_at = Some((from + down as isize - up as isize).clamp(0, found.len() as isize - 1) as usize);
            }
            let asked = self.pick_at.is_some() || !self.pick_filter.trim().is_empty();
            let mut chosen = found.get(self.pick_at.unwrap_or(0)).filter(|_| enter && r.lost_focus() && asked).map(|e| e.id);
            let (list, _) = ui.allocate_exact_size(vec2(ui.available_width(), 272.0), Sense::hover());
            let list = w::snap_rect(ui, list);
            ui.painter().rect_stroke(list, 0, Stroke::new(w::px(ui, 1.0), INK), StrokeKind::Inside);
            let mut lui = w::area(ui, list.shrink(w::px(ui, 1.0)), Layout::top_down(Align::Min));
            // opened on what is chosen now; typing starts at the top; the arrows keep their row in view
            let id = egui::Id::new(("pick", title, self.pick_filter.clone()));
            let fresh = ui.data_mut(|d| d.get_temp::<bool>(id).is_none());
            let mut scroll = egui::ScrollArea::vertical().auto_shrink([false, false]).id_salt(("pick-list", title));
            if fresh || moved {
                ui.data_mut(|d| d.insert_temp(id, true));
                scroll = scroll.vertical_scroll_offset((self.pick_at.unwrap_or(start) as f32 - 3.0).max(0.0) * 34.0);
            }
            // only the rows in view are laid out: the zones are some hundreds
            lui.spacing_mut().item_spacing.y = 0.0;
            scroll.show_rows(&mut lui, 34.0, found.len(), |ui, shown| {
                for i in shown {
                    let e = found[i];
                    let row = w::row(ui, &e.name, e.id == current);
                    if self.pick_at == Some(i) {
                        ui.painter().rect_stroke(row.rect, 0, Stroke::new(w::px(ui, 2.0), INK), StrokeKind::Inside);
                    }
                    if row.clicked() {
                        chosen = Some(e.id);
                    }
                }
            });
            if found.is_empty() {
                lui.add_space(S24);
                lui.vertical_centered(|ui| w::text(ui, Type::Small, INK2, none));
            }
            if let Some(c) = chosen {
                match what {
                    Pick::Zone => self.zone_chosen = Some(c),
                    Pick::Country => self.country_chosen = Some(c),
                    Pick::Language => self.language_chosen = Some(c),
                }
                close = true;
            }
            ui.add_space(S4);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if w::button(ui, Btn::Plain, "Cancel", true).clicked() {
                    close = true;
                }
            });
        });
        if close {
            ctx.data_mut(|d| d.remove_by_type::<bool>());
            self.dialog = Dialog::None;
        }
    }

    // ---- account (6.4) ---------------------------------------------------------------------------------------
    fn account_errors(&self) -> [Option<&'static str>; 4] {
        // anathema-core refuses the same names, but only once the drive has been prepared
        let full = self.full_name.trim();
        let name = if full.is_empty() {
            Some("Enter your name.")
        } else if full.chars().count() > 80 {
            Some("Use up to 80 characters.")
        } else if full.chars().any(char::is_control) {
            Some("That has a character the login window can’t take.")
        } else {
            None
        };
        let u = &self.user;
        let user_ok = u.chars().next().is_some_and(|c| c.is_ascii_alphabetic()) && u.len() <= 31 && u.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
        let user = if !user_ok {
            Some("Start with a letter. Only a–z, 0–9 and _, up to 31.")
        } else if ["root", "daemon", "nobody", "shared", "admin", "guest", "wheel", "staff"].contains(&u.to_ascii_lowercase().as_str()) {
            Some("macOS keeps that name for itself. Choose another.")
        } else {
            None
        };
        let pw = if self.password.chars().count() < 4 {
            Some("Use at least 4 characters.")
        } else if self.password.chars().any(|c| c.is_control()) {
            Some("That has a character the login window can’t take.")
        } else {
            None
        };
        let again = (self.password != self.password2).then_some("The two passwords don’t match.");
        [name, user, pw, again]
    }

    pub(crate) fn submit_account(&mut self) {
        self.account_tried = true;
        if self.account_errors().iter().any(Option::is_some) {
            return;
        }
        if !self.account_sent {
            self.account_sent = true;
            self.backend.send(Cmd::InstallAccount(Account { full_name: self.full_name.trim().to_string(), user: self.user.clone(), password: self.password.clone(), keyboard: self.layout_id.clone(), region: self.region() }));
        }
        self.go(Screen::Install);
    }

    fn account(&mut self, ui: &mut Ui) {
        self.download_line(ui);
        w::para(ui, Type::Title, INK, "Choose a login for the installed Mac.");
        w::para(ui, Type::Body, INK2, "Keep it separate from your Apple Account and use a password you don’t use anywhere else.");
        let e = if self.account_tried { self.account_errors() } else { [None, None, None, (!self.password2.is_empty() && self.password != self.password2 && self.password2.len() >= self.password.len()).then_some("The two passwords don’t match.")] };
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = S4;
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = S16;
                let before = self.full_name.clone();
                let r = Field::new("Full name").hint("e.g. Alex Smith").error(e[0]).width(300.0).show(ui, &mut self.full_name);
                if self.take_focus("Full name") {
                    r.request_focus();
                }
                if self.full_name != before && !self.user_edited {
                    self.user = suggest_user(&self.full_name);
                }
                let ub = self.user.clone();
                Field::new("User name").hint("e.g. alex").error(e[1]).width(300.0).show(ui, &mut self.user);
                if self.user != ub {
                    self.user_edited = !self.user.is_empty();
                }
            });
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = S16;
                Field::new("Password").password(!self.show_password).error(e[2]).width(300.0).show(ui, &mut self.password);
                Field::new("Repeat password").password(!self.show_password).error(e[3]).width(300.0).show(ui, &mut self.password2);
            });
        });
        w::tick(ui, &mut self.show_password, "Show the passwords");
        // by the fields, where it is read while typing
        if !crate::keymap::same_on_macos(&self.layout_id, &self.password) {
            w::para(ui, Type::Small, RED, "macOS may have some characters of this password on other keys, so you might not be able to log in with it. To be sure, use other characters.");
        }
        w::rule(ui);
        let name = crate::keymap::find(&self.layout_id).map(|l| l.name).unwrap_or("English (US)");
        w::para(ui, Type::Small, INK2, format!("Your password stays on this PC. It is never saved or logged. You are typing with the {name} keyboard layout."));
        if w::link(ui, "Change the keyboard layout").clicked() {
            self.kb_filter.clear();
            self.dialog = Dialog::Keyboard;
        }
    }

    // ---- install (6.5) ---------------------------------------------------------------------------------------
    fn install(&mut self, ui: &mut Ui) {
        let i = self.snap.install.clone();
        let failed = i.phase == Phase::Failed;
        match i.phase {
            Phase::Failed => {
                let mut f = failure_words(i.failure.as_ref());
                if self.snap.media.is_some() && !self.snap.net.ready() {
                    if let Some(t) = offline_retry(i.failure.as_ref()) {
                        f.1 = t.into();
                    }
                }
                // what it did to the drive belongs with the reason, where it is seen. (A drive that was changed under us
                // has its own sentence about that.)
                let code = i.failure.as_ref().map_or("", |f| f.code.as_str());
                let body = match code {
                    "prepare-check" => f.1,
                    "prepare" | "disk" | "write" => format!("{} {}", self.failed_note(), f.1),
                    _ => format!("{} {}", f.1, self.failed_note()),
                };
                w::notice(ui, Tone::Warn, f.0, &body, |_| {});
            }
            Phase::Stopped => {
                w::notice(ui, Tone::Note, "You stopped the installation.", self.stopped_note(), |_| {});
            }
            _ => {
                let line = match i.active() {
                    Some(st) => st.title.to_string(),
                    None if i.waiting_for_account => "Waiting for your login…".to_string(),
                    None => "Getting ready…".to_string(),
                };
                w::text(ui, Type::State, INK, line);
            }
        }
        // the connection is seen to be gone long before the download gives up on it
        let away = self.snap.net.phase != NetPhase::Online && self.snap.media.is_none();
        let waits = |s: &crate::model::Stage| s.note == crate::backend::NO_NET || (away && s.id == "download");
        let no_net = i.phase == Phase::Running && (i.active().is_some_and(waits) || i.step_time.as_deref() == Some(crate::backend::STANDS_STILL));
        if i.phase != Phase::Stopped {
            w::progress(ui, Some(i.fraction), failed);
            // Step {n} of {m}  /  {done} of {total}  /  {percent}%: the parts that are not known are left out
            let mut parts: Vec<String> = vec![];
            if let Some(k) = i.stages.iter().position(|s| matches!(s.state, StageState::Active | StageState::Failed)) {
                parts.push(format!("Step {} of {}", k + 1, i.stages.len()));
            }
            if let Some(st) = i.active().or_else(|| i.stages.iter().find(|s| s.state == StageState::Failed)) {
                let d = stage_detail(st);
                if !d.is_empty() {
                    parts.push(d);
                }
            }
            parts.push(format!("{:.0}%", i.fraction * 100.0));
            w::text_nowrap(ui, Type::SysLabel, INK2, parts.join(SEP));
            if i.phase == Phase::Running {
                // while it waits for the internet, nobody knows how long the step takes
                let now = i.step_time.as_ref().filter(|_| !no_net).map(|t| format!(" {}{}", upper_first(t), if t.ends_with('.') { "" } else { "." })).unwrap_or_default();
                w::para(ui, Type::Small, INK2, format!("{} in all.{now}", upper_first(crate::eta::IN_ALL)));
            }
        }
        if i.phase == Phase::Running && i.cooling.active() {
            // said plainly and without alarm: the installer is looking after the PC, and nothing is asked of anyone
            let (title, text) = if i.cooling.paused {
                ("Paused for a moment to let this PC cool down.", "It was getting hot. The installation carries on by itself in a minute or two. Nothing is wrong, and nothing is lost.")
            } else {
                ("Working a little slower to keep this PC cool.", "It was getting hot. This takes somewhat longer; nothing is wrong. Good airflow helps: keep the vents clear.")
            };
            w::notice(ui, Tone::Note, title, text, |_| {});
        }
        if i.phase == Phase::Running && self.snap.hw.on_battery == Some(true) {
            w::notice(ui, Tone::Warn, "This PC is running on its battery.", "Plug in the power adapter. If the battery runs out, the installation has to start again.", |_| {});
        }
        if no_net {
            let (title, text) = self.snap.net.missing_words(true).unwrap_or(("Waiting for the internet connection.", "It goes on by itself as soon as the connection is back.".into()));
            w::notice(ui, Tone::Note, title, &format!("{text} Everything downloaded so far is kept. A cable or Wi-Fi works too."), |_| {});
        }
        if (no_net || (failed && i.failure.as_ref().is_some_and(|f| matches!(f.code.as_str(), "fetch" | "network")))) && w::link(ui, "Network settings").clicked() {
            self.go(Screen::Network);
        }
        // every step, those behind and those ahead
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            for st in &i.stages {
                let (mark, right, estimate) = stage_row(st, i.phase);
                w::check_row(ui, mark, st.title, &right, estimate);
            }
        });
        let notes = self.backend.state(|s| s.log.lines.iter().filter(|l| l.level != "info").count());
        let label = if notes > 0 { format!("Details ({notes} {})", if notes == 1 { "note" } else { "notes" }) } else { "Details".to_string() };
        w::details(ui, &label, &mut self.details);
        if self.details {
            if let Some(f) = i.failure.as_ref().filter(|_| failed) {
                mono_box(ui, &format!("Code: {}\n{}\n{}", f.code, f.text, f.hint), 0.0);
            }
            self.log_view(ui);
        }
        if i.phase == Phase::Running {
            let copying = self.snap.media.is_some() && i.stages.iter().any(|s| s.id == "download" && s.state != StageState::Done);
            let keep = if copying { "Keep this PC awake and plugged in, and leave the installer’s USB drive in until macOS has been copied from it." } else { "Keep this PC awake and plugged in." };
            let said = w::para(ui, Type::Body, INK2, if no_net { keep.to_string() } else { format!("{keep} Nothing more is needed from you until it is done.") });
            w::status(ui, keep, said.rect);
        }
        if let Some(Ok(_)) = &i.log_copy {
            w::para(ui, Type::Small, INK2, "A copy of the log is on the installer’s USB drive, in the folder called logs. It has no passwords in it.");
        }
    }

    /// The log: machine text, so Martian Mono, in the Details box (5.9).
    fn log_view(&mut self, ui: &mut Ui) {
        // as tall as its lines need and no taller than 220; long lines wrap. The newest few hundred: the whole log is on
        // the USB drive
        let total = self.backend.state(|s| s.log.lines.len());
        egui::Frame::NONE.fill(PAPER).stroke(Stroke::new(w::px(ui, 1.0), LINE)).inner_margin(egui::Margin::same(8)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            egui::ScrollArea::vertical().id_salt("log").max_height(204.0).auto_shrink([false, true]).stick_to_bottom(true).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            let lines: Vec<LogLine> = self.backend.state(|s| s.log.lines.iter().skip(total.saturating_sub(300)).cloned().collect());
            for l in lines {
                let c = match l.level {
                    "error" => RED,
                    _ if l.source == Source::Installer => INK,
                    _ => INK2,
                };
                let who = match l.source {
                    Source::Installer => "installer",
                    Source::Core => "core     ",
                    Source::Kernel => "kernel   ",
                };
                let (m, s) = ((l.t / 60.0) as u64, l.t % 60.0);
                ui.add(egui::Label::new(egui::RichText::new(format!("{m:3}:{s:04.1}  {who}  {}", l.text.replace('\t', "  "))).font(font(Type::Mono)).color(c)).wrap());
            }
            });
        });
    }

    // ---- done (6.9) ------------------------------------------------------------------------------------------
    fn done(&mut self, ui: &mut Ui) {
        let i = self.snap.install.clone();
        let user = if i.user.is_empty() { self.user.clone() } else { i.user.clone() };
        w::text(ui, Type::State, INK, format!("{MACOS} is installed."));
        let on = i.disk.as_ref().map(|d| format!(" It is on your {}.", drive_name(&self.snap.disks, d))).unwrap_or_default();
        w::para(ui, Type::Title, INK2, format!("It took {}.{on} Your login on the new system is “{user}”.", spoken_duration(i.elapsed)));
        w::text(ui, Type::SysLabel, MUTED, self.snap.versions.plain_line());
        w::rule(ui);
        // above the steps: whoever restarts without scrolling down has to have seen it
        if let Some(t) = i.outcome.as_ref().and_then(|_| locked_windows(&self.snap.disks)) {
            w::notice(ui, Tone::Note, "", t, |_| {});
        }
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = S8;
            if i.disk.as_ref().is_some_and(|d| d.bus == Bus::Usb) {
                w::numbered(ui, 1, "Restart, and start from your new USB drive.", "Take out the installer’s USB drive when the screen goes dark. Then press the PC’s boot-menu key as it starts (F12 on most PCs) and choose the drive you installed to.");
            } else {
                w::numbered(ui, 1, "Restart, and take out the installer’s USB drive.", "Pull it out when the screen goes dark, so the PC starts from its own drive. If you started over the network, there is nothing to remove.");
            }
            // with another system still starting first, how to reach macOS comes before what its first start is like
            if let Some(t) = i.outcome.as_ref().and_then(|o| installed_other_first(o, &self.snap.vendor)) {
                w::notice(ui, Tone::Note, "", &t, |_| {});
            }
            w::numbered(ui, 2, "Give the first start a few minutes.", "macOS sets itself up the first time. The screen may stay on the progress bar for a while.");
            w::numbered(ui, 3, &format!("Log in as {user}."), "Use the password you chose here.");
        });
        if let Some(o) = &i.outcome {
            // another system is in this PC: what starts, as the firmware kept it (said above where that one still does)
            if installed_other_first(o, &self.snap.vendor).is_none() {
                w::notice(ui, Tone::Note, "", &start_text(o, &self.snap.vendor), |_| {});
            }
        } else if matches!(i.place, Place::Beside(_)) {
            w::para(ui, Type::Small, INK2, &after_beside_text(i.boot_entry.as_ref()));
        }
        // What to do if the PC does not start macOS, what may start from now on, and where help is: high enough to be
        // read without scrolling. Beside another system the text above has already said what may start.
        let after = if i.outcome.is_some() || matches!(i.place, Place::Beside(_)) { "" } else { " No other system was found on this PC." };
        let first = format!("If macOS doesn’t start, try this first: turn off Resize BAR. {RESIZE_BAR_WHERE}");
        let laptop = if self.snap.hw.laptop { format!(" {LAPTOP_TIP}") } else { String::new() };
        told(ui, Tone::Note, "", &format!("{first} {SCREENS_TIP}{laptop}"));
        let reminder = format!("If that isn’t it: switch the PC on again and press its boot-menu key as it starts (F12 on most PCs; F8, F9, F11 or Esc on others), then choose this drive.{after} Still stuck? Take a photo of the screen and ask in the Anathema Discord: discord.gg/ZSQxYC8RT7.");
        w::notice(ui, Tone::Note, "", &reminder, |_| {});
        if let Some(Ok(_)) = &i.log_copy {
            w::para(ui, Type::Small, INK2, "A copy of the log is on the installer’s USB drive, in the folder called logs. It has no passwords in it.");
        }
        // What will not work is said once more, plainly. Nothing here that only worries.
        let rows: Vec<Row> = self.snap.hw.items.iter().map(describe).filter(|r| r.status == Support::Unsupported).collect();
        let mut miss: Vec<&str> = rows.iter().map(|r| r.short).collect();
        miss.dedup();
        if !miss.is_empty() {
            w::para(ui, Type::Small, INK2, format!("A reminder: {} won’t work in macOS on this PC yet.", join_and(&miss)));
        }
    }
}

const RESIZE_BAR_WHERE: &str = "It is in the PC’s setup screen (BIOS), and may also be called Re-Size BAR or Smart Access Memory. If macOS still stops, turn off Above 4G Decoding too.";
/// A drive card narrower than this (a 640 by 480 screen) keeps the model on one line.
const WRAP_FROM: f32 = 320.0;

pub const SCREENS_TIP: &str = "Tip: some PCs only start with one screen. If more than one is connected, leave only one plugged in.";
pub const LAPTOP_TIP: &str = "A laptop’s own keyboard and touchpad may not work in macOS. Have a USB keyboard and mouse ready.";

/// The network screen's sentence when the USB drive has macOS.
pub const OFFLINE_OK: &str = "This USB drive has a copy of macOS, so you can go on without a connection.";

// ---- helpers ---------------------------------------------------------------------------------------------

/// A notice whose words tests and the debug port can read, like every control.
fn told(ui: &mut Ui, tone: Tone, title: &str, body: &str) {
    let rect = ui.scope(|ui| w::notice(ui, tone, title, body, |_| {})).response.rect;
    w::status(ui, &format!("{title} {body}"), rect);
}

/// Machine text in a box: 1 px `line` border, 8 padding, Martian Mono (5.9).
fn mono_box(ui: &mut Ui, s: &str, min_h: f32) {
    let width = ui.available_width();
    egui::Frame::NONE.stroke(Stroke::new(w::px(ui, 1.0), LINE)).inner_margin(egui::Margin::same(8)).show(ui, |ui| {
        ui.set_width(width - 16.0);
        ui.set_min_height(min_h);
        ui.add(egui::Label::new(egui::RichText::new(s).font(font(Type::Mono)).color(INK2).line_height(Some(leading(Type::Mono)))).wrap());
    });
}

fn upper_first(s: &str) -> String {
    // a first word with capitals inside it is a name (xHCI, macOS): it stays as it is
    if s.split_whitespace().next().is_some_and(|w| w.chars().skip(1).any(char::is_uppercase)) {
        return s.to_string();
    }
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
}

fn join_and(w: &[&str]) -> String {
    match w {
        [] => String::new(),
        [a] => a.to_string(),
        [a, b] => format!("{a} and {b}"),
        _ => format!("{} and {}", w[..w.len() - 1].join(", "), w[w.len() - 1]),
    }
}

fn thousands(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// "48 minutes", "1 hour 5 minutes": a time that has passed, in a sentence.
fn spoken_duration(secs: f64) -> String {
    let m = (secs / 60.0).round().max(1.0) as u64;
    let mins = |m: u64| if m == 1 { "1 minute".to_string() } else { format!("{m} minutes") };
    match (m / 60, m % 60) {
        (0, m) => mins(m),
        (1, 0) => "1 hour".to_string(),
        (h, 0) => format!("{h} hours"),
        (1, m) => format!("1 hour {}", mins(m)),
        (h, m) => format!("{h} hours {}", mins(m)),
    }
}

/// DESIGN.md 7.2: bytes as `{done} of {total}`, binaries as programs, files as files.
pub fn stage_detail(st: &Stage) -> String {
    if st.total == 0 {
        return String::new();
    }
    // a count that has reached its end while the step still runs (it has more to do than what it counted) would
    // read as "finished, and yet not": say what is true
    if st.done >= st.total && st.state == StageState::Active {
        return "finishing this step".to_string();
    }
    match st.unit.as_str() {
        // the translation counts the bytes of program code it has been through: a share says more than a size nobody
        // has a feeling for
        "bytes" if st.id == "translate" => format!("{:.0} % of the programs", st.done as f64 * 100.0 / st.total as f64),
        "bytes" => {
            let f = |b: u64| if st.total >= 1_000_000_000 { format!("{:.1} GB", b as f64 / 1e9) } else { format!("{:.0} MB", b as f64 / 1e6) };
            let speed = st.rate.filter(|_| st.id == "download" && st.state == StageState::Active && st.note.is_empty()).map(|r| format!("{SEP}{}", speed(r))).unwrap_or_default();
            format!("{} of {}{speed}", f(st.done), f(st.total))
        }
        "binaries" => format!("{} of {} programs", thousands(st.done), thousands(st.total)),
        unit => format!("{} of {} {unit}", thousands(st.done), thousands(st.total)),
    }
}

/// How fast it comes, as people read it off a download.
fn speed(bytes_a_second: f64) -> String {
    match bytes_a_second / 1e6 {
        m if m >= 10.0 => format!("{m:.0} MB/s"),
        m if m >= 0.1 => format!("{m:.1} MB/s"),
        m => format!("{:.0} KB/s", m * 1e3),
    }
}

/// DESIGN.md 7.1: a failure as the plain message, the next step, the button and what the button does. The core's
/// own text, hint and code go to Details, never into these.
pub fn failure_words(f: Option<&Failure>) -> (&'static str, String, &'static str, Act) {
    let code = f.map(|f| f.code.as_str()).unwrap_or("");
    match code {
        "license" => ("Apple’s license couldn’t be checked.", "Check your internet connection, then try again.".into(), "Try again", Act::Retry),
        // a damaged part of the USB drive's copy, and no network to get it from
        "media" => ("Part of macOS on the USB drive can’t be read.", "Plug in an Ethernet cable or a phone with USB tethering, then try again.".into(), "Try again", Act::Retry),
        "network" => ("You appear to be offline.", "Connect to the internet, then try again.".into(), "Try again", Act::Retry),
        "timeout" => ("This step is taking too long.", "Check your connection, then try again.".into(), "Try again", Act::Retry),
        "fetch" => ("macOS couldn’t be downloaded from Apple.", "Check your internet connection, then try again.".into(), "Try again", Act::Retry),
        "space" => ("There isn’t enough free space.", "The drive is smaller than this installation needs. Choose another drive.".into(), "Choose another drive", Act::ChooseAgain),
        "assets" | "translator" => ("This installer is missing some files it needs.", "Make the installer’s USB drive again from a fresh download.".into(), "Shut down", Act::PowerOff),
        "prepare-check" if f.is_some_and(|f| f.disk_erased) => ("The drive was removed or changed.", "It may already have been erased. Choose the drive again.".into(), "Choose another drive", Act::ChooseAgain),
        "prepare-check" => ("The drive was removed or changed.", "Nothing was erased. Choose the drive again.".into(), "Choose another drive", Act::ChooseAgain),
        "prepare" | "disk" | "write" => ("Writing to the drive didn’t finish.", "Try again. If it fails twice, choose another drive. Details say what happened.".into(), "Try again", Act::Retry),
        "" | "failed" | "aot" | "core" => ("It stopped before it finished.", "Try again. It picks up where it stopped.".into(), "Try again", Act::Retry),
        _ => ("Something went wrong.", "Try again. If it keeps happening, open Details below and ask on the Anathema Discord.".into(), "Try again", Act::Retry),
    }
}

/// With macOS from the USB drive and no connection, a step that failed for no reason we know may have wanted something
/// the drive does not have. Trying the same again would then fail the same way.
pub fn offline_retry(f: Option<&Failure>) -> Option<&'static str> {
    matches!(f.map_or("", |f| f.code.as_str()), "" | "failed" | "core").then_some("Connect this PC to the internet with an Ethernet cable or a phone’s USB tethering, then try again. It picks up where it stopped.")
}

fn suggest_user(full: &str) -> String {
    let first = full.split_whitespace().next().unwrap_or("");
    let mut u: String = first.chars().filter_map(|c| {
        let c = c.to_ascii_lowercase();
        match c {
            'a'..='z' | '0'..='9' => Some(c),
            'ä' | 'á' | 'à' | 'â' | 'å' | 'ã' => Some('a'),
            'ö' | 'ó' | 'ò' | 'ô' | 'ø' | 'õ' => Some('o'),
            'ü' | 'ú' | 'ù' | 'û' => Some('u'),
            'é' | 'è' | 'ê' | 'ë' => Some('e'),
            'í' | 'ì' | 'î' | 'ï' => Some('i'),
            'ñ' => Some('n'),
            'ç' => Some('c'),
            'ß' => Some('s'),
            _ => None,
        }
    }).collect();
    while u.chars().next().is_some_and(|c| c.is_ascii_digit()) {
        u.remove(0);
    }
    u.truncate(31);
    u
}

/// The line that tells this drive from the others. As much of the serial number as the text installer and the loader
/// show, so that people can compare them.
pub fn which_drive(d: &Disk) -> String {
    let serial: Vec<char> = d.serial.trim().chars().collect();
    format!("{}  /  {}  /  serial ending {}", d.model, bus_name(d), serial[serial.len().saturating_sub(6)..].iter().collect::<String>())
}

/// A copy of this drive is in the PC too: easy to take one for the other, and perhaps the two halves of a mirror.
pub fn copy_note(all: &[Disk], d: &Disk) -> Option<String> {
    let end = |d: &Disk| {
        let s: Vec<char> = d.serial.trim().chars().collect();
        s[s.len().saturating_sub(6)..].iter().collect::<String>()
    };
    let names: Vec<String> = copies(all, d).iter().map(|o| format!("the {} with the serial number ending in {}", o.friendly(), end(o))).collect();
    (!names.is_empty()).then(|| format!("This drive has a copy in this PC: {}. This one’s serial number ends in {}. They may belong together as a mirror (RAID): then changing one damages both. Go on only if you know that they don’t, and that this is the right one.", names.join(" and "), end(d)))
}

pub fn bus_name(d: &Disk) -> &'static str {
    match (d.bus, d.rotational) {
        (Bus::Nvme, _) => "NVMe SSD",
        (Bus::Sata, true) => "Hard disk drive",
        (Bus::Sata, false) => "SATA SSD",
        (Bus::Usb, _) => "USB",
        (Bus::Mmc, _) => "Built-in flash",
        (Bus::Virtual, _) => "Virtual drive",
        (Bus::Other, true) => "Hard disk drive",
        (Bus::Other, false) => "Internal drive",
    }
}

/// Why a drive that holds only an installation of ours has no "Start over…".
pub const LOOKS_DAMAGED: &str = "This looks like a finished installation with a damaged boot partition. Nothing was changed.";

/// What a drive without partitions is called when there is data on it. Only a drive that reads as zeros is empty.
pub const UNRECOGNISED: &str = "contains data we don’t recognise, may be encrypted";

pub fn contents(d: &Disk) -> String {
    if !d.systems.is_empty() {
        // behind another name it is in the middle of a sentence
        let said = |(i, s): (usize, &String)| if i > 0 && s == UNFINISHED { "an unfinished Anathema installation".to_string() } else { s.clone() };
        return d.systems.iter().enumerate().map(said).collect::<Vec<_>>().join(" and ");
    }
    match d.parts.len() {
        0 if d.unrecognised => UNRECOGNISED.into(),
        0 if d.table.is_empty() => "Empty".into(),
        0 => "Nothing on it".into(),
        1 => "1 section in use".into(),
        n => format!("{n} sections in use"),
    }
}

/// DESIGN.md 7.3, for internal drives.
fn refusal_text(r: &Refusal) -> String {
    match r {
        Refusal::BootMedium => "This is the installer’s own USB drive.".into(),
        Refusal::External => "This is a removable drive. macOS goes on an internal drive, or on an empty USB drive.".into(),
        Refusal::UsbNotEmpty => "This USB drive isn’t empty. The easiest way is to use a new, empty one. To use this one, first save what you need from it, then overwrite the whole drive with zeros on another computer. Deleting the files or formatting it isn’t enough.".into(),
        Refusal::TooSmall { need } => format!("Use a drive of {} or larger.", human_size(*need)),
        Refusal::ReadOnly => "This drive can’t be written to right now. It may be read-only.".into(),
        Refusal::Sector(_) => "This drive uses a sector size the installer can’t write.".into(),
        Refusal::InUse => "This drive is in use.".into(),
        Refusal::NoSerial => "This drive can’t be identified reliably.".into(),
        Refusal::Group => "This drive works together with another drive as one (RAID or similar). Erasing it could destroy what’s on the other one too. Use another drive.".into(),
        Refusal::SameSerial => "Another drive here has the same serial number. Unplug one of the two, then choose Look again.".into(),
    }
}

pub fn part_label(p: &Part) -> String {
    let what = if !p.label.is_empty() && !p.fs.is_empty() {
        format!("{} ({})", p.label, p.fs)
    } else if !p.fs.is_empty() {
        format!("{} ({})", if p.kind.is_empty() { "A section" } else { &p.kind }, p.fs)
    } else if !p.kind.is_empty() {
        p.kind.clone()
    } else {
        format!("Section {} of the drive", p.number)
    };
    format!("{what}, {}", human_size(p.size))
}

/// A partition as the drive page calls it: ours from an unfinished installation by name, everything else as before.
fn page_part_label(d: &Disk, p: &Part) -> String {
    match d.parts.iter().position(|x| x.number == p.number && x.start == p.start).and_then(|i| half_made(d, i)) {
        Some(name) => format!("{name}, {}", human_size(p.size)),
        None => part_label(p),
    }
}

/// "Start over…" can be used on this drive: it takes off our own partitions and nothing else.
fn can_start_over(d: &Disk) -> bool {
    (d.is_unfinished() || d.stopped_beside()) && matches!(d.refusal, None | Some(Refusal::InUse))
}

/// Erasing this drive would destroy something.
fn erasing_destroys(d: &Disk) -> bool {
    !d.is_empty() || d.unrecognised
}

/// What the page says, before "Install…" is pressed, when installing means erasing a drive that holds something: the
/// title and the sentences under it.
fn erase_warning(d: &Disk) -> (String, String) {
    let others: Vec<&str> = d.systems.iter().map(String::as_str).filter(|s| *s != UNFINISHED).collect();
    let ours = d.systems.iter().any(|s| s == UNFINISHED);
    let included = match (others.is_empty(), ours) {
        (false, _) => format!(", {} included", join_and(&others)),
        (true, true) => ", the unfinished installation included".to_string(),
        (true, false) => String::new(),
    };
    let keep = if others.is_empty() { "the rest of the drive".to_string() } else { join_and(&others) };
    let body = if !d.regions().is_empty() {
        format!("To keep {keep}, use the free space instead.")
    } else if can_start_over(d) && d.stopped_beside() {
        format!("To keep {keep}, choose “Start over…” first. It removes only what Anathema added.")
    } else if !others.is_empty() {
        format!("To keep {keep}, choose another drive.")
    } else {
        String::new()
    };
    (format!("Installing now erases everything on this drive{included}."), body)
}

/// What installing into `region` leaves alone, in the user's terms: every section but the empty one that is replaced.
pub fn what_is_kept(d: &Disk, region: &Region) -> Vec<String> {
    let mut parts = d.kept(region);
    parts.sort_by(|a, b| b.size.cmp(&a.size));
    let mut v: Vec<String> = vec![];
    for p in parts.iter().take(5) {
        v.push(format!("{}.", page_part_label(d, p)));
    }
    if parts.len() > 5 {
        v.push(format!("{} more sections of the drive.", parts.len() - 5));
    }
    v
}

/// What erasing this drive destroys, in the user's terms.
pub fn what_is_lost(d: &Disk) -> Vec<String> {
    if d.systems.len() == 1 && d.systems[0] == UNFINISHED {
        return vec!["An installation of macOS that was started on this drive and never finished. Nothing on it can be used as it is.".to_string()];
    }
    if d.unrecognised {
        return vec!["Data we don’t recognise. It may be encrypted.".to_string()];
    }
    let mut v: Vec<String> = d.systems.iter().map(|s| format!("{s}, and everything stored in it.")).collect();
    let mut parts: Vec<&Part> = d.parts.iter().collect();
    parts.sort_by(|a, b| b.size.cmp(&a.size));
    for p in parts.iter().take(4) {
        v.push(format!("{}.", part_label(p)));
    }
    if parts.len() > 4 {
        v.push(format!("{} more sections of the drive.", parts.len() - 4));
    }
    v
}

/// The drive as a bar: each partition a piece in proportion, free space left as paper. The palette has no
/// colours to spare, so pieces alternate between ink tones and each is named in the legend.
fn disk_map(ui: &mut Ui, d: &Disk, legend: bool) {
    const TONES: [egui::Color32; 4] = [INK, MUTED, INK2, LINE];
    ui.add_space(S4);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 12.0), Sense::hover());
    let rect = w::snap_rect(ui, rect);
    ui.painter().rect(rect, 0, PAPER, Stroke::new(w::px(ui, 1.0), INK), StrokeKind::Inside);
    let inner = rect.shrink(w::px(ui, 1.0) + 1.0);
    let scale = inner.width() / d.size.max(1) as f32;
    let clip = ui.painter().with_clip_rect(inner);
    for (k, p) in d.parts.iter().enumerate() {
        let x0 = inner.min.x + p.start as f32 * scale;
        let wd = (p.size as f32 * scale).max(3.0);
        clip.rect_filled(w::snap_rect(ui, Rect::from_min_max(pos2(x0, inner.min.y), pos2((x0 + wd - 1.0).max(x0 + 2.0), inner.max.y))), 0, TONES[k % TONES.len()]);
    }
    if !legend || d.parts.is_empty() {
        return;
    }
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(S4, 0.0);
        for (k, p) in d.parts.iter().enumerate() {
            let galley = ui.painter().layout_no_wrap(page_part_label(d, p), font(Type::SysLabel), INK2);
            let (r, _) = ui.allocate_exact_size(vec2(14.0 + galley.size().x + S12, 22.0), Sense::hover());
            let sq = w::snap_rect(ui, Rect::from_min_size(pos2(r.min.x, r.center().y - 4.0), vec2(8.0, 8.0)));
            ui.painter().rect_filled(sq, 0, TONES[k % TONES.len()]);
            ui.painter().galley(pos2(r.min.x + 14.0, r.center().y - galley.size().y / 2.0 - 1.0), galley, INK2);
        }
    });
}

// ---- the hardware check in plain words -----------------------------------------------------------------------

pub struct Row {
    pub status: Support,
    /// the label column: Processor, Memory, Graphics, ...
    pub label: &'static str,
    /// one or two words for a sentence ("Wi-Fi")
    pub short: &'static str,
    pub name: String,
    pub detail: String,
    /// ids and the core's own words, for Details
    pub technical: String,
    /// another word for the badge than the status's own ("Good" for Secure Boot being off)
    pub chip: Option<&'static str>,
}

fn vendor(name: &str) -> &'static str {
    let id = name.rsplit('[').next().unwrap_or(name).trim_end_matches(']');
    match id.split(':').next().unwrap_or("") {
        "8086" => "Intel",
        "10ec" => "Realtek",
        "14e4" => "Broadcom",
        "168c" | "17cb" => "Qualcomm Atheros",
        "14c3" => "MediaTek",
        "1022" => "AMD",
        "1002" => "AMD Radeon",
        "10de" => "NVIDIA",
        "144d" => "Samsung",
        "15b7" | "1b96" => "Western Digital",
        "1c5c" => "SK hynix",
        "c0a9" | "1344" => "Micron",
        "1e0f" => "Kioxia",
        "2646" => "Kingston",
        "1987" => "Phison",
        "126f" => "Silicon Motion",
        "1b21" => "ASMedia",
        "1af4" => "VirtIO",
        "1234" | "1b36" => "QEMU",
        "15ad" => "VMware",
        "1969" | "1cc1" => "Atheros",
        "11ab" | "1b4b" => "Marvell",
        "1d6a" => "Aquantia",
        _ => "",
    }
}

/// "Intel(R) Core(TM) i7-4790K CPU @ 4.00GHz" the way the box says it: "Intel Core i7-4790K, 4th generation".
fn processor_name(raw: &str) -> String {
    let mut n = raw.replace("(R)", "").replace("(TM)", "").replace("(tm)", "").replace(" CPU", "").replace(" Processor", "");
    if let Some(at) = n.find('@') {
        n.truncate(at);
    }
    let n = n.split_whitespace().collect::<Vec<_>>().join(" ");
    // Intel's model number starts with the generation: i7-4790K is the 4th, i9-10850K the 10th
    let gen = n.split_whitespace().find_map(|w| {
        let digits: String = w.strip_prefix("i3-").or(w.strip_prefix("i5-")).or(w.strip_prefix("i7-")).or(w.strip_prefix("i9-"))?.chars().take_while(char::is_ascii_digit).collect();
        match digits.len() {
            4 => digits[..1].parse::<u32>().ok(),
            5 => digits[..2].parse::<u32>().ok(),
            _ => None,
        }
    });
    match gen {
        Some(g) => format!("{n}, {g}{} generation", match (g % 10, g % 100) { (1, x) if x != 11 => "st", (2, x) if x != 12 => "nd", (3, x) if x != 13 => "rd", _ => "th" }),
        None => n,
    }
}

/// The driver from the list for a part that has none in Anathema, by the id in the part's name ("… [8086:08b1]", or the
/// id alone). Approved drivers only: test drivers are for people who ask for them, and this page has no place to.
pub fn driver_for<'a>(item: &CheckItem, drivers: &'a [FoundDriver]) -> Option<&'a FoundDriver> {
    if item.status != Support::Unsupported {
        return None;
    }
    let id = item.name.rsplit('[').next().unwrap_or_default().trim_end_matches(']');
    drivers.iter().find(|d| d.level == "approved" && d.hardware.strip_prefix("pci:") == Some(id))
}

/// What the page says about it. The name is somebody else's text: cut to the length the list allows, one line.
pub fn driver_line(d: &FoundDriver) -> String {
    let name: String = d.name.chars().filter(|c| !c.is_control()).take(40).collect();
    format!("Somebody made a driver for this. You can try it in Anathema after installing: {name}, an approved driver.")
}

/// One line of the core's check, said for the person whose PC it is. The verdict (works, partly, not yet, untested)
/// is the core's, from its hardware table; the words are ours, and the core's own text and the device ids stay
/// behind Details.
pub fn describe(i: &CheckItem) -> Row {
    use Support::*;
    let v = vendor(&i.name);
    let low = i.detail.to_lowercase();
    let wifi = i.item == "network" && (low.contains("wi-fi") || low.contains("wifi") || i.name.to_lowercase().contains("wireless") || i.name.to_lowercase().contains("wi-fi"));
    // a name the core gave ("Intel I217-LM [8086:153a]") is used without its id; a bare id becomes the maker's name
    let plain = i.name.split(" [").next().unwrap_or(&i.name).trim();
    let bare_id = plain.len() == 9 && plain.as_bytes().get(4) == Some(&b':');
    let named = |kind: &str| if !bare_id { plain.to_string() } else if v.is_empty() { kind.to_string() } else { format!("{v} {}", kind.to_lowercase()) };
    let secure_boot_on = plain.to_lowercase().ends_with(" on");
    let (label, short, name): (&'static str, &'static str, String) = match i.item.as_str() {
        "cpu" => ("Processor", "the processor", processor_name(plain)),
        "ram" => ("Memory", "memory", plain.to_string()),
        "firmware" => ("Startup", "the way this PC starts", plain.to_string()),
        "secure-boot" => ("Secure Boot", "Secure Boot", if secure_boot_on { "On" } else if plain.to_lowercase().ends_with(" off") { "Off" } else { plain }.to_string()),
        "storage" => ("Storage", "its drives", if v.is_empty() { "Storage".to_string() } else { format!("{v} storage") }),
        "network" if wifi => ("Network", "Wi-Fi", named("Wi-Fi")),
        "network" => ("Network", "the wired network", named("Ethernet")),
        "gpu" => ("Graphics", "graphics", named("Graphics")),
        "audio" => ("Sound", "sound", named("Sound")),
        "usb" => ("USB", "USB", if v.is_empty() { "USB ports".to_string() } else { format!("{v} USB ports") }),
        _ => ("Other", "a device", plain.to_string()),
    };
    let detail: &str = match (i.item.as_str(), i.status, wifi) {
        ("cpu", Supported, _) => "Expected to work. People have reached the desktop on processors like this one.",
        ("cpu", Partial, _) if i.name.contains("AMD") => "Experimental. A few people have reached the desktop on AMD PCs.",
        ("cpu", Partial | Unknown, _) => "Nobody has told us yet whether macOS runs on this processor.",
        ("cpu", Unsupported, _) if i.detail.contains("kernel does not know") => "macOS most likely doesn’t start on this processor.",
        ("cpu", Unsupported, _) => "macOS can’t run on this processor.",
        ("ram", Supported, _) => "",
        ("ram", _, _) => "Less than 8 GB. macOS will feel slow.",
        ("firmware", Supported, _) => "",
        ("firmware", _, _) => "This PC was started the old way (BIOS or “legacy” mode). macOS needs UEFI: choose it in the PC’s setup screen and start the installer again.",
        ("secure-boot", Supported, _) => "",
        ("secure-boot", Unsupported | Partial, _) => "If this PC has Windows with BitLocker, save its recovery key first: Windows can ask for it afterwards. Then turn Secure Boot off in the PC’s setup screen (BIOS), before starting macOS.",
        ("secure-boot", Unknown, _) => "We couldn’t tell whether Secure Boot is on. If macOS doesn’t start: if Windows uses BitLocker, save its recovery key first, then turn Secure Boot off in the PC’s setup screen (BIOS).",
        ("storage", Supported, _) => "Your drives can be used.",
        ("storage", Partial, _) => "Your drives should work. This kind hasn’t been tried on many PCs yet.",
        ("storage", Unknown, _) => "We don’t know yet whether macOS can use these drives.",
        ("storage", Unsupported, _) => "macOS can’t use the drives the way this PC is set up. In the PC’s setup screen (BIOS), switch the storage setting from RAID to AHCI, then start the installer again.",
        ("network", Supported, true) => "Wi-Fi works in macOS.",
        ("network", Partial, true) => "Wi-Fi should work in macOS. It hasn’t been tried on every PC yet.",
        ("network", Unsupported, true) => "Wi-Fi won’t work in macOS on this PC yet. Plan on an Ethernet cable.",
        ("network", Unknown, true) => "We don’t know yet whether this Wi-Fi works in macOS. Plan on an Ethernet cable.",
        ("network", Supported, false) => "Works in macOS.",
        ("network", Partial, false) => "Should work in macOS. It hasn’t been tried on every PC yet.",
        ("network", Unsupported, false) => "Won’t work in macOS yet. A USB Ethernet adapter may help.",
        ("network", Unknown, false) => "We don’t know yet whether this works in macOS.",
        ("gpu", Supported, _) => "Works in macOS.",
        ("gpu", Partial, _) => "Shows the desktop. Animations and games will be slow.",
        ("gpu", Unknown, _) => "We don’t know yet how well this works. Expect a slow but usable desktop.",
        ("gpu", Unsupported, _) => "macOS can’t show a picture with this yet.",
        ("audio", Supported, _) => "Sound works in macOS.",
        ("audio", Partial, _) => "Sound should work in macOS, with limits.",
        ("audio", Unsupported, _) => "No sound in macOS on this PC for now.",
        ("audio", Unknown, _) => "We don’t know yet whether sound works in macOS on this PC.",
        ("usb", Supported, _) => "USB works in macOS.",
        ("usb", Partial, _) => "USB works in macOS. On a PC with very many ports, a few may stay off.",
        ("usb", Unknown, _) => "These are older USB ports that haven’t been tried. Use a USB 3 port (often blue) if something isn’t found.",
        ("usb", Unsupported, _) => "These USB ports won’t work in macOS yet.",
        _ => "",
    };
    // "Off" is the good answer for Secure Boot, so its badge says so instead of "Works"
    let chip = match (i.item.as_str(), i.status) {
        ("cpu", Supported) => Some("Expected"),
        ("secure-boot", Supported) => Some("Good"),
        ("secure-boot", Partial | Unsupported) => Some("Turn off"),
        _ => None,
    };
    let technical = if matches!(i.item.as_str(), "ram" | "firmware" | "secure-boot") { String::new() } else { format!("{}\n{}: {}", i.name, i.item, if i.detail.is_empty() { "-" } else { &i.detail }) };
    Row { status: i.status, label, short, name, detail: detail.to_string(), technical, chip }
}

/// The mark and the right-hand text of one step in the list, and whether that text is a guess.
/// A finished step shows what it took (nothing for one that was over at once); a step ahead shows a guess, worded
/// and set as a guess, but only while the installation runs: once it has stopped or failed, nothing is "now" and no
/// guess about the rest makes sense.
pub fn stage_row(st: &Stage, phase: Phase) -> (Mark, String, bool) {
    let running = phase == Phase::Running;
    match st.state {
        StageState::Done if st.secs >= 1.0 => (Mark::Done, format!("took {}", exact_duration(st.secs)), false),
        StageState::Done => (Mark::Done, String::new(), false),
        StageState::Active if running => (Mark::Running, "now".to_string(), false),
        StageState::Active => (Mark::Running, "stopped here".to_string(), false),
        StageState::Failed => (Mark::Failed, "stopped here".to_string(), false),
        // no guess per step ahead: guesses move about, and the one range for all of it is above
        StageState::Pending => (Mark::Later, String::new(), true),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The text installer and the loader show six characters too: people compare them before they clear a drive.
    #[test]
    fn a_drive_is_named_with_the_last_six_characters_of_its_serial_number() {
        let mut d = crate::platform::sim::demo_disks().remove(0);
        assert_eq!(which_drive(&d), "Samsung SSD 970 EVO Plus 500GB  /  NVMe SSD  /  serial ending 512345");
        for (serial, shown) in [(" WD-WXK2A80P1T6R ", "0P1T6R"), ("1234", "1234"), ("", "")] {
            d.serial = serial.into();
            assert!(which_drive(&d).ends_with(&format!("serial ending {shown}")), "{serial}");
        }
    }

    #[test]
    fn a_stopped_installation_shows_no_step_as_running_and_guesses_nothing() {
        let stage = |state, secs, left| Stage { id: "download", title: "Downloading macOS from Apple…", state, done: 0, total: 0, unit: String::new(), rate: None, secs, left, note: String::new() };
        let active = stage(StageState::Active, 80.0, 0.0);
        let ahead = stage(StageState::Pending, 0.0, 660.0);
        assert_eq!(stage_row(&active, Phase::Running).1, "now");
        // no guess per step ahead, running or not
        assert_eq!(stage_row(&ahead, Phase::Running).1, "");
        for over in [Phase::Stopped, Phase::Failed] {
            assert_eq!(stage_row(&active, over).1, "stopped here");
            assert_eq!(stage_row(&ahead, over).1, "", "no guess once nothing runs");
        }
        assert_eq!(stage_row(&stage(StageState::Done, 102.0, 0.0), Phase::Stopped).1, "took 1 min 42 s");
    }
}

/// A warning that macOS will probably not start on this PC.
pub struct WontStart {
    /// the sentences on "Check this PC"
    pub why: String,
    /// one line for the erase question
    pub short: String,
    /// what goes into the log when the person continues: the part's name and the check's own words
    pub record: String,
}
