//! What the installer knows at any moment. The backend threads write it, the UI reads it once per frame, and the
//! debug port serialises it: one state, three readers.

use serde::Serialize;
use std::collections::VecDeque;
use std::sync::Arc;

/// What the drive screen calls a drive that an installation was started on and never finished.
/// See `Disk::unfinished_parts`.
pub fn unfinished_triple(parts: &[Part], table: &str) -> Option<Vec<usize>> {
    if table != "GPT" {
        return None;
    }
    let kinds = ["Linux filesystem", "Encrypted Linux"];
    let find = |new: &str, old: &str, fs: &[&str]| -> Option<usize> {
        let hits: Vec<usize> = parts.iter().enumerate().filter(|(_, p)| (p.name == new || p.name == old) && kinds.contains(&p.kind.as_str()) && fs.contains(&p.fs.as_str())).map(|(i, _)| i).collect();
        // a name that is also used by a finished (differently typed) partition is fine, but two unfinished ones are not
        (hits.len() == 1).then(|| hits[0])
    };
    if let (Some(e), Some(m), Some(b)) = (find(crate::gpt::NAME_ESP, crate::gpt::OLD_NAMES[0], &["", "FAT32"]), find(crate::gpt::NAME_MACOS, crate::gpt::OLD_NAMES[1], &["", "APFS"]), find(crate::gpt::NAME_BUILD, crate::gpt::OLD_NAMES[2], &[""])) {
        return Some(vec![e, m, b]);
    }
    // the table already final, but the loader's folder still under its waiting name: the cut came in the last second
    // (exactly one boot partition of ours that is waiting, and one macOS partition of ours)
    let ours = |p: &Part, name: &str, kind: &str, fs: &[&str]| p.name == name && p.kind == kind && fs.contains(&p.fs.as_str());
    let esps: Vec<usize> = parts.iter().enumerate().filter(|(_, p)| p.pending && ours(p, crate::gpt::NAME_ESP, "EFI system", &["FAT32"])).map(|(i, _)| i).collect();
    let macs: Vec<usize> = parts.iter().enumerate().filter(|(_, p)| ours(p, crate::gpt::NAME_MACOS, "APFS", &["", "APFS"])).map(|(i, _)| i).collect();
    // on a drive with other things the two have to stand next to each other, as they are made: a waiting boot partition
    // left on its own must not be paired with the macOS of a finished installation
    let pair = |e: usize, m: usize| parts.len() == 2 || parts[e].start + parts[e].size == parts[m].start;
    if esps.len() == 1 && macs.len() == 1 && parts.iter().filter(|p| p.pending).count() == 1 && pair(esps[0], macs[0]) {
        return Some(vec![esps[0], macs[0]]);
    }
    None
}

pub const UNFINISHED: &str = "An unfinished Anathema installation";

/// What partition `i` of the drive is called when it is one of ours from an installation that never finished. None for
/// anything that is not surely ours. It goes by the names we give our partitions in the table: our present names on a
/// partition that still has its not-yet-final type, and the earlier ones ("macOS", "EFI System Partition", which others
/// use too) only when the whole set of an unfinished installation is there. Never by size or by what is on it.
pub fn half_made(d: &Disk, i: usize) -> Option<&'static str> {
    let p = d.parts.get(i)?;
    let in_the_set = d.is_unfinished() && d.table == "GPT" || d.unfinished_parts().is_some_and(|set| set.contains(&i));
    let new_names = [crate::gpt::NAME_ESP, crate::gpt::NAME_MACOS, crate::gpt::NAME_BUILD];
    let not_final = d.table == "GPT" && matches!(p.kind.as_str(), "Linux filesystem" | "Encrypted Linux");
    if !in_the_set && !(not_final && new_names.contains(&p.name.as_str())) {
        return None;
    }
    let which = new_names.iter().position(|n| *n == p.name).or_else(|| crate::gpt::OLD_NAMES.iter().position(|n| *n == p.name))?;
    Some(["Anathema start-up files, unfinished", "Anathema macOS, unfinished", "Anathema work space, unfinished"][which])
}
pub const MACOS: &str = "macOS 27.3";
/// Apple's build the core pins.
pub const BUILD: &str = "26C62";
pub const GIB: u64 = 1 << 30;
pub const MIB: u64 = 1 << 20;

// ---- network ---------------------------------------------------------------------------------------------
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize)]
pub enum IfKind {
    Wired,
    Wifi,
    /// a phone sharing its connection over USB
    Tether,
}

#[derive(Clone, Debug, Serialize)]
pub struct Iface {
    pub name: String,
    pub kind: IfKind,
    /// A cable is plugged in (wired) or the adapter is associated (Wi-Fi).
    pub carrier: bool,
    pub driver: String,
    /// The interface is switched on. One that has just appeared is not, and shows no link until it is.
    pub up: bool,
    /// The kernel's number for it. A phone that is unplugged and plugged in again comes back under the same name, but
    /// as another interface, without an address.
    pub index: u32,
}

/// What this PC is connected through, or was when the connection went away.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub enum Lost {
    Iphone,
    Phone,
    Cable,
    Wifi(Option<String>),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize)]
pub enum WifiSecurity {
    Open,
    Wep,
    Psk,
    Sae,
    /// 802.1X: needs a user name and certificates, which the installer does not ask for
    Enterprise,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct WifiNet {
    pub ssid: String,
    /// 0 to 100
    pub signal: u8,
    pub security: WifiSecurity,
}

/// A Wi-Fi chip that is there but cannot work in the installer, and why.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub enum WifiGap {
    /// b43/b43legacy: the driver is here, its firmware may not be shipped; it can be fetched on this PC
    NeedsB43Firmware { chip: String, legacy: bool },
    /// only Broadcom's closed driver supports it
    NoDriver { chip: String },
    /// the driver loaded but its firmware file is not in the image
    MissingFirmware { chip: String },
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct WifiState {
    pub iface: Option<String>,
    pub scanning: bool,
    pub scanned: bool,
    pub nets: Vec<WifiNet>,
    pub joining: Option<String>,
    pub connected: Option<String>,
    pub error: Option<String>,
    pub gaps: Vec<WifiGap>,
    /// fetching b43 firmware: what it is doing now
    pub fetching: Option<String>,
    /// whether the files most Wi-Fi adapters need to start are there
    pub pack: WifiPack,
}

/// The Wi-Fi firmware lives in a pack on the installer's USB drive, not in the program that starts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub enum WifiPack {
    #[default]
    Present,
    /// started from a USB drive that should carry it, and it was not found there
    Missing,
    /// started over the network, which does not carry it (and has a cable)
    NotCarried,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub enum Reach {
    Unknown,
    Checking,
    Ok,
    /// the PC has an address but names cannot be looked up
    Dns,
    /// names resolve but Apple's servers do not answer (a firewall, a sign-in page, no route)
    Blocked,
    /// the connection is refused as untrusted: nearly always the PC's clock
    Clock,
    Other(String),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub enum NetPhase {
    /// looking at what is there, trying the cable on its own
    Auto,
    /// nothing works yet: the wizard is needed
    Offline,
    /// an address is being obtained on this interface
    Connecting(String),
    Online,
}

#[derive(Clone, Debug, Default, Serialize, PartialEq, Eq)]
pub struct Ipv4 {
    pub address: String,
    pub mask: String,
    pub gateway: String,
    pub dns: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct NetState {
    pub phase: NetPhase,
    pub ifaces: Vec<Iface>,
    /// the interface in use, with its settings
    pub active: Option<String>,
    pub ip: Ipv4,
    pub manual: bool,
    pub apple: Reach,
    /// why the last attempt failed, in plain words
    pub problem: Option<String>,
    pub wifi: WifiState,
    /// the number of the interface in use (`Iface::index`)
    pub active_index: u32,
    /// what the connection in use goes through, and the one that went away and is not back yet
    pub via: Option<Lost>,
    pub lost: Option<Lost>,
    /// an Android phone is on a USB cable (it may not share its connection)
    pub phone: bool,
}

impl Default for NetState {
    fn default() -> Self {
        NetState { phase: NetPhase::Auto, ifaces: vec![], active: None, ip: Ipv4::default(), manual: false, apple: Reach::Unknown, problem: None, wifi: WifiState::default(), active_index: 0, via: None, lost: None, phone: false }
    }
}

impl NetState {
    pub fn ready(&self) -> bool {
        self.phase == NetPhase::Online && self.apple == Reach::Ok
    }
    /// How this PC is connected, in the words the menu bar and the network screen use: "by Ethernet" (a USB
    /// network adapter is Ethernet too), "by Wi-Fi", or "via …" for a phone or another device sharing its
    /// connection over USB, named when its kind is known.
    pub fn connection_words(&self) -> &'static str {
        let active = self.active.as_ref().and_then(|a| self.ifaces.iter().find(|i| &i.name == a));
        match active.map(|i| (i.kind, i.driver.as_str())) {
            Some((IfKind::Wifi, _)) => "by Wi-Fi",
            Some((IfKind::Tether, "ipheth")) => "via iPhone tethering",
            Some((IfKind::Tether, "rndis_host")) => "via Android tethering",
            Some((IfKind::Tether, _)) => "via tethered device",
            _ => "by Ethernet",
        }
    }
    /// Why there is no connection and what to do about it, as a headline and a text. `downloading`: macOS is being
    /// downloaded, and waits. None when nothing more is known than that there is none.
    pub fn missing_words(&self, downloading: bool) -> Option<(&'static str, String)> {
        let goes = if downloading { "The download goes on by itself." } else { "It is used again by itself." };
        let tether = |iphone: bool| self.ifaces.iter().any(|i| i.kind == IfKind::Tether && (i.driver == "ipheth") == iphone);
        match &self.phase {
            NetPhase::Connecting(_) => return Some(("Connecting again…", format!("This takes a few seconds. {goes}"))),
            NetPhase::Online if self.active_kind() == Some(IfKind::Tether) => return Some(("Nothing comes through the phone’s connection.", format!("Check that the phone has a signal and mobile data. {goes}"))),
            NetPhase::Offline => {}
            _ => return None,
        }
        if self.ifaces.iter().any(|i| i.carrier) {
            return Some(("Connected, but without an address yet.", format!("This PC keeps asking the network for one. {goes}")));
        }
        if tether(true) {
            return Some(("The iPhone is plugged in, but isn’t sharing its connection.", format!("Unlock it, tap Trust if it asks, and switch on Personal Hotspot in its Settings. {goes}")));
        }
        // most Android phones switch it off whenever the cable is pulled out
        if self.phone && !tether(false) {
            return Some(("The phone is plugged in, but isn’t sharing its connection.", format!("Unlock it and switch on USB tethering in its settings, under Hotspot. Most phones switch it off when they are unplugged. {goes}")));
        }
        Some(match self.lost.as_ref()? {
            Lost::Iphone => ("Phone disconnected.", format!("Plug it back in and unlock it. {goes}")),
            Lost::Phone => ("Phone disconnected.", format!("Plug it back in and switch on USB tethering on the phone again. {goes}")),
            Lost::Cable => ("The network cable has no connection.", format!("Check that it is plugged in at both ends, and that the router is on. {goes}")),
            Lost::Wifi(name) => ("The Wi-Fi connection was lost.", format!("This PC looks for {} by itself. {goes}", name.as_ref().map_or("the network".to_string(), |n| format!("“{n}”")))),
        })
    }
    pub fn active_kind(&self) -> Option<IfKind> {
        let a = self.active.as_ref()?;
        self.ifaces.iter().find(|i| &i.name == a).map(|i| i.kind)
    }
}

// ---- this PC ---------------------------------------------------------------------------------------------
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize)]
pub enum Support {
    Supported,
    Partial,
    Unsupported,
    Unknown,
}

