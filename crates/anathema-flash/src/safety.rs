//! Which drives may be written. Every front end goes through `check`, and `write` runs it again right before the
//! first byte, on a fresh listing, so a drive that changed after the person looked (unplugged, swapped, now the
//! system disk) is refused.

use crate::disks::Disk;
use crate::MIN_DRIVE_BYTES;

#[derive(Debug, Clone, PartialEq)]
pub enum Refusal {
    /// the disk holding the running system (or one that could not be shown not to)
    System,
    /// a disk inside the machine: only USB drives and cards are offered
    Internal,
    TooSmall { need: u64 },
    /// the drive is not in the listing any more
    Gone,
    /// same id, but not the drive the person picked
    Changed,
    /// it looks like another drive that is attached, so it has to be the only one
    NotAlone(Alike),
    /// neither a serial number nor anything else tells this drive from another
    Unidentified,
    /// the confirmation typed is not the one for this drive (`confirm_text`)
    NotConfirmed,
    /// the installer's partition table and the copy of macOS are made for 512-byte logical sectors: on others no PC finds
    /// them. 0 is a drive that does not say, which only the copy is refused for
    Sector(u64),
}

impl Refusal {
    /// What to do about it. Every refusal comes before the first byte.
    pub fn hint(&self) -> String {
        match self {
            Refusal::System | Refusal::Internal => "Nothing was written. Pick a USB drive or card.".into(),
            Refusal::TooSmall { need } => format!("Nothing was written. Use a drive of {} GB or more.", need.div_ceil(100_000_000) as f64 / 10.0),
            Refusal::Unidentified => "Nothing was written. Unplug the other drives and pick it again.".into(),
            Refusal::Gone | Refusal::Changed | Refusal::NotAlone(_) | Refusal::NotConfirmed => {
                "Nothing was written. Plug in only the USB drive you want to erase, then pick it again.".into()
            }
            Refusal::Sector(0) => "Nothing was written. Write the drive without the copy of macOS.".into(),
            Refusal::Sector(_) => "Nothing was written. Use another USB drive.".into(),
        }
    }

    pub fn code(&self) -> &'static str {
        match self {
            Refusal::System => "system-disk",
            Refusal::Internal => "internal-disk",
            Refusal::TooSmall { .. } => "too-small",
            Refusal::Gone => "disk-gone",
            Refusal::Changed => "disk-changed",
            Refusal::NotAlone(_) => "not-alone",
            Refusal::Unidentified => "disk-unknown",
            Refusal::NotConfirmed => "not-confirmed",
            Refusal::Sector(_) => "sector-size",
        }
    }

    /// In plain words, for the person.
    pub fn text(&self) -> String {
        match self {
            Refusal::System => "That drive is the one this computer runs from, so it was not touched.".into(),
            Refusal::Internal => "That drive is inside this computer. Only USB drives and cards can be used.".into(),
            Refusal::TooSmall { need } => format!("That drive is too small: it needs at least {:.1} GB.", *need as f64 / 1e9),
            Refusal::Gone => "That drive is not plugged in any more.".into(),
            Refusal::Changed => "The drive was unplugged, or the one plugged in now is not the one you picked.".into(),
            Refusal::NotAlone(Alike::NoSerial) => "This drive has no serial number, so it can't be told apart from the other drives plugged in. Leave only this one plugged in.".into(),
            Refusal::NotAlone(Alike::SameSerial) => "Another drive reports the same serial number as this one. Leave only this one plugged in.".into(),
            Refusal::Unidentified => "This computer can't tell that drive apart from another one, so it was not touched.".into(),
            Refusal::NotConfirmed => "What was typed does not match the drive, so nothing was erased.".into(),
            Refusal::Sector(0) => "This drive does not say how large its sectors are, so the copy of macOS cannot be put on it. Write it without the copy.".into(),
            Refusal::Sector(n) => format!("A PC can't start the installer from this drive, because it has sectors of {n} bytes. Use another USB drive."),
        }
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct Policy {
    /// Let a drive that is not USB or a card through (CLI only, never an app). The system disk is still refused.
    pub allow_fixed: bool,
    /// bytes the image needs
    pub image_len: u64,
}

pub fn check(d: &Disk, p: &Policy) -> Result<(), Refusal> {
    if d.system {
        return Err(Refusal::System);
    }
    if !d.removable && !p.allow_fixed {
        return Err(Refusal::Internal);
    }
    if !matches!(d.sector, 0 | 512) {
        return Err(Refusal::Sector(d.sector));
    }
    let need = MIN_DRIVE_BYTES.max(p.image_len);
    if d.size < need {
        return Err(Refusal::TooSmall { need });
    }
    if d.serial.is_empty() && d.attachment.is_empty() {
        return Err(Refusal::Unidentified);
    }
    Ok(())
}

/// What the person saw when they picked the drive.
#[derive(Debug, Clone, PartialEq)]
pub struct Picked {
    pub id: String,
    pub model: String,
    pub size: u64,
    /// `Disk::serial` and `Disk::attachment` at that moment
    pub serial: String,
    pub attachment: String,
}

impl Picked {
    pub fn of(d: &Disk) -> Picked {
        Picked { id: d.id.clone(), model: d.model.clone(), size: d.size, serial: d.serial.clone(), attachment: d.attachment.clone() }
    }
}

/// Why a drive cannot be told from the others that are attached.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Alike {
    NoSerial,
    SameSerial,
}

