//! What a person is told, the same in the terminal app and in the apps for Windows, macOS and Linux: they show these
//! words as they are. A headline never holds a system's error or a code (those go to Details), says what happened, and
//! the line under it says whether the drive is safe and what to do next.

use crate::event::Failure;

#[cfg(windows)]
const WINDOWS_THAT_HOLD: &str = "File Explorer windows and disk tools";
#[cfg(target_os = "macos")]
const WINDOWS_THAT_HOLD: &str = "Finder windows and disk tools";
#[cfg(not(any(windows, target_os = "macos")))]
const WINDOWS_THAT_HOLD: &str = "file manager windows and disk tools";

const INCOMPLETE: &str = "The drive is incomplete and will not start a PC. Your other drives were not touched.";

/// The drive, or the system about the drive, answered with an error. `code` is io.
pub fn drive(wrote: bool, denied: bool, busy: bool, not_ready: bool) -> Failure {
    let (text, hint) = if not_ready && !wrote {
        ("Your USB drive wasn't ready.", "Nothing was written yet. Unplug it, plug it into another port of the PC (not through a hub), and try again.".to_string())
    } else if denied {
        let next = format!("Close {WINDOWS_THAT_HOLD} that show the drive, unplug it, plug it back in");
        ("The system did not let Anathema use the drive.", if wrote { format!("{INCOMPLETE} {next} and write it again.") } else { format!("Nothing was written. {next} and pick it again.") })
    } else if busy && !wrote {
        return in_use();
    } else if wrote {
        let port = if not_ready { "another port of the PC (not through a hub)" } else { "another USB port, then another drive" };
        ("Writing stopped before it finished.", format!("{INCOMPLETE} Unplug it, plug it back in and write it again. If it happens again, use {port}."))
    } else {
        ("The USB drive did not respond.", "Nothing was written. Unplug it, plug it back in and pick it again. If it happens again, use another USB port.".to_string())
    };
    Failure::new("io", text, hint).wrote(wrote)
}

/// code unmount
pub fn in_use() -> Failure {
    Failure::new("unmount", "Another program is using the USB drive.", "Nothing was written. Close File Explorer, Finder or disk tool windows that show it, then try again.")
}

/// code readback
pub fn check_failed() -> Failure {
    Failure::new(
        "readback",
        "The check after writing did not match.",
        "Do not start a PC from this drive yet. Your other drives were not touched. Unplug it, plug it back in and write it again. If it happens again, use another USB port, then another drive. The drive is not necessarily faulty.",
    )
    .wrote(true)
}

/// codes release and fetch
pub fn download(code: &str) -> Failure {
    Failure::new(code, "The installer couldn't be downloaded.", "Nothing was written to any drive. Check your internet connection and try again. What was already downloaded is kept.")
}

/// code app-old
pub fn app_too_old() -> Failure {
    Failure::new("app-old", "This app is too old for the newest installer.", "Nothing was written to any drive. Get the new app from anathema.summyt.net/download and open it.")
}

/// code macos-other
pub fn macos_other_copy() -> Failure {
    Failure::new("macos-other", "This app's copy of macOS doesn't go with the installer.", "Nothing was written to the USB drive. Get the new app from anathema.summyt.net/download, or leave the copy out.")
}

/// code disks
pub fn no_listing() -> Failure {
    let hint = if cfg!(target_os = "macos") {
        "Nothing was written. If your Mac asks whether Anathema may access files on a removable volume, choose Allow, then try again. If it doesn't ask, restart the Mac."
    } else {
        "Nothing was written. Unplug the USB drive, plug it back in and try again. If it still fails, restart the computer."
    };
    Failure::new("disks", "Anathema couldn't look for USB drives.", hint)
}

/// codes image and image-hash, before anything is written
pub fn bad_installer(code: &str) -> Failure {
    Failure::new(code, "The downloaded installer didn't pass its check.", "Nothing was written. Download it again.")
}

/// code image-changed
pub fn installer_changed(code: &str) -> Failure {
    Failure::new(code, "The downloaded installer changed while it was being written.", format!("{INCOMPLETE} Download it again and write it again.")).wrote(true)
}

/// code io, the downloaded file
pub fn installer_unreadable(wrote: bool) -> Failure {
    Failure::new("io", "The downloaded installer couldn't be read.", if wrote { format!("{INCOMPLETE} Download it again and write it again.") } else { "Nothing was written. Download it again.".to_string() }).wrote(wrote)
}

/// code macos-fetch
pub fn macos_download() -> Failure {
    Failure::new("macos-fetch", "macOS couldn't be downloaded.", "Nothing was written to the USB drive. Check your internet connection and free space, then try again. What was downloaded is kept.")
}

/// code macos-pack
pub fn macos_copy_unusable() -> Failure {
    Failure::new("macos-pack", "The downloaded copy of macOS can't be used.", "Nothing was written. Download it again, or write the drive without it.")
}

/// code macos: the drive has its plain installer
pub fn macos_not_added() -> Failure {
    Failure::new("macos", "The copy of macOS could not be added. The drive is still a good installer, only without the copy.", "Use it as it is, and the PC being installed downloads macOS itself. Or write the drive again.").wrote(true)
}

/// code macos-table: and not even that
pub fn macos_no_table() -> Failure {
    Failure::new("macos-table", "The copy of macOS could not be added, and the drive does not start like this.", "Your other drives were not touched. Unplug it, plug it back in and write it again without the copy of macOS. If it happens again, use another USB port, then another drive.").wrote(true)
}