#[derive(Clone, Debug, Serialize)]
pub struct CheckItem {
    pub item: String,
    pub name: String,
    pub status: Support,
    pub detail: String,
}

/// A driver somebody made for a part of this PC, from the list of drivers people send in.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct FoundDriver {
    /// "pci:8086:08b1"
    pub hardware: String,
    pub name: String,
    pub level: String,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct HwCheck {
    pub running: bool,
    pub done: bool,
    pub items: Vec<CheckItem>,
    pub limitations: Vec<String>,
    pub error: Option<String>,
    pub ram_mib: u64,
    pub cpus: usize,
    pub on_battery: Option<bool>,
    /// a graphics card's memory window is larger than it is without Resize BAR: macOS stops while starting then
    pub resize_bar: bool,
    pub laptop: bool,
    /// the processor as the kernel's model table sees it (CPUID family and model), for a report
    pub cpu_family: Option<u32>,
    pub cpu_model: Option<u32>,
    /// what "Check this PC" warned about when the person chose to go on all the same
    pub continued_despite: Vec<String>,
}

// ---- licence ---------------------------------------------------------------------------------------------
#[derive(Clone, Debug, Serialize)]
pub enum Licence {
    Idle,
    Loading,
    Ready {
        #[serde(skip)]
        text: Arc<str>,
        sha256: String,
    },
    Failed(String),
}

// ---- disks -----------------------------------------------------------------------------------------------
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize)]
pub enum Bus {
    Nvme,
    Sata,
    Usb,
    Mmc,
    Virtual,
    Other,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Part {
    pub number: u32,
    pub start: u64,
    pub size: u64,
    /// what the partition table says it is ("EFI system", "Microsoft basic data")
    pub kind: String,
    pub name: String,
    /// what is actually found in it ("NTFS", "ext4", "APFS"), if recognised
    pub fs: String,
    pub label: String,
    /// a partition a system needs to start or recover (EFI system, Microsoft reserved, Windows recovery, BIOS
    /// boot): never reused, even when it looks empty
    pub reserved: bool,
    /// no file system, no signature, and the first and last megabyte are zeros: only read for partitions big enough
    /// to hold an installation
    pub blank: bool,
    /// a boot partition that still holds the loader's folder under its waiting name: the last second of an
    /// installation never happened (target.rs, `name_loader`)
    pub pending: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub enum Refusal {
    BootMedium,
    External,
    TooSmall { need: u64 },
    ReadOnly,
    Sector(u32),
    InUse,
    NoSerial,
    /// a USB drive whose serial number another attached drive has too
    SameSerial,
    /// one member of a RAID, a cache or a volume that goes on on other drives (`group.rs`): erasing it destroys those too
    Group,
    /// a USB drive that already holds something: only an empty one is offered as a target
    UsbNotEmpty,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Disk {
    /// the kernel's name: stable while the disk stays plugged in
    pub id: String,
    pub model: String,
    pub serial: String,
    pub size: u64,
    pub bus: Bus,
    pub rotational: bool,
    pub table: String,
    pub parts: Vec<Part>,
    /// systems recognised on it, friendliest first ("Windows", "Ubuntu")
    pub systems: Vec<String>,
    pub refusal: Option<Refusal>,
    /// changes when the disk is unplugged and another takes its name
    pub generation: String,
    /// EFI/BOOT/BOOTX64.EFI was seen on a boot partition. That it was not seen proves nothing: the partition may be damaged
    pub loader: bool,
    /// no partitions, but not zeros either: a whole-drive encrypted volume, or a drive whose start was damaged
    pub unrecognised: bool,
    /// the drive's own id in its table (GPT) or its signature (MBR), empty without one: two drives with the same one are
    /// copies of each other
    pub guid: String,
}

/// The other drives here that are a copy of this one, or that it is a copy of.
pub fn copies<'a>(all: &'a [Disk], d: &Disk) -> Vec<&'a Disk> {
    all.iter().filter(|o| o.id != d.id && !d.guid.is_empty() && o.guid == d.guid).collect()
}

/// Other drives here that a person would call the same as `d`: the same make and size, or the same model.
fn alike<'a>(all: &'a [Disk], d: &'a Disk) -> impl Iterator<Item = &'a Disk> {
    all.iter().filter(move |o| o.id != d.id && o.refusal != Some(Refusal::BootMedium) && (o.model == d.model || o.friendly() == d.friendly()))
}

/// The end of the serial number: six characters, as the loader and the text installer show, and more where six do not
/// tell two of them apart.
pub fn serial_end(all: &[Disk], d: &Disk) -> String {
    let end = |d: &Disk, n: usize| {
        let s: Vec<char> = d.serial.trim().chars().collect();
        s[s.len().saturating_sub(n)..].iter().collect::<String>()
    };
    let mut n = 6;
    while n < d.serial.trim().chars().count() && alike(all, d).any(|o| end(o, n) == end(d, n)) {
        n += 1;
    }
    end(d, n)
}

/// What a drive is called in a list or a sentence: with the end of its serial number where it could be taken for another.
pub fn drive_name(all: &[Disk], d: &Disk) -> String {
    if alike(all, d).next().is_some() && !d.serial.trim().is_empty() {
        format!("{} (serial ending {})", d.friendly(), serial_end(all, d))
    } else {
        d.friendly()
    }
}

/// What the PC's firmware was told about the new system when the installation ended.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub enum BootEntry {
    /// an entry was added, it is the next start, and it is at the end of the boot order: the boot menu lists it
    Listed { number: u16 },
    /// an entry was added and is the next start, but it is not in the boot order (and why): the menu may not list it
    OnceOnly { number: u16, why: String },
    /// no entry could be added (and why): the drive has to be chosen in the boot menu
    None { why: String },
}

/// The installer only asks for one start of macOS (BootNext), but the drive now has a start-up file of its own, so a
/// firmware that puts this drive ahead may open macOS from then on. Said after a whole-drive installation, where the
/// other system is on another drive, and after one beside it on the same drive.
pub const AFTER_WHOLE: &str = "After this, your PC may start macOS first. To keep your other system as the default, put its drive first in the BIOS boot order.";
pub const AFTER_BESIDE: &str = "After this, your PC may start macOS first. To keep your other system as the default, put it first in the BIOS boot order.";

