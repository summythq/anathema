//! The "other system" of the VM tests (e2e-partitions.py): the firmware starts it like Windows' or GRUB's boot loader. It
//! reads its own name from `name.txt` in the folder it was put in, says on the console (OVMF's also goes to the serial port)
//! that it was started, and switches the PC off. Never part of an image anybody gets.

#![no_std]
#![no_main]

use core::fmt::Write;
use uefi::prelude::*;
use uefi::runtime::ResetType;
use uefi::CString16;

/// Where e2e-partitions.py puts it.
const NAMES: &str = "\\EFI\\other\\name.txt";

#[entry]
fn main() -> Status {
    let name = uefi::boot::get_image_file_system(uefi::boot::image_handle()).ok().and_then(|fs| {
        let path = CString16::try_from(NAMES).ok()?;
        uefi::fs::FileSystem::new(fs).read(path.as_ref() as &uefi::CStr16).ok()
    });
    let name = name.as_deref().and_then(|n| core::str::from_utf8(n).ok()).unwrap_or("without a name");
    uefi::system::with_stdout(|out| {
        let _ = write!(out, "\r\nOTHER SYSTEM STARTED: {}\r\n", name.trim());
    });
    uefi::boot::stall(core::time::Duration::from_secs(2));
    uefi::runtime::reset(ResetType::SHUTDOWN, Status::SUCCESS, None);
    Status::SUCCESS
}