/// Can `d` be told from every other drive in `all`? It can by its serial number. Without one it has to be the only drive
/// that could be written, and a number that two drives report is as good as none.
pub fn alike(all: &[Disk], d: &Disk) -> Option<Alike> {
    let others = || all.iter().filter(|o| o.id != d.id);
    let serial = typeable(&d.serial);
    if serial.is_empty() {
        return others().any(|o| o.removable).then_some(Alike::NoSerial);
    }
    others().any(|o| ends_with(&typeable(&o.serial), &serial) && ends_with(&serial, &typeable(&o.serial))).then_some(Alike::SameSerial)
}

/// The letters and digits of a serial number: what a person can be asked to type, and what every command line takes.
fn typeable(serial: &str) -> Vec<char> {
    serial.chars().filter(char::is_ascii_alphanumeric).collect()
}

/// Capitals do not count: nobody should have to tell two drives apart by them.
fn ends_with(all: &[char], end: &[char]) -> bool {
    all.len() >= end.len() && all[all.len() - end.len()..].iter().zip(end).all(|(a, b)| a.eq_ignore_ascii_case(b))
}

/// May `d` be written, with the drives in `all` attached?
pub fn check_among(all: &[Disk], d: &Disk, p: &Policy) -> Result<(), Refusal> {
    check(d, p)?;
    alike(all, d).map_or(Ok(()), |a| Err(Refusal::NotAlone(a)))
}

/// Shortest end of a serial number that is asked for.
const TAIL: usize = 4;

/// What the person types to agree to the erase: the drive's name and the end of its serial number, as much of it as
/// makes it unlike every other drive attached. Only a drive without a number, which then is the only one, goes by its
/// name alone.
pub fn confirm_text(all: &[Disk], d: &Disk) -> String {
    let serial = typeable(&d.serial);
    if serial.is_empty() {
        return d.display_name();
    }
    let others: Vec<Vec<char>> = all.iter().filter(|o| o.id != d.id).map(|o| typeable(&o.serial)).collect();
    let tail = (TAIL.min(serial.len())..=serial.len())
        .map(|n| &serial[serial.len() - n..])
        .find(|t| !others.iter().any(|o| ends_with(o, t)))
        .unwrap_or(&serial);
    format!("{} {}", d.display_name(), tail.iter().collect::<String>())
}

/// The last gate. `confirm` is what the person typed to agree to the erase; `fresh` is a listing made just now.
pub fn gate<'a>(fresh: &'a [Disk], picked: &Picked, confirm: &str, p: &Policy) -> Result<&'a Disk, Refusal> {
    let d = fresh.iter().find(|d| d.id == picked.id).ok_or(Refusal::Gone)?;
    // the system check comes before everything else: a disk that turned into the system disk is refused as that
    if d.system {
        return Err(Refusal::System);
    }
    if Picked::of(d) != *picked {
        return Err(Refusal::Changed);
    }
    check_among(fresh, d, p)?;
    // typed exactly, and still unlike the drives that are attached now
    if confirm != confirm_text(fresh, d) {
        return Err(Refusal::NotConfirmed);
    }
    Ok(d)
}