/// What the Done screen says after an installation beside another system: only what the firmware really took.
pub fn after_beside_text(entry: Option<&BootEntry>) -> String {
    let kept = "Everything else on the drive was left as it was.";
    let first = AFTER_BESIDE;
    match entry {
        Some(BootEntry::Listed { .. }) => format!("{kept} macOS starts now. Later, pick it in your PC’s boot menu (F12 on most PCs). {first}"),
        Some(BootEntry::OnceOnly { .. }) => format!("{kept} macOS starts now, this one time. The installer couldn’t safely add macOS to this PC’s boot menu, so it may be missing there: press the boot-menu key as the PC starts (F12 on most PCs) and choose “Anathema” if it is listed. If it isn’t, add a boot entry for this drive’s “Anathema EFI” partition in the PC’s firmware setup, or ask in the Anathema Discord. {first}"),
        _ => format!("{kept} The installer couldn’t tell this PC to open macOS. To open macOS, press the boot-menu key as the PC starts (F12 on most PCs) and look for this drive; if that opens the other system, add a boot entry for the drive’s “Anathema EFI” partition in the PC’s firmware setup, or ask in the Anathema Discord. {first}"),
    }
}

/// Another system in this PC, as far as it can be told: by its loader file, which is there.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub enum OtherSystem {
    #[default]
    Looking,
    None,
    /// "Windows on Samsung SSD 870"
    Named { name: String, on: String },
    /// more than one could be the one this PC uses, each as it is offered
    Several(Vec<String>),
    /// something that may be a system, and nothing that says what it is
    Unclear { on: String, old: bool },
}

/// Which system starts when the PC is turned on: the person's choice.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub enum Start {
    #[default]
    Other,
    MacOs,
}

/// What the PC kept of that choice.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Outcome {
    pub other: String,
    pub asked: Start,
    /// read back from the firmware
    pub kept: bool,
    /// `other` is a drive, not a system: one that could not be read, or with an old kind of system the menu can't start
    pub unread: bool,
    pub old: bool,
}

/// The key that opens the boot menu, by the maker the PC names itself.
pub fn boot_menu_key(vendor: &str) -> Option<&'static str> {
    let v = vendor.to_lowercase();
    [("hewlett", "Esc, then F9"), ("hp", "Esc, then F9"), ("dell", "F12"), ("lenovo", "F12"), ("asrock", "F11"), ("asustek", "F8 (Esc on laptops)"), ("asus", "F8 (Esc on laptops)"), ("gigabyte", "F12"), ("micro-star", "F11"), ("msi", "F11"), ("acer", "F12"), ("intel", "F10")]
        .iter()
        .find(|(n, _)| v.split(|c: char| !c.is_alphanumeric() && c != '-').any(|w| w == *n) || v.starts_with(n) && n.len() > 3)
        .map(|(_, k)| *k)
}

/// "press F12 as the PC starts", or the keys most PCs use when the maker is not one we know.
pub fn press_key(vendor: &str) -> String {
    match boot_menu_key(vendor) {
        Some(k) => format!("press {k} as the PC starts"),
        None => "press the boot-menu key as the PC starts (F12 on most PCs; F8, F9, F11 or Esc on others)".into(),
    }
}

const FROM_FILE: &str = "Not listed there? Use “boot from file” in the BIOS and pick \\EFI\\Anathema\\BOOTX64.EFI on the “Anathema EFI” partition.";

/// Said only when macOS is chosen to start: some boards go by their drive list, whatever the boot order says.
pub fn anyway_line(other: &str) -> String {
    format!("If your PC starts {other} anyway, put the drive with macOS first in the BIOS, or choose it in the boot menu (F12 on most PCs).")
}

/// Said where the menu has nothing of the other drive to start. `old`: it was read, and holds an old (MBR) system.
pub fn unread_line(on: &str, old: bool) -> String {
    if old {
        format!("{on} has an older kind of system that Anathema’s menu can’t start. You can still choose it in the boot menu.")
    } else {
        format!("{on} couldn’t be read. A system on it can still be chosen in the boot menu.")
    }
}

/// The line a system is offered with where there are several. `files_on`: the drive its files are on, if that is another
/// one. `unread`: what is there isn't recognised, so nobody but the person knows whether this system still works.
pub fn system_line(name: &str, files_on: Option<&str>, unread: bool) -> String {
    match (files_on, unread) {
        (Some(files), false) => format!("{name}. Its files are on the {files}."),
        (Some(files), true) => format!("{name}. Its files should be on the {files}, but we can’t read them. Choose it only if you still use it."),
        (None, true) => format!("{name}. We can’t read its files. Choose it only if you still use it."),
        (None, false) => name.to_string(),
    }
}

/// The Done screen, where the other system keeps starting first: said before what the first start of macOS is like.
/// Picking “Anathema” in the boot menu opens our start menu, which goes on to the other system after ten seconds.
/// None in every other case, where `start_text` is what is said.
pub fn installed_other_first(o: &Outcome, vendor: &str) -> Option<String> {
    if o.unread || !o.kept || o.asked != Start::Other {
        return None;
    }
    let key = match boot_menu_key(vendor) {
        Some(k) => format!("press {k}"),
        None => "press the boot-menu key (F12 on most PCs; F8, F9, F11 or Esc on others)".into(),
    };
    Some(format!("When you restart, this PC starts {}, as before. To start macOS: turn on the PC, {key}, choose Anathema, and then choose macOS before the ten seconds are over. {FROM_FILE} If macOS starts by itself all the same, start this installer again and choose “Change which system starts first”.", o.other))
}

/// What the Done screen says about starting the two systems: only what the PC kept.
pub fn start_text(o: &Outcome, vendor: &str) -> String {
    let key = press_key(vendor);
    if o.unread {
        let then = match o.asked {
            Start::Other => "its own menu then waits for you",
            Start::MacOs => "macOS then starts by itself",
        };
        return format!("{} To open the boot menu, {key}. For macOS choose “Anathema” there; {then}. {FROM_FILE}", unread_line(&o.other, o.old));
    }
    let other = &o.other;
    match (o.kept, o.asked) {
        (true, Start::Other) => format!("The boot order is set so that {other} starts when you turn on this PC. For macOS, {key} and choose “Anathema”. {FROM_FILE} If macOS starts by itself all the same, start this installer again and choose “Change which system starts first”."),
        (true, Start::MacOs) => format!("The boot order is set so that macOS starts when you turn on this PC. For {other}, {key} and choose it. {FROM_FILE} {}", anyway_line(other)),
        (false, _) => format!("This PC did not keep the boot order, so which system starts is not certain. Set it in the BIOS boot order. To pick one at start, {key}. {FROM_FILE}"),
    }
}

/// Said beside another system where a partition here is encrypted by BitLocker (device encryption is the same). Windows
/// asks for the recovery key when anything but its own boot entry starts it, as the start menu's last line does; it was
/// seen to start without it by its own entry afterwards, unless the key had been typed: then it is bound to that way, and
/// its own entry asks (Windows 11 26300 with a TPM, in a VM).
pub fn locked_windows(disks: &[Disk]) -> Option<&'static str> {
    disks.iter().flat_map(|d| &d.parts).any(|p| p.fs == "BitLocker").then_some(
        "Windows on this PC is encrypted with BitLocker. If it asks for its recovery key, don’t type it: switch the PC off, start it again and choose the first line with Windows in the start menu, or Windows in the boot menu. Type the key only if it asks there too. Save the key in any case: aka.ms/myrecoverykey.",
    )
}

/// "Change which system starts first", or the way back: what was found and can be done.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct BootMovePlan {
    /// our loader is at its own path already, so the drive can be let start by itself again
    pub can_go_back: bool,
    /// the other system, when there is one to choose against
    pub other: Option<String>,
    /// more than one could be the one this PC uses: chosen from before anything else
    pub several: Vec<String>,
    /// a drive the menu has nothing to start on, and whether it was read
    pub unclear: Option<(String, bool)>,
    pub found: Vec<String>,
    /// the boot list in plain words
    pub list: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub enum BootMove {
    #[default]
    Idle,
    Looking,
    Plan(BootMovePlan),
    Working,
    Done(String),
    Failed(String),
}

/// Where an installation goes on the chosen drive.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub enum Place {
    /// the whole drive, erased
    Whole,
    /// into free space (or one empty partition) of a drive that keeps everything else it has
    Beside(Region),
}

/// A stretch of a drive an installation can go in, in bytes from the start of the drive, on 1 MiB boundaries.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Region {
    pub start: u64,
    pub size: u64,
    /// the number of an empty partition that is replaced; None for free space
    pub partition: Option<u32>,
}

/// The smallest stretch of free space an installation fits in: boot partition, the smallest macOS, the build area and
/// a little to spare.
pub const REGION_MIN: u64 = ESP_SIZE + MACOS_MIN + SCRATCH_SIZE + GIB;

/// The first and last sector the table itself leaves usable on a disk of this size (GPT, 128 entries).
fn usable_bytes(size: u64) -> (u64, u64) {
    (34 * 512, size.saturating_sub(34 * 512))
}

