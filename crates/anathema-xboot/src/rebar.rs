//! NVIDIA display cards with a large BAR1. With Resizable BAR on, the firmware gives a 16-24 GB card a BAR1 of 16-32
//! GiB. macOS's PCI configurator cannot take a BAR over 1 GiB: IOPCIFamily's IOPCIConfigurator.cpp (MAX_BAR_SIZE,
//! 1 GiB) cuts the size to its low 32 bits, calls the BAR 32-bit and probes its upper dword as a BAR of its own. BAR1
//! then gets no address and its upper half gets a 32-bit one (0xf2000000 in a QEMU VM with a 16 GiB BAR1), and NVClean
//! finds no BAR1. A larger 64-bit host bridge window does not help, the size limit comes first. So before the kernel
//! starts the loader shrinks such a BAR1 to 256 MiB through the card's resizable BAR capability and keeps its address:
//! the boot framebuffer the GOP put at BAR1 offset 0 stays valid. NVClean has NVIDIA's resource manager use only the
//! first 256 MiB of BAR1 anyway. Nothing is put back: the firmware sizes BAR1 again on every boot.

use alloc::format;
use alloc::string::String;

pub const NVIDIA: u16 = 0x10de;
/// PCIe extended capability ID of Resizable BAR
pub const EXT_CAP_REBAR: u16 = 0x15;
/// BAR size code of the control register and capability bit (code + 4) for 256 MiB: sizes are 1 MiB << code
pub const TARGET_CODE: u32 = 8;
pub const TARGET: u64 = 1 << (20 + TARGET_CODE);
const BAR1: u16 = 0x14;

/// One function's configuration space, by dword
pub trait Config {
    fn read32(&mut self, off: u16) -> u32;
    fn write32(&mut self, off: u16, v: u32);
}

/// Offset of an extended capability (from 0x100), None when the list ends or looks broken
pub fn find_ext_cap(c: &mut dyn Config, id: u16) -> Option<u16> {
    let mut at = 0x100u16;
    // the list can hold at most (0x1000 - 0x100) / 4 entries; more means a loop
    for _ in 0..0x3c0 {
        let h = c.read32(at);
        if h == 0 || h == u32::MAX {
            return None;
        }
        if h & 0xffff == id as u32 {
            return Some(at);
        }
        let next = (h >> 20) as u16 & 0xffc;
        if next < 0x100 {
            return None;
        }
        at = next;
    }
    None
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// not an NVIDIA display controller (class 03, header type 0): never touched
    NotNvidiaDisplay,
    NoRebarCap,
    /// the capability has no entry for BAR1
    NoBar1Entry,
    /// BAR1 does not read as 64-bit prefetchable memory, as it does on every NVIDIA card with the capability
    Bar1Type(u32),
    AlreadySmall(u64),
    /// no address assigned: nothing to keep, and macOS places it anyway
    Unassigned(u64),
    /// the address is not a multiple of the size the capability reports: the two disagree, so neither is trusted
    Misaligned { base: u64, size: u64 },
    /// the capability does not offer 256 MiB (sizes: its capability register)
    NoTargetSize { size: u64, sizes: u32 },
    /// the firmware's framebuffer reaches past the first 256 MiB of BAR1: shrinking would cut it off
    FramebufferBeyond { size: u64, fb_end: u64 },
    Shrunk { base: u64, from: u64, control_before: u32, control_after: u32, command: u16 },
    /// the card did not take the new size; everything was written back (`restored`: and reads as before)
    Failed { from: u64, control_after: u32, bar_size: u64, base_after: u64, restored: bool },
}

impl Outcome {
    /// A card the loader looked at for real (worth a log line)
    pub fn is_candidate(&self) -> bool {
        !matches!(self, Outcome::NotNvidiaDisplay)
    }
}

