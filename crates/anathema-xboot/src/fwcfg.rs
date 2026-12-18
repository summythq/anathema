//! QEMU's fw_cfg device through its legacy I/O ports, read once before the kernel starts so the VM launcher can
//! hand the guest a switch without touching the stick's files. Only the selector/data port pair is used (no DMA):
//! write a 16-bit key to the selector port, then read the item byte by byte from the data port, starting at 0.
//! Key 0x0000 holds the signature "QEMU"; key 0x0019 is the file directory, a big-endian entry count followed by
//! 64-byte entries (big-endian size u32, big-endian select key u16, two reserved bytes, a NUL-padded 56-byte name).
//!
//! The ports are only touched when the machine says it is QEMU (`qemu_signs`): on a real PC 0x510 can belong to
//! anything, and the loader must never write to it there.

use alloc::string::String;
use alloc::vec::Vec;

pub const SELECTOR_PORT: u16 = 0x510;
pub const DATA_PORT: u16 = 0x511;
pub const KEY_SIGNATURE: u16 = 0x0000;
pub const KEY_FILE_DIR: u16 = 0x0019;
const ENTRY_LEN: usize = 64;
const NAME_OFF: usize = 8;
/// QEMU lists a few dozen files; a larger count means the reads return garbage, and walking it would only waste time
const MAX_FILES: u32 = 4096;

/// Set by Anthem (`-fw_cfg name=opt/anthem/scanout,string=1`) when its display can show direct-scanout blobs
pub const SCANOUT_FILE: &str = "opt/anthem/scanout";
/// The boot-arg the guest framebuffer kext reads
pub const SCANOUT_ARG: &str = "anfb_scanout";
/// The switch is one character; anything longer is not a value we know
pub const SCANOUT_MAX: u32 = 64;
/// Set by Anthem (`-fw_cfg name=opt/anthem/guestblob,string=1`) when its QEMU can scan out guest-memory blobs (memfd
/// guest RAM, a usable /dev/udmabuf with room for a whole surface): the display pipe may then show IOSurfaces in place
pub const GUESTBLOB_FILE: &str = "opt/anthem/guestblob";
/// The boot-arg AnathemaFB reads for it
pub const GUESTBLOB_ARG: &str = "anfb_guestblob";

/// CPUID 0x40000000 vendor signatures of QEMU's own accelerators (KVM and TCG)
pub const QEMU_HV_VENDORS: [&[u8; 12]; 2] = [b"KVMKVMKVM\0\0\0", b"TCGTCGTCGTCG"];
/// The ACPI OEM ID QEMU writes into the tables it builds for the guest
pub const QEMU_ACPI_OEM: &[u8; 6] = b"BOCHS ";

/// The two fw_cfg ports
pub trait Ports {
    fn select(&mut self, key: u16);
    fn read_byte(&mut self) -> u8;
}

fn read_into<P: Ports>(p: &mut P, buf: &mut [u8]) {
    for b in buf.iter_mut() {
        *b = p.read_byte();
    }
}

/// True only under a hypervisor (CPUID.1:ECX bit 31) that names itself as QEMU's KVM or TCG in a CPUID
/// 0x40000000-range vendor leaf, or whose ACPI tables carry QEMU's OEM ID. Real PCs never set the hypervisor bit.
pub fn qemu_signs(hypervisor_bit: bool, hv_vendors: &[[u8; 12]], acpi_oem: Option<&[u8]>) -> bool {
    hypervisor_bit
        && (hv_vendors.iter().any(|v| QEMU_HV_VENDORS.iter().any(|q| v == *q)) || acpi_oem == Some(&QEMU_ACPI_OEM[..]))
}

