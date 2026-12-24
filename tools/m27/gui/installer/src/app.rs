//! The screen: a grey desk with a menu bar, the steps on the bare desk at the left, one editorial line
//! right-anchored above one window. Screens live in screens.rs; this file is the frame around them, the dialogs
//! and the rules for moving between them. Layout and components follow apps/shared/DESIGN.md.

use crate::backend::{Backend, Cmd};
use crate::model::*;
use crate::theme::*;
use crate::widgets::{self as w, Btn, Tone};
use egui::{pos2, vec2, Align, Align2, Key, Layout, Rect, Sense, Stroke, StrokeKind, Ui};
use serde::Serialize;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Hash, Serialize)]
pub enum Screen {
    Welcome,
    Network,
    ThisPc,
    Licence,
    Disk,
    Region,
    Account,
    Install,
    Done,
}

impl Screen {
    /// The names in the sidebar and the title bar.
    pub const STEPS: [(Screen, &'static str); 9] = [
        (Screen::Welcome, "Welcome"),
        (Screen::Network, "Network"),
        (Screen::ThisPc, "Check this PC"),
        (Screen::Licence, "License"),
        (Screen::Disk, "Choose a drive"),
        (Screen::Region, "Region"),
        (Screen::Account, "Account"),
        (Screen::Install, "Install"),
        (Screen::Done, "Done"),
    ];
    pub fn name(self) -> &'static str {
        Self::STEPS.iter().find(|(s, _)| *s == self).map(|(_, n)| *n).unwrap_or("")
    }
}

/// What has to be typed before sections are deleted, and the name of the field.
pub const CONFIRM_WORD: &str = "delete";
pub const CONFIRM_FIELD: &str = "Type “delete” to go on";

#[derive(Clone, PartialEq, Debug)]
pub enum Dialog {
    None,
    Keyboard,
    /// the time zone, region or language list
    Pick(Pick),
    Limits,
    About,
    Disagree,
    /// the drive about to be erased
    Erase(Box<Disk>),
    /// installing into free space of a drive that keeps everything else it has
    Beside(Box<Disk>, Region),
    /// deleting the sections that were marked, and installing where they were
    Replace(Box<Disk>, Region),
    /// erasing a drive that holds only an unfinished installation
    StartOver(Box<Disk>),
    /// what is on a drive, why each piece isn't offered, and how to make room
    Room(Box<Disk>),
    /// moving our start-up file so the other system starts first, or back
    PutFirst(Box<Disk>),
    /// which system should start, asked before the last confirmation
    Which(Box<Disk>),
    /// how much of the drive macOS gets
    Size,
    Stop,
    Power,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Pick {
    Zone,
    Country,
    Language,
}

/// What a control in the footer does.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Act {
    Back,
    Next,
    Agree,
    Disagree,
    AskErase,
    /// the marked sections are the place
    UsePlan,
    SubmitAccount,
    AskStop,
    Retry,
    Restart,
    ShutDown,
    /// switch off at once: for the screens where that is the plain next thing to do and nothing is at risk
    PowerOff,
    /// "Check this PC" warned that macOS probably won't start here, and the person goes on all the same
    TryAnyway,
    NetApplyManual,
    NetCancel,
    NetJoin,
    Rescan,
    Keyboard,
    Limits,
    ChooseAgain,
    Size,
    About,
}

pub struct FootBtn {
    pub kind: Btn,
    pub label: String,
    pub enabled: bool,
    pub act: Act,
}

/// The window's footer: links on the left, buttons on the right, the primary right-most.
#[derive(Default)]
pub struct Foot {
    pub links: Vec<(String, Act)>,
    /// why the main button can't be pressed yet, beside the buttons
    pub note: Option<&'static str>,
    pub buttons: Vec<FootBtn>,
}

impl Foot {
    pub fn link(mut self, label: &str, act: Act) -> Self {
        self.links.push((label.into(), act));
        self
    }
    pub fn note(mut self, why: Option<&'static str>) -> Self {
        self.note = why;
        self
    }
    pub fn back(self, enabled: bool) -> Self {
        self.button(Btn::Plain, "Back", enabled, Act::Back)
    }
    pub fn button(mut self, kind: Btn, label: &str, enabled: bool, act: Act) -> Self {
        self.buttons.push(FootBtn { kind, label: label.into(), enabled, act });
        self
    }
}

#[derive(Clone, PartialEq, Debug)]
pub enum NetView {
    /// the status and, when offline, the ways to connect
    Main,
    Manual,
    /// a network was picked and wants its password
    Password(WifiNet),
    Hidden,
}

/// The backend's state as it was at the start of this frame.
#[derive(Clone)]
pub struct Snap {
    pub net: NetState,
    pub hw: HwCheck,
    pub licence: Licence,
    pub disks: Vec<Disk>,
    pub disks_loaded: bool,
    pub install: Install,
    pub versions: Versions,
    pub translator: Translator,
    pub start_over: StartOver,
    pub boot_move: BootMove,
    pub other: OtherSystem,
    pub other_zone: Option<String>,
    pub vendor: String,
    pub written: Vec<DriveKey>,
    pub media: Option<std::path::PathBuf>,
}

pub struct App {
    pub backend: Backend,
    pub screen: Screen,
    pub dialog: Dialog,
    pub snap: Snap,
    /// "Debug port on, 192.168.1.57:7000" when the boot parameter switched it on
    pub debug_note: Option<String>,
    /// the debug port's number while it is open, for the About window
    pub debug_port: Option<u16>,
    /// the keyboard layout in use; `layout_dirty` tells the input side to switch
    pub layout_id: String,
    pub layout_dirty: bool,
    /// the PC's power button was pressed: the next frame asks what is wanted (while installing, with the same
    /// patience as stopping)
    pub power_button: bool,
    /// the network screen was reached while the silent attempt was still running
    net_waiting: bool,
    pub(crate) focus_request: Option<&'static str>,
    prev_focus_kind: Option<&'static str>,
    /// when a key was last pressed or a button clicked, and whether that happened in this frame
    last_input: f64,
    input_now: bool,
    dialog_opened: f64,
    /// the pointer went down after enough quiet: its release may press a destructive button
    press_armed: bool,
    release_armed: bool,
    entered: f64,
    /// where the window's body ends on the screen: a screen that fills the body (the license) sizes itself by it
    pub(crate) body_bottom: f32,
    pub last_widgets: Vec<w::WidgetInfo>,

    // welcome
    pub(crate) kb_filter: String,
    pub(crate) kb_test: String,
    // region: what was chosen by hand; anything not chosen follows the guess
    pub zone_chosen: Option<&'static str>,
    pub country_chosen: Option<&'static str>,
    pub language_chosen: Option<&'static str>,
    pub(crate) pick_filter: String,
    /// the row the arrow keys are on, once they were used
    pub(crate) pick_at: Option<usize>,
    // network
    pub(crate) net_view: NetView,
    pub(crate) net_change: bool,
    pub(crate) manual: Ipv4,
    pub(crate) manual_iface: String,
    pub(crate) manual_tried: bool,
    pub(crate) wifi_password: String,
    pub(crate) wifi_show: bool,
    /// a join was under way at the last frame (when it fails, the password field takes the keyboard again)
    pub(crate) wifi_was_joining: bool,
    pub(crate) hidden_ssid: String,
    // check
    pub(crate) open_details: std::collections::HashSet<String>,
    // license
    pub agreed_sha256: Option<String>,
    /// the warning on "Check this PC" was read and the person chose "Try anyway"
    pub tried_anyway: bool,
    // drive
    pub disk_choice: Option<String>,
    /// what was chosen on that drive; None: nothing yet, and then nothing can be started
    pub place: Option<Place>,
    /// the drive as it was when `place` was chosen: a list that changed under the choice is noticed by it
    pub place_on: Option<Disk>,
    /// the screen on which sections are marked for deletion, with the drive as it was when it was opened
    pub(crate) sections: Option<Disk>,
    /// the numbers of the marked ones; marking changes nothing on the drive
    pub marked: Vec<u32>,
    /// chosen on that page instead of marks: empty space, or the whole drive
    pub page_choice: Option<Place>,
    /// what was typed into the question before anything is deleted
    pub(crate) confirm_word: String,
    /// a choice was dropped because the drive changed: the next one is made by hand, even with one drive to choose from
    pub(crate) choice_dropped: bool,
    /// "Start over" was confirmed from this screen (so the dialog shows its progress, not the question)
    pub(crate) start_over_asked: bool,
    /// the choice on the "which system" page, and on the page that changes it later
    pub start_choice: Start,
    looked: Option<((String, String), Place)>,
    /// what macOS gets: None is the recommended size, Some(u64::MAX) as much as fits, otherwise bytes
    pub macos_size: Option<u64>,
    pub(crate) size_text: String,
    // account
    pub(crate) full_name: String,
    pub(crate) user: String,
    pub(crate) user_edited: bool,
    pub(crate) password: String,
    pub(crate) password2: String,
    pub(crate) show_password: bool,
    pub(crate) account_tried: bool,
    pub(crate) account_sent: bool,
    // install
    pub(crate) details: bool,
}

