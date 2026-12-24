//! Everything the installer asks of the machine it runs on. Two implementations: `linux` is the boot image
//! (real disks, real network), `sim` is a desktop stand-in for design work and tests, driven by a scenario.

use crate::core::CoreCmd;
use crate::model::*;
use std::path::{Path, PathBuf};
use std::time::Duration;

#[cfg(target_os = "linux")]
pub mod linux;
pub mod sim;

#[derive(Debug)]
pub enum JoinError {
    WrongPassword,
    NotFound,
    Timeout,
    Other(String),
}

/// Why a step that changes a drive failed, and whether it may have written to the drive by then. An error made from a
/// plain text counts as "may have": only a step that is known to come before the first write says otherwise, so a step
/// nobody thought about never claims that the drive is untouched.
#[derive(Debug)]
pub struct DriveError {
    pub text: String,
    pub written: bool,
}
impl DriveError {
    pub fn nothing_written(text: impl Into<String>) -> DriveError {
        DriveError { text: text.into(), written: false }
    }
}
impl From<String> for DriveError {
    fn from(text: String) -> DriveError {
        DriveError { text, written: true }
    }
}
impl From<&str> for DriveError {
    fn from(text: &str) -> DriveError {
        text.to_string().into()
    }
}

/// A disk that has been erased and laid out, with its build area mounted.
#[derive(Clone, Debug)]
pub struct Target {
    pub disk: Disk,
    pub layout: Layout,
    /// the build area: the download, the unpacked installer and the image live here and vanish with it
    pub work: PathBuf,
    pub esp_dev: PathBuf,
    pub macos_dev: PathBuf,
    /// where on the drive it went: the whole drive, or beside what was there
    pub place: Place,
    /// the partition numbers of boot partition, macOS partition and build area, and their unique ids: the finishing
    /// step finds its own entries by these and touches nothing else
    pub numbers: [u32; 3],
    pub unique: [[u8; 16]; 3],
    /// where the engine keeps the download for after a restart (`crate::kept`), when there is room for that
    pub kept: Option<PathBuf>,
}

pub type Note<'a> = &'a (dyn Fn(&str) + Sync);

/// Whether `drive` (a whole drive) has a finished copy of macOS for `manifest`, in its second partition.
pub fn has_pack(drive: &Path, manifest: anathema_mediapack::Manifest) -> bool {
    use anathema_mediapack::{gpt, At, Pack};
    struct Place(std::fs::File, u64);
    impl At for Place {
        fn read_at(&self, off: u64, buf: &mut [u8]) -> std::io::Result<()> {
            At::read_at(&self.0, self.1 + off, buf)
        }
    }
    let Ok(file) = std::fs::File::open(drive) else { return false };
    let mut front = vec![0u8; gpt::FRONT];
    if manifest.build != BUILD || At::read_at(&file, 0, &mut front).is_err() {
        return false;
    }
    gpt::find_pack(&front).is_some_and(|(start, _)| Pack::open(Place(file, start), manifest).is_ok())
}

#[cfg(test)]
mod tests {
    use super::*;
    use anathema_mediapack::{gpt, Manifest, FIRST};

    #[test]
    fn only_a_drive_with_a_finished_copy_counts() {
        let m = Manifest::parse(&format!("build {BUILD}\nproduct p\nfile 10 plain 4096 n http://x/n\nblock 0 10 {}\n", "0".repeat(64))).unwrap();
        let start = 2 * FIRST;
        let mut drive = vec![0u8; (start + m.pack_len) as usize];
        drive[512..520].copy_from_slice(b"EFI PART");
        drive[1024..1040].copy_from_slice(&gpt::TYPE);
        drive[1024 + 32..1024 + 40].copy_from_slice(&(start / 512).to_le_bytes());
        drive[1024 + 40..1024 + 48].copy_from_slice(&((start + m.pack_len) / 512 - 1).to_le_bytes());
        let path = std::env::temp_dir().join(format!("anathema-haspack-{}", std::process::id()));
        std::fs::write(&path, &drive).unwrap();
        assert!(!has_pack(&path, m.clone()), "the writer has not finished it");
        drive[start as usize..][..anathema_mediapack::HEAD].copy_from_slice(&m.head());
        std::fs::write(&path, &drive).unwrap();
        assert!(has_pack(&path, m.clone()));
        let mut other = m.clone();
        other.build = "1A1".into();
        assert!(!has_pack(&path, other));
        let _ = std::fs::remove_file(&path);
        assert!(!has_pack(&path, m));
    }
}

