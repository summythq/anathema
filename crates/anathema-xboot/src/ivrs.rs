//! AMD IOMMU (AMD-Vi): where the IVRS says the units are, what their registers say, and how to turn one off.
//! macOS has no AMD-Vi driver, so an IOMMU the firmware leaves on stays on for the whole boot.

use alloc::string::String;
use alloc::vec::Vec;

/// MMIO register offsets (AMD IOMMU specification, 48882)
pub const REG_DEVTAB: u64 = 0x00;
pub const REG_CONTROL: u64 = 0x18;
pub const REG_EXT_FEATURE: u64 = 0x30;
pub const REG_STATUS: u64 = 0x2020;

pub const CTRL_IOMMU_EN: u64 = 1 << 0;
const CTRL_EVT_LOG_EN: u64 = 1 << 2;
const CTRL_EVT_INT_EN: u64 = 1 << 3;
const CTRL_COM_WAIT_INT_EN: u64 = 1 << 4;
const CTRL_CMD_BUF_EN: u64 = 1 << 12;
const CTRL_PPR_LOG_EN: u64 = 1 << 13;
const CTRL_PPR_INT_EN: u64 = 1 << 14;
const CTRL_PPR_EN: u64 = 1 << 15;
const CTRL_GA_EN: u64 = 1 << 17;
const CTRL_GA_LOG_EN: u64 = 1 << 28;
const CTRL_GA_INT_EN: u64 = 1 << 29;
const CTRL_XT_EN: u64 = 1 << 50;
const CTRL_INT_CAP_XT_EN: u64 = 1 << 51;

const STATUS_EVT_RUN: u64 = 1 << 3;
const STATUS_CMD_RUN: u64 = 1 << 4;
const STATUS_PPR_RUN: u64 = 1 << 7;
const STATUS_GA_RUN: u64 = 1 << 8;
/// the "still running" status bits that have to drop before the unit counts as quiet
pub const STATUS_RUNNING: u64 = STATUS_EVT_RUN | STATUS_CMD_RUN | STATUS_PPR_RUN | STATUS_GA_RUN;

const CONTROL_BITS: [(u64, &str); 13] = [
    (CTRL_IOMMU_EN, "IommuEn"),
    (CTRL_EVT_LOG_EN, "EventLogEn"),
    (CTRL_EVT_INT_EN, "EventIntEn"),
    (CTRL_COM_WAIT_INT_EN, "ComWaitIntEn"),
    (CTRL_CMD_BUF_EN, "CmdBufEn"),
    (CTRL_PPR_LOG_EN, "PPRLogEn"),
    (CTRL_PPR_INT_EN, "PPRIntEn"),
    (CTRL_PPR_EN, "PPREn"),
    (CTRL_GA_EN, "GAEn"),
    (CTRL_GA_LOG_EN, "GALogEn"),
    (CTRL_GA_INT_EN, "GAIntEn"),
    (CTRL_XT_EN, "XTEn"),
    (CTRL_INT_CAP_XT_EN, "IntCapXTEn"),
];

const STATUS_BITS: [(u64, &str); 7] = [
    (1 << 0, "EventOverflow"),
    (1 << 1, "EventLogInt"),
    (STATUS_EVT_RUN, "EventLogRun"),
    (STATUS_CMD_RUN, "CmdBufRun"),
    (1 << 5, "PPROverflow"),
    (STATUS_PPR_RUN, "PPRLogRun"),
    (STATUS_GA_RUN, "GALogRun"),
];

fn names(v: u64, table: &[(u64, &str)]) -> String {
    let on: Vec<&str> = table.iter().filter(|(bit, _)| v & bit != 0).map(|&(_, n)| n).collect();
    if on.is_empty() {
        String::from("none")
    } else {
        on.join(" ")
    }
}

pub fn control_names(v: u64) -> String {
    names(v, &CONTROL_BITS)
}

pub fn status_names(v: u64) -> String {
    names(v, &STATUS_BITS)
}

/// The control register values to write, in order, to turn a unit off: command processing first, then the logs and
/// their interrupts, then translation itself (the order Linux's iommu_disable uses).
pub fn disable_steps(control: u64) -> [u64; 3] {
    let a = control & !CTRL_CMD_BUF_EN;
    let b = a
        & !(CTRL_EVT_LOG_EN
            | CTRL_EVT_INT_EN
            | CTRL_COM_WAIT_INT_EN
            | CTRL_PPR_LOG_EN
            | CTRL_PPR_INT_EN
            | CTRL_GA_LOG_EN
            | CTRL_GA_INT_EN);
    let c = b & !(CTRL_IOMMU_EN | CTRL_PPR_EN | CTRL_GA_EN | CTRL_XT_EN | CTRL_INT_CAP_XT_EN);
    [a, b, c]
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Iommu {
    /// type of the first IVHD that named this unit (10h, 11h or 40h)
    pub kind: u8,
    pub flags: u8,
    pub device_id: u16,
    pub segment: u16,
    pub mmio_base: u64,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Ivrs {
    pub ivinfo: u32,
    /// one per register block: firmware describes the same unit in several IVHD types
    pub iommus: Vec<Iommu>,
}

impl Ivrs {
    /// IVinfo bit 1: the firmware had DMA remapping on before the OS (pre-boot DMA protection)
    pub fn preboot_dma_remap(&self) -> bool {
        self.ivinfo & 2 != 0
    }
}

/// `t` is the whole table with its ACPI header. A block with a bad length ends the walk.
pub fn parse(t: &[u8]) -> Option<Ivrs> {
    if t.len() < 48 || &t[..4] != b"IVRS" {
        return None;
    }
    let len = (u32::from_le_bytes(t[4..8].try_into().ok()?) as usize).min(t.len());
    let ivinfo = u32::from_le_bytes(t[36..40].try_into().ok()?);
    let mut iommus: Vec<Iommu> = Vec::new();
    let mut off = 48;
    while off + 4 <= len {
        let n = u16::from_le_bytes([t[off + 2], t[off + 3]]) as usize;
        if n < 4 || off + n > len {
            break;
        }
        let b = &t[off..off + n];
        if matches!(b[0], 0x10 | 0x11 | 0x40) && n >= 24 {
            let mmio_base = u64::from_le_bytes(b[8..16].try_into().ok()?);
            if mmio_base != 0 && !iommus.iter().any(|i| i.mmio_base == mmio_base) {
                iommus.push(Iommu {
                    kind: b[0],
                    flags: b[1],
                    device_id: u16::from_le_bytes([b[4], b[5]]),
                    segment: u16::from_le_bytes([b[16], b[17]]),
                    mmio_base,
                });
            }
        }
        off += n;
    }
    Some(Ivrs { ivinfo, iommus })
}