impl Disk {
    /// The reason this drive may not be installed beside other systems, if there is one. A drive that is too small
    /// for a whole install is judged by its free space instead, so that refusal does not count here.
    pub fn beside_refusal(&self) -> Option<Refusal> {
        match &self.refusal {
            Some(Refusal::TooSmall { .. }) | None => None,
            Some(r) => Some(r.clone()),
        }
    }

    /// Stretches of this drive an installation can go in without touching anything: free space, and empty
    /// partitions of installable size. Empty unless the drive is internal, has a plain GPT and nothing refuses it.
    pub fn regions(&self) -> Vec<Region> {
        if self.table != "GPT" || self.beside_refusal().is_some() || !matches!(self.bus, Bus::Nvme | Bus::Sata) {
            return vec![];
        }
        let (lo_limit, hi_limit) = usable_bytes(self.size);
        let mut parts: Vec<&Part> = self.parts.iter().collect();
        parts.sort_by_key(|p| p.start);
        let mut out = vec![];
        let mut cur = lo_limit;
        let end_mark = Part { number: 0, start: hi_limit, size: 0, kind: String::new(), name: String::new(), fs: String::new(), label: String::new(), reserved: false, blank: false, pending: false };
        for p in parts.iter().copied().chain(std::iter::once(&end_mark)) {
            let lo = cur.div_ceil(MIB) * MIB;
            let hi = p.start.min(hi_limit) / MIB * MIB;
            if hi > lo && hi - lo >= REGION_MIN {
                out.push(Region { start: lo, size: hi - lo, partition: None });
            }
            cur = cur.max(p.start + p.size);
        }
        for p in &self.parts {
            if !p.reserved && p.blank && p.size >= REGION_MIN && p.number > 0 {
                out.push(Region { start: p.start, size: p.size, partition: Some(p.number) });
            }
        }
        out
    }

    /// What stays exactly as it is when installing into `region`: every partition but the one being replaced.
    pub fn kept(&self, region: &Region) -> Vec<&Part> {
        self.parts.iter().filter(|p| Some(p.number) != region.partition).collect()
    }

    /// An installation that was started on this drive and never finished: its table is exactly the partitions this
    /// installer (or the text one) names, nothing else, and nothing in them that is not ours. Two states count: the
    /// three partitions with the build area still there, and the final table (boot and macOS partition) with the loader
    /// seen under its waiting name. A final table without that proof may be a finished installation, somebody's macOS.
    /// The three partitions need no look at the loader: the build area goes in the same table write that gives the other
    /// two their types, and macOS does not find its volume on a partition without the APFS type.
    /// The three partitions of an installation of ours that was started and never finished (a build area still in the
    /// table, all three with a not-yet-final type), found among whatever else the drive holds. Exactly one of each name:
    /// two half-made installs, or a name on another type, is "don't know" and gives None.
    pub fn unfinished_parts(&self) -> Option<Vec<usize>> {
        unfinished_triple(&self.parts, &self.table)
    }

    /// A stopped, failed or cut installation beside other things: our three partitions can be removed on their own.
    pub fn stopped_beside(&self) -> bool {
        self.unfinished_parts().is_some() && !self.is_unfinished()
    }

    pub fn is_unfinished(&self) -> bool {
        if self.table != "GPT" {
            return false;
        }
        let names = |n: [&str; 3]| self.parts.iter().map(|p| p.name.as_str()).eq(n);
        let numbered = |k: u32| self.parts.iter().map(|p| p.number).eq(1..=k);
        let ours = |p: &Part, kinds: &[&str], fs: &[&str]| kinds.contains(&p.kind.as_str()) && fs.contains(&p.fs.as_str());
        let new_names = [crate::gpt::NAME_ESP, crate::gpt::NAME_MACOS, crate::gpt::NAME_BUILD];
        match self.parts.len() {
            3 if numbered(3) && (names(new_names) || names(crate::gpt::OLD_NAMES)) => {
                let unfinished_kind = ["Linux filesystem", "Encrypted Linux"];
                ours(&self.parts[0], &unfinished_kind, &["", "FAT32"]) && ours(&self.parts[1], &unfinished_kind, &["", "APFS"]) && ours(&self.parts[2], &unfinished_kind, &[""])
            }
            2 => self.has_final_table() && self.parts[0].pending,
            _ => false,
        }
    }

    /// Only our boot and macOS partition, typed for their purpose: what a finished installation has, and one that was
    /// cut just before its loader got its name.
    fn has_final_table(&self) -> bool {
        let [esp, mac] = &self.parts[..] else { return false };
        let ours = |p: &Part, number: u32, name: &str, kind: &str, fs: &str| p.number == number && p.name == name && p.kind == kind && (p.fs.is_empty() || p.fs == fs);
        self.table == "GPT" && ours(esp, 1, crate::gpt::NAME_ESP, "EFI system", "FAT32") && ours(mac, 2, crate::gpt::NAME_MACOS, "APFS", "APFS")
    }

    /// Looks like a finished installation of ours whose boot partition is damaged or was changed: the loader is neither in
    /// place nor waiting. It is never offered for "Start over", and the drive screen says why.
    pub fn looks_damaged(&self) -> bool {
        self.has_final_table() && !self.loader && !self.parts[0].pending
    }

    pub fn is_empty(&self) -> bool {
        self.parts.is_empty() && self.systems.is_empty()
    }
    /// Who made it, when the model says so in a way we know ("Samsung SSD 970 EVO" does, "QEMU HARDDISK" does not).
    pub fn maker(&self) -> Option<&'static str> {
        const MAKERS: [(&str, &str); 44] = [
            ("samsung", "Samsung"), ("sandisk", "SanDisk"), ("wdc", "Western Digital"), ("wd ", "Western Digital"), ("wd_", "Western Digital"),
            ("western digital", "Western Digital"), ("crucial", "Crucial"), ("kingston", "Kingston"), ("intel", "Intel"), ("toshiba", "Toshiba"),
            ("kioxia", "Kioxia"), ("seagate", "Seagate"), ("hitachi", "Hitachi"), ("hgst", "HGST"), ("micron", "Micron"), ("sk hynix", "SK hynix"),
            ("skhynix", "SK hynix"), ("hynix", "SK hynix"), ("adata", "ADATA"), ("sabrent", "Sabrent"), ("corsair", "Corsair"), ("pny", "PNY"),
            ("lexar", "Lexar"), ("transcend", "Transcend"), ("apple", "Apple"), ("lite-on", "Lite-On"), ("liteon", "Lite-On"), ("patriot", "Patriot"),
            ("teamgroup", "Team"), ("sony", "Sony"), ("verbatim", "Verbatim"), ("plextor", "Plextor"), ("ocz", "OCZ"), ("mushkin", "Mushkin"),
            ("gigabyte", "Gigabyte"), ("silicon power", "Silicon Power"), ("netac", "Netac"), ("maxtor", "Maxtor"), ("fujitsu", "Fujitsu"),
            ("phison", "Phison"), ("solidigm", "Solidigm"), ("lenovo", "Lenovo"), ("dell", "Dell"), ("hp ", "HP"),
        ];
        let m = self.model.trim().to_lowercase();
        if let Some((_, name)) = MAKERS.iter().find(|(k, _)| m.starts_with(k) || m.replace('-', " ").starts_with(k)) {
            return Some(name);
        }
        // model numbers that are a maker's own scheme: ST2000DM008 (Seagate), CT1000MX500SSD1 (Crucial), MTFD… (Micron)
        let digit_after = |pre: &str| m.strip_prefix(pre).is_some_and(|r| r.starts_with(|c: char| c.is_ascii_digit()));
        if digit_after("st") {
            Some("Seagate")
        } else if digit_after("ct") {
            Some("Crucial")
        } else if m.starts_with("mtfd") {
            Some("Micron")
        } else if m.starts_with("hfs") || m.starts_with("hfm") {
            Some("SK hynix")
        } else {
            None
        }
    }
    /// What a person calls it: "500 GB Samsung drive". The model string is for the small print.
    pub fn friendly(&self) -> String {
        let kind = if self.bus == Bus::Usb { "USB drive" } else { "drive" };
        match self.maker() {
            Some(m) => format!("{} {m} {kind}", human_size(self.size)),
            None => format!("{} {kind}", human_size(self.size)),
        }
    }
    pub fn key(&self) -> DriveKey {
        (self.id.clone(), self.generation.clone())
    }
    /// The same physical disk as `other`, as far as the kernel can tell.
    pub fn same_as(&self, other: &Disk) -> bool {
        self.id == other.id && self.serial == other.serial && self.size == other.size && self.model == other.model && self.generation == other.generation
    }
}

/// Sizes of what the installer puts on the target (tools/m27/online/installer.py measured them).
#[derive(Clone, Copy, Debug, Serialize)]
pub struct Layout {
    pub esp: u64,
    pub macos: u64,
    pub scratch: u64,
}

