//! A stand-in for an installed system: says its name on the serial port and restarts. run.py writes the name into NAME.
//! Under the name "menu" it does what our boot menu does, without the pictures.
#![no_main]
#![no_std]
extern crate alloc;

use alloc::vec::Vec;
use fwsim_efi::disk::{Drives, Target};
use fwsim_efi::*;
use uefi::boot;
use uefi::prelude::*;
use uefi::proto::loaded_image::LoadedImage;
use uefi::runtime::{self, ResetType};

#[used]
#[no_mangle]
static NAME: [u8; 32] = *b"FWSIM-NAME:unnamed.............\0";

#[entry]
fn main() -> Status {
    let name: [u8; 32] = unsafe { core::ptr::read_volatile(&NAME) };
    let name = core::str::from_utf8(&name[11..]).unwrap_or("?").trim_end_matches(['.', '\0']);
    if name == "menu" {
        menu();
    } else {
        say!("RUN {name}");
        if name != "ours" && get(SELF_FIRST, &SIM).is_some() {
            self_first();
        }
    }
    if get(COLD, &SIM).is_some() {
        runtime::reset(ResetType::COLD, Status::SUCCESS, None);
    }
    Status::SUCCESS
}

/// Puts the named entry of this system first: the one that was started, else the one with the same file.
fn self_first() {
    let mine = |n: &u16| entry(*n).is_some_and(|e| e.label != "Anathema" && !e.optional.ends_with(&OWN) && e.partition.is_some());
    let current = get("BootCurrent", &GLOBAL).map(|v| words(&v)[0]);
    let Some(n) = current.filter(mine).or_else(|| order().into_iter().find(mine)) else { return };
    let mut o = order();
    o.retain(|x| *x != n);
    o.insert(0, n);
    set_order(&o);
}

/// Our menu. Somebody picks macOS: start it. Nobody there: the other system, by BootNext and a restart. When that
/// already happened in this same start (the real one looks at the clock), BootNext was ignored: start its file from
/// here. When even that leads back to us, stay and wait for a key.
fn menu() {
    if get(KEY, &SIM).is_some() {
        delete(KEY, &SIM);
        say!("RUN ours");
        return;
    }
    let now = words(&get(NOW, &SIM).unwrap_or_default());
    let tried = words(&get("Tried", &SIM).unwrap_or_default());
    let tries = if tried.first() == now.first() { tried.get(1).copied().unwrap_or(0) } else { 0 };
    set("Tried", &SIM, &bytes(&[now.first().copied().unwrap_or(0), tries + 1]));

    let image = boot::open_protocol_exclusive::<LoadedImage>(boot::image_handle()).unwrap().device();
    let mut d = Drives::new();
    let here = d.partitions.iter().position(|p| Some(p.handle) == image);
    // the other system's own entry: in the order first, then any, never one that leads to our partition
    let mut numbers = order();
    numbers.extend(entries());
    let mut others: Vec<Target> = numbers.into_iter().filter(|n| entry(*n).is_some_and(|e| e.active)).filter_map(|n| d.target(n)).filter(|t| Some(t.partition) != here).collect();
    if tries == 0 {
        if let Some(n) = others.first().and_then(|t| t.number) {
            say!("MENU next {}", boot_name(n));
            set("BootNext", &GLOBAL, &bytes(&[n]));
            if get("BootNext", &GLOBAL) == Some(bytes(&[n])) {
                set(AGAIN, &SIM, &[1]);
                return;
            }
        }
    }
    others.extend(d.files().into_iter().filter(|t| Some(t.partition) != here));
    if tries < 2 {
        if let Some(t) = others.first() {
            say!("MENU direct");
            if d.run(t) {
                return;
            }
        }
    }
    say!("RUN waits");
}
