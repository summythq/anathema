//! Display cards with a BAR macOS cannot take. With Resizable BAR on, the firmware gives a card a BAR as large as its
//! video memory (8-32 GiB): BAR1 on NVIDIA cards, BAR0 on AMD's (their BAR2, the doorbells, is resizable too, up to
//! 256 MiB), BAR2 on Intel's Arc. macOS's PCI configurator takes no BAR over 1 GiB: IOPCIFamily's
//! IOPCIConfigurator.cpp (MAX_BAR_SIZE) cuts the size to its low 32 bits, calls the BAR 32-bit and probes its upper
//! dword as a BAR of its own. The BAR then gets no address and its upper half gets a 32-bit one (0xf2000000 in a QEMU
//! VM with a 16 GiB BAR). A larger 64-bit host bridge window does not help, the size limit comes first. macOS also
//! switches the screen off for its PCI configuration and afterwards draws where the console's BAR went, which it does
//! not know for such a BAR: the picture stands still there, while in QEMU macOS mounts its disk and starts its services,
//! but WindowServer gets no framebuffer.
//!
//! So before the kernel starts the loader shrinks such a BAR through the card's resizable BAR capability, to the size
//! it has with Resizable BAR off (256 MiB). The address stays, so every bridge window above the card (AMD's and
//! Intel's cards have a PCIe switch of their own) still holds the BAR, and the boot framebuffer the GOP put into its
//! first megabytes stays valid. If the framebuffer ends past 256 MiB, the BAR gets 512 MiB or 1 GiB instead, which
//! macOS takes too. The rule is the size, not the vendor: every resizable BAR over 256 MiB, since our boot line
//! (npci=0x3000) has macOS place all BARs below 4 GiB, where 512 MiB or 1 GiB in one piece is often not free. (NVClean
//! has NVIDIA's resource manager use only the first 256 MiB anyway.) Only display functions (class 03) are touched,
//! nothing is ever enlarged, and nothing is put back: the firmware sizes the BARs again on every boot.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

/// PCIe extended capability ID of Resizable BAR
pub const EXT_CAP_REBAR: u16 = 0x15;
/// The size every card has with Resizable BAR off, and the largest one left alone
pub const TARGET: u64 = 256 << 20;
/// The largest BAR macOS takes at all (MAX_BAR_SIZE)
pub const MACOS_MAX: u64 = 1 << 30;
/// BAR size codes tried in this order, 256 MiB to 1 GiB (macOS's limit): the sizes are 1 MiB << code, and the
/// capability register offers a size with bit (code + 4)
pub(crate) const TARGET_CODES: [u32; 3] = [8, 9, 10];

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

/// One BAR of the card's resizable BAR capability
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Entry {
    /// BAR number, 0-5
    pub bar: u8,
    /// offset of its control register; the capability register (the sizes offered) is the dword before it
    pub ctl_at: u16,
}

/// The BARs a function's resizable BAR capability lists; None without the capability
pub fn entries(c: &mut dyn Config) -> Option<Vec<Entry>> {
    let cap = find_ext_cap(c, EXT_CAP_REBAR)?;
    // a broken capability at the end of the space: what follows is the next function
    let room = (0x1000 - cap - 4) / 8;
    if room == 0 {
        return Some(Vec::new());
    }
    // the number of resizable BARs is in the first entry's control register; each entry is capability + control
    let n = ((c.read32(cap + 8) >> 5 & 7) as u16).clamp(1, 6).min(room);
    Some((0..n).map(|i| cap + 8 + 8 * i).map(|a| Entry { bar: (c.read32(a) & 7) as u8, ctl_at: a }).collect())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// not a display controller (class 03, header type 0): never touched
    NotDisplay,
    /// not a 64-bit memory BAR (its low dword), as every large one is
    BarType(u32),
    SmallEnough(u64),
    /// no address assigned: no place to shrink it at
    Unassigned(u64),
    /// the address is not a multiple of the size the capability reports: the two disagree, so neither is trusted
    Misaligned { base: u64, size: u64 },
    /// the capability offers none of 256 MiB, 512 MiB and 1 GiB (sizes: its capability register)
    NoTargetSize { size: u64, sizes: u32 },
    /// the firmware's framebuffer reaches past the largest of these sizes the card offers: shrinking would cut it off
    FramebufferBeyond { size: u64, fb_end: u64 },
    Shrunk { base: u64, from: u64, to: u64, control_before: u32, control_after: u32, command: u16 },
    /// the card did not take the new size; everything was written back (`restored`: and reads as before)
    Failed { from: u64, to: u64, control_after: u32, bar_size: u64, base_after: u64, restored: bool },
}

impl Outcome {
    /// The BAR stayed larger than macOS can take
    pub fn too_large(&self) -> bool {
        match *self {
            Outcome::NoTargetSize { size, .. } | Outcome::FramebufferBeyond { size, .. } | Outcome::Misaligned { size, .. } => size > MACOS_MAX,
            Outcome::Unassigned(size) | Outcome::Failed { from: size, .. } => size > MACOS_MAX,
            _ => false,
        }
    }
}

fn size_text(s: u64) -> String {
    if s >= 1 << 30 && s % (1 << 30) == 0 {
        format!("{} GiB", s >> 30)
    } else {
        format!("{} MiB", s >> 20)
    }
}