/// 512 MiB: continuing an interrupted installation needs a temporary loader and installer on it, and with the Wi-Fi
/// pack 200 MiB left about 36 MB (destinal's review of the shared layout). The text installer follows after beta1.
pub const ESP_SIZE: u64 = 512 * MIB;
pub const MACOS_MIN: u64 = 40 * GIB;
pub const MACOS_MAX: u64 = 512 * GIB;
/// The build area. With the core writing the volume straight onto its partition, main's engine peaked at 52.4 GiB
/// (the e2e of #351, 2026-12-19); 64 GiB leaves 18 % for the file system's own needs and room to be wrong, and a
/// drive sold as 120 GB still fits. (An engine with the later fast-install commits peaked at 39.6 GiB.)
pub const SCRATCH_SIZE: u64 = 64 * GIB;
pub const DISK_MIN: u64 = ESP_SIZE + MACOS_MIN + SCRATCH_SIZE + 2 * GIB;

/// The most macOS can get on a drive of this size: everything but the boot partition and the build area.
pub fn macos_room(disk_size: u64) -> Option<u64> {
    if disk_size < DISK_MIN {
        return None;
    }
    Some(((disk_size - ESP_SIZE - SCRATCH_SIZE - 4 * MIB) / GIB * GIB).min(MACOS_MAX))
}

/// What macOS gets when the user does not say: about half of what fits, never under 64 GiB (when that fits) and
/// never over 256 GiB, so a second system has room on a large drive and macOS has room on a small one.
pub fn macos_default(disk_size: u64) -> Option<u64> {
    let room = macos_room(disk_size)?;
    Some((room / 2 / GIB * GIB).clamp((64 * GIB).min(room), (256 * GIB).min(room)))
}

/// The layout with macOS at `macos` bytes (the default when None). The build area is whatever is left behind it.
pub fn layout_with(disk_size: u64, macos: Option<u64>) -> Option<Layout> {
    let room = macos_room(disk_size)?;
    let macos = macos.or_else(|| macos_default(disk_size))? / GIB * GIB;
    if macos < MACOS_MIN || macos > room {
        return None;
    }
    Some(Layout { esp: ESP_SIZE, macos, scratch: disk_size - ESP_SIZE - macos - 4 * MIB })
}

/// The layout inside a stretch of `size` bytes of a drive that keeps other things (the room is the stretch itself, and
/// the table needs no margin there). `macos` as for `layout_with`.
pub fn layout_beside(size: u64, macos: Option<u64>) -> Option<Layout> {
    if size < REGION_MIN {
        return None;
    }
    let room = ((size - ESP_SIZE - SCRATCH_SIZE) / GIB * GIB).min(MACOS_MAX);
    let default = (room / 2 / GIB * GIB).clamp((64 * GIB).min(room), (256 * GIB).min(room));
    let macos = macos.unwrap_or(default) / GIB * GIB;
    if !(MACOS_MIN..=room).contains(&macos) {
        return None;
    }
    Some(Layout { esp: ESP_SIZE, macos, scratch: size - ESP_SIZE - macos })
}

/// The most macOS can get in a stretch of this size.
pub fn macos_room_beside(size: u64) -> Option<u64> {
    (size >= REGION_MIN).then(|| ((size - ESP_SIZE - SCRATCH_SIZE) / GIB * GIB).min(MACOS_MAX))
}

pub fn layout_for(disk_size: u64) -> Option<Layout> {
    layout_with(disk_size, None)
}

// ---- the translator --------------------------------------------------------------------------------------
/// How Apple's arm64 programs are turned into x86-64 ones. The fast backend (Cranelift) takes about ten minutes
/// for a system; the old one (C through clang) takes hours, so falling back to it unnoticed must not happen.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Translator {
    /// "cranelift" or "c"; empty before the self-test has run
    pub backend: String,
    /// who makes the glue: "cranelift" (no compiler needed) or "clang"
    pub glue: String,
    /// the backends the image's m27aot has
    pub available: Vec<String>,
    /// the C compiler the image carries, if any
    pub clang: Option<String>,
    /// what the core reported when the build started (must agree)
    pub confirmed: bool,
    pub problem: Option<String>,
}

// ---- versions: what someone reads out when reporting a bug ------------------------------------------------------
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Versions {
    /// the Anathema release this installs, from the core bundle's own description ("beta1")
    pub release: String,
    /// the bundle the kexts, the loader and the companion app were taken from ("v6.3")
    pub bundle: String,
    /// the commit the engine (anathema-core and the translator) was built from: this checkout, not the bundle
    pub engine_commit: String,
    /// what that commit holds beyond main ("main 8714498c + #342 #347 …"), from image/engine.txt
    pub engine_contains: String,
    /// this program: its version, the commit it was built from, and when
    pub installer: String,
    pub installer_commit: String,
    pub built: String,
    pub macos: String,
    pub macos_build: String,
    /// the boot image's id (empty on a desktop)
    pub image_id: String,
    /// started in safe mode (the S key at start-up, or the safe-mode file)
    pub safe_mode: bool,
}

impl Versions {
    /// For the log and the debug port: "Anathema beta1 (engine 8bfd9b3a), macOS 27.3 (26C62)"
    pub fn line(&self) -> String {
        format!("Anathema {} (engine {}), {} ({})", self.release, self.engine_short(), self.macos, self.macos_build)
    }
    /// For the screens: no commit ids outside the About window.
    pub fn plain_line(&self) -> String {
        format!("Anathema {}, {} ({})", self.version_words(), self.macos, self.macos_build)
    }
    /// "beta 1, version 0.1.2": the release's name stays the same over several versions, so both are shown.
    pub fn version_words(&self) -> String {
        match self.release_words() {
            r if r.is_empty() => format!("version {}", self.installer),
            r => format!("{r}, version {}", self.installer),
        }
    }
    /// "beta1" as people write it: "beta 1".
    pub fn release_words(&self) -> String {
        match self.release.find(|c: char| c.is_ascii_digit()) {
            Some(i) if i > 0 && !self.release[..i].ends_with(' ') => format!("{} {}", &self.release[..i], &self.release[i..]),
            _ => self.release.clone(),
        }
    }
    pub fn engine_short(&self) -> &str {
        let c = self.engine_commit.split('+').next().unwrap_or_default();
        if c.len() > 8 && c.bytes().all(|b| b.is_ascii_hexdigit()) { &c[..8] } else { &self.engine_commit }
    }
    /// The parts every platform knows: this program and the macOS it installs.
    pub fn of_this_program() -> Versions {
        Versions {
            installer: env!("CARGO_PKG_VERSION").to_string(),
            installer_commit: option_env!("ANATHEMA_INSTALLER_COMMIT").unwrap_or("not recorded").to_string(),
            built: option_env!("ANATHEMA_BUILD_DATE").unwrap_or("a development build").to_string(),
            macos: MACOS.to_string(),
            macos_build: BUILD.to_string(),
            ..Versions::default()
        }
    }
}

// ---- account ---------------------------------------------------------------------------------------------
#[derive(Clone, Debug, Default)]
pub struct Account {
    pub full_name: String,
    pub user: String,
    pub password: String,
    pub keyboard: String,
    pub region: crate::region::RegionChoice,
}

// ---- installation ----------------------------------------------------------------------------------------
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize)]
pub enum StageState {
    Pending,
    Active,
    Done,
    Failed,
}

#[derive(Clone, Debug, Serialize)]
pub struct Stage {
    pub id: &'static str,
    /// what it is doing, for the list ("Downloading macOS")
    pub title: &'static str,
    pub state: StageState,
    pub done: u64,
    pub total: u64,
    pub unit: String,
    /// units per second, smoothed; None until measured
    pub rate: Option<f64>,
    /// seconds it has run (or ran)
    pub secs: f64,
    /// seconds it is still expected to take
    pub left: f64,
    /// what holds this stage up (`backend::NO_NET`), empty when nothing does
    pub note: String,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize)]
pub enum Phase {
    Idle,
    Running,
    Done,
    Failed,
    Stopped,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct Failure {
    pub stage: String,
    pub code: String,
    pub text: String,
    pub hint: String,
    /// something may have been written to the disk by then, in this attempt or an earlier one (`State::written`)
    pub disk_erased: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct Install {
    pub phase: Phase,
    pub stages: Vec<Stage>,
    pub elapsed: f64,
    /// seconds left over all stages; None before anything is known
    pub eta: Option<f64>,
    /// true while the estimate rests on typical numbers rather than this PC's
    pub eta_rough: bool,
    /// What the screen says about the time left in the running step, when there is something sure to say.
    pub step_time: Option<String>,
    pub fraction: f32,
    /// the download is done (or far enough) and the account is still missing
    pub waiting_for_account: bool,
    pub failure: Option<Failure>,
    pub disk: Option<Disk>,
    pub user: String,
    /// the account's full name, kept only to hide it in a shared log
    pub full_name: String,
    pub peak_ram_mib: u64,
    pub peak_scratch_mib: u64,
    /// what the installer is doing about heat (full speed when nothing)
    pub cooling: crate::cooling::Cooling,
    /// the reading nearest its limit, for the debug port
    pub hottest: Option<crate::cooling::Reading>,
    /// where on the drive it goes: the whole drive, or beside what is there
    pub place: Place,
    /// the copy of the log on the installer's USB drive, once the installation ended: the file's name, or why not
    pub log_copy: Option<Result<String, String>>,
    /// what the firmware was told about the new system (None: nothing was tried, as for a USB drive)
    pub boot_entry: Option<BootEntry>,
    /// what the person chose, when another system was found, and what the PC kept of it
    pub start: Start,
    pub outcome: Option<Outcome>,
}

impl Default for Install {
    fn default() -> Self {
        Install { phase: Phase::Idle, stages: vec![], elapsed: 0.0, eta: None, eta_rough: true, step_time: None, fraction: 0.0, waiting_for_account: false, failure: None, disk: None, user: String::new(), full_name: String::new(), peak_ram_mib: 0, peak_scratch_mib: 0, cooling: crate::cooling::Cooling::default(), hottest: None, place: Place::Whole, log_copy: None, boot_entry: None, start: Start::Other, outcome: None }
    }
}

impl Install {
    pub fn active(&self) -> Option<&Stage> {
        self.stages.iter().find(|s| s.state == StageState::Active)
    }
}

// ---- log -------------------------------------------------------------------------------------------------
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize)]
pub enum Source {
    Installer,
    Core,
    Kernel,
}

