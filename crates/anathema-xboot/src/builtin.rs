//! The drive macOS starts from, told to it as a built-in one. Apple's NVMe driver calls every drive external
//! ("Physical Interconnect Location") unless its PCI device has the property `built-in`. The loader finds the drive and
//! puts its place into the device tree (dt::start_drive_node), AnathemaACPIPlatform sets the property. For macOS an external drive is
//! one somebody plugged in for a while: orange icon on the desktop, offered for eject, volumes unmounted at logout and
//! mounted without owners.
//!
//! Only the drive the loader was started from is marked, and only when all of this can be told: it is an NVMe drive, an
//! APFS container is on it (the loader can also sit on a Windows drive's boot partition), and no port on the way to it
//! can be plugged while the PC runs. Anything else stays as it was. SATA drives need nothing: Apple's AHCI driver calls
//! them internal by itself (seen in QEMU), and the property would sit on the controller, which they all share.

use alloc::vec::Vec;

/// `anxinternal=0` in the boot arguments leaves every drive as macOS sees it by itself. The last one counts.
pub fn wanted(args: &str) -> bool {
    !matches!(args.split_whitespace().rev().find(|a| a.starts_with("anxinternal=")), Some("anxinternal=0"))
}

/// What a PCI bridge says of what is behind it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Port {
    Fixed,
    /// A slot for plugging while the PC runs: Thunderbolt and USB4 ports, ExpressCard, SD Express, drive bays.
    HotPlug,
    /// A bridge of an Intel Thunderbolt chip, in the PC or in the device.
    Thunderbolt,
}

/// Reads a bridge's config space (`read` takes a dword's offset). None when it cannot be read.
pub fn port(mut read: impl FnMut(u16) -> Option<u32>) -> Option<Port> {
    // status bit 4: there is a capability list, its start is at 0x34
    if read(4)? >> 20 & 1 == 0 {
        return Some(Port::Fixed);
    }
    let mut at = read(0x34)? as u16 & 0xfc;
    let mut express = false;
    for _ in 0..48 {
        if at < 0x40 {
            break;
        }
        let head = read(at)?;
        if head as u8 == 0x10 {
            express = true;
            // slot implemented (capabilities register bit 8), then slot capabilities: bit 5 surprise, bit 6 hot-plug
            if head >> 24 & 1 != 0 && read(at + 0x14)? & 0x60 != 0 {
                return Some(Port::HotPlug);
            }
        }
        at = (head >> 8) as u16 & 0xfc;
    }
    // extended capabilities: vendor-specific (0x000b) with ID 0x1234 is in every Intel Thunderbolt bridge (Linux knows
    // them by it too, set_pcie_thunderbolt)
    let mut at = if express { 0x100 } else { 0 };
    for _ in 0..64 {
        if at < 0x100 {
            break;
        }
        let head = read(at)?;
        if head == 0 || head == u32::MAX {
            break;
        }
        if head as u16 == 0x000b && read(at + 4)? as u16 == 0x1234 {
            return Some(Port::Thunderbolt);
        }
        at = (head >> 20) as u16 & 0xffc;
    }
    Some(Port::Fixed)
}

/// Where the drive to mark is.
#[derive(PartialEq, Eq, Debug)]
pub struct Place {
    /// The device path of the first PCI function on the way, which is on the root bus.
    pub first: Vec<u8>,
    /// Device and function of each bridge and of the drive's controller, from the root bus on.
    pub hops: Vec<u8>,
}

/// The drive to mark, or why there is none. `own` is the path of the partition the loader was started from, `parts` the
/// paths of all drives and partitions and whether an APFS container is on them, `port` tells about the bridge at a
/// path; paths come without end nodes.
pub fn choose(
    own: &[u8],
    parts: &[(Vec<u8>, bool)],
    mut port: impl FnMut(&[u8]) -> Option<Port>,
) -> Result<Place, &'static str> {
    let drive = crate::twin::drive_path(own).0;
    // a PCI root, PCI devices, an NVMe namespace and nothing else
    let (mut ends, mut hops) = (Vec::new(), Vec::new());
    let mut at = 0;
    let mut nvme = false;
    while at < drive.len() {
        let len = drive.get(at..at + 4).map_or(0, |n| u16::from_le_bytes([n[2], n[3]]) as usize);
        let Some(node) = drive.get(at..at + len).filter(|n| n.len() >= 4) else { return Err("its device path is broken") };
        let root = len == 12 && matches!(node[4..8], [0xd0, 0x41, 0x03, 0x0a] | [0xd0, 0x41, 0x08, 0x0a]);
        match (node[0], node[1]) {
            (2, 1) if at == 0 && root => {}
            (1, 1) if at > 0 && len == 6 && !nvme => {
                ends.push(at + len);
                hops.extend([node[5], node[4]]); // the function comes first there
            }
            (3, 23) if !ends.is_empty() && !nvme => nvme = true,
            _ => return Err("not an NVMe drive on the PCI bus"),
        }
        at += len;
    }
    let (true, Some((_, bridges))) = (nvme, ends.split_last()) else {
        return Err("not an NVMe drive on the PCI bus");
    };
    if !parts.iter().any(|(path, apfs)| *apfs && crate::twin::drive_path(path).0 == drive) {
        return Err("no APFS on it, macOS is on another drive");
    }
    for &end in bridges {
        match port(&drive[..end]) {
            Some(Port::Fixed) => {}
            Some(Port::HotPlug) => return Err("behind a port for plugging while the PC runs"),
            Some(Port::Thunderbolt) => return Err("behind Thunderbolt"),
            None => return Err("a PCI bridge before it cannot be read"),
        }
    }
    Ok(Place { first: drive[..ends[0]].to_vec(), hops })
}