/// One log line about what was done to BAR `bar`
pub fn describe(bar: u8, o: &Outcome) -> String {
    match *o {
        Outcome::NotDisplay => String::from("not a display card, left alone"),
        Outcome::BarType(v) => format!("BAR{} {:#010x} is not 64-bit memory, left alone", bar, v),
        Outcome::SmallEnough(s) => format!("BAR{} {}, small enough for macOS, left alone", bar, size_text(s)),
        Outcome::Unassigned(s) => format!("BAR{} {} has no address, left alone", bar, size_text(s)),
        Outcome::Misaligned { base, size } => {
            format!("BAR{} at {:#x} is not aligned to its size {}, left alone", bar, base, size_text(size))
        }
        Outcome::NoTargetSize { size, sizes } => format!(
            "BAR{} {}: the card offers no size of 256 MiB to 1 GiB (sizes {:#010x}), left alone: turn Resize BAR off",
            bar,
            size_text(size),
            sizes
        ),
        Outcome::FramebufferBeyond { size, fb_end } => format!(
            "BAR{} {}: the boot framebuffer ends at BAR offset {:#x}, past every smaller size, left alone: turn Resize BAR off",
            bar,
            size_text(size),
            fb_end
        ),
        Outcome::Shrunk { base, from, to, control_before, control_after, command } => format!(
            "BAR{} {} -> {} at {:#x} (control {:#010x} -> {:#010x}, BAR reads the new size, address kept, command {:#06x})",
            bar,
            size_text(from),
            size_text(to),
            base,
            control_before,
            control_after,
            command
        ),
        Outcome::Failed { from, to, control_after, bar_size, base_after, restored } => format!(
            "BAR{} {}: the card did not take {} (control {:#010x}, BAR size {:#x}, at {:#x}); put back: {}",
            bar,
            size_text(from),
            size_text(to),
            control_after,
            bar_size,
            base_after,
            if restored { "yes" } else { "NO, check the card" }
        ),
    }
}

pub(crate) fn is_display(c: &mut dyn Config) -> bool {
    c.read32(8) >> 24 == 0x03 && c.read32(0x0c) >> 16 & 0x7f == 0
}

fn bar64(c: &mut dyn Config, at: u16) -> u64 {
    (c.read32(at) & !0xf) as u64 | (c.read32(at + 4) as u64) << 32
}

/// Shrinks one resizable BAR of a display card over 256 MiB, at the same address. `fb` is the
/// firmware's framebuffer (address, length). Every value is checked before anything is written, and the result is read
/// back; a card that does not take the new size is put back as it was. Allocates nothing: the caller holds the TPL.
pub fn shrink(c: &mut dyn Config, e: Entry, fb: Option<(u64, u64)>) -> Outcome {
    if !is_display(c) {
        return Outcome::NotDisplay;
    }
    let sizes = c.read32(e.ctl_at - 4);
    let ctl = c.read32(e.ctl_at);
    let from = 1u64 << (20 + (ctl >> 8 & 0x3f)).min(63);
    let bar = 0x10 + 4 * e.bar as u16;
    // a 64-bit BAR takes two of the six places, so the last one cannot be one (numbers 6 and 7 do not exist)
    if e.bar > 4 {
        return Outcome::BarType(0);
    }
    let (lo, hi) = (c.read32(bar), c.read32(bar + 4));
    if from <= TARGET {
        return Outcome::SmallEnough(from);
    }
    if lo & 7 != 4 {
        return Outcome::BarType(lo);
    }
    let base = (lo & !0xf) as u64 | (hi as u64) << 32;
    if base == 0 {
        return Outcome::Unassigned(from);
    }
    if base & (from - 1) != 0 {
        return Outcome::Misaligned { base, size: from };
    }
    // where the boot framebuffer ends in this BAR; 0 if it lies elsewhere (another card)
    let fb_end = match fb {
        Some((fs, fl)) if fs >= base && fs - base < from => (fs - base).saturating_add(fl),
        _ => 0,
    };
    let mut offered = TARGET_CODES.into_iter().filter(|c| sizes >> (c + 4) & 1 != 0 && 1 << (20 + c) < from).peekable();
    if offered.peek().is_none() {
        return Outcome::NoTargetSize { size: from, sizes };
    }
    let Some(code) = offered.find(|c| fb_end <= 1 << (20 + c)) else {
        return Outcome::FramebufferBeyond { size: from, fb_end };
    };
    let to = 1u64 << (20 + code);
    // the PCIe spec: memory decode off while the size changes, and the BAR's contents are undefined after it, so the
    // address is written again. Status bits are write-1-to-clear: the upper half of the dword is written as 0.
    let command = c.read32(4) & 0xffff;
    c.write32(4, command & !2);
    c.write32(e.ctl_at, ctl & !(0x3f << 8) | code << 8);
    c.write32(bar, lo);
    c.write32(bar + 4, hi);
    // what the BAR itself now decodes, the way every PCI enumerator sizes it
    c.write32(bar, u32::MAX);
    c.write32(bar + 4, u32::MAX);
    let bar_size = bar64(c, bar).wrapping_neg();
    c.write32(bar, lo);
    c.write32(bar + 4, hi);
    let control_after = c.read32(e.ctl_at);
    let base_after = bar64(c, bar);
    if control_after >> 8 & 0x3f != code || bar_size != to || base_after != base {
        c.write32(e.ctl_at, ctl);
        c.write32(bar, lo);
        c.write32(bar + 4, hi);
        let restored = c.read32(e.ctl_at) == ctl && bar64(c, bar) == base;
        c.write32(4, command);
        return Outcome::Failed { from, to, control_after, bar_size, base_after, restored };
    }
    c.write32(4, command);
    Outcome::Shrunk { base, from, to, control_before: ctl, control_after, command: c.read32(4) as u16 }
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

/// Bus, device, function and ECAM address of every display function (class 03, header type 0)
///
/// # Safety
/// The ECAM window must be mapped, as it is while boot services run.
pub unsafe fn displays(ecam: u64, first: u8, last: u8) -> Vec<(u8, u8, u8, u64)> {
    let mut out = Vec::new();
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
                if is_display(&mut c) {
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
