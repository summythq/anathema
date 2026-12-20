//! Exact copies of a drive. The kernel finds its root volume by the volume's UUID alone, so with a copy of the system
//! drive connected (a clone onto a bigger SSD, both still plugged in) it can take either one, whichever drive the
//! loader came from: seen in QEMU with the copy before and behind the system drive, 60 MB written to the copy each
//! time. Nothing here decides which drive is right. Every APFS container found twice stops the start, and a person
//! disconnects one. Only reads, and only the first blocks of each partition.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt::Write;

/// The word in `\anathema\xargs.txt` that starts macOS although there are copies.
pub const OPTION: &str = "anxtwin=1";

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

/// The indexes of the partitions that hold the same container, one group per container found more than once.
pub fn copies(found: &[Option<Container>]) -> Vec<Vec<usize>> {
    let mut groups: Vec<Vec<usize>> = Vec::new();
    for (i, c) in found.iter().enumerate().filter(|(_, c)| c.is_some()) {
        match groups.iter_mut().find(|g| found[g[0]] == *c) {
            Some(g) => g.push(i),
            None => groups.push(alloc::vec![i]),
        }
    }
    groups.retain(|g| g.len() > 1);
    groups
}

/// Whether the boot arguments say to start although there are copies.
pub fn allowed(args: &str) -> bool {
    args.split_whitespace().any(|a| a == OPTION)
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

/// A drive's own name for itself: printable ASCII, padding removed.
fn model(bytes: impl Iterator<Item = u8>) -> Option<String> {
    let s: String = bytes.filter(|b| (0x20..0x7f).contains(b)).map(char::from).collect();
    let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    (!s.is_empty()).then_some(s)
}

/// From ATA IDENTIFY DEVICE: words 27 to 46, the bytes of each word swapped.
pub fn ata_model(identify: &[u8]) -> Option<String> {
    model(identify.get(54..94)?.chunks(2).flat_map(|w| [w[1], w[0]]))
}

/// From NVMe Identify Controller.
pub fn nvme_model(identify: &[u8]) -> Option<String> {
    model(identify.get(24..64)?.iter().copied())
}

/// From a SCSI INQUIRY answer (USB drives too): vendor and product.
pub fn scsi_model(inquiry: &[u8]) -> Option<String> {
    model(inquiry.get(8..32)?.iter().copied())
}

/// One copy, for the screen.
pub struct Place {
    pub model: Option<String>,
    pub bytes: u64,
    pub port: String,
    pub partition: Option<u32>,
    pub started_from: bool,
}

impl Place {
    pub fn line(&self) -> String {
        let mut s = self.model.clone().unwrap_or_else(|| "Drive without a name".into());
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
