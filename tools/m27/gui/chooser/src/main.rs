//! The start menu. It is the file a firmware, a boot entry or another boot menu starts on Anathema's boot partition, so
//! whichever of them picks Anathema, the person's choice decides what comes up:
//!
//!   - the other system: its own boot entry is asked for once (BootNext) and the PC restarts, so that system starts the
//!     way it always does. Its boot path is not changed, which BitLocker would notice.
//!   - macOS: the loader beside this file is started.
//!
//! When anything is wrong it shows the menu and waits: it never loops and never leaves a black screen.
#![cfg_attr(target_os = "uefi", no_main)]
#![cfg_attr(target_os = "uefi", no_std)]

#[cfg(not(target_os = "uefi"))]
fn main() {}

#[cfg(target_os = "uefi")]
extern crate alloc;
#[cfg(target_os = "uefi")]
mod font;
#[cfg(target_os = "uefi")]
mod menu;

#[cfg(target_os = "uefi")]
#[uefi::entry]
fn main() -> uefi::Status {
    uefi::helpers::init().unwrap();
    menu::run()
}
