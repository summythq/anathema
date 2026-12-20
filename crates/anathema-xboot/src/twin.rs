//! Exact copies of a drive. The kernel finds its root volume by the volume's UUID alone, so with a copy of the system
//! drive connected (a clone onto a bigger SSD, both still plugged in) it can take either one, whichever drive the
//! loader came from: seen in QEMU with the copy before and behind the system drive, 60 MB written to the copy each
//! time. Nothing here decides which drive is right. Every APFS container found twice stops the start, and a person
//! disconnects one. Only reads, and only the first blocks of each partition.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt::Write;

/// What the boot arguments say about copies.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Choice {
    /// Look for copies and stop if there are any.
    Ask,
    /// `anxtwin=1`: look for them, log them, start anyway.
    GoOn,
    /// `anxtwin=0`: neither connect drives nor look, for a PC whose firmware hangs on a controller.
    Off,
}

/// Reads `anxtwin=` from the boot arguments. The last one counts, anything but 0 and 1 is ignored.
pub fn choice(args: &str) -> Choice {
    let word = |a: &str| match a {
        "anxtwin=0" => Some(Choice::Off),
        "anxtwin=1" => Some(Choice::GoOn),
        _ => None,
    };
    args.split_whitespace().rev().find_map(word).unwrap_or(Choice::Ask)
}

/// Whether drives can hang on a PCI function of this class (class, subclass, interface), and what to call it. The
/// number is the order to connect them in: built-in drives, then card readers, USB last.
pub fn drive_controller(class: u32) -> Option<(u8, &'static str)> {
    Some(match (class >> 8, class as u8) {
        (0x0108, _) => (0, "NVMe"),
        (0x0106, _) => (1, "SATA"),
        (0x0104, _) => (2, "RAID"),
        (0x0100..=0x01ff, _) => (3, "storage"),
        (0x0805, _) => (4, "SD card"),
        (0x0c03, 0x00 | 0x10 | 0x20 | 0x30) => (5, "USB"),
        _ => return None,
    })
}

/// What is read of each partition: one APFS block, the container's superblock.
pub const HEAD: usize = 4096;

/// The container a partition belongs to. The two drives of a Fusion Drive hold one container under one UUID and are
/// no copies of each other; `fusion` (nx_fusion_uuid, zero otherwise) differs between them in its highest bit.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Container {
    uuid: [u8; 16],
    fusion: [u8; 16],
}

/// The container superblock's identity (Apple File System Reference, nx_superblock_t), if `head` is one.
pub fn container(head: &[u8]) -> Option<Container> {
    if head.get(32..36)? != b"NXSB" {
        return None;
    }
    Some(Container { uuid: head.get(72..88)?.try_into().ok()?, fusion: head.get(1280..1296)?.try_into().ok()? })
}

/// A partition, or a drive without any, as the firmware shows it.
pub trait Blocks {
    fn block_size(&self) -> u32;
    fn last_block(&self) -> u64;
    /// The first `len` bytes; `len` is a whole number of blocks.
    fn read(&mut self, len: usize) -> Result<Vec<u8>, String>;
}

/// The container on `p`. A drive that cannot be read is not a reason to stop: it gets a line in `log`.
pub fn identify(name: &str, p: &mut impl Blocks, log: &mut String) -> Option<Container> {
    let size = p.block_size() as usize;
    if !(512..=0x1_0000).contains(&size) {
        let _ = writeln!(log, "copies: {name}: not checked, blocks of {size} bytes");
        return None;
    }
    let len = HEAD.div_ceil(size) * size;
    if p.last_block() < (len / size) as u64 {
        return None; // too small for a container
    }
    match p.read(len) {
        Ok(head) => container(&head),
        Err(e) => {
            let _ = writeln!(log, "copies: {name}: not checked, cannot be read ({e})");
            None
        }
    }
}

/// The indexes of the partitions that hold the same container, one group per container found more than once. Each
/// comes with its device path: firmware that lists one partition twice under the same path has not found a copy.
pub fn copies(found: &[(Vec<u8>, Option<Container>)]) -> Vec<Vec<usize>> {
    let mut groups: Vec<Vec<usize>> = Vec::new();
    for (i, (path, c)) in found.iter().enumerate().filter(|(_, f)| f.1.is_some()) {
        match groups.iter_mut().find(|g| found[g[0]].1 == *c) {
            Some(g) if !path.is_empty() && g.iter().any(|&k| found[k].0 == *path) => {}
            Some(g) => g.push(i),
            None => groups.push(alloc::vec![i]),
        }
    }
    groups.retain(|g| g.len() > 1);
    groups
}

