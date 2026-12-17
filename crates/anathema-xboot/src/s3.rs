//! Firmware memory under the kernel's load area, kept for S3 (suspend to RAM).
//!
//! The kernel loads at fixed physical addresses from 1 MiB up, whatever the firmware keeps there. It boots fine over
//! firmware-owned pages, but an S3 resume starts in the firmware, which needs them: OVMF has its resume code, page
//! tables and scratch memory in ACPI NVS at 8 MiB, in the middle of the kernel. So the loader saves what those pages
//! held when boot services ended, in memory no one else uses, and tells AnathemaACPIPlatform in `/anathema-s3`. The
//! driver puts the firmware's bytes back as the last thing before S3 and the kernel's as the first after it.

use crate::dt::node;
use alloc::vec::Vec;

/// UEFI memory types the firmware still owns after ExitBootServices: reserved, runtime code and data, ACPI NVS.
const FIRMWARE_TYPES: [u32; 4] = [0, 5, 6, 10];
/// Entries the `regions` property has room for.
pub const MAX_REGIONS: usize = 16;
/// The most firmware memory that is kept. OVMF has 1 MiB there; a board with far more has something else in it.
pub const MAX_BYTES: u64 = 16 << 20;
/// Pages in front of the copies: identity page tables and GDT (7, `write_identity_tables_and_gdt`), the driver's code.
pub const HEAD_PAGES: u64 = 8;
const REGION_LEN: usize = 32;

/// One region: where it is, its length, where the firmware's bytes are, where the kernel's go during sleep.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Region {
    pub pa: u64,
    pub len: u64,
    pub firmware: u64,
    pub kernel: u64,
}

/// The firmware-owned ranges (start, length) inside `lo..hi`, sorted, neighbours joined. `map` is (type, start, pages).
pub fn firmware_ranges(map: impl Iterator<Item = (u32, u64, u64)>, lo: u64, hi: u64) -> Vec<(u64, u64)> {
    let mut v: Vec<(u64, u64)> = map
        .filter(|(t, _, _)| FIRMWARE_TYPES.contains(t))
        .filter_map(|(_, start, pages)| {
            let (a, b) = (start.max(lo), start.saturating_add(pages.saturating_mul(4096)).min(hi));
            (a < b).then_some((a, b))
        })
        .collect();
    v.sort_unstable();
    let mut out: Vec<(u64, u64)> = Vec::new();
    for (a, b) in v {
        match out.last_mut() {
            Some(l) if a <= l.1 => l.1 = l.1.max(b),
            _ => out.push((a, b)),
        }
    }
    out.into_iter().map(|(a, b)| (a, b - a)).collect()
}

/// The ranges if they can be kept, else why not. `mapped` says if the firmware's page tables have a page: one that they
/// leave out cannot be read, and trying to would end the boot.
pub fn usable(ranges: Option<Vec<(u64, u64)>>, mapped: impl Fn(u64) -> bool) -> Result<Vec<(u64, u64)>, &'static str> {
    let ranges = ranges.ok_or("no memory map")?;
    if ranges.len() > MAX_REGIONS {
        return Err("the firmware's memory under the kernel is in too many pieces");
    }
    if ranges.iter().map(|r| r.1).sum::<u64>() > MAX_BYTES {
        return Err("too much firmware memory under the kernel");
    }
    if !ranges.iter().all(|&(pa, len)| (pa..pa + len).step_by(4096).all(&mapped)) {
        return Err("firmware memory under the kernel is not mapped");
    }
    Ok(ranges)
}

/// Pages to allocate for `ranges`: the head, then two copies of every range.
pub fn block_pages(ranges: &[(u64, u64)]) -> u64 {
    HEAD_PAGES + ranges.iter().map(|r| r.1.div_ceil(4096) * 2).sum::<u64>()
}

/// Lays the copies of `ranges` out in the block at `block`.
pub fn layout(block: u64, ranges: &[(u64, u64)]) -> Vec<Region> {
    let mut at = block + HEAD_PAGES * 4096;
    ranges
        .iter()
        .map(|&(pa, len)| {
            let step = len.div_ceil(4096) * 4096;
            let r = Region { pa, len, firmware: at, kernel: at + step };
            at += 2 * step;
            r
        })
        .collect()
}

/// The `anathema-s3` node. Its size does not depend on the regions, since they follow from where the tree ends.
pub fn s3_node(block: u64, regions: &[Region]) -> Vec<u8> {
    let mut raw = [0u8; MAX_REGIONS * REGION_LEN];
    for (r, b) in regions.iter().zip(raw.chunks_exact_mut(REGION_LEN)) {
        for (v, w) in [r.pa, r.len, r.firmware, r.kernel].iter().zip(b.chunks_exact_mut(8)) {
            w.copy_from_slice(&v.to_le_bytes());
        }
    }
    node(&[("name", b"anathema-s3\0"), ("block", &block.to_le_bytes()), ("regions", &raw)], &[])
}
