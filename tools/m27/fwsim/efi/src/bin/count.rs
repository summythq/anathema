//! How a real firmware counts its starts: by how much the high half of GetNextMonotonicCount goes up over one cold and
//! one warm restart. The start menu's guard against loops relies on it.
//!
//! Started ONCE from Linux through BootNext. It writes a line, restarts cold, writes a line, restarts warm, writes a line,
//! asks the runtime service too (which raises the count itself, so it comes last), and leaves with "not found", so that
//! the firmware goes on to the boot order. What it writes: count.txt beside it, and BootNext, twice, for its own return.
//! It touches no entry and no order. It cannot loop: it restarts only when the line it has just written reads back, and
//! never when count.txt has more than two.
#![no_main]
#![no_std]
extern crate alloc;

use alloc::format;
use alloc::string::String;
use alloc::vec;
use core::time::Duration;
use fwsim_efi::{bytes, get, words, GLOBAL};
use uefi::boot;
use uefi::prelude::*;
use uefi::proto::loaded_image::LoadedImage;
use uefi::proto::media::file::{File, FileAttribute, FileMode, RegularFile};
use uefi::proto::media::fs::SimpleFileSystem;
use uefi::runtime::{self, ResetType, VariableAttributes};

const LOG: &uefi::CStr16 = cstr16!("\\EFI\\count\\count.txt");

fn with_log<T>(mode: FileMode, f: impl FnOnce(&mut RegularFile) -> uefi::Result<T>) -> uefi::Result<T> {
    let device = boot::open_protocol_exclusive::<LoadedImage>(boot::image_handle())?.device().ok_or(uefi::Error::from(Status::NOT_FOUND))?;
    let mut fs = boot::open_protocol_exclusive::<SimpleFileSystem>(device)?;
    let mut root = fs.open_volume()?;
    let mut file = root.open(LOG, mode, FileAttribute::empty())?.into_regular_file().ok_or(uefi::Error::from(Status::NOT_FOUND))?;
    f(&mut file)
}

fn read() -> String {
    let mut buf = vec![0u8; 4096];
    let n = with_log(FileMode::Read, |f| f.read(&mut buf)).unwrap_or(0);
    String::from_utf8_lossy(&buf[..n]).into_owned()
}

fn append(line: &str) -> bool {
    let done = with_log(FileMode::CreateReadWrite, |f| {
        f.set_position(RegularFile::END_OF_FILE)?;
        f.write(line.as_bytes()).map_err(|e| uefi::Error::from(e.status()))?;
        f.flush()
    });
    done.is_ok() && read().ends_with(line)
}

fn count() -> String {
    match boot::get_next_monotonic_count() {
        Ok(c) => format!("high {} low {}", c >> 32, c as u32),
        Err(e) => format!("error {:?}", e.status()),
    }
}

#[entry]
fn main() -> Status {
    let step = read().lines().count();
    let current = get("BootCurrent", &GLOBAL).map(|v| words(&v)[0]);
    let time = runtime::get_time().map(|t| format!("{}-{:02}-{:02} {:02}:{:02}:{:02}", t.year(), t.month(), t.day(), t.hour(), t.minute(), t.second())).unwrap_or("no clock".into());
    let what = ["start 1", "start 2, after a cold restart", "start 3, after a warm restart"].get(step);
    let Some(what) = what else { return Status::NOT_FOUND };
    // twice: reading must not change the high half
    let line = format!("{what}: {}, again {}, {time}, BootCurrent {current:04X?}\n", count(), count());
    uefi::println!("{line}");
    boot::stall(Duration::from_secs(2));
    let kept = append(&line);
    if step == 2 {
        let high = runtime::get_next_high_monotonic_count();
        append(&format!("runtime service: {high:?}, then {}\n", count()));
        return Status::NOT_FOUND;
    }
    if let (true, Some(n)) = (kept, current) {
        let a = VariableAttributes::NON_VOLATILE | VariableAttributes::BOOTSERVICE_ACCESS | VariableAttributes::RUNTIME_ACCESS;
        if runtime::set_variable(cstr16!("BootNext"), &GLOBAL, a, &bytes(&[n])).is_ok() {
            runtime::reset(if step == 0 { ResetType::COLD } else { ResetType::WARM }, Status::SUCCESS, None);
        }
    }
    Status::NOT_FOUND
}