impl App {
    pub fn new(backend: Backend) -> App {
        let snap = snapshot(&backend);
        App {
            backend,
            screen: Screen::Welcome,
            dialog: Dialog::None,
            snap,
            debug_note: None,
            debug_port: None,
            layout_id: "us".into(),
            layout_dirty: false,
            power_button: false,
            net_waiting: false,
            focus_request: None,
            prev_focus_kind: None,
            last_input: -100.0,
            input_now: false,
            dialog_opened: -100.0,
            press_armed: false,
            release_armed: false,
            entered: -1.0,
            body_bottom: 0.0,
            last_widgets: vec![],
            kb_filter: String::new(),
            kb_test: String::new(),
            zone_chosen: None,
            country_chosen: None,
            language_chosen: None,
            pick_filter: String::new(),
            pick_at: None,
            net_view: NetView::Main,
            net_change: false,
            manual: Ipv4 { mask: "255.255.255.0".into(), ..Ipv4::default() },
            manual_iface: String::new(),
            manual_tried: false,
            wifi_password: String::new(),
            wifi_show: false,
            wifi_was_joining: false,
            hidden_ssid: String::new(),
            open_details: Default::default(),
            agreed_sha256: None,
            tried_anyway: false,
            disk_choice: None,
            place: None,
            place_on: None,
            sections: None,
            marked: vec![],
            page_choice: None,
            confirm_word: String::new(),
            choice_dropped: false,
            start_over_asked: false,
            start_choice: Start::Other,
            looked: None,
            macos_size: None,
            size_text: String::new(),
            full_name: String::new(),
            user: String::new(),
            user_edited: false,
            password: String::new(),
            password2: String::new(),
            show_password: false,
            account_tried: false,
            account_sent: false,
            details: false,
        }
    }

    /// The network page is also reached from an installation that lost its connection, and leads back there.
    fn after_network(&self, otherwise: Screen) -> Screen {
        if matches!(self.snap.install.phase, Phase::Running | Phase::Failed) { Screen::Install } else { otherwise }
    }

    pub fn go(&mut self, s: Screen) {
        if s == self.screen {
            return;
        }
        self.screen = s;
        self.entered = -1.0;
        self.dialog = Dialog::None;
        match s {
            Screen::Network => {
                self.net_view = NetView::Main;
                self.net_change = false;
            }
            Screen::ThisPc if !self.snap.hw.done && !self.snap.hw.running => self.backend.send(Cmd::HwCheck),
            Screen::Licence if matches!(self.snap.licence, Licence::Idle) => self.backend.send(Cmd::LicenceFetch),
            Screen::Disk => self.backend.send(Cmd::Disks),
            Screen::Account => self.focus_request = Some("Full name"),
            _ => {}
        }
    }

    fn next(&mut self) {
        match self.screen {
            Screen::Welcome => {
                // a working connection needs no screen of its own
                if self.snap.net.ready() {
                    self.go(Screen::ThisPc)
                } else {
                    self.net_waiting = matches!(self.snap.net.phase, NetPhase::Auto | NetPhase::Connecting(_)) || self.snap.net.apple == Reach::Checking;
                    self.go(Screen::Network)
                }
            }
            Screen::Network => self.go(self.after_network(Screen::ThisPc)),
            Screen::ThisPc => self.go(Screen::Licence),
            Screen::Licence => self.go(Screen::Disk),
            Screen::Disk => self.go(Screen::Region),
            Screen::Region => self.go(Screen::Account),
            Screen::Account => self.go(Screen::Install),
            Screen::Install => self.go(Screen::Done),
            Screen::Done => {}
        }
    }

    fn back(&mut self) {
        let to = match self.screen {
            Screen::Network if self.net_view != NetView::Main => {
                self.net_view = NetView::Main;
                return;
            }
            Screen::Network => self.after_network(Screen::Welcome),
            Screen::ThisPc => Screen::Network,
            Screen::Licence => Screen::ThisPc,
            Screen::Disk if self.sections.is_some() => {
                self.sections = None;
                return;
            }
            Screen::Disk => Screen::Licence,
            Screen::Account => Screen::Region,
            _ => return,
        };
        self.net_waiting = false;
        self.go(to);
    }

    pub fn act(&mut self, a: Act, now: f64) {
        match a {
            Act::Back => self.back(),
            Act::Next => self.next(),
            Act::Agree => {
                if let Licence::Ready { sha256, .. } = &self.snap.licence {
                    self.agreed_sha256 = Some(sha256.clone());
                    self.backend.log("info", format!("the licence was agreed to on the screen (sha256 {sha256})"));
                    self.next();
                }
            }
            Act::Disagree => self.open(Dialog::Disagree, now),
            Act::AskErase => {
                self.sync_place();
                if let Some(d) = self.chosen_disk() {
                    if self.chosen_place().is_some() {
                        if matches!(self.snap.other, OtherSystem::Looking | OtherSystem::Named { .. }) {
                            self.start_choice = Start::Other;
                            self.open(Dialog::Which(Box::new(d)), now);
                        } else {
                            self.confirm(d, now);
                        }
                    }
                }
            }
            Act::UsePlan => {
                self.sync_sections();
                if let Some(d) = self.sections.take() {
                    match self.page_place(&d) {
                        Ok(p) => self.choose_place(&d, Some(p)),
                        Err(_) => self.sections = Some(d),
                    }
                }
            }
            Act::SubmitAccount => self.submit_account(),
            Act::AskStop => self.open(Dialog::Stop, now),
            Act::Retry => self.backend.send(Cmd::InstallRetry),
            Act::Restart => self.backend.send(Cmd::Power { off: false }),
            Act::PowerOff => self.backend.send(Cmd::Power { off: true }),
            Act::TryAnyway => {
                if let Some(w) = self.wont_start() {
                    self.backend.continued_despite(&w.record);
                    self.tried_anyway = true;
                    self.next();
                }
            }
            Act::ShutDown => self.open(Dialog::Power, now),
            Act::NetApplyManual => self.apply_manual(),
            Act::NetCancel => self.net_view = NetView::Main,
            Act::NetJoin => self.join_wifi(),
            Act::Rescan => self.backend.send(Cmd::Disks),
            Act::Keyboard => {
                self.kb_filter.clear();
                self.open(Dialog::Keyboard, now);
            }
            Act::Limits => self.open(Dialog::Limits, now),
            Act::Size => self.open(Dialog::Size, now),
            Act::About => self.open(Dialog::About, now),
            Act::ChooseAgain => {
                self.backend.send(Cmd::InstallStop);
                // a new installation asks for its login again, and what is typed then counts
                self.account_sent = false;
                self.go(Screen::Disk);
            }
        }
    }

    // ---- was the drive erased? Said in four places, and all of them ask the same list (`State::written`)

    /// Something may have been written to the drive of this installation; and whether it went beside other things.
    fn written_beside(&self) -> (bool, bool) {
        let i = &self.snap.install;
        (i.disk.as_ref().is_some_and(|d| self.snap.written.contains(&d.key())), i.place != Place::Whole)
    }

