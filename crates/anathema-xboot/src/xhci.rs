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

// The 26C5056a AppleUSBXHCIRequest::prepare path sets target 1 on setup,
// data (including the TD-size calculation), status and event-data TRBs.
// addTD also builds event-data TRBs from a runtime target. Keep length,
// TD size and control intact. Do not change the isochronous request class.
// Offsets are relative to the same text image, never absolute KC addresses.
const PRIMARY_SITES: &[(usize, &[u8], usize)] = &[
    (0x175e, &[0xc7,0x41,8,8,0,0x40,0,0x49,0x8b,7], 5),
    (0x1b5a, &[0xb9,0,0,0x40,0,0x4c,0x89,0xad,0xd0,0xfe,0xff,0xff], 3),
    (0x1b8d, &[0x83,0xc9,0x20,0xc1,0xe1,0x11,0x4c,0x8d,0x2c,0x2b], 2),
    (0x1d67, &[0xc7,0x44,8,8,0,0,0x40,0,0xc7,0x44,8,0x0c,0x21,4,0,0], 6),
    (0x1dfd, &[0xc7,0x44,0x18,8,0,0,0x40,0,0x49,0x8b,7,0x4c,0x89,0xff], 6),
    (0x1e51, &[0xc7,0x44,8,8,0,0,0x40,0,0xc7,0x44,8,0x0c,0,0x18,0,0], 6),
];
const ADD_TD: &[u8] = &[0x41,0xc1,0xe4,0x16,0x44,0x89,0x64,0x32,8,0x41,0x81,0xcf,1,0x18,0,0];
const ADD_TD_OFFSET: usize = 0x3c32;

/// Explicit xusb-primary only. Validate every site before editing the RAM copy.
/// This changes all controllers using the matched driver in this boot.
pub fn route_primary(blob: &mut [u8]) -> bool {
    let Some(h) = crate::macho::parse_xkc_header(blob) else { return false };
    if h.kext_bytes > h.plist_off || h.plist_off > h.blob_len {
        return false;
    }
    let code = &mut blob[64..][..h.kext_bytes as usize];
    let mut hits = code.windows(ADD_TD.len()).enumerate().filter(|(_, w)| *w == ADD_TD);
    let Some((anchor, _)) = hits.next() else { return false };
    if hits.next().is_some() || anchor < ADD_TD_OFFSET {
        return false;
    }
    let text = &mut code[anchor - ADD_TD_OFFSET..];
    for &(offset, expected, _) in PRIMARY_SITES {
        if text.get(offset..offset + expected.len()) != Some(expected) {
            return false;
        }
    }
    for &(offset, _, index) in PRIMARY_SITES {
        text[offset + index] = 0;
    }
    // shl r12d,22 -> xor r12d,r12d; nop. Only the target goes into this word.
    text[ADD_TD_OFFSET..ADD_TD_OFFSET + 4].copy_from_slice(&[0x45,0x31,0xe4,0x90]);
    true
}

#[cfg(test)]
mod primary_tests {
    use super::*;
    use alloc::vec;
    #[test]
    fn primary_changes_only_the_verified_target_fields() {
        let mut blob = vec![0u8; 64 + 0x5000];
        blob[..8].copy_from_slice(&crate::macho::XKC_MAGIC.to_le_bytes());
        blob[8..16].copy_from_slice(&0xffffff8002000000u64.to_le_bytes());
        for i in [16, 24, 56] {
            blob[i..i+8].copy_from_slice(&0x5000u64.to_le_bytes());
        }
        let base = 128;
        for &(off, bytes, _) in PRIMARY_SITES {
            blob[base+off..base+off+bytes.len()].copy_from_slice(bytes);
        }
        let at = base + ADD_TD_OFFSET;
        blob[at..at+ADD_TD.len()].copy_from_slice(ADD_TD);
        let reject = |mut data: alloc::vec::Vec<u8>| {
            let before = data.clone();
            assert!(!route_primary(&mut data));
            assert_eq!(before, data);
        };
        for &(off, _, _) in PRIMARY_SITES {
            let mut partial = blob.clone();
            partial[base+off] ^= 1;
            reject(partial);
        }
        let mut dup = blob.clone();
        dup[100..100+ADD_TD.len()].copy_from_slice(ADD_TD);
        reject(dup);
        let mut plist = blob.clone();
        plist[16..24].copy_from_slice(&0x3000u64.to_le_bytes());
        reject(plist);
        let mut expected = blob.clone();
        for off in [0x1763, 0x1b5d, 0x1b8f, 0x1d6d, 0x1e03, 0x1e57] {
            expected[base + off] = 0;
        }
        expected[at..at+4].copy_from_slice(&[0x45,0x31,0xe4,0x90]);
        assert!(route_primary(&mut blob));
        assert_eq!(expected, blob);
        reject(blob);
    }
}
