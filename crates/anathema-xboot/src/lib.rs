#![cfg_attr(target_os = "uefi", no_std)]

extern crate alloc;

pub mod acpi;
pub mod boot_data;
pub mod dt;
pub mod early;
pub mod fwvars;
pub mod hwdump;
pub mod macho;
pub mod patches;
pub mod report;
pub mod s3;
pub mod tco;
pub mod update;
pub mod usbmap;
pub mod xhci;

/// A one-shot switch file (`\anathema\xpoweroff`): true only if it was there and is really gone after the delete,
/// so a file the loader cannot delete (read-only or broken FAT) never makes it act on every start. `exists` gives None
/// when it cannot tell.
pub fn consume_once<T>(fs: &mut T, exists: impl Fn(&mut T) -> Option<bool>, remove: impl FnOnce(&mut T)) -> bool {
    exists(fs) == Some(true) && {
        remove(fs);
        exists(fs) == Some(false)
    }
}