pub trait Platform: Send + Sync {
    fn name(&self) -> &'static str;
    /// How much faster than a clock this platform's work runs: 1 on a real PC. The simulated PC replays an
    /// installation many times faster, and reports times as they would have been.
    fn time_scale(&self) -> f64 {
        1.0
    }

    /// Resize BAR is seen to be on. False says nothing: it is not proof that it is off.
    fn resize_bar_on(&self) -> bool {
        false
    }
    fn laptop(&self) -> bool {
        false
    }

    // ---- network
    fn ifaces(&self) -> Vec<Iface>;
    fn link_up(&self, iface: &str);
    /// An Android phone is on a USB cable, whether it shares its connection or not.
    fn phone(&self) -> bool {
        false
    }
    /// Asks the network for an address and applies it. Blocks for at most `wait`; without an answer it goes on asking,
    /// until `release`, another `dhcp` or `apply_static` on that interface.
    fn dhcp(&self, iface: &str, wait: Duration) -> Result<Ipv4, String>;
    /// The address `dhcp` got on this interface, also when it came after the wait. Does not block.
    fn lease(&self, iface: &str) -> Option<Ipv4>;
    fn apply_static(&self, iface: &str, ip: &Ipv4) -> Result<(), String>;
    /// Drops the interface's address (before another interface takes over).
    fn release(&self, iface: &str);
    /// Things the platform did by itself that belong in the log (Wake-on-LAN armed on a card), each given once.
    fn notes(&self) -> Vec<String> {
        Vec::new()
    }
    fn wifi_gaps(&self) -> Vec<WifiGap>;
    /// Whether the Wi-Fi firmware pack was found.
    fn wifi_pack(&self) -> WifiPack;
    fn wifi_scan(&self, iface: &str) -> Result<Vec<WifiNet>, String>;
    fn wifi_join(&self, iface: &str, net: &WifiNet, password: &str) -> Result<(), JoinError>;
    /// Downloads Broadcom's driver archive and cuts the b43 firmware out of it, on this PC.
    fn fetch_b43_firmware(&self, legacy: bool, note: Note) -> Result<(), String>;
    /// Can Apple's download servers be reached? Names, then a connection. (Trust is proven by the licence fetch.)
    fn reach_apple(&self) -> Reach;
    /// Sets the clock from the network. True if it changed by more than a minute.
    fn sync_clock(&self) -> bool;

    // ---- this PC
    fn disks(&self) -> Vec<Disk>;
    /// RAM in MiB, CPU threads, and whether it runs on battery (None: no battery).
    fn machine(&self) -> (u64, usize, Option<bool>);
    /// The processor's CPUID family and model, when the platform can tell.
    fn cpu_id(&self) -> Option<(u32, u32)> {
        None
    }
    fn mem_used_mib(&self) -> u64;
    fn core(&self) -> CoreCmd;
    /// The start-up self-test of the translator: which backends the image's m27aot has, and whether a C
    /// compiler is there. The installer always asks for Cranelift.
    /// Where the core writes the macOS volume itself (`build --target`); None when the installer copies an image.
    /// An error when that partition is not on the chosen drive any more.
    fn volume_target(&self, target: &Target) -> Result<Option<std::path::PathBuf>, String>;
    /// Temperatures, fans, the processor's clock.
    fn sensors(&self) -> crate::cooling::Sensors;
    /// Lets the processor use at most this share of its speed (percent). False when this PC has no such control.
    fn set_speed(&self, percent: u8) -> bool;
    /// How many jobs the build may run at most, when whoever started the PC set a limit (`anathema.jobs=N`).
    fn jobs_limit(&self) -> Option<usize>;
    /// A folder on the target drive itself, outside the encrypted build area, where the log is written as the
    /// installation goes: what a PC that switches itself off leaves behind.
    fn log_dir(&self, target: &Target) -> Option<std::path::PathBuf>;
    /// The end of the log an earlier, interrupted installation left on a drive of this PC.
    fn previous_log(&self) -> Option<String>;
    fn translator(&self) -> Translator;
    /// Which Anathema, engine and image this is.
    fn versions(&self) -> Versions;
    /// A folder in RAM for small things (the licence preview's cache).
    fn temp_dir(&self) -> PathBuf;
    /// The USB drive this PC was started from, when it holds a finished copy of macOS for this installer
    /// (`fetch --media`).
    fn media(&self) -> Option<PathBuf> {
        None
    }

