//! xHCI controllers with a single interrupt vector. Apple's AppleUSBXHCI sets up eight interrupters and puts transfer
//! events on interrupters 1 to 7. With one MSI vector and at most one MSI-X entry (AMD Krackan, Ryzen AI 300), only
//! interrupter 0 signals, so every transfer completion waits for the next MFINDEX wrap event on interrupter 0, every
//! 2.048 s. The INTx pin ORs all interrupters, so on such controllers the loader makes the driver take INTx.

/// Whether to patch: some xHCI has a single vector and none has more. The patch changes the shared driver code, so
/// every controller takes INTx, which can be far slower on ones with more vectors (an A520 board with a GTX 1650:
/// one-vector USB-C xHCI on the GPU, 8-vector chipset and CPU ones).
pub fn intx_wanted(vectors: &[u32]) -> bool {
    vectors.contains(&1) && vectors.iter().all(|&n| n <= 1)
}

/// ECAM base, first and last bus of PCI segment 0 from an MCFG table
pub fn mcfg_segment0(mcfg: &[u8]) -> Option<(u64, u8, u8)> {
    mcfg.get(44..)?.chunks_exact(16).find_map(|e| {
        let segment = u16::from_le_bytes([e[8], e[9]]);
        (segment == 0).then(|| (u64::from_le_bytes(e[..8].try_into().unwrap()), e[10], e[11]))
    })
}

pub const fn cfg_addr(ecam: u64, first_bus: u8, bus: u8, dev: u8, func: u8) -> u64 {
    ecam + (((bus - first_bus) as u64) << 20) + ((dev as u64) << 15) + ((func as u64) << 12)
}

/// Interrupt vectors a function can get through MSI or MSI-X, from its config space (at least 256 bytes)
pub fn msi_vectors(cfg: &[u8]) -> u32 {
    let r16 = |o: usize| u16::from_le_bytes([cfg[o], cfg[o + 1]]);
    if cfg.len() < 0x100 || r16(6) & 0x10 == 0 {
        return 0;
    }
    let mut best = 0;
    let mut p = cfg[0x34] as usize & 0xfc;
    for _ in 0..48 {
        if p < 0x40 || p > 0xfc {
            break;
        }
        match cfg[p] {
            0x05 => best = best.max(1 << (r16(p + 2) >> 1 & 7).min(5)),
            0x11 => best = best.max((r16(p + 2) & 0x7ff) as u32 + 1),
            _ => {}
        }
        p = cfg[p + 1] as usize & 0xfc;
    }
    best
}

/// Bus, device, function and config space of every xHCI (class 0c0330) in the ECAM window
///
/// # Safety
/// The window must be mapped, as it is while boot services run.
pub unsafe fn functions(ecam: u64, first: u8, last: u8) -> impl Iterator<Item = (u8, u8, u8, &'static [u8])> {
    (first..=last)
        .flat_map(move |b| (0..32u8).flat_map(move |d| (0..8u8).map(move |f| (b, d, f))))
        .map(move |(b, d, f)| (b, d, f, core::slice::from_raw_parts(cfg_addr(ecam, first, b, d, f) as *const u8, 0x100)))
        .filter(|(.., c)| c[..4] != [0xff; 4] && c[9..12] == [0x30, 0x03, 0x0c])
}

/// The whole config space of every network card (class 02) in the ECAM window
///
/// # Safety
/// The window must be mapped, as it is while boot services run.
pub unsafe fn network_cards(ecam: u64, first: u8, last: u8) -> impl Iterator<Item = &'static [u8]> {
    (first..=last)
        .flat_map(move |b| (0..32u8).flat_map(move |d| (0..8u8).map(move |f| cfg_addr(ecam, first, b, d, f))))
        .filter(|&at| core::ptr::read_volatile(at as *const u32) != u32::MAX && core::ptr::read_volatile((at + 11) as *const u8) == 2)
        .map(|at| core::slice::from_raw_parts(at as *const u8, 0x1000))
}

// ---- usb ownership handoff: take the controllers from the firmware's smm legacy support before the kernel starts ----