#[derive(Clone, Debug, Serialize)]
pub struct LogLine {
    pub seq: u64,
    /// seconds since the installer started
    pub t: f64,
    pub source: Source,
    pub level: &'static str,
    pub text: String,
}

#[derive(Default)]
pub struct Log {
    pub lines: VecDeque<LogLine>,
    pub next: u64,
}

impl Log {
    pub const KEEP: usize = 20_000;
    pub fn push(&mut self, t: f64, source: Source, level: &'static str, text: impl Into<String>) {
        let text = text.into();
        if self.lines.len() >= Self::KEEP {
            self.lines.pop_front();
        }
        self.lines.push_back(LogLine { seq: self.next, t, source, level, text });
        self.next += 1;
    }
}

/// A drive for as long as it stays plugged in: the kernel's name and `generation`.
pub type DriveKey = (String, String);

/// Erasing a drive that holds only an unfinished installation ("Start over"), by the drive's id.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub enum StartOver {
    Idle,
    Running(String),
    Done(String),
    Failed(String, String),
}

// ---- everything ------------------------------------------------------------------------------------------
pub struct State {
    pub start_over: StartOver,
    pub boot_move: BootMove,
    pub other: OtherSystem,
    /// the maker the PC names itself, for the boot menu key
    pub vendor: String,
    /// The drives this installer may have written to since it started. A drive is in here before the first step that
    /// could write, and goes out again only when it is known that nothing was written. Every sentence about whether a
    /// drive was erased asks this list.
    pub written: Vec<DriveKey>,
    /// None until the list of drivers is asked for; empty while it is on its way, and when there is nothing in it
    pub drivers: Option<Vec<FoundDriver>>,
    /// "Change which system starts first" was used: Some(true) when it was done, Some(false) when it stopped with a
    /// problem and may have changed a part
    pub boot_changed: Option<bool>,
    pub net: NetState,
    pub hw: HwCheck,
    pub licence: Licence,
    pub disks: Vec<Disk>,
    pub disks_loaded: bool,
    /// the time zone another system on this PC is set to, as that system names it
    pub other_zone: Option<String>,
    pub install: Install,
    pub translator: Translator,
    pub versions: Versions,
    /// The installer's USB drive, when it holds a copy of macOS: nothing has to be downloaded.
    pub media: Option<std::path::PathBuf>,
    pub log: Log,
    /// raw events of the core, as the debug port relays them
    pub events: VecDeque<(u64, String)>,
    pub next_event: u64,
}

impl Default for State {
    fn default() -> Self {
        State { start_over: StartOver::Idle, boot_move: BootMove::Idle, other: OtherSystem::Looking, vendor: String::new(), written: vec![], drivers: None, boot_changed: None, net: NetState::default(), hw: HwCheck::default(), licence: Licence::Idle, disks: vec![], disks_loaded: false, other_zone: None, install: Install::default(), translator: Translator::default(), versions: Versions::default(), media: None, log: Log::default(), events: VecDeque::new(), next_event: 0 }
    }
}

/// The smallest drive that takes this installation, as a size drives are sold in ("128 GB").
pub fn smallest_drive_gb() -> u64 {
    const SOLD: [u64; 9] = [32, 64, 120, 128, 240, 250, 256, 480, 500];
    // a drive sold as N GB holds a little less than N * 10^9 bytes once it is formatted; 2 % covers that
    SOLD.iter().copied().find(|gb| gb * 1_000_000_000 * 98 / 100 >= DISK_MIN).unwrap_or(512)
}

pub fn human_size(bytes: u64) -> String {
    // disks are sold in decimal units, so that is what people recognise ("500 GB")
    let b = bytes as f64;
    if b >= 0.95e12 {
        format!("{:.1} TB", b / 1e12).replace(".0 ", " ")
    } else if b >= 0.95e9 {
        format!("{:.0} GB", b / 1e9)
    } else if b >= 0.95e6 {
        format!("{:.0} MB", b / 1e6)
    } else {
        format!("{:.0} KB", (b / 1e3).max(1.0))
    }
}

/// "about 40 minutes", "about 1 hour 10 minutes", "less than a minute": never falsely exact.
pub fn human_duration(secs: f64) -> String {
    let s = secs.max(0.0);
    if s < 50.0 {
        return "less than a minute".into();
    }
    let mins = (s / 60.0).round() as u64;
    let mins = if mins > 20 { (mins + 2) / 5 * 5 } else { mins.max(1) };
    let (h, m) = (mins / 60, mins % 60);
    let hours = |h| if h == 1 { "1 hour".to_string() } else { format!("{h} hours") };
    let minutes = |m| if m == 1 { "1 minute".to_string() } else { format!("{m} minutes") };
    match (h, m) {
        (0, m) => format!("about {}", minutes(m)),
        (h, 0) => format!("about {}", hours(h)),
        (h, m) => format!("about {} {}", hours(h), minutes(m)),
    }
}

/// "3 min 20 s" for something that has happened.
pub fn exact_duration(secs: f64) -> String {
    let s = secs.round() as u64;
    match (s / 3600, s % 3600 / 60, s % 60) {
        (0, 0, s) => format!("{s} s"),
        (0, m, s) => format!("{m} min {s:02} s"),
        (h, m, _) => format!("{h} h {m:02} min"),
    }
}

#[cfg(test)]
mod size_tests {
    use super::*;

    /// The numbers the user is told: a drive sold as 120 GB (120,034,123,776 bytes is the usual one) is enough, and
    /// the build area holds main's measured peak with room to spare.
    #[test]
    fn a_120_gb_drive_is_enough_and_the_build_area_has_a_margin() {
        assert_eq!(smallest_drive_gb(), 120);
        assert!(macos_room(120_034_123_776).is_some_and(|m| m >= MACOS_MIN));
        assert!(macos_room(100 * 1_000_000_000).is_none());
        let peak = 524 * GIB / 10; // 52.4 GiB
        assert!(SCRATCH_SIZE * 85 / 100 >= peak, "the build area keeps 15 % above the measured peak");
    }
}

/// The log as it is handed on: network names and the serial numbers of drives are left out, because people post logs.
/// (Passwords and Wi-Fi keys never reach the log at all.)
pub fn mask_log(text: &str, serials: &[String], ssids: &[String], accounts: &[String]) -> String {
    let mut out = text.to_string();
    // longest first, so a name that contains another is hidden whole
    let mut hide: Vec<(&str, &str)> = serials.iter().filter(|s| s.trim().len() >= 4).map(|s| (s.trim(), "[serial number]")).chain(ssids.iter().filter(|s| !s.is_empty()).map(|s| (s.as_str(), "[network name]"))).collect();
    hide.sort_by_key(|(s, _)| std::cmp::Reverse(s.len()));
    for (what, with) in hide {
        out = out.replace(what, with);
    }
    // account names only as whole words ("al" must not be cut out of "failed")
    for a in accounts.iter().map(|a| a.trim()).filter(|a| a.len() >= 3) {
        out = replace_word(&out, a, "[account name]");
    }
    // a network that has left the scan list is still named between quotes on the Wi-Fi lines
    out = out.lines().map(|l| if l.to_lowercase().contains("wifi") || l.to_lowercase().contains("wi-fi") { hide_quoted(l) } else { l.to_string() }).collect::<Vec<_>>().join("\n") + if out.ends_with('\n') { "\n" } else { "" };
    hide_addresses(&out)
}

fn is_word(c: Option<char>) -> bool {
    c.is_some_and(|c| c.is_alphanumeric() || c == '_')
}

fn replace_word(text: &str, word: &str, with: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(i) = rest.find(word) {
        let (before, after) = (rest[..i].chars().last(), rest[i + word.len()..].chars().next());
        out.push_str(&rest[..i]);
        out.push_str(if is_word(before) || is_word(after) { word } else { with });
        rest = &rest[i + word.len()..];
    }
    out.push_str(rest);
    out
}

