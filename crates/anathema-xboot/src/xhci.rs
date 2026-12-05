//! xHCI controllers with a single interrupt vector. Apple's AppleUSBXHCI sets up eight interrupters and puts transfer
//! events on interrupters 1 to 7. With one MSI vector and at most one MSI-X entry (AMD Krackan, Ryzen AI 300), only
//! interrupter 0 signals, so every transfer completion waits for the next MFINDEX wrap event on interrupter 0, every
//! 2.048 s. The INTx pin ORs all interrupters, so on such controllers the loader makes the driver take INTx.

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