const BIOS_OWNED: u32 = 1 << 16;
const OS_OWNED: u32 = 1 << 24;
/// RW1C status bits 29-31 of USBLEGCTLSTS
const LEGCTL_STATUS: u32 = 7 << 29;
/// USBLEGCTLSTS enables of an xHCI: USB SMI (0), host system error (4), OS ownership change (13), pci command (14), bar (15)
const XHCI_SMI_ENABLES: u32 = 1 | 1 << 4 | 7 << 13;
/// USBLEGCTLSTS enables of an EHCI: bits 0-5 and 13-15
const EHCI_SMI_ENABLES: u32 = 0x3f | 7 << 13;

/// Intel PCH xHCIs that start with their ports routed to EHCI: Panther Point, Lynx Point (H, LP), Wildcat Point (H, LP)
pub fn is_intel_pch_xhci(vendor: u16, device: u16) -> bool {
    vendor == 0x8086 && matches!(device, 0x1e31 | 0x8c31 | 0x9c31 | 0x8cb1 | 0x9cb1)
}

/// USBLEGCTLSTS with the SMI enables cleared and the status bits set so that writing it clears them
pub fn legctl_cleared(v: u32, enables: u32) -> u32 {
    (v & !enables) | LEGCTL_STATUS
}

/// Offset of USB Legacy Support (ext cap id 1) in the xHCI extended capabilities, `read` fetching the dword at an
/// offset from BAR0. `xecp` is HCCPARAMS1 bits 31:16 (in dwords).
pub fn xhci_legacy_cap(xecp: u32, read: &mut dyn FnMut(u32) -> u32) -> Option<u32> {
    let mut off = xecp << 2;
    if off == 0 {
        return None;
    }
    for _ in 0..64 {
        let h = read(off);
        if h & 0xff == 1 {
            return Some(off);
        }
        let next = (h >> 8 & 0xff) << 2;
        if next == 0 {
            return None;
        }
        off += next;
    }
    None
}

/// Offset of USB Legacy Support (cap id 1) in the EHCI capability list in pci config space, from `eecp` (HCCPARAMS 15:8)
pub fn ehci_legacy_cap(eecp: u32, read: &mut dyn FnMut(u32) -> u32) -> Option<u32> {
    let mut off = eecp;
    for _ in 0..48 {
        if off < 0x40 || off > 0xfc {
            return None;
        }
        let h = read(off & !3);
        if h & 0xff == 1 {
            return Some(off & !3);
        }
        off = h >> 8 & 0xff;
    }
    None
}

unsafe fn rd32(a: u64) -> u32 {
    core::ptr::read_volatile(a as *const u32)
}
unsafe fn wr32(a: u64, v: u32) {
    core::ptr::write_volatile(a as *mut u32, v)
}

/// Ask the firmware for ownership at the legacy support dword at `cap` (mmio for xHCI, config space for EHCI), wait up
/// to 1 s for it to let go, force it if not, then silence the SMI enables.
unsafe fn take_ownership(
    cap: u64,
    enables: u32,
    stall_us: &dyn Fn(usize),
    log: &mut dyn FnMut(&str),
    name: &str,
) {
    use alloc::format;
    let sup = rd32(cap);
    let ctl = rd32(cap + 4);
    log(&format!("{}: legacy support {:#010x} control {:#010x}", name, sup, ctl));
    wr32(cap, sup | OS_OWNED);
    let mut waited_ms = 0u32;
    while rd32(cap) & BIOS_OWNED != 0 && waited_ms < 1000 {
        stall_us(1000);
        waited_ms += 1;
    }
    if rd32(cap) & BIOS_OWNED != 0 {
        wr32(cap, rd32(cap) & !BIOS_OWNED | OS_OWNED);
        log(&format!("{}: firmware kept ownership for {} ms, forced bios-owned clear", name, waited_ms));
    } else {
        log(&format!("{}: firmware released ownership after {} ms", name, waited_ms));
    }
    wr32(cap + 4, legctl_cleared(rd32(cap + 4), enables));
    log(&format!("{}: after: legacy support {:#010x} control {:#010x}", name, rd32(cap), rd32(cap + 4)));
}

/// Captured before ExitBootServices. No allocation, firmware calls or device
/// discovery are safe during the optional reset after it.
#[derive(Default)]
pub struct ResetTargets {
    controllers: [(u64, u64); 8], // PCI config address and BAR0
    count: usize,
}