    /// How the rest of the drive is after something was written: untouched, but for what the person gave up.
    fn the_rest(&self) -> &'static str {
        match self.snap.install.place.region() {
            Some(r) if !r.gone.is_empty() => "The partitions you chose are deleted. Everything else on the drive is as it was.",
            _ => "Everything else on the drive is as it was.",
        }
    }

    /// Under a failed installation.
    pub fn failed_note(&self) -> String {
        let rest = self.the_rest();
        match self.written_beside() {
            (true, true) if self.snap.media.is_some() => format!("The space set aside for macOS has no system in it yet. {rest} What was copied and finished is kept."),
            (true, false) if self.snap.media.is_some() => "The drive has been erased and has no system on it yet. What was copied and finished is kept.".into(),
            (true, true) => format!("The space set aside for macOS has no system in it yet. {rest} What was downloaded and finished is kept."),
            (true, false) => "The drive has been erased and has no system on it yet. What was downloaded and finished is kept.".into(),
            (false, _) => "Nothing on the drive was changed.".into(),
        }
    }

    /// After a stop.
    pub fn stopped_note(&self) -> String {
        let rest = self.the_rest();
        match self.written_beside() {
            (true, true) => format!("The space that was set aside for macOS is empty and has no system on it. {rest} To install, start this PC from the installer again."),
            (true, false) => "The drive was erased and has no system on it. To install, start this PC from the installer again.".into(),
            (false, _) => "Nothing on the drive was changed. To install, start this PC from the installer again.".into(),
        }
    }

    /// Before a stop.
    pub fn stop_question(&self) -> String {
        let drive = self.snap.install.disk.as_ref().map(|d| format!("your {}", d.friendly())).unwrap_or_else(|| "the drive".to_string());
        let fetched = if self.snap.media.is_some() { "copying" } else { "download" };
        match self.written_beside() {
            (true, true) => format!("If you stop now, the space on {drive} that was set aside for macOS is left empty and unusable until you install again. {} To install later you start again from the beginning, {fetched} included.", self.the_rest()),
            (true, false) => format!("If you stop now, {drive} is left unusable: it has already been erased and has no system on it. Nothing else in this PC is touched. To install later you start again from the beginning, {fetched} included."),
            (false, _) => format!("Nothing on {drive} has been changed so far. To install later you start again from the beginning."),
        }
    }

    /// Before the PC is switched off or restarted.
    pub fn power_question(&self) -> String {
        let text = match (self.snap.install.phase, self.written_beside()) {
            (Phase::Done, _) => "macOS is installed. Take out the installer’s USB drive before you turn the PC on again.",
            (Phase::Running, (true, false)) => "macOS is still being installed. The drive has already been erased: shutting down now leaves it without a system.",
            (Phase::Running, (true, true)) => return format!("macOS is still being installed. Shutting down now leaves the space set aside for it without a system. {}", self.the_rest()),
            (_, (true, false)) => "The drive was erased and has no system on it. Nothing else in this PC was changed.",
            // beside other systems, after "Start over", or on a drive that was chosen before this one
            _ if !self.snap.written.is_empty() => "What the installer already changed on the drive you chose stays that way. Nothing else in this PC was changed.",
            _ => "Nothing on this PC has been changed.",
        };
        text.into()
    }

    /// Where on the chosen drive the installation goes. None until the person has chosen: only what cannot cost anybody
    /// anything is chosen beforehand (see `choose_disk`), and a choice counts only as long as the drive is the one, and
    /// in the state, it was made for.
    pub fn chosen_place(&self) -> Option<Place> {
        let (d, on, place) = (self.chosen_disk()?, self.place_on.as_ref()?, self.place.as_ref()?);
        let still = d.same_as(on)
            && crate::offer::offered(&d, place)
            // what costs something was agreed to for the drive as it was on the screen, not for what it holds now
            && (matches!(place, Place::Beside(_)) || d == *on);
        still.then(|| place.clone())
    }

    pub(crate) fn choose_place(&mut self, d: &Disk, place: Option<Place>) {
        self.place_on = place.is_some().then(|| d.clone());
        self.place = place;
    }

    /// Keeps the choice of a place honest when the list of drives changed under it (Look again, a drive that went): when
    /// the place, or the drive as it was, is gone, the drive is no longer chosen. The choice never turns into another
    /// place and never into erasing the whole drive.
    pub(crate) fn sync_place(&mut self) {
        let gone = self.disk_choice.is_some() && self.chosen_disk().is_none();
        if gone || (self.place.is_some() && self.chosen_place().is_none()) {
            self.disk_choice = None;
            self.place = None;
            self.place_on = None;
            self.choice_dropped = true;
        }
    }

    /// The same for the screen where sections are marked: marks are only good for the drive they were made on.
    pub(crate) fn sync_sections(&mut self) {
        let Some(on) = &self.sections else { return };
        if !self.snap.disks.iter().any(|d| d == on) {
            self.sections = None;
            self.marked.clear();
            self.page_choice = None;
            self.place = None;
            self.place_on = None;
            self.disk_choice = None;
            self.choice_dropped = true;
        }
    }

    /// Looks for other systems whenever the drive or the place on it has changed.
    pub(crate) fn look_for_others(&mut self) {
        let (Some(d), Some(place)) = (self.chosen_disk(), self.chosen_place()) else { return };
        // what is deleted on the way changes the answer, so the place is part of the question
        let now = Some((d.key(), place.clone()));
        if self.looked != now {
            self.looked = now;
            self.backend.sh.set(|s| s.other = OtherSystem::Looking);
            self.backend.send(Cmd::OtherLook(d, place));
        }
    }

    /// The last question before anything is written.
    fn confirm(&mut self, d: Disk, now: f64) {
        // the question about which system starts was on the screen for a while: the drive has to be the same still
        match self.chosen_place().filter(|_| self.chosen_disk().as_ref() == Some(&d)) {
            Some(Place::Beside(r)) => self.open(Dialog::Beside(Box::new(d), r), now),
            Some(Place::Instead(r)) => {
                self.confirm_word.clear();
                self.focus_request = Some(CONFIRM_FIELD);
                self.open(Dialog::Replace(Box::new(d), r), now);
            }
            Some(Place::Whole) => self.open(Dialog::Erase(Box::new(d)), now),
            None => self.dialog = Dialog::None,
        }
    }

    pub(crate) fn open_sections(&mut self, d: &Disk) {
        // marks made before are shown again as long as they were made on this drive as it is now
        (self.marked, self.page_choice) = match self.chosen_place() {
            Some(Place::Instead(r)) => (r.gone, None),
            // an empty partition is shown as what it is, a partition that goes
            Some(Place::Beside(r)) if !r.gone.is_empty() => (r.gone, None),
            other => (vec![], other),
        };
        self.sections = Some(d.clone());
    }

    /// A drive has just been chosen. Free space is chosen with it, because using it costs nothing, and so is the whole
    /// of an empty drive. On a drive that holds anything, erasing it or replacing a section, even one that looks empty, is
    /// never chosen beforehand.
    pub(crate) fn choose_disk(&mut self, d: &Disk) {
        self.choice_dropped = false;
        self.disk_choice = Some(d.id.clone());
        let place = match d.regions().into_iter().find(|r| r.gone.is_empty()) {
            Some(r) => Some(Place::Beside(r)),
            None => (d.refusal.is_none() && d.holds_nothing()).then_some(Place::Whole),
        };
        self.choose_place(d, place);
    }

    /// Why "Install…" can't be pressed although a drive is chosen.
    pub fn place_missing(&self) -> Option<&'static str> {
        (self.chosen_disk().is_some() && self.chosen_place().is_none()).then_some("First choose how to install on this drive.")
    }

    /// The most macOS can get in the chosen place, and what it gets when the person does not say.
    pub fn macos_limits(&self) -> Option<(u64, u64)> {
        Self::limits_of(&self.chosen_disk()?, &self.chosen_place()?)
    }

    pub(crate) fn limits_of(d: &Disk, place: &Place) -> Option<(u64, u64)> {
        match place {
            Place::Whole => Some((macos_room(d.size)?, macos_default(d.size)?)),
            Place::Beside(r) | Place::Instead(r) => Some((macos_room_beside(r.size)?, layout_beside(r.size, None)?.macos)),
        }
    }

    /// The layout the chosen drive gets with the size the user picked.
    pub fn chosen_layout(&self) -> Option<crate::model::Layout> {
        self.layout_of(&self.chosen_disk()?, &self.chosen_place()?)
    }

    /// The layout of a place with the size the user picked. A size picked for another one may not fit: then it is the
    /// recommended size.
    pub(crate) fn layout_of(&self, d: &Disk, place: &Place) -> Option<crate::model::Layout> {
        let (room, _) = Self::limits_of(d, place)?;
        let want = self.macos_size.map(|m| if m == u64::MAX { room } else { m });
        // whole GB are typed, and whole GiB are laid out: the smallest number that can be typed is still enough
        match place {
            Place::Whole => layout_with(d.size, want).or_else(|| layout_with(d.size, None)),
            Place::Beside(r) | Place::Instead(r) => layout_beside(r.size, want).or_else(|| layout_beside(r.size, None)),
        }
    }

    pub fn chosen_disk(&self) -> Option<Disk> {
        let id = self.disk_choice.as_ref()?;
        self.snap.disks.iter().find(|d| &d.id == id && (d.refusal.is_none() || !d.regions().is_empty())).cloned()
    }

    /// Seconds of quiet a destructive answer needs before it is taken.
    pub const ARM_SECS: f64 = 2.0;

    /// Called with every frame's input before egui sees it. While an installation runs or a question is on the
    /// screen, a held key counts once: its repeats are dropped, so leaning on the keyboard is one key press.
    pub fn filter_input(&mut self, raw: &mut egui::RawInput) {
        let guarded = self.snap.install.phase == Phase::Running || self.dialog != Dialog::None;
        if guarded {
            let mut repeated = false;
            raw.events.retain(|e| {
                let r = matches!(e, egui::Event::Key { repeat: true, .. });
                repeated |= r;
                !r
            });
            if repeated {
                // the text a repeating key would type goes with it
                raw.events.retain(|e| !matches!(e, egui::Event::Text(_)));
                self.input_now = true;
            }
        }
        // a click is a press and, a frame or more later, a release: the release inherits what held at the press
        let quiet = self.armed(raw.time.unwrap_or(0.0)) && !self.input_now;
        for e in &raw.events {
            match e {
                egui::Event::PointerButton { pressed: true, .. } => self.press_armed = quiet,
                egui::Event::PointerButton { pressed: false, .. } => self.release_armed = std::mem::take(&mut self.press_armed),
                egui::Event::Key { pressed: true, .. } | egui::Event::Text(_) => self.press_armed = false,
                _ => {}
            }
        }
        self.input_now |= raw.events.iter().any(|e| matches!(e, egui::Event::Key { pressed: true, .. } | egui::Event::PointerButton { pressed: true, .. } | egui::Event::Text(_) | egui::Event::MouseWheel { .. }));
    }

    /// May a destructive button be pressed now? Only after two seconds in which nothing was pressed: a cat on
    /// the keyboard, a dropped book or a double click never gets that far, a person reading the question does.
    fn armed(&self, now: f64) -> bool {
        now - self.last_input.max(self.dialog_opened) >= Self::ARM_SECS
    }

    fn open(&mut self, d: Dialog, now: f64) {
        self.dialog = d;
        self.dialog_opened = now;
    }

    /// One frame.
    #[allow(deprecated)]
    pub fn ui(&mut self, ctx: &egui::Context) {
        w::track_keyboard_mode(ctx);
        self.snap = snapshot(&self.backend);
        let now = ctx.input(|i| i.time);
        if std::mem::take(&mut self.power_button) && self.dialog == Dialog::None {
            self.open(Dialog::Power, now);
        }
        let armed = self.armed(now) || std::mem::take(&mut self.release_armed);
        if self.input_now {
            self.last_input = now;
            self.input_now = false;
        }
        if self.entered < 0.0 {
            self.entered = now;
        }
        self.automatic(now);
        let open = self.dialog != Dialog::None;
        let enter = ctx.input(|i| i.key_pressed(Key::Enter)) && !open;
        let escape = ctx.input(|i| i.key_pressed(Key::Escape));
        // Return does the screen's main thing unless a button or a list entry has the focus (then it presses that)
        let enter_free = enter && matches!(self.prev_focus_kind, None | Some("field") | Some("password"));

        let mut clicked: Option<Act> = None;
        egui::CentralPanel::default().frame(egui::Frame::NONE.fill(DESK)).show(ctx, |ui| {
            let full = ui.max_rect();
            if let Some(a) = self.menu_bar(ui, Rect::from_min_size(full.min, vec2(full.width(), MENU_H))) {
                clicked = Some(a);
            }
            // the desk (section 3): padding 30 left, 29 right, 23 below; the steps in a 208 px column
            let top = full.min.y + MENU_H + BORDER + S16;
            let side_w = if full.width() >= 875.0 { SIDEBAR_W } else { 176.0 };
            let (title, headline) = (self.screen.name(), self.headline());
            let small = full.height() < 610.0 || {
                let g = ui.painter().layout_no_wrap(headline.to_string(), font(Type::Headline), INK);
                g.size().x > full.width() - 30.0 - side_w - 27.0 - 33.0
            };
            let ht = if small { Type::HeadlineSmall } else { Type::Headline };
            let panel = Rect::from_min_max(pos2(full.min.x + 30.0 + side_w + 27.0, top + font(ht).size + S16), pos2(full.max.x - 29.0 - SHADOW, full.max.y - 23.0 - SHADOW));
            // the one big statement, on the bare desk, right-anchored
            ui.painter().text(pos2(panel.max.x - S4, panel.min.y - S16 + 6.0), Align2::RIGHT_BOTTOM, headline, font(ht), INK);
            self.sidebar(ui, Rect::from_min_max(pos2(full.min.x + 30.0, panel.min.y), pos2(full.min.x + 30.0 + side_w, panel.max.y)));

            let inner = w::window(ui, panel, title);
            let f = self.foot();
            let foot_h = S12 + BUTTON_H + 10.0 + S12;
            let foot = Rect::from_min_max(pos2(inner.min.x, inner.max.y - foot_h), inner.max);
            let body = Rect::from_min_max(inner.min + vec2(S24, 0.0), pos2(inner.max.x - S24, foot.min.y));
            self.body_bottom = body.max.y;
            let mut bui = w::area(ui, body, Layout::top_down(Align::Min));
            bui.set_clip_rect(Rect::from_min_max(pos2(inner.min.x, body.min.y), pos2(inner.max.x, body.max.y)));
            let out = egui::ScrollArea::vertical().id_salt(("body", self.screen, format!("{:?}", self.net_view).len())).auto_shrink([false, false]).show(&mut bui, |ui| {
                ui.set_width(body.width() - S12);
                ui.spacing_mut().item_spacing.y = S12;
                ui.add_space(S20);
                self.body(ui);
                ui.add_space(S20);
            });
            // more below: say so with the fade over the bottom edge (section 3), the one gradient in the system
            let more = out.content_size.y - out.inner_rect.height() - out.state.offset.y;
            if more > 2.0 {
                let r = Rect::from_min_max(pos2(inner.min.x, foot.min.y - 24.0), pos2(inner.max.x - 14.0, foot.min.y));
                let mut m = egui::Mesh::default();
                let clear = egui::Color32::from_rgba_unmultiplied(255, 255, 255, 0);
                m.colored_vertex(r.left_top(), clear);
                m.colored_vertex(r.right_top(), clear);
                m.colored_vertex(r.right_bottom(), PAPER);
                m.colored_vertex(r.left_bottom(), PAPER);
                m.add_triangle(0, 1, 2);
                m.add_triangle(0, 2, 3);
                ui.painter().add(m);
            }
            // and in words, when a good part is out of sight, for whoever does not read a fade as "there is more"
            if more > 48.0 {
                let label = "More below";
                let g = ui.painter().layout_no_wrap(label.to_string(), font(Type::SysSmall), INK);
                let tab = w::snap_rect(ui, Rect::from_min_size(pos2(inner.center().x - g.size().x / 2.0 - S12 - 8.0, foot.min.y - 22.0), vec2(g.size().x + 2.0 * S12 + 16.0, 22.0)));
                ui.painter().rect(tab, 0, PAPER, Stroke::new(w::px(ui, 1.0), LINE), StrokeKind::Inside);
                ui.painter().galley(pos2(tab.min.x + S12, tab.center().y - g.size().y / 2.0 - 1.0), g, INK);
                // a down arrow in squares
                let (ax, ay, u) = (tab.max.x - S12 - 8.0, tab.center().y - 3.0, 2.0);
                for (x, y, wd) in [(0.0, 0.0, 5.0), (1.0, 1.0, 3.0), (2.0, 2.0, 1.0)] {
                    ui.painter().rect_filled(Rect::from_min_size(pos2(ax + x * u, ay + y * u), vec2(wd * u, u)), 0, INK);
                }
            }

            // the footer: one hairline, links on the left, buttons on the right, 12 apart
            ui.painter().rect_filled(Rect::from_min_size(pos2(inner.min.x, w::snap(ui, foot.min.y)), vec2(inner.width(), w::hair(ui))), 0, LINE);
            let primary = f.buttons.iter().rev().find(|b| b.kind == Btn::Primary && b.enabled).map(|b| b.act);
            let row = Rect::from_min_max(pos2(foot.min.x + S20, foot.min.y), pos2(foot.max.x - S16, foot.max.y));
            let mut lui = w::area(ui, row, Layout::left_to_right(Align::Center));
            lui.spacing_mut().item_spacing.x = S16;
            for (label, act) in &f.links {
                if w::link(&mut lui, label).clicked() {
                    clicked = Some(*act);
                }
            }
            let mut rui = w::area(ui, row, Layout::right_to_left(Align::Center));
            rui.spacing_mut().item_spacing.x = S12;
            for b in f.buttons.iter().rev() {
                if w::button(&mut rui, b.kind, &b.label, b.enabled).clicked() {
                    clicked = Some(b.act);
                }
            }
            if let Some(why) = f.note {
                w::text_nowrap(&mut rui, Type::Small, INK2, why);
            }
            if enter_free && clicked.is_none() {
                clicked = primary;
            }
            // Escape is Back where Back exists and is safe
            if escape && !open && clicked.is_none() && f.buttons.iter().any(|b| b.act == Act::Back && b.enabled) {
                clicked = Some(Act::Back);
            }
        });

        if let Some(a) = clicked {
            self.act(a, now);
        }
        self.dialogs(ctx, armed, escape && open);

        self.last_widgets = w::registry_take(ctx);
        self.prev_focus_kind = self.last_widgets.iter().find(|i| i.focused).map(|i| i.kind);
        // the numbers move while a job runs; otherwise the screen is still and nothing is drawn
        if self.snap.install.phase == Phase::Running {
            ctx.request_repaint_after(std::time::Duration::from_millis(250));
        }
    }

    /// Steps the user is spared: moving on when a wait ends by itself.
    fn automatic(&mut self, now: f64) {
        match self.screen {
            Screen::Network if self.net_waiting => {
                if self.snap.net.ready() {
                    // let "Connected" be seen for a moment, then carry on
                    if now - self.entered > 0.9 {
                        self.net_waiting = false;
                        self.go(self.after_network(Screen::ThisPc));
                    }
                } else if self.snap.net.phase == NetPhase::Offline || !matches!(self.snap.net.apple, Reach::Unknown | Reach::Checking | Reach::Ok) {
                    self.net_waiting = false;
                }
            }
            Screen::Install if self.snap.install.phase == Phase::Done => self.go(Screen::Done),
            _ => {}
        }
    }

    /// The desk's menu bar (kit): the pixel mark, the name, the two things that are always within reach, and
    /// on the right what is true the whole way through.
    fn menu_bar(&mut self, ui: &mut Ui, rect: Rect) -> Option<Act> {
        let mut act = None;
        ui.painter().rect_filled(rect, 0, PAPER);
        ui.painter().rect_filled(Rect::from_min_size(rect.left_bottom(), vec2(rect.width(), BORDER)), 0, INK);
        let mut l = w::area(ui, Rect::from_min_max(pos2(rect.min.x + S16, rect.min.y), rect.max), Layout::left_to_right(Align::Center));
        l.spacing_mut().item_spacing.x = S8;
        let size = w::mark().size(&l, 1.0);
        let (mr, _) = l.allocate_exact_size(size, Sense::hover());
        w::mark().paint(&l, mr.min, 1.0);
        if w::menu_title(&mut l, "Anathema").clicked() {
            act = Some(Act::About);
        }
        l.add_space(S4);
        if w::link_styled(&mut l, "Shut down", false, true).clicked() {
            act = Some(Act::ShutDown);
        }
        let n = &self.snap.net;
        let status = match (&n.phase, &n.apple) {
            (NetPhase::Online, Reach::Ok) => match (n.active_kind(), n.wifi.connected.as_deref()) {
                // the network's name too, when it is short enough to leave the bar readable
                (Some(IfKind::Wifi), Some(name)) if name.chars().count() <= 20 && rect.width() >= 1100.0 => format!("Connected by Wi-Fi ({name})"),
                _ => format!("Connected {}", n.connection_words()),
            },
            (NetPhase::Online, Reach::Unknown | Reach::Checking) => "Checking the connection".to_string(),
            (NetPhase::Online, _) => "Apple is out of reach".to_string(),
            (NetPhase::Offline, _) => "Not connected".to_string(),
            _ => "Connecting".to_string(),
        };
        let kb = crate::keymap::find(&self.layout_id).map(|l| l.name).unwrap_or("English (US)");
        // right to left: how this PC is connected, the keyboard layout (the one place to change it from any
        // screen), and the note that someone may be helping from afar
        let mut r = w::area(ui, Rect::from_min_max(pos2(rect.center().x, rect.min.y), pos2(rect.max.x - S16, rect.max.y)), Layout::right_to_left(Align::Center));
        r.spacing_mut().item_spacing.x = S4;
        let whole = match &self.debug_note {
            Some(d) => format!("{d}  /  {kb}  /  {status}"),
            None => format!("{kb}  /  {status}"),
        };
        // readable by tests and the debug port, like every control
        w::status(&r, &whole, Rect::from_min_max(pos2(rect.center().x, rect.min.y), rect.max));
        w::text_nowrap(&mut r, Type::SysBody, MUTED, &status);
        w::text_nowrap(&mut r, Type::SysBody, MUTED, "/");
        if w::link_styled(&mut r, kb, false, true).clicked() {
            act = Some(Act::Keyboard);
        }
        if let Some(d) = &self.debug_note {
            w::text_nowrap(&mut r, Type::SysBody, MUTED, "/");
            w::text_nowrap(&mut r, Type::SysBody, MUTED, d);
        }
        act
    }

    fn sidebar(&mut self, ui: &mut Ui, rect: Rect) {
        let current = Screen::STEPS.iter().position(|(s, _)| *s == self.screen).unwrap_or(0);
        for (i, (_, name)) in Screen::STEPS.iter().enumerate() {
            let row = Rect::from_min_size(pos2(rect.min.x, rect.min.y + i as f32 * 37.0), vec2(rect.width(), 37.0));
            let c = pos2(row.min.x + 6.0, row.center().y);
            let slot = w::snap_rect(ui, Rect::from_center_size(c, vec2(12.0, 12.0)));
            // Progress, not boxes to tick: a step behind has a check mark, the step you are on a solid block, a step
            // ahead a small dot.
            let (color, t) = if i == current {
                ui.painter().rect_filled(slot, 0, INK);
                (INK, Type::SysBodyBold)
            } else if i < current {
                w::tick_mark(ui, c, MUTED);
                (MUTED, Type::SysBody)
            } else {
                ui.painter().rect_filled(w::snap_rect(ui, Rect::from_center_size(c, vec2(4.0, 4.0))), 0, MUTED);
                (MUTED, Type::SysBody)
            };
            ui.painter().text(pos2(row.min.x + 24.0, row.center().y - 1.0), Align2::LEFT_CENTER, *name, font(t), color);
        }
        // the footer of the sidebar, small and grey: which Anathema this is (for a bug report; About has the rest)
        // and what it installs
        let y = rect.max.y - 4.0;
        let v = &self.snap.versions;
        ui.painter().text(pos2(rect.min.x, y), Align2::LEFT_BOTTOM, format!("{} ({})", v.macos, v.macos_build), font(Type::SysSmall), MUTED);
        ui.painter().text(pos2(rect.min.x, y - 20.0), Align2::LEFT_BOTTOM, format!("{}  /  build {}", v.release_words(), v.engine_short()), font(Type::SysSmall), MUTED);
    }

    fn dialogs(&mut self, ctx: &egui::Context, armed: bool, escape: bool) {
        let buttons = |ui: &mut Ui, add: &mut dyn FnMut(&mut Ui)| {
            ui.add_space(S4);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = S12;
                add(ui);
            });
        };
        match self.dialog.clone() {
            Dialog::None => {}
            Dialog::Keyboard => self.keyboard_dialog(ctx, escape),
            Dialog::Room(d) => self.room_dialog(ctx, escape, &d),
            Dialog::Pick(what) => self.pick_dialog(ctx, what, escape),
            Dialog::Limits => {
                let mut close = escape;
                let limits = self.snap.hw.limitations.clone();
                w::modal(ctx, "limits", "What does not work yet", 520.0, |ui| {
                    let fallback = ["The desktop uses software rendering, so graphics are slow.", "Wi-Fi, Bluetooth and sound do not work on most PCs.", "Most Ethernet adapters are untested.", "Spotlight has no search window and speech is silent.", "Apple Account services do not work."];
                    let list: Vec<String> = if limits.is_empty() { fallback.iter().map(|s| s.to_string()).collect() } else { limits.iter().map(|l| format!("{}.", l.replace('`', "").trim_end_matches('.'))).collect() };
                    ui.spacing_mut().item_spacing.y = S8;
                    for l in &list {
                        bullet(ui, l);
                    }
                    ui.add_space(S4);
                    w::notice(ui, Tone::Warn, "", "Use a test account and keep personal data off this system. The loader is unsigned, and some macOS protections are incomplete.", |_| {});
                    buttons(ui, &mut |ui| {
                        let r = w::button(ui, Btn::Primary, "Close", true);
                        if self.take_focus("Close") {
                            r.request_focus();
                        }
                        if r.clicked() {
                            close = true;
                        }
                    });
                });
                if close {
                    self.dialog = Dialog::None;
                }
            }
            Dialog::About => {
                let mut close = escape;
                let (v, t) = (self.snap.versions.clone(), self.snap.translator.clone());
                w::modal(ctx, "about", "About this installer", 640.0, |ui| {
                    // what someone reads out when reporting a bug: names in the system face, hashes in mono
                    let row = |ui: &mut Ui, label: &str, value: &str, mono: &str| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = S8;
                            let (lab, _) = ui.allocate_exact_size(vec2(132.0, 24.0), Sense::hover());
                            ui.painter().text(pos2(lab.min.x, lab.center().y - 1.0), Align2::LEFT_CENTER, label, font(Type::SysLabelBold), MUTED);
                            if !value.is_empty() {
                                w::text_nowrap(ui, Type::SysBody, INK, value);
                            }
                            if !mono.is_empty() {
                                w::text_nowrap(ui, Type::Mono, INK2, mono);
                            }
                        });
                    };
                    ui.spacing_mut().item_spacing.y = S4;
                    row(ui, "Anathema", &v.release, "");
                    row(ui, "macOS", &v.macos.replace("macOS ", ""), &v.macos_build);
                    row(ui, "Parts", &format!("Kexts, loader, companion app: bundle {}", v.bundle), "");
                    row(ui, "Engine", "Built from a branch", &v.engine_commit);
                    row(ui, "Holds", "", &v.engine_contains);
                    row(ui, "Installer", &v.installer, &format!("{}  {}", v.installer_commit, v.built));
                    row(ui, "Translator", if t.backend == "cranelift" { "Cranelift" } else { &t.backend }, &match (&t.problem, t.glue.as_str()) {
                        (Some(p), _) => p.clone(),
                        (None, "clang") => "glue through clang".to_string(),
                        _ => "no C compiler".to_string(),
                    });
                    row(ui, "Image", "", if v.image_id.is_empty() { "not a boot image" } else { &v.image_id });
                    if v.safe_mode {
                        row(ui, "Safe mode", "On", "started with the S key or the safe-mode file");
                    }
                    if let Some(port) = self.debug_port {
                        row(ui, "Remote help", "On", &format!("debug port {port}, asked for when this PC was started"));
                    }
                    ui.add_space(S8);
                    w::para(ui, Type::Small, INK2, "The installed system does not record which Anathema put it there yet. Note the lines above if you report a problem.");
                    buttons(ui, &mut |ui| {
                        let r = w::button(ui, Btn::Primary, "Close", true);
                        if self.take_focus("Close") {
                            r.request_focus();
                        }
                        if r.clicked() {
                            close = true;
                        }
                    });
                });
                if close {
                    self.dialog = Dialog::None;
                }
            }
            Dialog::Disagree => {
                let mut close = escape;
                w::modal(ctx, "disagree", "Apple’s license", 480.0, |ui| {
                    w::text(ui, Type::Title, INK, "macOS can’t be installed without it.");
                    w::para(ui, Type::Body, INK2, "macOS is Apple’s software, and Apple’s license is the condition for using it. If you don’t agree, nothing is downloaded and nothing on this PC is changed.");
                    buttons(ui, &mut |ui| {
                        let r = w::button(ui, Btn::Primary, "Read it again", true);
                        if self.take_focus("Read it again") {
                            r.request_focus();
                        }
                        if r.clicked() {
                            close = true;
                        }
                        if w::button(ui, Btn::Plain, "Shut down", true).clicked() {
                            self.backend.send(Cmd::Power { off: true });
                        }
                    });
                });
                if close {
                    self.dialog = Dialog::None;
                }
            }
            Dialog::Erase(disk) => {
                let mut close = escape;
                let mut go = false;
                // a second Return or a double click must not be able to answer for the user
                if !armed {
                    ctx.request_repaint_after(std::time::Duration::from_millis(100));
                }
                let tallest = ctx.content_rect().height() - 150.0;
                w::modal(ctx, "erase", "Erase this drive?", 760.0, |ui| {
                    // on a small screen the text scrolls, and the answers stay where they can be reached
                    egui::ScrollArea::vertical().max_height(tallest).min_scrolled_height(tallest).show(ui, |ui| {
                    // kit: warnings get the 45 degree cut
                    w::notice(ui, Tone::Warn, &upper(&disk.friendly()), &crate::screens::which_drive(&disk), |_| {});
                    crate::screens::bars(ui, &disk, &Place::Whole, self.layout_of(&disk, &Place::Whole).as_ref());
                    let lost = crate::screens::what_is_lost(&disk);
                    if lost.is_empty() {
                        w::para(ui, Type::Body, INK2, "On it now: nothing we can read. Anything that is on it all the same will be deleted for good.");
                    } else {
                        w::para(ui, Type::Body, INK2, "Everything on it will be deleted for good:");
                        ui.spacing_mut().item_spacing.y = S4;
                        for l in &lost {
                            bullet(ui, l);
                        }
                        ui.spacing_mut().item_spacing.y = S12;
                    }
                    if let Some(note) = crate::say::copies(&self.snap.disks, &disk) {
                        w::para(ui, Type::Body, INK, note);
                    }
                    // the moment that counts: what "Check this PC" warned about, once more, in one line
                    if let Some(warn) = self.wont_start() {
                        w::para(ui, Type::Body, INK, format!("Remember: {} The drive will be erased all the same.", warn.short));
                    }
                    w::para(ui, Type::Body, INK2, "This can’t be undone, and it starts as soon as you confirm. No other drive is touched.");
                    w::para(ui, Type::Body, INK2, after_line(&self.snap.other, self.start_choice));
                    });
                    buttons(ui, &mut |ui| {
                        // the safe choice is the default and sits on the right (5.13)
                        let r = w::button(ui, Btn::Primary, "Cancel", true);
                        if self.take_focus("Cancel") {
                            r.request_focus();
                        }
                        if r.clicked() {
                            close = true;
                        }
                        if w::button(ui, Btn::Danger, "Erase and install", armed).clicked() {
                            go = true;
                        }
                    });
                });
                if go {
                    let sha = self.agreed_sha256.clone().unwrap_or_default();
                    self.backend.log("info", format!("erasing {} ({}) was confirmed on the screen", disk.model, human_size(disk.size)));
                    let macos = self.chosen_layout().map(|l| l.macos);
                    self.backend.send(Cmd::InstallStart { disk: *disk, licence_sha256: sha, macos, place: Place::Whole });
                    self.dialog = Dialog::None;
                    self.go(Screen::Region);
                } else if close {
                    self.dialog = Dialog::None;
                }
            }
            Dialog::Beside(disk, region) => {
                let mut close = escape;
                let mut go = false;
                if !armed {
                    ctx.request_repaint_after(std::time::Duration::from_millis(100));
                }
                let layout = self.layout_of(&disk, &Place::Beside(region.clone()));
                let tallest = ctx.content_rect().height() - 150.0;
                w::modal(ctx, "beside", "Install next to what is on this drive?", 760.0, |ui| {
                    // on a small screen the text scrolls, and the answers stay where they can be reached
                    egui::ScrollArea::vertical().max_height(tallest).min_scrolled_height(tallest).show(ui, |ui| {
                    w::notice(ui, Tone::Note, &upper(&disk.friendly()), &crate::screens::which_drive(&disk), |_| {});
                    if let Some(note) = crate::say::copies(&self.snap.disks, &disk) {
                        w::para(ui, Type::Body, INK, note);
                    }
                    crate::screens::bars(ui, &disk, &Place::Beside(region.clone()), layout.as_ref());
                    if let Some(n) = region.gone.first() {
                        let what = disk.parts.iter().find(|p| p.number == *n).map(crate::screens::part_label).unwrap_or_else(|| "an empty partition".to_string());
                        w::para(ui, Type::Body, INK, format!("One partition will be replaced: {what}. It looks empty. Every byte of it is read first, which can take a while on a large drive, and if anything is found nothing is changed. Everything else stays exactly as it is:"));
                    } else {
                        w::para(ui, Type::Body, INK, "Nothing on this drive is erased or changed. These stay exactly as they are:");
                    }
                    ui.spacing_mut().item_spacing.y = S4;
                    let kept = crate::screens::what_is_kept(&disk, &region);
                    if kept.is_empty() {
                        bullet(ui, "Nothing: this drive has no other partitions.");
                    }
                    for k in &kept {
                        bullet(ui, k);
                    }
                    ui.spacing_mut().item_spacing.y = S12;
                    if let Some(t) = crate::say::sleeping(&self.snap.disks, &disk, &region.gone) {
                        w::para(ui, Type::Body, INK, t);
                    }
                    let what = if !region.gone.is_empty() { "the empty partition" } else { "empty space" };
                    match layout {
                        Some(l) => w::para(ui, Type::Body, INK2, format!("macOS goes into {} of {what}: {} for macOS, and the rest is working space while installing, which is free again afterwards.", human_size(region.size), human_size(l.macos))),
                        None => w::para(ui, Type::Body, INK2, format!("macOS goes into {} of {what}.", human_size(region.size))),
                    };
                    w::para(ui, Type::Body, INK2, after_line(&self.snap.other, self.start_choice));
                    if let Some(warn) = self.wont_start() {
                        w::para(ui, Type::Body, INK, format!("Remember: {} The installation goes ahead all the same.", warn.short));
                    }
                    });
                    buttons(ui, &mut |ui| {
                        let r = w::button(ui, Btn::Primary, "Cancel", true);
                        if self.take_focus("Cancel") {
                            r.request_focus();
                        }
                        if r.clicked() {
                            close = true;
                        }
                        if w::button(ui, Btn::Plain, "Install next to it", armed).clicked() {
                            go = true;
                        }
                    });
                });
                if go {
                    let sha = self.agreed_sha256.clone().unwrap_or_default();
                    self.backend.log("info", format!("installing beside what is on {} ({}), into {} at byte {}, was confirmed on the screen", disk.model, human_size(disk.size), human_size(region.size), region.start));
                    let macos = layout.map(|l| l.macos);
                    self.backend.send(Cmd::InstallStart { disk: *disk, licence_sha256: sha, macos, place: Place::Beside(region) });
                    self.dialog = Dialog::None;
                    self.go(Screen::Region);
                } else if close {
                    self.dialog = Dialog::None;
                }
            }
            Dialog::Replace(disk, region) => self.replace_dialog(ctx, escape, armed, *disk, region),
            Dialog::StartOver(disk) => {
                let mut close = escape;
                let mut go = false;
                if !armed {
                    ctx.request_repaint_after(std::time::Duration::from_millis(100));
                }
                let state = if self.start_over_asked { self.snap.start_over.clone() } else { StartOver::Idle };
                let mine = |id: &String| *id == disk.id;
                w::modal(ctx, "startover", "Erase the unfinished installation?", 540.0, |ui| match &state {
                    StartOver::Running(id) if mine(id) => {
                        w::para(ui, Type::Body, INK2, "Erasing the unfinished installation… This takes a few seconds. Don’t switch the PC off.");
                    }
                    StartOver::Done(id) if mine(id) => {
                        w::para(ui, Type::Body, INK, if disk.stopped_beside() { "Done. The unfinished installation is gone and its room is free again. Everything else on the drive is as it was." } else { "Done. The drive is empty again and ready for a new installation." });
                        buttons(ui, &mut |ui| {
                            let r = w::button(ui, Btn::Primary, "Close", true);
                            if self.take_focus("Close") {
                                r.request_focus();
                            }
                            if r.clicked() {
                                close = true;
                            }
                        });
                    }
                    StartOver::Failed(id, _) if mine(id) => {
                        w::notice(ui, Tone::Warn, "The drive could not be erased.", "Nothing else in this PC was touched. Choose Look again to see what the drive holds now, or shut the PC down and start the installer again.", |_| {});
                        buttons(ui, &mut |ui| {
                            let r = w::button(ui, Btn::Primary, "Close", true);
                            if self.take_focus("Close") {
                                r.request_focus();
                            }
                            if r.clicked() {
                                close = true;
                            }
                        });
                    }
                    _ => {
                        w::notice(ui, Tone::Warn, &upper(&disk.friendly()), &crate::screens::which_drive(&disk), |_| {});
                        if disk.stopped_beside() {
                            w::para(ui, Type::Body, INK2, "macOS was started next to other things on this drive and never finished. Those partitions are removed and their room is free again. Everything else on the drive stays exactly as it is.");
                            w::para(ui, Type::Body, INK2, "This can’t be undone. No other drive is touched.");
                        } else {
                            w::para(ui, Type::Body, INK2, "macOS was started on this drive and never finished, so nothing on it works. It will be erased and the drive left empty, ready for a new installation.");
                            w::para(ui, Type::Body, INK2, "This can’t be undone. No other drive is touched.");
                        }
                        buttons(ui, &mut |ui| {
                            let r = w::button(ui, Btn::Primary, "Cancel", true);
                            if self.take_focus("Cancel") {
                                r.request_focus();
                            }
                            if r.clicked() {
                                close = true;
                            }
                            if w::button(ui, Btn::Danger, "Erase it", armed).clicked() {
                                go = true;
                            }
                        });
                    }
                });
                if go {
                    self.start_over_asked = true;
                    self.backend.sh.set(|s| s.start_over = StartOver::Running(disk.id.clone()));
                    self.backend.send(Cmd::EraseUnfinished(*disk));
                } else if close {
                    self.start_over_asked = false;
                    self.dialog = Dialog::None;
                    self.backend.send(Cmd::Disks);
                }
            }
            Dialog::Which(disk) => {
                let mut close = escape;
                let mut go = false;
                match self.snap.other.clone() {
                    // nothing to choose: straight on to the question about the drive
                    OtherSystem::None => {
                        let now = ctx.input(|i| i.time);
                        self.confirm(*disk, now);
                    }
                    other => {
                        w::modal(ctx, "which", "Which system should start when you turn on this PC?", 640.0, |ui| {
                            match &other {
                                OtherSystem::Named { name, .. } => {
                                    start_choice(ui, name, &mut self.start_choice);
                                    if self.start_choice == Start::MacOs {
                                        w::para(ui, Type::Small, INK2, anyway_line(name));
                                    }
                                    if name.starts_with("OpenCore") {
                                        w::para(ui, Type::Small, INK2, "OpenCore decides on this PC which system starts. Anathema does not appear in its menu: start macOS from the PC’s boot menu.");
                                    }
                                }
                                OtherSystem::Unclear { on, old } => {
                                    w::para(ui, Type::Body, INK2, unread_line(on, *old));
                                    ask_choice(ui, &mut self.start_choice);
                                }
                                _ => {
                                    w::para(ui, Type::Body, INK2, "Looking for other systems on this PC…");
                                    return;
                                }
                            }
                            buttons(ui, &mut |ui| {
                                let r = w::button(ui, Btn::Primary, "Continue", true);
                                if self.take_focus("Continue") {
                                    r.request_focus();
                                }
                                if r.clicked() {
                                    go = true;
                                }
                                if w::button(ui, Btn::Plain, "Cancel", true).clicked() {
                                    close = true;
                                }
                            });
                        });
                        if go {
                            self.backend.send(Cmd::StartChoice(self.start_choice));
                            let now = ctx.input(|i| i.time);
                            self.confirm(*disk, now);
                        } else if close {
                            self.dialog = Dialog::None;
                        }
                    }
                }
            }
            Dialog::PutFirst(disk) => {
                let mut close = escape;
                let mut go: Option<Option<Start>> = None;
                let mut once = false;
                let state = self.snap.boot_move.clone();
                w::modal(ctx, "putfirst", "Change which system starts first", 640.0, |ui| {
                    let done = |app: &mut App, ui: &mut Ui, close: &mut bool| {
                        buttons(ui, &mut |ui| {
                            let r = w::button(ui, Btn::Primary, "Close", true);
                            if app.take_focus("Close") {
                                r.request_focus();
                            }
                            if r.clicked() {
                                *close = true;
                            }
                        });
                    };
                    match &state {
                        BootMove::Idle | BootMove::Looking => {
                            w::para(ui, Type::Body, INK2, "Looking at the boot files and settings…");
                        }
                        BootMove::Working => {
                            w::para(ui, Type::Body, INK2, "Changing the boot settings. This takes a few seconds. Don’t switch the PC off.");
                        }
                        BootMove::Done(said) => {
                            w::para(ui, Type::Body, INK, said.as_str());
                            w::para(ui, Type::Body, INK2, "What the settings were before is in the logs folder on this USB drive.");
                            done(self, ui, &mut close);
                        }
                        BootMove::Failed(why) => {
                            w::para(ui, Type::Body, INK, why.as_str());
                            done(self, ui, &mut close);
                        }
                        BootMove::Plan(plan) => {
                            ui.spacing_mut().item_spacing.y = S4;
                            for f in &plan.found {
                                w::para(ui, Type::Body, INK, f.as_str());
                            }
                            if !plan.list.is_empty() {
                                w::para(ui, Type::Small, INK2, format!("The boot list now: {}", plan.list.join("   ")));
                            }
                            if let Some(name) = &plan.other {
                                w::para(ui, Type::Body, INK, "Which system should start when you turn on this PC?");
                                start_choice(ui, name, &mut self.start_choice);
                                if self.start_choice == Start::MacOs {
                                    w::para(ui, Type::Small, INK2, anyway_line(name));
                                }
                                w::para(ui, Type::Small, INK2, "Only Anathema’s own start-up file and the boot settings are changed. Nothing of any other system is written or renamed.");
                            }
                            if w::link(ui, "Start macOS once, now").clicked() {
                                once = true;
                            }
                            w::para(ui, Type::Small, INK2, "Restarts into macOS this one time. Take out this USB drive when the screen goes dark.");
                            if plan.unclear.is_some() {
                                w::para(ui, Type::Body, INK, "What should happen when you turn on this PC?");
                                ask_choice(ui, &mut self.start_choice);
                            }
                            if plan.can_go_back {
                                if w::link(ui, "Let this drive start by itself again").clicked() {
                                    go = Some(None);
                                }
                                w::para(ui, Type::Small, INK2, "For a PC whose boot menu doesn’t list macOS. Your PC may then start macOS first.");
                            }
                            buttons(ui, &mut |ui| {
                                let r = w::button(ui, Btn::Primary, "Cancel", true);
                                if self.take_focus("Cancel") {
                                    r.request_focus();
                                }
                                if r.clicked() {
                                    close = true;
                                }
                                if (plan.other.is_some() || plan.unclear.is_some()) && w::button(ui, Btn::Plain, "Change", true).clicked() {
                                    go = Some(Some(self.start_choice));
                                }
                            });
                        }
                    }
                });
                if once {
                    self.backend.sh.set(|s| s.boot_move = BootMove::Working);
                    self.backend.send(Cmd::StartMacos((*disk).clone()));
                } else if let Some(start) = go {
                    self.backend.sh.set(|s| s.boot_move = BootMove::Working);
                    self.backend.send(Cmd::BootMove(*disk, start));
                } else if close && !matches!(state, BootMove::Working) {
                    self.dialog = Dialog::None;
                    self.backend.send(Cmd::Disks);
                }
            }
            Dialog::Size => self.size_dialog(ctx, escape),
            Dialog::Stop => {
                let mut close = escape;
                if !armed {
                    ctx.request_repaint_after(std::time::Duration::from_millis(100));
                }
                let text = self.stop_question();
                w::modal(ctx, "stop", "Stop installing?", 520.0, |ui| {
                    w::para(ui, Type::Body, INK2, text);
                    buttons(ui, &mut |ui| {
                        let r = w::button(ui, Btn::Primary, "Keep installing", true);
                        if self.take_focus("Keep installing") {
                            r.request_focus();
                        }
                        if r.clicked() {
                            close = true;
                        }
                        if w::button(ui, Btn::Plain, "Stop", armed).clicked() {
                            self.backend.log("warn", "stopping the installation was confirmed on the screen");
                            self.backend.send(Cmd::InstallStop);
                            close = true;
                        }
                    });
                });
                if close {
                    self.dialog = Dialog::None;
                }
            }
            Dialog::Power => {
                let mut close = escape;
                let busy = self.snap.install.phase == Phase::Running;
                // while installing, turning the PC off is as final as stopping: the same patience is asked
                let may = armed || !busy;
                if !may {
                    ctx.request_repaint_after(std::time::Duration::from_millis(100));
                }
                let text = self.power_question();
                w::modal(ctx, "power", "Shut down", 480.0, |ui| {
                    w::para(ui, Type::Body, INK2, text);
                    buttons(ui, &mut |ui| {
                        let r = w::button(ui, Btn::Primary, "Cancel", true);
                        if self.take_focus("Cancel") {
                            r.request_focus();
                        }
                        if r.clicked() {
                            close = true;
                        }
                        if w::button(ui, Btn::Plain, "Restart", may).clicked() {
                            self.backend.send(Cmd::Power { off: false });
                            close = true;
                        }
                        if w::button(ui, Btn::Plain, "Shut down", may).clicked() {
                            self.backend.send(Cmd::Power { off: true });
                            close = true;
                        }
                    });
                });
                if close {
                    self.dialog = Dialog::None;
                }
            }
        }
        // a dialog that just opened puts the focus on its safe answer
        if self.dialog != Dialog::None && self.focus_request.is_none() && self.prev_dialog_closed() {
            self.focus_request = Some(match self.dialog {
                Dialog::Disagree => "Read it again",
                Dialog::Stop => "Keep installing",
                Dialog::Keyboard | Dialog::Pick(_) => "Search",
                Dialog::Limits | Dialog::About | Dialog::Room(_) => "Close",
                Dialog::Size => "Done",
                Dialog::StartOver(_) if self.start_over_asked => "Close",
                _ => "Cancel",
            });
        }
    }

    fn prev_dialog_closed(&self) -> bool {
        // no control of a dialog was on the screen last frame
        !self.last_widgets.iter().any(|i| matches!(i.label.as_str(), "Read it again" | "Keep installing" | "Cancel" | "Search" | "Close" | "Done"))
    }

    /// True once, for the control that was asked to take the focus.
    pub(crate) fn take_focus(&mut self, label: &str) -> bool {
        if self.focus_request.is_some_and(|f| f == label) {
            self.focus_request = None;
            true
        } else {
            false
        }
    }
}

