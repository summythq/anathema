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

/// Intel xHCI controllers `usb_handoff` found (BAR0 addresses), for `reset_intel_xhcis`.
static mut INTEL_XHCIS: [u64; 8] = [0; 8];
static mut INTEL_XHCI_N: usize = 0;

/// True when `usb_handoff` found at least one Intel xHCI.
pub fn intel_xhci_present() -> bool {
    unsafe { INTEL_XHCI_N != 0 }
}

/// Halts and resets every Intel xHCI controller `usb_handoff` found: USBCMD.RS = 0, wait for USBSTS.HCH, USBCMD.HCRST,
/// wait for it and CNR to clear. Call it only after ExitBootServices, just before the kernel jump: while boot services
/// run the firmware's usb driver may still be using the controller, and resetting it earlier crashes the firmware's own
/// exit handler. macOS's xHCI driver starts by writing the event ring registers of a controller the firmware left
/// running; on the Intel 51ed (Raptor Lake) that froze the whole machine. No allocation, no firmware calls: `spin_us` is
/// a busy wait. Returns how many controllers came back from the reset.
///
/// # Safety
/// Boot services must be gone and nothing may be using the controllers.
pub unsafe fn reset_intel_xhcis(spin_us: &dyn Fn(u64)) -> usize {
    let mut ok = 0;
    for i in 0..INTEL_XHCI_N.min(8) {
        let base = INTEL_XHCIS[i];
        let op = base + (rd32(base) & 0xff) as u64; // CAPLENGTH: where the operational registers start
        wr32(op, rd32(op) & !1);
        for _ in 0..200 {
            if rd32(op + 4) & 1 != 0 {
                break;
            }
            spin_us(100);
        }
        wr32(op, rd32(op) | 2);
        for _ in 0..1000 {
            if rd32(op) & 2 == 0 && rd32(op + 4) & (1 << 11) == 0 {
                ok += 1;
                break;
            }
            spin_us(1000);
        }
    }
    ok
}

/// Hand every usb controller (pci class 0c03) over from the firmware, like OpenCore's ReleaseUsbOwnership, and on Intel
/// PCH xHCIs route the ports to xHCI.
///
/// # Safety
/// The ECAM window and the controllers' BARs must be mapped as they are while boot services run, and nothing else may
/// be using the controllers.
pub unsafe fn usb_handoff(ecam: u64, first: u8, last: u8, stall_us: &dyn Fn(usize), log: &mut dyn FnMut(&str)) {
    use alloc::format;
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
                if bar0 & 1 != 0 || base == 0 || cmd & 2 == 0 {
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
                    if vendor == 0x8086 && INTEL_XHCI_N < 8 {
                        INTEL_XHCIS[INTEL_XHCI_N] = base;
                        INTEL_XHCI_N += 1;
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
}
