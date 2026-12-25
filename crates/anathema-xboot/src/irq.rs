//! The interrupt sources a firmware leaves open. An interrupt with a vector below 16 is a local APIC error
//! ("received illegal vector"), and xnu panics on the first one while it boots with `debug=` set. The loader logs
//! what it finds and masks it all right before the kernel starts; this is the part that needs no hardware.

use alloc::string::String;
use alloc::vec::Vec;

/// Mask bit of a local vector table entry and of the low half of an I/O APIC redirection entry.
pub const MASKED: u32 = 1 << 16;

/// An I/O APIC named by the MADT.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct IoApic {
    pub id: u8,
    pub address: u32,
    pub gsi_base: u32,
}

/// Every I/O APIC (entry type 1) of a MADT, the whole table with its header. A broken entry ends the walk.
pub fn madt_ioapics(madt: &[u8]) -> Vec<IoApic> {
    let mut out = Vec::new();
    // 36 bytes of header, the local apic address and the flags come before the entries
    let mut at = 44;
    while let Some(&[kind, len]) = madt.get(at..at + 2) {
        let len = len as usize;
        let Some(e) = (len >= 2).then(|| madt.get(at..at + len)).flatten() else { break };
        if kind == 1 && len >= 12 {
            let word = |o: usize| u32::from_le_bytes(e[o..o + 4].try_into().unwrap());
            out.push(IoApic { id: e[2], address: word(4), gsi_base: word(8) });
        }
        at += len;
    }
    out
}

/// The registers of one I/O APIC, behind its index and data window.
pub trait IoApicRegs {
    fn read(&mut self, register: u8) -> u32;
    fn write(&mut self, register: u8, value: u32);
}

/// Redirection entries, from the version register. 0 when nothing answers there.
pub fn entries(regs: &mut impl IoApicRegs) -> u8 {
    let version = regs.read(1);
    if version == u32::MAX {
        return 0;
    }
    // the last register of entry n is 0x11 + 2n, and register numbers are one byte
    ((version >> 16) & 0xff).min(119) as u8 + 1
}

/// The low and high half of redirection entry `n`.
pub fn entry(regs: &mut impl IoApicRegs, n: u8) -> (u32, u32) {
    (regs.read(0x10 + 2 * n), regs.read(0x11 + 2 * n))
}

/// Masks every redirection entry and leaves the rest of each as it was.
pub fn mask_all(regs: &mut impl IoApicRegs) {
    for n in 0..entries(regs) {
        let low = regs.read(0x10 + 2 * n);
        regs.write(0x10 + 2 * n, low | MASKED);
    }
}

/// A local vector table entry that delivers a fixed interrupt with a vector the local APIC refuses.
pub fn fixed_below_16(lvt: u32) -> bool {
    (lvt >> 8) & 7 == 0 && lvt & 0xff < 16
}

/// What the FADT says about handing ACPI from the firmware to the system.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AcpiMode {
    pub sci_int: u16,
    pub smi_cmd: u32,
    pub acpi_enable: u8,
    /// I/O port of the PM1a control register, whose bit 0 is SCI_EN. 0: none
    pub pm1a_cnt: u16,
}

pub fn fadt_acpi_mode(fadt: &[u8]) -> Option<AcpiMode> {
    let word = |o: usize| fadt.get(o..o + 4).map(|b| u32::from_le_bytes(b.try_into().unwrap()));
    Some(AcpiMode {
        sci_int: u16::from_le_bytes(fadt.get(46..48)?.try_into().unwrap()),
        smi_cmd: word(48)?,
        acpi_enable: *fadt.get(52)?,
        pm1a_cnt: u16::try_from(word(64)?).unwrap_or(0),
    })
}

/// The command line with `lapic_dont_panic=1`, unless it already says something about it: a second line behind the
/// masking, for an interrupt the firmware's SMI handler unmasks again later.
pub fn with_lapic_dont_panic(args: &str) -> String {
    if args.split_whitespace().any(|a| a == "lapic_dont_panic" || a.starts_with("lapic_dont_panic=")) {
        return args.into();
    }
    let mut out = String::from(args);
    if !out.is_empty() {
        out.push(' ');
    }
    out.push_str("lapic_dont_panic=1");
    out
}
