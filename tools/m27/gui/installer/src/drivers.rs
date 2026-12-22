//! The "Drivers" step: with the person's permission, the parts of this PC are matched to extra drivers, and the ones
//! they tick are fetched before any drive is touched. A core without the `drivers` commands has no such step.

use crate::app::{Act, App, Foot, Screen};
use crate::backend::Cmd;
use crate::model::*;
use crate::theme::*;
use crate::widgets::{self as w, Btn, Tone};
use egui::{vec2, Align, Layout, Ui};

/// The one sentence about what happens when macOS doesn't start. The number of tries is the engine's.
pub const FALLBACK_NOTE: &str = "If macOS doesn’t start with these, Anathema goes back to starting without them after three tries.";
pub const QUESTION: &str = "Anathema can look at the parts in this PC and match them to extra drivers. The list is downloaded from us. Your PC’s details stay on this PC.";
pub const NEEDS_INTERNET: &str = "Extra drivers need the internet, and this PC isn’t connected.";
pub const ONLY_VM: &str = "Only tested in a virtual machine so far.";
pub const ON_PC: &str = "Tested on a real PC.";
pub const NOT_TESTED: &str = "Not tested yet.";
pub const NEEDED: &str = "Added as well: a ticked driver needs it.";
/// The ways to start without the extra drivers, for the Done screen: the key first, the file behind Details.
pub const HOLD_N: &str = "To start without them, hold N while the PC starts.";
pub const OFF_FILE: &str = "Or put a file called no-extra-drivers in the anathema folder of the boot partition.";

/// Why there is no list, in one sentence.
pub fn list_failure(code: &str) -> &'static str {
    match code {
        "drivers-network" => "The list of drivers couldn’t be downloaded: check the internet connection.",
        "drivers-signature" => "The list of drivers that arrived couldn’t be verified, so nothing from it is used.",
        _ => "We couldn’t check this PC for drivers this time.",
    }
}

/// Why the ticked drivers are not here, in one sentence.
pub fn fetch_failure(code: &str) -> &'static str {
    match code {
        "drivers-network" => "The drivers couldn’t be downloaded: check the internet connection.",
        "drivers-signature" => "A downloaded driver couldn’t be verified, so it isn’t used.",
        _ => "The drivers couldn’t be downloaded and checked.",
    }
}