fn size_text(s: u64) -> String {
    if s >= 1 << 30 && s % (1 << 30) == 0 {
        format!("{} GiB", s >> 30)
    } else {
        format!("{} MiB", s >> 20)
    }
}

/// One log line about what was done to the card
pub fn describe(o: &Outcome) -> String {
    match *o {
        Outcome::NotNvidiaDisplay => String::from("not an NVIDIA display card, left alone"),
        Outcome::NoRebarCap => String::from("no resizable BAR capability, left alone"),
        Outcome::NoBar1Entry => String::from("resizable BAR capability without BAR1, left alone"),
        Outcome::Bar1Type(v) => format!("BAR1 {:#010x} is not 64-bit prefetchable memory, left alone", v),
        Outcome::AlreadySmall(s) => format!("BAR1 {}, small enough for macOS, left alone", size_text(s)),
        Outcome::Unassigned(s) => format!("BAR1 {} has no address, left alone", size_text(s)),
        Outcome::Misaligned { base, size } => {
            format!("BAR1 at {:#x} is not aligned to its size {}, left alone", base, size_text(size))
        }
        Outcome::NoTargetSize { size, sizes } => {
            format!("BAR1 {}: the card does not offer 256 MiB (sizes {:#010x}), left alone", size_text(size), sizes)
        }
        Outcome::FramebufferBeyond { size, fb_end } => format!(
            "BAR1 {}: the boot framebuffer ends at BAR1 offset {:#x}, past 256 MiB, left alone",
            size_text(size),
            fb_end
        ),
        Outcome::Shrunk { base, from, control_before, control_after, command } => format!(
            "BAR1 {} -> 256 MiB at {:#x} (control {:#010x} -> {:#010x}, BAR reads 256 MiB, address kept, command {:#06x})",
            size_text(from),
            base,
            control_before,
            control_after,
            command
        ),
        Outcome::Failed { from, control_after, bar_size, base_after, restored } => format!(
            "BAR1 {}: the card did not take 256 MiB (control {:#010x}, BAR size {:#x}, at {:#x}); put back: {}",
            size_text(from),
            control_after,
            bar_size,
            base_after,
            if restored { "yes" } else { "NO, check the card" }
        ),
    }
}

fn bar1(c: &mut dyn Config) -> u64 {
    (c.read32(BAR1) & !0xf) as u64 | (c.read32(BAR1 + 4) as u64) << 32
}