/// Splits a device path (no end node) into the drive's own path and the partition number.
pub fn drive_path(path: &[u8]) -> (&[u8], Option<u32>) {
    let mut at = 0;
    while let Some(n) = path.get(at..at + 4) {
        let len = u16::from_le_bytes([n[2], n[3]]) as usize;
        if len < 4 {
            break;
        }
        // media (4), hard drive (1): the partition number comes first
        if n[..2] == [4, 1] {
            let number = path.get(at + 4..at + 8).map(|b| u32::from_le_bytes(b.try_into().unwrap()));
            return (&path[..at], number);
        }
        at += len;
    }
    (path, None)
}

/// Where a drive is plugged in, from its device path and its controller's PCI address.
pub fn port(path: &[u8], pci: Option<(u8, u8, u8)>) -> String {
    let mut text = String::new();
    let mut at = 0;
    while let Some(n) = path.get(at..at + 4) {
        let len = u16::from_le_bytes([n[2], n[3]]) as usize;
        let Some(node) = path.get(at..at + len).filter(|n| n.len() >= 4) else { break };
        match (node[0], node[1]) {
            (3, 18) if len >= 6 => text = format!("SATA port {} (the first is 0)", u16::from_le_bytes([node[4], node[5]])),
            (3, 23) => text = "NVMe".into(),
            _ => {}
        }
        at += len;
    }
    if let Some((ports, _)) = crate::hwdump::usb_ports_from_device_path(path) {
        text = String::from("USB port ");
        for (i, p) in ports.iter().enumerate() {
            let _ = write!(text, "{}{p}", if i > 0 { "." } else { "" });
        }
    }
    if let Some((b, d, f)) = pci {
        let _ = write!(text, "{}PCI {b:02x}:{d:02x}.{f}", if text.is_empty() { "" } else { " at " });
    }
    text
}

/// What a drive says of itself: printable ASCII, padding removed.
fn words(bytes: impl Iterator<Item = u8>) -> Option<String> {
    let s: String = bytes.filter(|b| (0x20..0x7f).contains(b)).map(char::from).collect();
    let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    (!s.is_empty()).then_some(s)
}

/// A drive's name and serial number, as far as it gives them.
#[derive(Default, Debug, PartialEq)]
pub struct Names {
    pub model: Option<String>,
    pub serial: Option<String>,
}

/// From ATA IDENTIFY DEVICE: words 27 to 46 and 10 to 19, the bytes of each word swapped.
pub fn ata_names(identify: &[u8]) -> Names {
    let text = |r: core::ops::Range<usize>| words(identify.get(r)?.chunks(2).flat_map(|w: &[u8]| [w[1], w[0]]));
    Names { model: text(54..94), serial: text(20..40) }
}

/// From NVMe Identify Controller.
pub fn nvme_names(identify: &[u8]) -> Names {
    let text = |r: core::ops::Range<usize>| words(identify.get(r)?.iter().copied());
    Names { model: text(24..64), serial: text(4..24) }
}

/// From a SCSI INQUIRY answer (USB drives too): vendor and product. The serial number would be another command.
pub fn scsi_names(inquiry: &[u8]) -> Names {
    Names { model: inquiry.get(8..32).and_then(|b| words(b.iter().copied())), serial: None }
}

/// One copy, for the screen.
pub struct Place {
    pub names: Names,
    pub bytes: u64,
    pub port: String,
    pub partition: Option<u32>,
    pub started_from: bool,
}

impl Place {
    /// For the log, which people send along with problem reports: without the serial number.
    pub fn line(&self) -> String {
        let mut s = self.names.model.clone().unwrap_or_else(|| "Drive without a name".into());
        if self.bytes > 0 {
            let _ = write!(s, ", {} GB", (self.bytes + 500_000_000) / 1_000_000_000);
        }
        if !self.port.is_empty() {
            let _ = write!(s, ", {}", self.port);
        }
        if let Some(n) = self.partition {
            let _ = write!(s, ", partition {n}");
        }
        s
    }
}

/// What the person at the PC reads. It must not say which drive macOS would take: nobody knows.
pub fn screen(groups: &[Vec<Place>]) -> String {
    let mut s = String::from("Anathema has stopped before starting macOS.\n");
    for g in groups {
        s.push_str("\nThese drives are exact copies of each other:\n\n");
        for p in g {
            let _ = writeln!(s, "  - {}", p.line());
            // two drives of one model are told apart by this; the installers show it in the same words
            if let Some(n) = &p.names.serial {
                let end = n.len().saturating_sub(6); // ASCII, see words()
                let _ = writeln!(s, "    serial ending {}", &n[end..]);
            }
            if p.started_from {
                s.push_str("    (this PC started Anathema from this drive)\n");
            }
        }
    }
    s.push_str(
        "\nmacOS cannot tell them apart and may use and change the wrong one.\n\
         \n\
         Switch this PC off, disconnect all but one of these drives, and start again.\n\
         \n\
         To start anyway, press C. macOS may then change any of these drives.\n",
    );
    s
}