/// "A, B (experimental), C (needed by A)"
pub fn names(added: &[Added]) -> String {
    added
        .iter()
        .map(|a| {
            let mut notes: Vec<String> = vec![];
            if a.experimental {
                notes.push("experimental".into());
            }
            if let Some(by) = &a.needed_by {
                notes.push(format!("needed by {by}"));
            }
            if notes.is_empty() {
                a.name.clone()
            } else {
                format!("{} ({})", a.name, notes.join(", "))
            }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// What the Done screen says about the drivers the installation was built with.
pub fn done_note(added: &[Added]) -> String {
    let (what, them) = if added.len() == 1 { ("Extra driver added", "it") } else { ("Extra drivers added", "them") };
    format!("{what}: {}. {}", names(added), HOLD_N.replace("them", them))
}

/// And about the ones the build had to leave out.
pub fn skipped_note(skipped: &[Added]) -> String {
    let (what, them) = if skipped.len() == 1 { ("This driver wasn’t added", "it") } else { ("These drivers weren’t added", "them") };
    format!("{what}: {}. macOS is installed without {them}.", names(skipped))
}

fn same_ids(a: &[String], b: &[String]) -> bool {
    a.iter().collect::<std::collections::BTreeSet<_>>() == b.iter().collect::<std::collections::BTreeSet<_>>()
}

impl App {
    pub fn has_drivers_step(&self) -> bool {
        self.snap.drivers.list != DriverList::Unsupported
    }

    /// The parts that can be added.
    fn addable(&self) -> Vec<&Driver> {
        match &self.snap.drivers.list {
            DriverList::Ready(v) => v.iter().filter(|d| d.state == DriverState::Add && d.id.is_some()).collect(),
            _ => vec![],
        }
    }

    /// The ticked drivers, each id once, in the order of the list.
    pub fn ticked_drivers(&self) -> Vec<Added> {
        let mut out: Vec<Added> = vec![];
        for d in self.addable() {
            let id = d.id.clone().unwrap_or_default();
            if self.driver_ticks.contains(&id) && out.iter().all(|a| a.id != id) {
                out.push(Added { id, name: d.name.clone(), experimental: d.tested != Some(Tested::Pc), needed_by: None });
            }
        }
        out
    }

    /// Whether what is here was fetched for exactly what is ticked now.
    fn drivers_are_here(&self) -> bool {
        let ids: Vec<String> = self.ticked_drivers().into_iter().map(|a| a.id).collect();
        ids.is_empty() || same_ids(&ids, &self.snap.drivers.fetched_for)
    }

    /// What the installation will be built with: exactly what the fetch for these ticks brought, unless it was given
    /// up on. That can be more than was ticked, when a driver needs another.
    pub fn chosen_drivers(&self) -> Vec<Added> {
        let ticked = self.ticked_drivers();
        if self.drivers_off || ticked.is_empty() || !self.drivers_are_here() {
            return vec![];
        }
        let by = if ticked.len() == 1 { ticked[0].name.clone() } else { "the ones you ticked".to_string() };
        self.snap
            .drivers
            .fetched
            .iter()
            .map(|id| {
                ticked.iter().find(|a| &a.id == id).cloned().unwrap_or_else(|| {
                    // the list names only what matches a part of this PC: a needed driver may not be on it
                    let listed = self.addable().into_iter().find(|d| d.id.as_ref() == Some(id));
                    let name = listed.map_or_else(|| "one more driver".to_string(), |d| d.name.clone());
                    // one the list did not name is not known to have been tried on a real PC
                    Added { id: id.clone(), name, experimental: listed.is_none_or(|d| d.tested != Some(Tested::Pc)), needed_by: Some(by.clone()) }
                })
            })
            .collect()
    }

    /// Start of each frame: the ticks a new list starts with, and moving on when a wait ends by itself.
    pub(crate) fn drivers_automatic(&mut self) {
        if self.snap.drivers.seq != self.ticks_seq {
            self.ticks_seq = self.snap.drivers.seq;
            let on: Vec<String> = self.addable().iter().filter(|d| d.tested == Some(Tested::Pc)).filter_map(|d| d.id.clone()).collect();
            self.driver_ticks = on.into_iter().collect();
        }
        if self.screen != Screen::Drivers {
            return;
        }
        if !self.has_drivers_step() {
            self.go(Screen::Licence);
        } else if self.drivers_waiting {
            match self.snap.drivers.fetch {
                DriverFetch::Running { .. } => {}
                DriverFetch::Failed(..) => self.drivers_waiting = false,
                DriverFetch::Idle => {
                    self.drivers_waiting = false;
                    if self.drivers_are_here() {
                        self.go(Screen::Licence);
                    }
                }
            }
        }
    }

    pub(crate) fn drivers_next(&mut self) {
        let ticked = self.ticked_drivers();
        self.drivers_off = false;
        let ids: Vec<String> = ticked.iter().map(|a| a.id.clone()).collect();
        self.backend.log("info", format!("drivers: chosen: {}", if ids.is_empty() { "none".to_string() } else { ids.join(", ") }));
        if self.drivers_are_here() {
            self.go(Screen::Licence);
        } else {
            self.drivers_waiting = true;
            self.backend.send(Cmd::DriversFetch(ids));
        }
    }

    /// "Skip" and "Go on without them".
    pub(crate) fn drivers_skip(&mut self) {
        self.drivers_off = true;
        let what = match (&self.snap.drivers.list, &self.snap.drivers.fetch) {
            (DriverList::NotAsked, _) => "skipped, nothing was read or downloaded",
            (DriverList::Ready(_), _) => "going on without extra drivers",
            _ => "skipped, there is no list",
        };
        self.backend.log("info", format!("drivers: {what}"));
        if matches!(self.snap.drivers.fetch, DriverFetch::Failed(..)) {
            self.backend.sh.set(|s| s.drivers.fetch = DriverFetch::Idle);
        }
        self.go(Screen::Licence);
    }

    /// "Start over" clears the choice and the permission with it.
    pub(crate) fn reset_drivers(&mut self) {
        self.driver_ticks.clear();
        self.drivers_off = false;
        self.drivers_waiting = false;
        self.backend.sh.set(|s| {
            if s.drivers.list != DriverList::Unsupported {
                s.drivers = Drivers { seq: s.drivers.seq, ..Drivers::default() };
            }
        });
    }

    /// With macOS on the USB drive the installer goes on without a network, but drivers cannot.
    fn drivers_offline(&self) -> bool {
        self.snap.media.is_some() && !self.snap.net.ready() && matches!(self.snap.drivers.list, DriverList::NotAsked | DriverList::Failed(..))
    }

    pub(crate) fn drivers_headline(&self) -> &'static str {
        match self.snap.drivers.list {
            DriverList::NotAsked | DriverList::Loading => "Find drivers for this PC?",
            _ => "Extra drivers.",
        }
    }

    pub(crate) fn drivers_foot(&self) -> Foot {
        let foot = Foot::default().back(true);
        if self.drivers_offline() {
            return foot.button(Btn::Plain, "Skip", true, Act::DriversSkip).button(Btn::Plain, "Try again", true, Act::DriversOnline);
        }
        match (&self.snap.drivers.list, &self.snap.drivers.fetch) {
            // as with Apple's license, Return never says yes for the person
            (DriverList::NotAsked, _) => foot.button(Btn::Plain, "Skip", true, Act::DriversSkip).button(Btn::Plain, "Check my PC", true, Act::DriversCheck),
            (DriverList::Loading, _) => foot.button(Btn::Plain, "Skip", true, Act::DriversSkip),
            (DriverList::Failed(..), _) => foot.button(Btn::Plain, "Skip", true, Act::DriversSkip).button(Btn::Primary, "Try again", true, Act::DriversCheck),
            (_, DriverFetch::Running { .. }) => foot.button(Btn::Plain, "Go on without them", true, Act::DriversSkip),
            (_, DriverFetch::Failed(..)) => foot.button(Btn::Plain, "Go on without them", true, Act::DriversSkip).button(Btn::Primary, "Try again", true, Act::DriversNext),
            _ => foot.button(Btn::Primary, "Next", true, Act::DriversNext),
        }
    }

    pub(crate) fn drivers(&mut self, ui: &mut Ui) {
        if self.drivers_offline() {
            said(ui, Type::Title, INK, NEEDS_INTERNET);
            if w::link(ui, "Network settings").clicked() {
                self.go(Screen::Network);
            }
            return;
        }
        match (self.snap.drivers.list.clone(), self.snap.drivers.fetch.clone()) {
            (DriverList::NotAsked, _) => {
                said(ui, Type::Title, INK, QUESTION);
            }
            (DriverList::Loading, _) => w::waiting(ui, "Checking this PC’s parts…", "This takes a few seconds."),
            (DriverList::Failed(code, text), _) => {
                w::notice(ui, Tone::Note, "", list_failure(&code), |_| {});
                w::status(ui, list_failure(&code), ui.min_rect());
                self.drivers_details(ui, "drivers-list", &format!("Code: {code}\n{text}"));
            }
            (DriverList::Ready(_), DriverFetch::Running { done, total }) => {
                w::text(ui, Type::Item, INK, "Downloading the drivers…");
                w::progress(ui, (total > 0).then(|| done as f32 / total as f32), false);
                w::para(ui, Type::Body, INK2, "Nothing on this PC is changed by this.");
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(250));
            }
            (DriverList::Ready(_), DriverFetch::Failed(code, text)) => {
                w::notice(ui, Tone::Note, "", fetch_failure(&code), |_| {});
                w::status(ui, fetch_failure(&code), ui.min_rect());
                w::para(ui, Type::Body, INK2, format!("You ticked: {}. Nothing on this PC has been changed by this.", names(&self.ticked_drivers())));
                self.drivers_details(ui, "drivers-fetch", &format!("Code: {code}\n{text}"));
            }
            (DriverList::Ready(parts), DriverFetch::Idle) => self.drivers_list(ui, &parts),
            (DriverList::Unsupported, _) => {}
        }
    }

    pub(crate) fn drivers_details(&mut self, ui: &mut Ui, key: &str, what: &str) {
        let mut open = self.open_details.contains(key);
        w::details(ui, "Details", &mut open);
        if open {
            self.open_details.insert(key.to_string());
            crate::screens::mono_box(ui, what, 0.0);
        } else {
            self.open_details.remove(key);
        }
    }

    fn drivers_list(&mut self, ui: &mut Ui, parts: &[Driver]) {
        // one row for a driver, however many of this PC's parts it is for
        let mut rows: Vec<Driver> = vec![];
        for d in parts {
            match rows.iter_mut().find(|r| d.state == DriverState::Add && d.id.is_some() && r.id == d.id) {
                Some(r) => r.device = format!("{}\n{}", r.device, d.device),
                None => rows.push(d.clone()),
            }
        }
        let of = |state: DriverState| -> Vec<(usize, &Driver)> { rows.iter().enumerate().filter(|(_, d)| if d.state == DriverState::Add && d.id.is_none() { state == DriverState::None } else { d.state == state }).collect() };
        let add = of(DriverState::Add);
        let lead = match add.len() {
            0 => "There are no extra drivers to add for this PC.",
            1 => "We have an extra driver for this PC. Tick it to add it.",
            _ => "We have extra drivers for this PC. Tick the ones to add.",
        };
        said(ui, Type::Title, INK, lead);
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = S8;
            if !add.is_empty() {
                heading(ui, "Drivers you can add");
                for (k, d) in &add {
                    self.driver_row(ui, *k, d);
                }
                if !self.ticked_drivers().is_empty() {
                    w::notice(ui, Tone::Note, "", FALLBACK_NOTE, |_| {});
                    w::status(ui, FALLBACK_NOTE, ui.min_rect());
                }
            }
            for (state, heading) in [(DriverState::Included, "Already work with every install"), (DriverState::None, "No driver yet")] {
                let group = of(state);
                if group.is_empty() {
                    continue;
                }
                ui.add_space(S8);
                self::heading(ui, heading);
                for (k, d) in group {
                    self.driver_row(ui, k, d);
                }
            }
        });
    }

    /// A hairline, what the part is, and how it stands, like the rows of "Check this PC".
    fn driver_row(&mut self, ui: &mut Ui, k: usize, d: &Driver) {
        let add = d.state == DriverState::Add && d.id.is_some();
        w::rule(ui);
        let width = ui.available_width();
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            ui.allocate_ui_with_layout(vec2(width - 132.0, 0.0), Layout::top_down(Align::Min), |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                let indent = if add { 22.0 + S12 } else { 0.0 };
                if add {
                    let id = d.id.clone().unwrap_or_default();
                    let mut on = self.driver_ticks.contains(&id);
                    if w::tick(ui, &mut on, &d.name).clicked() {
                        if on {
                            self.driver_ticks.insert(id);
                        } else {
                            self.driver_ticks.remove(&id);
                        }
                    }
                } else {
                    w::text(ui, Type::Title, INK, &d.name);
                }
                ui.horizontal_top(|ui| {
                    ui.add_space(indent);
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        if !d.description.is_empty() {
                            w::text(ui, Type::Small, INK2, &d.description);
                        }
                        if add {
                            let tried = match d.tested {
                                Some(Tested::Pc) => ON_PC,
                                Some(Tested::Vm) => ONLY_VM,
                                None => NOT_TESTED,
                            };
                            said(ui, Type::Small, INK, tried);
                            if self.chosen_drivers().iter().any(|a| a.needed_by.is_some() && Some(&a.id) == d.id.as_ref()) {
                                said(ui, Type::Small, INK, NEEDED);
                            }
                        }
                        let size = if add { format!("\nDownload: {}", human_size(d.bytes)) } else { String::new() };
                        self.drivers_details(ui, &format!("driver-{k}"), &format!("{}{size}", d.device));
                    });
                });
            });
            ui.with_layout(Layout::right_to_left(Align::Min), |ui| match d.state {
                DriverState::Add if add && d.tested != Some(Tested::Pc) => {
                    w::chip_as(ui, Support::Partial, "Experimental");
                }
                DriverState::Add if add => {}
                DriverState::Included => {
                    w::chip_as(ui, Support::Partial, "Included");
                }
                _ => {
                    w::chip(ui, Support::Unsupported);
                }
            });
        });
    }
}

/// A group's heading, named for tests and the debug port like the sentences.
fn heading(ui: &mut Ui, s: &str) {
    let r = w::text_nowrap(ui, Type::SysHeading, INK, s);
    w::status(ui, s, r.rect);
}

/// A sentence that is also readable by tests and the debug port.
pub fn said(ui: &mut Ui, t: Type, color: egui::Color32, s: &str) {
    let r = w::para(ui, t, color, s);
    w::status(ui, s, r.rect);
}
