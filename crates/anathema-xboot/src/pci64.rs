//! Graphics cards that the firmware put above 4 GiB and that do not fit below. Our boot line has npci=0x3000, and the
//! 0x2000 in it forbids IOPCIFamily (kIOPCIConfiguratorPFM64) to place anything above 4 GiB, so macOS moves such a card
//! down. That works where there is room. On AM4 boards with 8 GB below 4 GiB the room can be one hole of 256 MiB, with
//! the ECAM window right behind it, and a card needs a little more: a Radeon 550 has a BAR0 of 256 MiB and a BAR2 of 2
//! MiB, which lie in one window of the bridge above. macOS then finds no place, loses the console, and the picture
//! stands still at "PCI configuration begin", with Resize BAR off too.
//!
//! With "Above 4G Decoding" on, the firmware already gave that card a good place above 4 GiB. So if it does not fit
//! below, the loader takes the 0x2000 out of the boot line, and macOS leaves the card where it is. Where it fits,
//! nothing changes, also if macOS has to move other devices for it: those PCs start today. What is free below 4 GiB is
//! taken from the firmware's memory map, the ECAM window and the bridges' windows. ACPI may know of more that is
//! taken, so this rather says "fits" once too often than "does not fit" about a PC that works. anxpci64=0 leaves the
//! boot line alone, anxpci64=1 always allows places above 4 GiB.

use crate::rebar::{self, Config};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

const GIB4: u64 = 1 << 32;
/// from here on it is the I/O APIC, HPET, local APIC and flash on every PC
const CHIPSET: u64 = 0xfec0_0000;
/// npci as our images have it, and without kIOPCIConfiguratorPFM64
const NPCI: &str = "npci=0x3000";
const NPCI_64: &str = "npci=0x1000";

pub type Bdf = (u8, u8, u8);

/// The machine's configuration space
pub trait Pci {
    fn read32(&mut self, at: Bdf, off: u16) -> u32;
    /// How much the memory BAR at `off` decodes (size_bar, with nothing else running)
    fn size(&mut self, at: Bdf, off: u16) -> u64;
}

struct Function<'a>(&'a mut dyn Pci, Bdf);

impl Config for Function<'_> {
    fn read32(&mut self, off: u16) -> u32 {
        self.0.read32(self.1, off)
    }
    fn write32(&mut self, _: u16, _: u32) {}
}

/// The size of a memory BAR, as every PCI enumerator asks for it: decode off, all ones, read back, all as it was
pub fn size_bar(c: &mut dyn Config, off: u16) -> u64 {
    let command = c.read32(4) & 0xffff;
    let lo = c.read32(off);
    c.write32(4, command & !2);
    c.write32(off, u32::MAX);
    let mut mask = u64::from(c.read32(off) & !0xf);
    c.write32(off, lo);
    if lo & 7 == 4 {
        let hi = c.read32(off + 4);
        c.write32(off + 4, u32::MAX);
        mask |= u64::from(c.read32(off + 4)) << 32;
        c.write32(off + 4, hi);
    } else if mask != 0 {
        mask |= !0 << 32;
    }
    c.write32(4, command);
    mask.wrapping_neg()
}

/// First and last address
pub type Range = (u64, u64);