fn hide_quoted(line: &str) -> String {
    let mut out = String::new();
    let mut parts = line.split('"');
    if let Some(first) = parts.next() {
        out.push_str(first);
    }
    for (k, p) in parts.enumerate() {
        // pieces at even positions after the first quote are inside quotes
        if k % 2 == 0 && line.matches('"').count() > k {
            out.push_str("\"[network name]");
        } else {
            out.push('"');
            out.push_str(p);
        }
    }
    out
}

/// MAC addresses (six pairs of hex digits) and IPv4 addresses.
fn hide_addresses(text: &str) -> String {
    let is_mac = |t: &str| {
        let p: Vec<&str> = t.split(|c| c == ':' || c == '-').collect();
        p.len() == 6 && p.iter().all(|x| x.len() == 2 && x.chars().all(|c| c.is_ascii_hexdigit()))
    };
    let is_v6 = |t: &str| {
        let g: Vec<&str> = t.split(':').collect();
        let hex = g.iter().all(|x| x.len() <= 4 && x.chars().all(|c| c.is_ascii_hexdigit()));
        hex && ((t.contains("::") && g.len() >= 3 && g.iter().any(|x| !x.is_empty())) || (g.len() == 8 && g.iter().all(|x| !x.is_empty())))
    };
    let is_ip = |t: &str| {
        let p: Vec<&str> = t.split('.').collect();
        p.len() == 4 && p.iter().all(|x| !x.is_empty() && x.len() <= 3 && x.chars().all(|c| c.is_ascii_digit()) && x.parse::<u16>().is_ok_and(|n| n <= 255))
    };
    let mut out = String::new();
    let mut tok = String::new();
    let flush = |tok: &mut String, out: &mut String| {
        if is_mac(tok) {
            out.push_str("[hardware address]");
        } else if is_v6(tok) {
            out.push_str("[network address]");
        } else if is_ip(tok) {
            out.push_str("[network address]");
        } else {
            out.push_str(tok);
        }
        tok.clear();
    };
    for c in text.chars() {
        if c.is_ascii_alphanumeric() || c == ':' || c == '-' || c == '.' {
            tok.push(c);
        } else {
            // a trailing full stop ends the sentence, not the address
            let dots = tok.len() - tok.trim_end_matches(['.', ':', '-']).len();
            let tail = tok.split_off(tok.len() - dots);
            flush(&mut tok, &mut out);
            out.push_str(&tail);
            out.push(c);
        }
    }
    let dots = tok.len() - tok.trim_end_matches(['.', ':', '-']).len();
    let tail = tok.split_off(tok.len() - dots);
    flush(&mut tok, &mut out);
    out.push_str(&tail);
    out
}

/// The file a copy of the log gets on the installer's USB drive: `anathema-20261219-141530-done.log`, in UTC, with why
/// it was saved (`done`, `stopped`, `poweroff`).
pub fn log_file_name(unix_secs: u64, reason: &str) -> String {
    let (days, rest) = ((unix_secs / 86_400) as i64, unix_secs % 86_400);
    // civil date from days since 1970-01-01 (Howard Hinnant's algorithm)
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    let reason: String = reason.chars().filter(|c| c.is_ascii_alphanumeric()).collect();
    format!("anathema-{year:04}{month:02}{day:02}-{:02}{:02}{:02}-{reason}.log", rest / 3600, rest % 3600 / 60, rest % 60)
}

#[cfg(test)]
mod place_tests {
    use super::*;

    fn gpt_disk(parts: Vec<Part>, size: u64) -> Disk {
        Disk { id: "nvme0n1".into(), model: "Test".into(), serial: "S1".into(), size, bus: Bus::Nvme, rotational: false, table: "GPT".into(), parts, systems: vec![], refusal: None, generation: "1".into(), loader: false, unrecognised: false, guid: String::new() }
    }
    fn part(number: u32, start_gib: u64, gib: u64, kind: &str, name: &str, fs: &str) -> Part {
        Part { number, start: start_gib * GIB, size: gib * GIB, kind: kind.into(), name: name.into(), fs: fs.into(), label: String::new(), reserved: kind == "EFI system" || kind == "Microsoft reserved" || kind == "Windows recovery", blank: false, pending: false }
    }

    #[test]
    fn free_space_after_windows_is_offered_and_the_windows_partitions_are_kept() {
        let d = gpt_disk(vec![part(1, 0, 1, "EFI system", "", "FAT32"), part(2, 1, 99, "Microsoft basic data", "", "NTFS")], 512 * GIB);
        let r = d.regions();
        assert_eq!(r.len(), 1);
        assert_eq!((r[0].start, r[0].partition), (100 * GIB, None));
        assert!(r[0].size >= REGION_MIN && r[0].start + r[0].size <= d.size - 34 * 512);
        assert_eq!(r[0].start % MIB, 0);
        assert_eq!(r[0].size % MIB, 0);
        assert_eq!(d.kept(&r[0]).len(), 2);
    }

    #[test]
    fn too_little_free_space_offers_nothing() {
        // 100 GiB of space left is not enough for 200 MiB + 40 + 64 + 1 GiB
        let d = gpt_disk(vec![part(1, 0, 400, "Microsoft basic data", "", "NTFS")], 500 * GIB + MIB * 2);
        assert!(d.regions().is_empty());
        let d = gpt_disk(vec![part(1, 0, 400, "Microsoft basic data", "", "NTFS")], 506 * GIB);
        assert_eq!(d.regions().len(), 1, "106 GiB free is enough");
    }

    #[test]
    fn a_gap_in_the_middle_counts_and_the_biggest_gaps_are_all_listed() {
        let d = gpt_disk(vec![part(1, 0, 10, "Microsoft basic data", "", "NTFS"), part(2, 200, 50, "Linux filesystem", "", "ext4")], 600 * GIB);
        let r = d.regions();
        assert_eq!(r.len(), 2);
        assert_eq!((r[0].start, r[0].size), (10 * GIB, 190 * GIB));
        assert_eq!(r[1].start, 250 * GIB);
    }

    #[test]
    fn only_a_plain_internal_gpt_drive_is_offered() {
        let base = vec![part(1, 0, 10, "Microsoft basic data", "", "NTFS")];
        let mut d = gpt_disk(base.clone(), 600 * GIB);
        assert!(!d.regions().is_empty());
        d.table = "MBR".into();
        assert!(d.regions().is_empty(), "MBR");
        let mut d = gpt_disk(base.clone(), 600 * GIB);
        d.bus = Bus::Usb;
        assert!(d.regions().is_empty(), "USB");
        let mut d = gpt_disk(base.clone(), 600 * GIB);
        d.bus = Bus::Virtual;
        assert!(d.regions().is_empty(), "the text installer takes nvme and sata only");
        for r in [Refusal::BootMedium, Refusal::External, Refusal::ReadOnly, Refusal::Sector(4096), Refusal::InUse, Refusal::NoSerial, Refusal::SameSerial, Refusal::Group] {
            let mut d = gpt_disk(base.clone(), 600 * GIB);
            d.refusal = Some(r.clone());
            assert!(d.regions().is_empty(), "{r:?}");
        }
        let mut d = gpt_disk(base, 600 * GIB);
        d.refusal = Some(Refusal::TooSmall { need: DISK_MIN });
        assert!(!d.regions().is_empty(), "too small to erase and install is judged by free space instead");
    }

    #[test]
    fn an_empty_big_partition_can_be_replaced_but_never_a_system_one() {
        let mut empty = part(3, 100, 150, "Microsoft basic data", "", "");
        empty.blank = true;
        let mut esp = part(1, 0, 200, "EFI system", "", "");
        esp.blank = true; // looks empty, still never offered
        let d = gpt_disk(vec![esp, part(2, 200, 100, "Microsoft basic data", "", "NTFS")], 300 * GIB);
        assert!(d.regions().is_empty());
        let d = gpt_disk(vec![part(1, 0, 10, "EFI system", "", "FAT32"), empty.clone(), part(2, 250, 49, "Microsoft basic data", "", "NTFS")], 300 * GIB);
        let r = d.regions();
        let Some(rep) = r.iter().find(|r| r.partition == Some(3)) else { panic!("no replace option: {r:?}") };
        assert_eq!((rep.start, rep.size), (100 * GIB, 150 * GIB));
        assert_eq!(d.kept(rep).len(), 2, "the partition being replaced is not in what is kept");
        empty.fs = "ext4".into();
        empty.blank = false;
        let d = gpt_disk(vec![empty], 300 * GIB);
        assert!(d.regions().iter().all(|r| r.partition.is_none()));
    }

    #[test]
    fn layouts_inside_a_region_leave_no_margin_and_respect_the_minimum() {
        let size = 150 * GIB;
        let l = layout_beside(size, None).unwrap();
        assert_eq!(l.esp + l.macos + l.scratch, size);
        assert!(l.scratch >= SCRATCH_SIZE);
        assert!(l.macos >= MACOS_MIN);
        assert!(layout_beside(REGION_MIN - MIB, None).is_none());
        assert_eq!(layout_beside(REGION_MIN, Some(MACOS_MIN)).map(|l| l.macos), Some(MACOS_MIN));
        assert!(layout_beside(REGION_MIN, Some(MACOS_MIN + 5 * GIB)).is_none(), "more than fits");
        assert_eq!(macos_room_beside(REGION_MIN), Some(41 * GIB));
    }