/// Shrinks an NVIDIA display card's BAR1 over 256 MiB to 256 MiB through its resizable BAR capability, at the same
/// address. `fb` is the firmware's framebuffer (address, length). Every value is checked before anything is written,
/// and the result is read back; a card that does not take the new size is put back as it was.
pub fn shrink_bar1(c: &mut dyn Config, fb: Option<(u64, u64)>) -> Outcome {
    let id = c.read32(0);
    let class = c.read32(8) >> 24;
    let header = c.read32(0x0c) >> 16 & 0x7f;
    if id & 0xffff != NVIDIA as u32 || class != 0x03 || header != 0 {
        return Outcome::NotNvidiaDisplay;
    }
    let Some(cap) = find_ext_cap(c, EXT_CAP_REBAR) else { return Outcome::NoRebarCap };
    // the number of resizable BARs is in the first entry's control register; each entry is capability + control
    let n = (c.read32(cap + 8) >> 5 & 7).clamp(1, 6) as u16;
    let Some(ctl_at) = (0..n).map(|i| cap + 8 + 8 * i).find(|&a| c.read32(a) & 7 == 1) else {
        return Outcome::NoBar1Entry;
    };
    let sizes = c.read32(ctl_at - 4);
    let ctl = c.read32(ctl_at);
    let code = ctl >> 8 & 0x3f;
    let from = 1u64 << (20 + code);
    let (lo, hi) = (c.read32(BAR1), c.read32(BAR1 + 4));
    if lo & 0xf != 0xc {
        return Outcome::Bar1Type(lo);
    }
    let base = (lo & !0xf) as u64 | (hi as u64) << 32;
    if from <= TARGET {
        return Outcome::AlreadySmall(from);
    }
    if base == 0 {
        return Outcome::Unassigned(from);
    }
    if base & (from - 1) != 0 {
        return Outcome::Misaligned { base, size: from };
    }
    if sizes >> (TARGET_CODE + 4) & 1 == 0 {
        return Outcome::NoTargetSize { size: from, sizes };
    }
    if let Some((fs, fl)) = fb {
        if fs >= base && fs < base + from && fs + fl > base + TARGET {
            return Outcome::FramebufferBeyond { size: from, fb_end: fs + fl - base };
        }
    }
    // the PCIe spec: memory decode off while the size changes, and the BAR's contents are undefined after it, so the
    // address is written again. Status bits are write-1-to-clear: the upper half of the dword is written as 0.
    let command = c.read32(4) & 0xffff;
    c.write32(4, command & !2);
    c.write32(ctl_at, ctl & !(0x3f << 8) | TARGET_CODE << 8);
    c.write32(BAR1, lo);
    c.write32(BAR1 + 4, hi);
    // what the BAR itself now decodes, the way every PCI enumerator sizes it
    c.write32(BAR1, u32::MAX);
    c.write32(BAR1 + 4, u32::MAX);
    let bar_size = bar1(c).wrapping_neg();
    c.write32(BAR1, lo);
    c.write32(BAR1 + 4, hi);
    let control_after = c.read32(ctl_at);
    let base_after = bar1(c);
    if control_after >> 8 & 0x3f != TARGET_CODE || bar_size != TARGET || base_after != base {
        c.write32(ctl_at, ctl);
        c.write32(BAR1, lo);
        c.write32(BAR1 + 4, hi);
        let restored = c.read32(ctl_at) == ctl && bar1(c) == base;
        c.write32(4, command);
        return Outcome::Failed { from, control_after, bar_size, base_after, restored };
    }
    c.write32(4, command);
    Outcome::Shrunk { base, from, control_before: ctl, control_after, command: c.read32(4) as u16 }
}

/// A function's configuration space in the ECAM window
pub struct Ecam(u64);

impl Ecam {
    /// # Safety
    /// `at` must be the function's base in a mapped ECAM window.
    pub unsafe fn new(at: u64) -> Ecam {
        Ecam(at)
    }
}

impl Config for Ecam {
    fn read32(&mut self, off: u16) -> u32 {
        unsafe { core::ptr::read_volatile((self.0 + off as u64) as *const u32) }
    }
    fn write32(&mut self, off: u16, v: u32) {
        unsafe { core::ptr::write_volatile((self.0 + off as u64) as *mut u32, v) }
    }
}

/// Bus, device, function and ECAM address of every NVIDIA display function (class 03, header type 0)
///
/// # Safety
/// The ECAM window must be mapped, as it is while boot services run.
pub unsafe fn nvidia_displays(ecam: u64, first: u8, last: u8) -> alloc::vec::Vec<(u8, u8, u8, u64)> {
    let mut out = alloc::vec::Vec::new();
    for b in first..=last {
        for d in 0..32u8 {
            for f in 0..8u8 {
                let at = crate::xhci::cfg_addr(ecam, first, b, d, f);
                let mut c = Ecam(at);
                let id = c.read32(0);
                if id & 0xffff == 0xffff {
                    if f == 0 {
                        break;
                    }
                    continue;
                }
                let header = c.read32(0x0c) >> 16;
                if id & 0xffff == NVIDIA as u32 && c.read32(8) >> 24 == 0x03 && header & 0x7f == 0 {
                    out.push((b, d, f, at));
                }
                // a single-function device can answer for functions 1-7 with function 0's registers
                if f == 0 && header & 0x80 == 0 {
                    break;
                }
            }
        }
    }
    out
}