/// What a graphics card and everything behind the same root port needs in one piece
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Need {
    pub card: Bdf,
    pub size: u64,
    /// a multiple of this: the largest BAR's size
    pub align: u64,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Survey {
    /// one for each root port (or root bus function) with a graphics card above 4 GiB
    pub needs: Vec<Need>,
    /// what bridges and devices on the root buses have below 4 GiB
    pub taken: Vec<Range>,
    /// BARs that the firmware found no place for: macOS looks for one. Sizes
    pub homeless: Vec<u64>,
    /// a card's BARs that stay too large for macOS wherever they lie: function, BAR number, address, size
    pub too_large: Vec<(Bdf, u8, u64, u64)>,
}

/// The size a resizable BAR will have once rebar::shrink was there; None if the capability does not list the BAR
fn size_later(c: &mut dyn Config, bar: u8) -> Option<u64> {
    let e = rebar::entries(c)?.into_iter().find(|e| e.bar == bar)?;
    let now = 1u64 << (20 + (c.read32(e.ctl_at) >> 8 & 0x3f)).min(63);
    let sizes = c.read32(e.ctl_at - 4);
    let small = rebar::TARGET_CODES.into_iter().find(|n| sizes >> (n + 4) & 1 != 0).map(|n| 1u64 << (20 + n));
    Some(small.map_or(now, |s| s.min(now)))
}

pub fn survey(pci: &mut dyn Pci, first: u8, last: u8) -> Survey {
    let mut out = Survey::default();
    let mut found: Vec<(Bdf, bool)> = Vec::new();
    for b in first..=last {
        for d in 0..32 {
            for f in 0..8 {
                if pci.read32((b, d, f), 0) & 0xffff == 0xffff {
                    if f == 0 {
                        break;
                    }
                    continue;
                }
                let header = pci.read32((b, d, f), 0x0c) >> 16;
                found.push(((b, d, f), header & 0x7f == 1));
                if f == 0 && header & 0x80 == 0 {
                    break;
                }
            }
        }
    }
    // buses behind each bridge, nothing if the firmware left it without
    let behind = |pci: &mut dyn Pci, at: Bdf| {
        let r = pci.read32(at, 0x18);
        let (sec, sub) = ((r >> 8) as u8, (r >> 16) as u8);
        (sec > at.0 && sub >= sec).then_some((sec, sub))
    };
    let bridges: Vec<(u8, u8)> = found.iter().filter(|f| f.1).filter_map(|f| behind(pci, f.0)).collect();
    for &(at, bridge) in found.iter().filter(|f| !bridges.iter().any(|b| (b.0..=b.1).contains(&f.0 .0))) {
        let below = if bridge {
            for (reg, upper) in [(0x20, None), (0x24, Some((0x28, 0x2c)))] {
                let r = pci.read32(at, reg);
                let (mut from, mut to) = ((r as u64 & 0xfff0) << 16, r as u64 & 0xfff0_0000 | 0xf_ffff);
                if let (Some((base, limit)), 1) = (upper, r & 0xf) {
                    from |= (pci.read32(at, base) as u64) << 32;
                    to |= (pci.read32(at, limit) as u64) << 32;
                }
                if from != 0 && from < to && from < GIB4 {
                    out.taken.push((from, to));
                }
            }
            behind(pci, at)
        } else {
            for n in 0..6 {
                let v = pci.read32(at, 0x10 + 4 * n);
                // its size is not asked for: it cannot reach over the next multiple of it, so its start is enough
                if v & 1 == 0 && v & !0xf != 0 && (v & 6 == 0 || n < 5 && v & 6 == 4 && pci.read32(at, 0x14 + 4 * n) == 0) {
                    out.taken.push((v as u64 & !0xf, v as u64 | 0xfff));
                }
            }
            Some((at.0, at.0))
        };
        let Some((sec, sub)) = below else { continue };
        let family: Vec<(Bdf, bool)> =
            found.iter().copied().filter(|f| if bridge { (sec..=sub).contains(&f.0 .0) } else { f.0 == at }).collect();
        let Some(card) = family.iter().map(|f| f.0).find(|&f| rebar::is_display(&mut Function(pci, f))) else { continue };
        let mut sizes: Vec<u64> = Vec::new();
        for &(f, bridge) in &family {
            let mut n = 0u8;
            while n < if bridge { 1 } else { 5 } {
                let reg = 0x10 + 4 * n as u16;
                let v = pci.read32(f, reg);
                let is64 = v & 7 == 4;
                let base = (v & !0xf) as u64 | (pci.read32(f, reg + 4) as u64) << 32;
                if is64 && base >= GIB4 {
                    let size = size_later(&mut Function(pci, f), n).unwrap_or_else(|| pci.size(f, reg));
                    // a BAR that takes no writes says nothing
                    if size.is_power_of_two() && size < 1 << 47 {
                        if size > rebar::MACOS_MAX {
                            out.too_large.push((f, n, base, size));
                        }
                        sizes.push(size);
                    }
                }
                n += if is64 { 2 } else { 1 };
            }
        }
        if !bridge {
            // no window around them: every BAR has a place of its own
            out.needs.extend(sizes.iter().map(|&s| Need { card, size: s, align: s }));
        } else if let Some(&align) = sizes.iter().max() {
            // largest first they lie without gaps; a bridge's window ends at a full MiB
            let size = sizes.iter().sum::<u64>().next_multiple_of(1 << 20);
            out.needs.push(Need { card, size, align });
        }
    }
    // a device without memory decode whose BAR lies in no window of a bridge on the root bus
    for &(at, _) in found.iter().filter(|f| !f.1 && bridges.iter().any(|b| (b.0..=b.1).contains(&f.0 .0))) {
        if pci.read32(at, 4) & 2 != 0 {
            continue;
        }
        let mut n = 0;
        while n < 6 {
            let v = pci.read32(at, 0x10 + 4 * n);
            let is64 = v & 7 == 4;
            let high = is64 && pci.read32(at, 0x14 + 4 * n) != 0;
            let base = v as u64 & !0xf;
            if v & 1 == 0 && v != 0 && !high && !out.taken.iter().any(|t| t.0 <= base && base <= t.1) {
                let size = pci.size(at, 0x10 + 4 * n);
                if size.is_power_of_two() && size <= rebar::MACOS_MAX {
                    out.homeless.push(size);
                }
            }
            n += if is64 { 2 } else { 1 };
        }
    }
    out
}

/// The free pieces between the end of the RAM below 4 GiB and the chipset's registers
pub fn holes(ram_end: u64, taken: &[Range]) -> Vec<Range> {
    let mut taken: Vec<Range> = taken.iter().copied().filter(|t| t.1 >= ram_end && t.0 < CHIPSET && t.0 <= t.1).collect();
    taken.push((CHIPSET, GIB4 - 1));
    taken.sort();
    let (mut at, mut out) = (ram_end, Vec::new());
    for (from, to) in taken {
        if from > at {
            out.push((at, from - 1));
        }
        at = at.max(to.saturating_add(1));
    }
    out
}

/// Gives each of them a place in this order, in the first piece that will do or in the smallest one, and adds it to
/// `taken`. False if one finds none.
fn place(needs: &mut [Need], ram_end: u64, taken: &mut Vec<Range>, smallest: bool) -> bool {
    needs.sort_by_key(|n| core::cmp::Reverse((n.align, n.size)));
    needs.iter().all(|n| {
        let start = |h: &Range| {
            let start = h.0.next_multiple_of(n.align.max(1));
            (start.checked_add(n.size)? <= h.1 + 1).then_some(start)
        };
        let mut good: Vec<Range> = holes(ram_end, taken).into_iter().filter(|h| start(h).is_some()).collect();
        if smallest {
            good.sort_by_key(|h| h.1 - h.0);
        }
        good.first().and_then(start).map(|p| taken.push((p, p + n.size - 1))).is_some()
    })
}

/// Whether the cards fit into what is free now
pub fn fits(cards: &[Need], ram_end: u64, taken: &[Range]) -> bool {
    place(&mut cards.to_vec(), ram_end, &mut taken.to_vec(), false)
}

/// Whether the cards fit if macOS gives all the others new places. It does that if a card has no room, and it places the
/// others first (seen in its log), so one small device in the last large piece is enough to spoil it. Which piece it
/// takes for a small one is not simply the smallest, so the cards have to fit either way.
pub fn fits_anew(cards: &[Need], others: &[Need], ram_end: u64, fixed: &[Range]) -> bool {
    [false, true].into_iter().all(|smallest| {
        let mut taken = fixed.to_vec();
        place(&mut others.to_vec(), ram_end, &mut taken, smallest) && place(&mut cards.to_vec(), ram_end, &mut taken, smallest)
    })
}

/// What a range takes when macOS places all anew: its size, at a multiple of the largest power of two it can hold and
/// starts at (a bridge's window is as aligned as the largest BAR in it)
fn movable(r: &Range) -> Need {
    let size = r.1 - r.0 + 1;
    Need { card: (0, 0, 0), size, align: (r.0 & r.0.wrapping_neg()).min(1 << size.ilog2()) }
}

/// The boot line to use, and what to say about it. `ram_end`: end of the RAM below 4 GiB, `reserved`: what the memory
/// map has besides RAM (memory the chipset keeps for itself lies above the RAM), `ecam`: the configuration space.
pub fn with_places_above_4g(args: &str, s: &Survey, ram_end: u64, reserved: &[Range], ecam: Range) -> (String, String) {
    let choice = args.split_whitespace().find_map(|a| a.strip_prefix("anxpci64="));
    if choice == Some("0") {
        return (args.into(), String::from("pci64: off (anxpci64=0), boot line left alone"));
    }
    // some firmware lists the whole PCI window as reserved: an entry with a PCI device in it is no memory
    let memory = reserved.iter().filter(|r| !s.taken.iter().any(|t| t.0 <= r.1 && r.0 <= t.1));
    let fixed: Vec<Range> = memory.chain([&ecam]).copied().collect();
    let all: Vec<Range> = fixed.iter().chain(&s.taken).copied().collect();
    // IOPCIFamily first leaves everything where it is; if a device has no room then, it places all of them anew
    let homeless = s.homeless.iter().map(|&size| Need { card: (0, 0, 0), size, align: size });
    let others: Vec<Need> = s.taken.iter().map(movable).chain(homeless).collect();
    let why = match s.needs.iter().max_by_key(|n| n.size) {
        _ if choice == Some("1") => String::from("anxpci64=1"),
        // places above 4 GiB do not help there: IOPCIFamily refuses the size itself
        _ if !s.too_large.is_empty() => {
            return (args.into(), String::from("pci64: a graphics card's BAR stays over 1 GiB, boot line left alone"));
        }
        None => return (args.into(), String::from("pci64: no graphics card above 4 GiB, boot line left alone")),
        Some(n) => {
            let hole = holes(ram_end, &all).into_iter().max_by_key(|h| h.1 - h.0).unwrap_or((0, 0));
            let (b, d, f) = n.card;
            let text = format!(
                "graphics card {:02x}:{:02x}.{} is above 4 GiB and needs {} MiB in one piece, largest free piece below {:#x}-{:#x}",
                b, d, f, n.size >> 20, hole.0, hole.1
            );
            if s.homeless.is_empty() && fits(&s.needs, ram_end, &all) || fits_anew(&s.needs, &others, ram_end, &fixed) {
                return (args.into(), format!("pci64: {}: fits, boot line left alone", text));
            }
            text
        }
    };
    // a boot line that somebody changed is theirs
    if !args.split_whitespace().any(|a| a == NPCI) {
        return (args.into(), format!("pci64: {}: no {} in the boot line, left alone", why, NPCI));
    }
    let line = args.split_whitespace().map(|a| if a == NPCI { NPCI_64 } else { a }).collect::<Vec<_>>().join(" ");
    (line, format!("pci64: {}: does not fit, {} -> {}, macOS leaves it where the firmware put it", why, NPCI, NPCI_64))
}