    #[test]
    fn an_encrypted_windows_is_named_and_a_plain_one_is_not() {
        let with = |fs: &str| [gpt_disk(vec![], 64 * GIB), gpt_disk(vec![part(1, 0, 1, "EFI system", "", "FAT32"), part(3, 1, 200, "Microsoft basic data", "", fs)], 256 * GIB)];
        assert_eq!(locked_windows(&with("NTFS")), None);
        assert!(locked_windows(&with("BitLocker")).unwrap().contains("recovery key"));
    }

    #[test]
    fn unfinished_means_exactly_our_partitions_and_nothing_of_anyone_elses() {
        let ours3 = |names: [&str; 3]| vec![part(1, 0, 1, "Linux filesystem", names[0], "FAT32"), part(2, 1, 60, "Linux filesystem", names[1], "APFS"), part(3, 61, 64, "Encrypted Linux", names[2], "")];
        let new = ["Anathema EFI", "Anathema macOS", "Anathema build"];
        assert!(gpt_disk(ours3(new), 200 * GIB).is_unfinished());
        assert!(gpt_disk(ours3(["EFI System Partition", "macOS", "anathema-build"]), 200 * GIB).is_unfinished(), "the GUI's earlier names");
        // anything else on the drive, or a foreign file system in one of ours, and it is not offered
        let mut p = ours3(new);
        p.push(part(4, 130, 10, "Microsoft basic data", "", "NTFS"));
        assert!(!gpt_disk(p, 200 * GIB).is_unfinished());
        let mut p = ours3(new);
        p[1].fs = "NTFS".into();
        assert!(!gpt_disk(p, 200 * GIB).is_unfinished());
        let mut p = ours3(new);
        p[2].fs = "ext4".into();
        assert!(!gpt_disk(p, 200 * GIB).is_unfinished());
        let mut p = ours3(new);
        p[0].name = "Backup".into();
        assert!(!gpt_disk(p, 200 * GIB).is_unfinished());
        let mut p = ours3(new);
        p[1].kind = "Microsoft basic data".into();
        assert!(!gpt_disk(p, 200 * GIB).is_unfinished());
        // a build area beside a partition with its final type is no state the installer makes: somebody may be using it
        for (i, kind) in [(0, "EFI system"), (1, "APFS")] {
            let mut p = ours3(new);
            p[i].kind = kind.into();
            let d = gpt_disk(p, 200 * GIB);
            assert!(!d.is_unfinished() && d.unfinished_parts().is_none());
        }
        let mut d = gpt_disk(ours3(new), 200 * GIB);
        d.table = "MBR".into();
        assert!(!d.is_unfinished());
    }

    #[test]
    fn a_stopped_install_beside_other_things_can_be_removed_on_its_own() {
        let ours3 = || vec![part(10, 300, 1, "Linux filesystem", "Anathema EFI", "FAT32"), part(11, 301, 60, "Linux filesystem", "Anathema macOS", "APFS"), part(12, 361, 64, "Encrypted Linux", "Anathema build", "")];
        let windows = || vec![part(1, 0, 1, "EFI system", "EFI system partition", "FAT32"), part(2, 1, 250, "Microsoft basic data", "", "NTFS")];
        let mut p = windows();
        p.extend(ours3());
        let d = gpt_disk(p, 600 * GIB);
        assert!(d.stopped_beside() && !d.is_unfinished());
        assert_eq!(d.unfinished_parts(), Some(vec![2, 3, 4]));
        // alone, it is the whole-drive kind and not the beside kind
        let mut alone = ours3();
        for (i, p) in alone.iter_mut().enumerate() {
            p.number = i as u32 + 1;
        }
        let d = gpt_disk(alone, 600 * GIB);
        assert!(d.is_unfinished() && !d.stopped_beside());
        // two half-made installs: don't know which is which
        let mut p = windows();
        p.extend(ours3());
        p.extend(ours3());
        assert_eq!(gpt_disk(p, 600 * GIB).unfinished_parts(), None);
        // a finished install beside it does not count as part of the half-made one
        let mut p = windows();
        p.push(part(5, 700, 1, "EFI system", "Anathema EFI", "FAT32"));
        p.push(part(6, 701, 60, "APFS", "Anathema macOS", "APFS"));
        p.extend(ours3());
        let d = gpt_disk(p, 700 * GIB);
        assert_eq!(d.unfinished_parts(), Some(vec![4, 5, 6]));
        // a partition of someone else with one of our names is not ours
        let mut p = windows();
        p.extend(ours3());
        p[4].fs = "ext4".into();
        assert!(!gpt_disk(p, 600 * GIB).stopped_beside());
        let mut p = windows();
        p.extend(ours3());
        let mut d = gpt_disk(p, 600 * GIB);
        d.table = "MBR".into();
        assert!(!d.stopped_beside());
    }

    #[test]
    fn a_cut_after_the_final_table_beside_another_system_is_unfinished_while_the_loader_waits() {
        let base = || vec![part(1, 0, 1, "EFI system", "EFI system partition", "FAT32"), part(2, 1, 250, "Microsoft basic data", "", "NTFS"), part(3, 300, 1, "EFI system", "Anathema EFI", "FAT32"), part(4, 301, 60, "APFS", "Anathema macOS", "APFS")];
        let mut p = base();
        p[2].pending = true;
        let d = gpt_disk(p, 600 * GIB);
        assert_eq!(d.unfinished_parts(), Some(vec![2, 3]));
        assert!(d.stopped_beside());
        // the loader has its name: a finished system
        assert_eq!(gpt_disk(base(), 600 * GIB).unfinished_parts(), None);
        // a waiting folder on someone else's partition, or on two, is not ours to call unfinished
        let mut p = base();
        p[0].pending = true;
        assert_eq!(gpt_disk(p, 600 * GIB).unfinished_parts(), None);
        let mut p = base();
        p[2].pending = true;
        p[0].pending = true;
        assert_eq!(gpt_disk(p, 600 * GIB).unfinished_parts(), None);
    }

    #[test]
    fn a_final_table_without_its_loader_is_unfinished_and_with_it_is_a_system() {
        let two = || vec![part(1, 0, 1, "EFI system", "Anathema EFI", "FAT32"), part(2, 1, 60, "APFS", "Anathema macOS", "APFS")];
        // no loader seen is no proof: the boot partition may be damaged. Only the waiting loader is
        let mut d = gpt_disk(two(), 200 * GIB);
        assert!(!d.is_unfinished() && d.looks_damaged());
        d.parts[0].fs = String::new();
        assert!(!d.is_unfinished() && d.looks_damaged(), "the boot sector is gone");
        d.loader = true;
        assert!(!d.is_unfinished() && !d.looks_damaged());
        let mut p = two();
        p[0].pending = true;
        let d = gpt_disk(p.clone(), 200 * GIB);
        assert!(d.is_unfinished() && !d.looks_damaged());
        p[0].name = "EFI System Partition".into();
        assert!(!gpt_disk(p, 200 * GIB).is_unfinished(), "the old names were only ever used with the build area");
    }

    #[test]
    fn serials_and_network_names_are_hidden_in_a_shared_log() {
        let log = "wifi: joining \"Linden House\"\nLinden House Guest is open\nerasing S4EVNX0M512345 (serial S4EVNX0M512345)\nok";
        let m = mask_log(log, &["S4EVNX0M512345".into(), "ab".into()], &["Linden House".into(), "Linden House Guest".into(), String::new()], &[]);
        assert_eq!(m, "wifi: joining \"[network name]\"\n[network name] is open\nerasing [serial number] (serial [serial number])\nok");
        assert_eq!(mask_log("nothing here", &[], &[], &[]), "nothing here");
        // a network that is not on the scan list any more, addresses and the account name
        let log = "wifi: joined \"Old Cafe\" with 3c:22:fb:0a:11:9c, got 192.168.1.42.\ncreated the account maryam (maryam@home), failed to look at 1.2.3 or v10.0\n";
        let log = format!("{log}link-local fe80::1c2d:3e4f:5a6b:7c8d and 2001:db8::1, at 12:30:45\n");
        let m = mask_log(&log, &[], &[], &["maryam".into(), "ry".into()]);
        assert_eq!(m, "wifi: joined \"[network name]\" with [hardware address], got [network address].\ncreated the account [account name] ([account name]@home), failed to look at 1.2.3 or v10.0\nlink-local [network address] and [network address], at 12:30:45\n");
    }

    #[test]
    fn log_files_are_named_by_time_and_reason() {
        assert_eq!(log_file_name(0, "done"), "anathema-19700101-000000-done.log");
        assert_eq!(log_file_name(1_797_000_000, "stopped"), "anathema-20261211-144000-stopped.log");
        assert_eq!(log_file_name(1_582_934_400 + 3661, "po/wer off"), "anathema-20200229-010101-poweroff.log");
    }
}