    // ---- the target disk
    /// Checks the disk is still the one that was chosen, lays it out (wiping it, or only adding partitions beside
    /// what is there) and mounts the build area.
    fn prepare_target(&self, disk: &Disk, layout: Layout, place: &Place, note: Note) -> Result<Target, DriveError>;
    /// The downloads that interrupted installations left on these drives. Only looks.
    fn kept(&self, _disks: &[Disk]) -> Vec<(DriveKey, crate::kept::Kept)> {
        vec![]
    }
    /// `prepare_target` for a drive with such a download: everything else of ours on it is made anew.
    fn prepare_again(&self, _disk: &Disk, _kept: &crate::kept::Kept, _note: Note) -> Result<Target, DriveError> {
        Err(DriveError::nothing_written("this platform keeps no download"))
    }
    /// Notes on the drive how much of the download is there; `count` goes up each time.
    fn note_kept(&self, _target: &Target, _count: u64, _bytes: u64, _total: u64) -> Result<(), String> {
        Ok(())
    }
    /// Erases a drive that holds nothing but an unfinished installation of ours. Looks at the drive again first and
    /// refuses anything else.
    fn erase_unfinished(&self, disk: &Disk, note: Note) -> Result<(), DriveError>;
    /// Copies the log to the installer's USB drive (a `logs` folder, one file per call). The name of the file it
    /// wrote, or why not. The text has been cleaned of every password already.
    fn save_log(&self, reason: &str, text: &str) -> Result<String, String>;
    /// Bytes of the build area in use.
    fn scratch_used(&self, target: &Target) -> u64;
    /// Puts the finished volume and boot files (the core's `out` folder) onto the disk.
    fn write_system(&self, target: &Target, out: &Path, progress: &(dyn Fn(u64, u64) + Sync), note: Note) -> Result<(), String>;
    /// Unmounts and destroys the build area. With `ok`, also marks the partitions bootable.
    fn finish_target(&self, target: &Target, ok: bool, note: Note) -> Result<(), String>;
    /// What the last `finish_target` told the PC's firmware about the new system. None when it told it nothing.
    fn boot_entry(&self) -> Option<crate::model::BootEntry> {
        None
    }

    /// The time zone another system on one of these drives is set to, as it names it. Only looks, changes nothing.
    fn other_time_zone(&self, _disks: &[Disk]) -> Option<String> {
        None
    }

    /// Another system that will still be there after installing to `disk` at `place`, found by its loader file.
    fn other_system(&self, _disk: &Disk, _place: &Place) -> OtherSystem {
        OtherSystem::None
    }
    /// The maker the PC names itself.
    fn vendor(&self) -> String {
        String::new()
    }
    /// Which of `OtherSystem::Several` the person uses; None forgets it.
    fn pick_other(&self, _index: Option<usize>) {}
    /// Which system the person wants to start, told before the installation is finished.
    fn choose_start(&self, _start: Start) {}
    /// What the last `finish_target` made of that choice. None when there was no other system.
    fn outcome(&self) -> Option<Outcome> {
        None
    }
    /// Asks the firmware for one start of the installation on this drive.
    fn start_macos_once(&self, _disk: &Disk, _note: Note) -> Result<(), String> {
        Err("this platform starts nothing".into())
    }
    fn boot_move_plan(&self, _disk: &Disk) -> Result<BootMovePlan, String> {
        Err("this platform has no boot settings".into())
    }
    /// Puts the chosen system first on an installation that is there already (`None`: the way back).
    fn boot_move(&self, _disk: &Disk, _start: Option<Start>, _note: Note) -> Result<String, String> {
        Err("this platform has no boot settings".into())
    }

    // ---- the rest
    fn power(&self, off: bool);
    /// Lines of the kernel log after `seq`, with the next `seq`.
    fn kernel_log(&self, after: u64) -> (Vec<String>, u64);
    /// A plain description of the machine for the debug port: interfaces, addresses, disks, memory, load.
    fn report(&self) -> serde_json::Value;
}