impl ResetTargets {
    /// # Safety
    /// Boot services have ended, ECAM and BARs remain mapped, no other driver
    /// is using the controllers and spin_us waits at least the supplied time.
    pub unsafe fn reset(&self, spin_us: &dyn Fn(u64)) -> usize {
        let mut ok = 0;
        for &(cfg, base) in &self.controllers[..self.count] {
            let command = rd32(cfg + 4) as u16;
            let bar = rd32(cfg + 0x10);
            let high = if bar & 6 == 4 { rd32(cfg + 0x14) } else { 0 };
            if bar & 1 != 0 || high == u32::MAX || (u64::from(high) << 32 | u64::from(bar & !15)) != base {
                continue;
            }
            let read = |offset| rd32(base + offset);
            let write = |offset, value| wr32(base + offset, value);
            if reset_one(command, read, write, spin_us).is_some() {
                ok += 1;
            }
        }
        ok
    }
}

// Intel 51ed can freeze when the OS programs the event ring of a controller
// left running by firmware. Abort on an inaccessible register at any step.
fn reset_one(command: u16, read: impl Fn(u64) -> u32, write: impl Fn(u64, u32), spin_us: &dyn Fn(u64)) -> Option<()> {
    if command == u16::MAX || command & 2 == 0 {
        return None;
    }
    let reg = |addr| {
        let v = read(addr);
        (v != u32::MAX).then_some(v)
    };
    let op = u64::from(reg(0)? & 0xff);
    if op < 0x20 || op % 4 != 0 {
        return None;
    }
    let cmd = reg(op)?;
    if cmd & 2 != 0 || reg(op + 4)? & (1 << 11) != 0 {
        return None;
    }
    write(op, cmd & !1); // clear Run/Stop
    for _ in 0..200 {
        if reg(op + 4)? & 1 != 0 { // HCHalted
            let halted = reg(op)?;
            if halted & 3 != 0 {
                return None;
            }
            write(op, halted | 2); // HCRST
            // Intel controllers can hang on any MMIO access in the first ms.
            spin_us(1000);
            for _ in 0..1000 {
                if reg(op)? & 2 == 0 && reg(op + 4)? & (1 << 11) == 0 {
                    return Some(());
                }
                spin_us(1000);
            }
            return None;
        }
        spin_us(100);
    }
    None
}

#[cfg(test)]
mod reset_tests {
    use super::reset_one;
    use core::cell::Cell;

    #[test]
    fn memory_decode_is_required_before_mmio() {
        for command in [0, 1, 4, 0xffff] {
            assert_eq!(reset_one(command, |_| panic!(), |_, _| panic!(), &|_| panic!()), None);
        }
    }

    #[test]
    fn halt_timeout_never_starts_reset() {
        let waits = Cell::new(0);
        let writes = Cell::new(0);
        let read = |o| match o { 0 => 0x40, 0x40 => 1, 0x44 => 0, _ => panic!() };
        let write = |o, v| { assert_eq!((o, v), (0x40, 0)); writes.set(writes.get() + 1); };
        let spin = |us| waits.set(waits.get() + us);
        assert_eq!(reset_one(2, read, write, &spin), None);
        assert_eq!((writes.get(), waits.get()), (1, 20_000));
    }

    #[test]
    fn inaccessible_register_aborts_at_each_step_and_reset_waits_one_ms() {
        let reads = [(0, 0x40), (0x40, 5), (0x44, 0), (0x44, 1), (0x40, 4), (0x40, 4), (0x44, 1)];
        for bad in 0..=reads.len() {
            let index = Cell::new(0);
            let delay = Cell::new(0);
            let writes = Cell::new(0);
            let read = |o| {
                let i = index.get();
                assert_eq!(o, reads[i].0);
                if writes.get() == 2 { assert!(delay.get() >= 1000); }
                index.set(i + 1);
                if i == bad { u32::MAX } else { reads[i].1 }
            };
            let write = |o, v| {
                assert_eq!((index.get(), o, v), [(3, 0x40, 4), (5, 0x40, 6)][writes.get()]);
                delay.set(0);
                writes.set(writes.get() + 1);
            };
            let ok = reset_one(2, read, write, &|us| delay.set(delay.get() + us));
            assert_eq!(ok.is_some(), bad == reads.len());
            assert_eq!(index.get(), (bad + 1).min(reads.len()));
            assert_eq!(writes.get(), usize::from(bad >= 3) + usize::from(bad >= 5));
        }
    }
}