/// The signature item reads "QEMU"
pub fn present<P: Ports>(p: &mut P) -> bool {
    let mut sig = [0u8; 4];
    p.select(KEY_SIGNATURE);
    read_into(p, &mut sig);
    &sig == b"QEMU"
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileEntry {
    pub size: u32,
    pub select: u16,
}

/// The directory entry for `name`, walking key 0x0019
pub fn find_file<P: Ports>(p: &mut P, name: &str) -> Option<FileEntry> {
    let mut count = [0u8; 4];
    p.select(KEY_FILE_DIR);
    read_into(p, &mut count);
    let count = u32::from_be_bytes(count);
    if count > MAX_FILES {
        return None;
    }
    let mut e = [0u8; ENTRY_LEN];
    for _ in 0..count {
        read_into(p, &mut e);
        let raw = &e[NAME_OFF..];
        let end = raw.iter().position(|&c| c == 0).unwrap_or(raw.len());
        if &raw[..end] == name.as_bytes() {
            return Some(FileEntry {
                size: u32::from_be_bytes([e[0], e[1], e[2], e[3]]),
                select: u16::from_be_bytes([e[4], e[5]]),
            });
        }
    }
    None
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Probe {
    /// No QEMU signs, so the ports were left alone
    NotQemu,
    /// QEMU, but no "QEMU" signature at the selector port
    NoDevice,
    NoFile,
    TooBig(u32),
    Content(Vec<u8>),
}

/// Look up `name` and read it whole if it is at most `max` bytes. Call only when `qemu_signs` said yes.
pub fn probe_file<P: Ports>(p: &mut P, name: &str, max: u32) -> Probe {
    if !present(p) {
        return Probe::NoDevice;
    }
    let Some(f) = find_file(p, name) else { return Probe::NoFile };
    if f.size > max {
        return Probe::TooBig(f.size);
    }
    let mut data = alloc::vec![0u8; f.size as usize];
    p.select(f.select);
    read_into(p, &mut data);
    Probe::Content(data)
}

/// "1", with any trailing NUL, CR or LF bytes (`string=` and a file written by hand both work)
pub fn scanout_wanted(content: &[u8]) -> bool {
    let mut c = content;
    while let [rest @ .., b'\0' | b'\n' | b'\r'] = c {
        c = rest;
    }
    c == b"1"
}

fn shown(content: &[u8]) -> String {
    content.iter().flat_map(|&b| core::ascii::escape_default(b)).map(char::from).collect()
}

/// `args` with ` anfb_scanout=1` appended when the probe found the switch on and `args` sets no `anfb_scanout=` of
/// its own (xargs.txt wins), plus the one line for boot.log
pub fn with_scanout_arg(args: &str, probe: &Probe) -> (String, String) {
    with_switch_arg(args, probe, SCANOUT_FILE, SCANOUT_ARG)
}

/// The same for any one-character fw_cfg switch: ` ARG=1` appended when FILE holds "1" and `args` has no `ARG=`
pub fn with_switch_arg(args: &str, probe: &Probe, file: &str, arg: &str) -> (String, String) {
    let line = match probe {
        Probe::NotQemu => String::from("fw_cfg: not probed (no QEMU signs in cpuid or acpi)"),
        Probe::NoDevice => String::from("fw_cfg: not present"),
        Probe::NoFile => alloc::format!("fw_cfg: no {}, nothing added", file),
        Probe::TooBig(n) => alloc::format!("fw_cfg: {} is {} bytes, not a switch, nothing added", file, n),
        Probe::Content(c) if !scanout_wanted(c) => {
            alloc::format!("fw_cfg: {}=\"{}\" -> nothing added", file, shown(c))
        }
        Probe::Content(_) => {
            let prefix = alloc::format!("{}=", arg);
            if let Some(own) = args.split_whitespace().find(|t| t.starts_with(&prefix)) {
                return (args.into(), alloc::format!("fw_cfg: {}=1, but the command line already has {}, kept", file, own));
            }
            let sep = if args.is_empty() { "" } else { " " };
            return (
                alloc::format!("{}{}{}=1", args, sep, arg),
                alloc::format!("fw_cfg: {}=1 -> {}=1", file, arg),
            );
        }
    };
    (args.into(), line)
}
