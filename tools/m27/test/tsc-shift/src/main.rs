//! Test only: moves time stamp counters apart the way a bad firmware leaves them, then starts the loader inside.
//! Build with TSC_SHIFT_LOADER=/path/BOOTX64.EFI, TSC_SHIFT_WHO=others|boot|last|spread, TSC_SHIFT_BY=ticks, and use the
//! result as BOOTX64.EFI. `others` is the Lenovo Legion Pro 7 16AFR10H: all but the boot processor ahead.
#![no_main]
#![no_std]
extern crate alloc;

use alloc::borrow::ToOwned;
use core::sync::atomic::{AtomicU64, Ordering::SeqCst};
use uefi::boot::{self, LoadImageSource};
use uefi::prelude::*;
use uefi::proto::device_path::DevicePath;
use uefi::proto::pi::mp::MpServices;

static LOADER: &[u8] = include_bytes!(env!("TSC_SHIFT_LOADER"));
const WHO: &str = env!("TSC_SHIFT_WHO");
static BY: AtomicU64 = AtomicU64::new(0);

extern "efiapi" fn shift(_: *mut core::ffi::c_void) {
    unsafe {
        core::arch::asm!(
            "mov ecx, 0x10", "lfence", "rdtsc", "shl rdx, 32", "or rax, rdx", "add rax, {}", "mov rdx, rax", "shr rdx, 32", "wrmsr",
            in(reg) BY.load(SeqCst), out("rax") _, out("rcx") _, out("rdx") _,
        );
    }
}

fn look<P: uefi::proto::ProtocolPointer + ?Sized>(handle: Handle) -> boot::ScopedProtocol<P> {
    let params = boot::OpenProtocolParams { handle, agent: boot::image_handle(), controller: None };
    unsafe { boot::open_protocol::<P>(params, boot::OpenProtocolAttributes::GetProtocol) }.unwrap()
}

#[entry]
fn main() -> Status {
    uefi::helpers::init().unwrap();
    let by: u64 = env!("TSC_SHIFT_BY").parse().unwrap();
    BY.store(by, SeqCst);
    let none = core::ptr::null_mut();
    {
        let mp = look::<MpServices>(boot::get_handle_for_protocol::<MpServices>().unwrap());
        let n = mp.get_number_of_processors().unwrap().total;
        match WHO {
            "others" => mp.startup_all_aps(false, shift, none, None, None).unwrap(),
            "boot" => shift(none),
            "last" => mp.startup_this_ap(n - 1, shift, none, None, None).unwrap(),
            // each one further ahead than the one before
            "spread" => (1..n).for_each(|i| {
                BY.store(by * i as u64, SeqCst);
                mp.startup_this_ap(i, shift, none, None, None).unwrap()
            }),
            _ => panic!("TSC_SHIFT_WHO"),
        }
        uefi::println!("tsc-shift: {} by {} on {} processors", WHO, by, n);
    }
    let me = boot::image_handle();
    let path = look::<uefi::proto::loaded_image::LoadedImage>(me)
        .device()
        .map(|d| (*look::<DevicePath>(d)).to_owned());
    let image = boot::load_image(me, LoadImageSource::FromBuffer { buffer: LOADER, file_path: path.as_deref() }).unwrap();
    boot::start_image(image).unwrap();
    Status::SUCCESS
}