/// A list item: a 7 px ink square in a 22 px column, then the sentence.
/// The two choices, as they are on the page before installing and on the one that changes it later.
fn start_choice(ui: &mut Ui, other: &str, start: &mut Start) {
    let mut first = *start == Start::Other;
    if w::tick(ui, &mut first, &format!("{other}. For macOS, choose Anathema in the boot menu, then macOS within five seconds.")).clicked() {
        *start = Start::Other;
    }
    let mut mac = *start == Start::MacOs;
    if w::tick(ui, &mut mac, &format!("macOS. Pick {other} in the boot menu when you want it.")).clicked() {
        *start = Start::MacOs;
    }
}

/// The choice where the menu has nothing of the other drive to start.
fn ask_choice(ui: &mut Ui, start: &mut Start) {
    let mut ask = *start == Start::Other;
    if w::tick(ui, &mut ask, "Ask me at every start").clicked() {
        *start = Start::Other;
    }
    let mut mac = *start == Start::MacOs;
    if w::tick(ui, &mut mac, "macOS").clicked() {
        *start = Start::MacOs;
    }
}

/// What the last confirmation says about which system will start.
pub(crate) fn after_line(other: &OtherSystem, start: Start) -> String {
    match (other, start) {
        (OtherSystem::Named { name, .. }, Start::Other) => format!("Afterwards this PC starts {name}. macOS is in the boot menu."),
        (OtherSystem::Named { name, .. }, Start::MacOs) => format!("Afterwards this PC starts macOS. {name} is in the boot menu. {}", anyway_line(name)),
        (OtherSystem::Unclear { .. }, Start::Other) => "Anathema’s start menu will ask at every start.".to_string(),
        (OtherSystem::Unclear { .. }, Start::MacOs) => "Afterwards this PC starts macOS.".to_string(),
        _ => "No other system was found on this PC.".to_string(),
    }
}

pub fn bullet(ui: &mut Ui, s: &str) {
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        let (col, _) = ui.allocate_exact_size(vec2(22.0, leading(Type::Body)), Sense::hover());
        ui.painter().rect_filled(w::snap_rect(ui, Rect::from_center_size(pos2(col.min.x + 4.0, col.center().y + 1.0), vec2(7.0, 7.0))), 0, INK);
        w::para(ui, Type::Body, INK2, s);
    });
}

pub fn snapshot(b: &Backend) -> Snap {
    b.state(|s| Snap { net: s.net.clone(), hw: s.hw.clone(), licence: s.licence.clone(), disks: s.disks.clone(), disks_loaded: s.disks_loaded, install: s.install.clone(), versions: s.versions.clone(), translator: s.translator.clone(), start_over: s.start_over.clone(), boot_move: s.boot_move.clone(), other: s.other.clone(), other_zone: s.other_zone.clone(), vendor: s.vendor.clone(), written: s.written.clone(), media: s.media.clone() })
}

/// The first letter as a capital, for a phrase that starts a line.
pub(crate) fn upper(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
}
