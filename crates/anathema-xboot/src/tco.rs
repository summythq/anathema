//! Intel TCO watchdog (ICH9 up to the 8/9-series PCH), armed just before `exit_boot_services` when the ESP file
//! `\anathema\watchdog` exists, so a remote test machine resets itself if the macOS boot hangs, or after a set time
//! if it succeeds. macOS does not drive the iTCO, so nothing pets it. The reset comes on the second timeout, which
//! makes the effective time about twice TCO_TMR.

pub const DEFAULT_SECS: u32 = 600;
pub const MIN_SECS: u32 = 60;
pub const MAX_SECS: u32 = 1200;

const LPC_VENDOR_INTEL: u32 = 0x8086;
const TCO_RLD: u16 = 0x00;
const TCO1_STS: u16 = 0x04;
const TCO2_STS: u16 = 0x06;
const TCO1_CNT: u16 = 0x08;
const TCO_TMR: u16 = 0x12;
const TCO_TMR_HLT: u16 = 1 << 11;
const TCO1_STS_TIMEOUT: u16 = 1 << 3;
const TCO2_STS_SECOND_TO: u16 = 1 << 1;
const GCS_OFF: u64 = 0x3410;
const GCS_NO_REBOOT: u32 = 1 << 5;
const SMI_EN: u16 = 0x30;
const SMI_EN_TCO_EN: u32 = 1 << 13;

/// Seconds from the marker file: a decimal number, 600 if empty or invalid, clamped to 60..=1200
pub fn parse_secs(content: &[u8]) -> u32 {
    let s = core::str::from_utf8(content).unwrap_or("");
    let s = s.trim_matches(|c: char| c.is_ascii_whitespace() || c == '\0');
    s.parse::<u32>().unwrap_or(DEFAULT_SECS).clamp(MIN_SECS, MAX_SECS)
}

/// TCO_TMR for a total time: the reset comes on the second timeout, and a tick is 0.6 s, so secs / 2 / 0.6
pub fn tmr_ticks(secs: u32) -> u16 {
    ((secs as u64 * 5 / 6) as u16).clamp(2, 0x3ff)
}

/// Effective time before the reset in tenths of a second for a TCO_TMR value
pub fn total_deciseconds(ticks: u16) -> u32 {
    ticks as u32 * 6 * 2
}

/// PMBASE from LPC config 0x40
pub fn pmbase(cfg40: u32) -> u16 {
    (cfg40 & 0xff80) as u16
}

/// RCBA from LPC config 0xF0, None if the enable bit is clear
pub fn rcba(cfgf0: u32) -> Option<u64> {
    (cfgf0 & 1 != 0).then(|| (cfgf0 & 0xffff_c000) as u64)
}

/// What the arming code needs from the machine
pub trait Hw {
    /// dword of the LPC bridge (0:31:0) config space
    fn cfg_read32(&mut self, off: u16) -> u32;
    fn io_read16(&mut self, port: u16) -> u16;
    fn io_write16(&mut self, port: u16, v: u16);
    fn io_read32(&mut self, port: u16) -> u32;
    fn mmio_read32(&mut self, addr: u64) -> u32;
    fn mmio_write32(&mut self, addr: u64, v: u32);
}