/// Hand every usb controller (pci class 0c03) over from the firmware, like OpenCore's ReleaseUsbOwnership, and on Intel
/// PCH xHCIs route the ports to xHCI.
///
/// # Safety
/// The ECAM window and the controllers' BARs must be mapped as they are while boot services run, and nothing else may
/// be using the controllers.
pub unsafe fn usb_handoff(ecam: u64, first: u8, last: u8, stall_us: &dyn Fn(usize), log: &mut dyn FnMut(&str)) -> ResetTargets {
    use alloc::format;
    let mut targets = ResetTargets::default();
    for b in first..=last {
        for d in 0..32u8 {
            for f in 0..8u8 {
                let c = cfg_addr(ecam, first, b, d, f);
                let id = rd32(c);
                if id & 0xffff == 0xffff {
                    if f == 0 {
                        break;
                    }
                    continue;
                }
                let class = rd32(c + 8);
                if class >> 16 != 0x0c03 {
                    continue;
                }
                let progif = (class >> 8 & 0xff) as u8;
                let (vendor, device) = (id as u16, (id >> 16) as u16);
                let name = format!("usb {:02x}:{:02x}.{} {:04x}:{:04x}", b, d, f, vendor, device);
                if progif != 0x30 && progif != 0x20 {
                    log(&format!("{}: prog-if {:#04x}, left alone", name, progif));
                    continue;
                }
                let cmd = rd32(c + 4) as u16;
                let bar0 = rd32(c + 0x10);
                let base = if bar0 & 6 == 4 {
                    (bar0 as u64 & !0xf) | (rd32(c + 0x14) as u64) << 32
                } else {
                    bar0 as u64 & !0xf
                };
                if bar0 & 1 != 0 || base == 0 || cmd == u16::MAX || cmd & 2 == 0 {
                    log(&format!("{}: no usable bar0 (bar {:#x}, command {:#06x}), skipped", name, bar0, cmd));
                    continue;
                }
                if progif == 0x30 {
                    let xecp = rd32(base + 0x10) >> 16;
                    let mut read = |o: u32| rd32(base + o as u64);
                    match xhci_legacy_cap(xecp, &mut read) {
                        Some(off) => take_ownership(base + off as u64, XHCI_SMI_ENABLES, stall_us, log, &name),
                        None => log(&format!("{}: xhci, no legacy cap (xecp {:#x})", name, xecp)),
                    }
                    if vendor == 0x8086 && targets.count < targets.controllers.len() {
                        targets.controllers[targets.count] = (c, base);
                        targets.count += 1;
                    }
                    if is_intel_pch_xhci(vendor, device) {
                        let (pssen, usb3prm, xusb2pr, xusb2prm) = (rd32(c + 0xd8), rd32(c + 0xdc), rd32(c + 0xd0), rd32(c + 0xd4));
                        wr32(c + 0xd8, usb3prm);
                        wr32(c + 0xd0, xusb2prm);
                        log(&format!(
                            "{}: port routing USB3_PSSEN {:#x} -> {:#x} (USB3PRM {:#x}), XUSB2PR {:#x} -> {:#x} (XUSB2PRM {:#x})",
                            name, pssen, rd32(c + 0xd8), usb3prm, xusb2pr, rd32(c + 0xd0), xusb2prm
                        ));
                    }
                } else {
                    let eecp = rd32(base + 8) >> 8 & 0xff;
                    let mut read = |o: u32| rd32(c + o as u64);
                    match ehci_legacy_cap(eecp, &mut read) {
                        Some(off) => take_ownership(c + off as u64, EHCI_SMI_ENABLES, stall_us, log, &name),
                        None => log(&format!("{}: ehci, no legacy cap (eecp {:#x})", name, eecp)),
                    }
                }
            }
        }
    }
    targets
}