/// Arm the watchdog for `secs` seconds. Returns false (with a log line) if it could not.
pub fn arm(hw: &mut dyn Hw, secs: u32, log: &mut dyn FnMut(&str)) -> bool {
    use alloc::format;
    let id = hw.cfg_read32(0);
    let class = hw.cfg_read32(8) >> 16;
    if id & 0xffff != LPC_VENDOR_INTEL || class != 0x0601 {
        log(&format!("watchdog: 0:31:0 is {:04x}:{:04x} class {:04x}, not an intel lpc bridge, refused", id & 0xffff, id >> 16, class));
        return false;
    }
    let acpi_cntl = hw.cfg_read32(0x44);
    let pm = pmbase(hw.cfg_read32(0x40));
    let rcba_cfg = hw.cfg_read32(0xf0);
    log(&format!(
        "watchdog: lpc {:04x}:{:04x} pmbase {:#x} acpi_cntl {:#x} rcba reg {:#x}",
        id & 0xffff, id >> 16, pm, acpi_cntl & 0xff, rcba_cfg
    ));
    if pm == 0 || pm == 0xff80 || hw.cfg_read32(0x40) & 1 == 0 {
        log("watchdog: pmbase looks invalid, refused");
        return false;
    }
    if acpi_cntl & 0x80 == 0 {
        log("watchdog: ACPI_EN clear, the pm io range is not decoded, refused");
        return false;
    }
    let Some(rcba) = rcba(rcba_cfg).filter(|&b| b != 0 && b != 0xffff_c000) else {
        log("watchdog: rcba disabled or invalid, refused");
        return false;
    };
    let tco = pm + 0x60;
    let smi_en = hw.io_read32(pm + SMI_EN);
    log(&format!(
        "watchdog: tcobase {:#x} smi_en {:#x} (tco_en {}) tco_tmr {:#x} tco1_cnt {:#x} tco1_sts {:#x} tco2_sts {:#x}",
        tco, smi_en, (smi_en & SMI_EN_TCO_EN != 0) as u8,
        hw.io_read16(tco + TCO_TMR), hw.io_read16(tco + TCO1_CNT), hw.io_read16(tco + TCO1_STS), hw.io_read16(tco + TCO2_STS)
    ));
    let gcs = hw.mmio_read32(rcba + GCS_OFF);
    hw.mmio_write32(rcba + GCS_OFF, gcs & !GCS_NO_REBOOT);
    let gcs_after = hw.mmio_read32(rcba + GCS_OFF);
    log(&format!("watchdog: gcs {:#x} -> {:#x} (no_reboot {})", gcs, gcs_after, (gcs_after & GCS_NO_REBOOT != 0) as u8));
    if gcs_after & GCS_NO_REBOOT != 0 {
        log("watchdog: NO_REBOOT would not clear, refused");
        return false;
    }
    let cnt = hw.io_read16(tco + TCO1_CNT);
    if cnt & (1 << 12) != 0 {
        log("watchdog: TCO_LOCK is set, refused");
        return false;
    }
    let ticks = tmr_ticks(secs);
    let tmr = hw.io_read16(tco + TCO_TMR);
    hw.io_write16(tco + TCO_TMR, tmr & !0x3ff | ticks);
    hw.io_write16(tco + TCO_RLD, 1);
    hw.io_write16(tco + TCO1_STS, TCO1_STS_TIMEOUT);
    hw.io_write16(tco + TCO2_STS, TCO2_STS_SECOND_TO);
    hw.io_write16(tco + TCO1_CNT, cnt & !TCO_TMR_HLT);
    hw.io_write16(tco + TCO_RLD, 1);
    log(&format!(
        "watchdog: armed, tco_tmr {:#x} -> {:#x}, tco1_cnt {:#x} -> {:#x}, tco1_sts {:#x} tco2_sts {:#x}, reset in about {} s",
        tmr, hw.io_read16(tco + TCO_TMR), cnt, hw.io_read16(tco + TCO1_CNT),
        hw.io_read16(tco + TCO1_STS), hw.io_read16(tco + TCO2_STS), total_deciseconds(ticks) / 10
    ));
    hw.io_read16(tco + TCO1_CNT) & TCO_TMR_HLT == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secs_from_marker() {
        assert_eq!(parse_secs(b"120\n"), 120);
        assert_eq!(parse_secs(b""), 600);
        assert_eq!(parse_secs(b"abc"), 600);
        assert_eq!(parse_secs(b"5"), 60);
        assert_eq!(parse_secs(b"99999"), 1200);
        assert_eq!(parse_secs(b" 300\r\n\0"), 300);
    }

    #[test]
    fn timer_math() {
        assert_eq!(tmr_ticks(120), 100);
        assert_eq!(total_deciseconds(100), 1200);
        assert_eq!(tmr_ticks(60), 50);
        assert_eq!(tmr_ticks(1200), 1000);
        assert_eq!(tmr_ticks(600), 500);
        for s in MIN_SECS..=MAX_SECS {
            let t = tmr_ticks(s);
            assert!(t <= 0x3ff);
            let eff = total_deciseconds(t) as i64;
            assert!((eff - s as i64 * 10).abs() <= 12, "{} -> {}", s, eff);
        }
    }

    #[test]
    fn bases() {
        assert_eq!(pmbase(0x0000_1801), 0x1800);
        assert_eq!(rcba(0xfed1_c001), Some(0xfed1_c000));
        assert_eq!(rcba(0xfed1_c000), None);
    }
}
