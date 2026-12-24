//! What the quirk layer and the stand-in systems share: the serial port, the boot variables and load options.
#![no_std]
extern crate alloc;

pub mod disk;

use alloc::string::String;
use alloc::vec::Vec;
use core::fmt::Write;
use uefi::runtime::{self, VariableAttributes, VariableVendor};
use uefi::{guid, CString16};

/// The simulator's own variables: what a real board keeps in places nobody sees.
pub const SIM: VariableVendor = VariableVendor(guid!("5f3a1c60-77d1-4b0e-9a43-a7a5b0c1f5e1"));
pub const GLOBAL: VariableVendor = VariableVendor::GLOBAL_VARIABLE;

/// Set by the layer while the system it starts should put itself first in the boot order.
pub const SELF_FIRST: &str = "SelfFirst";
/// Set by the layer when a stand-in has to restart the PC for real instead of returning.
pub const COLD: &str = "Cold";

/// The number of the start the plan is at: stands for the clock in the menu's guard.
pub const NOW: &str = "Now";
/// Set by the layer while somebody sits at the PC and picks macOS in our menu.
pub const KEY: &str = "Key";
/// Set by the layer before it starts anything in a run with real restarts, and deleted by the system that comes up. Still
/// there at the next start: somebody restarted the PC before a system ran.
pub const PENDING: &str = "Pending";
/// Set by the menu when it restarts the PC, for the layer to count.
pub const AGAIN: &str = "Again";

/// AMI marks the entries it makes itself with these bytes behind the path.
pub const OWN: [u8; 4] = [0x00, 0x00, 0x42, 0x4f];

pub const MICROSOFT: &str = "\\EFI\\Microsoft\\Boot\\bootmgfw.efi";
pub const FALLBACK: &str = "\\EFI\\BOOT\\BOOTX64.EFI";

/// COM1, written directly: the firmware's own console output comes with escape sequences.
pub struct Serial;

impl Write for Serial {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        for b in s.bytes() {
            unsafe {
                let mut lsr: u8 = 0;
                while lsr & 0x20 == 0 {
                    core::arch::asm!("in al, dx", in("dx") 0x3fdu16, out("al") lsr, options(nomem, nostack));
                }
                core::arch::asm!("out dx, al", in("dx") 0x3f8u16, in("al") b, options(nomem, nostack));
            }
        }
        Ok(())
    }
}

/// One line for run.py, which only reads lines that start with @@.
#[macro_export]
macro_rules! say {
    ($($a:tt)*) => {{
        use core::fmt::Write;
        let _ = write!($crate::Serial, "\r\n@@ {}\r\n", format_args!($($a)*));
    }};
}

pub fn get(name: &str, vendor: &VariableVendor) -> Option<Vec<u8>> {
    runtime::get_variable_boxed(&CString16::try_from(name).ok()?, vendor).ok().map(|(v, _)| v.into_vec())
}

pub fn set(name: &str, vendor: &VariableVendor, value: &[u8]) {
    if get(name, vendor).as_deref() == Some(value) {
        return;
    }
    let a = VariableAttributes::NON_VOLATILE | VariableAttributes::BOOTSERVICE_ACCESS | VariableAttributes::RUNTIME_ACCESS;
    let n = CString16::try_from(name).unwrap();
    // an existing variable with other attributes has to go first
    if runtime::set_variable(&n, vendor, a, value).is_err() {
        let _ = runtime::delete_variable(&n, vendor);
        if let Err(e) = runtime::set_variable(&n, vendor, a, value) {
            say!("ERROR writing {name}: {e}");
        }
    }
}

/// BootCurrent is volatile: EDK2 refuses it with other attributes.
pub fn set_current(n: u16) {
    let a = VariableAttributes::BOOTSERVICE_ACCESS | VariableAttributes::RUNTIME_ACCESS;
    let _ = runtime::set_variable(&CString16::try_from("BootCurrent").unwrap(), &GLOBAL, a, &n.to_le_bytes());
}

pub fn delete(name: &str, vendor: &VariableVendor) {
    let _ = runtime::delete_variable(&CString16::try_from(name).unwrap(), vendor);
}

pub fn words(v: &[u8]) -> Vec<u16> {
    v.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect()
}

pub fn bytes(v: &[u16]) -> Vec<u8> {
    v.iter().flat_map(|n| n.to_le_bytes()).collect()
}

pub fn order() -> Vec<u16> {
    words(&get("BootOrder", &GLOBAL).unwrap_or_default())
}

pub fn set_order(order: &[u16]) {
    if order.is_empty() {
        delete("BootOrder", &GLOBAL);
    } else {
        set("BootOrder", &GLOBAL, &bytes(order));
    }
}

pub fn boot_name(n: u16) -> String {
    alloc::format!("Boot{n:04X}")
}

/// All Boot#### numbers, ascending.
pub fn entries() -> Vec<u16> {
    let mut v: Vec<u16> = runtime::variable_keys()
        .flatten()
        .filter(|k| k.vendor == GLOBAL)
        .filter_map(|k| {
            let name = alloc::string::ToString::to_string(&k.name);
            let hex = name.strip_prefix("Boot")?;
            (hex.len() == 4).then(|| u16::from_str_radix(hex, 16).ok()).flatten()
        })
        .collect();
    v.sort();
    v
}

/// An EFI_LOAD_OPTION, as far as the simulator needs it.
#[derive(Clone)]
pub struct Entry {
    pub active: bool,
    pub label: String,
    /// the GPT partition's unique id, when the path has a hard drive node
    pub partition: Option<[u8; 16]>,
    pub path: Option<String>,
    pub optional: Vec<u8>,
}

pub fn parse(v: &[u8]) -> Option<Entry> {
    let attributes = u32::from_le_bytes(v.get(..4)?.try_into().unwrap());
    let list_len = u16::from_le_bytes(v.get(4..6)?.try_into().unwrap()) as usize;
    let label: Vec<u16> = v[6..].chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).take_while(|u| *u != 0).collect();
    let start = 6 + (label.len() + 1) * 2;
    let list = v.get(start..start + list_len)?;
    let mut e = Entry { active: attributes & 1 != 0, label: String::from_utf16_lossy(&label), partition: None, path: None, optional: v[start + list_len..].to_vec() };
    let mut i = 0;
    while i + 4 <= list.len() && list[i] != 0x7f {
        let len = u16::from_le_bytes([list[i + 2], list[i + 3]]) as usize;
        let node = list.get(i..i + len).filter(|n| n.len() >= 4)?;
        match (node[0], node[1]) {
            (4, 1) if len == 42 => e.partition = Some(node[24..40].try_into().unwrap()),
            (4, 4) => e.path = Some(String::from_utf16_lossy(&words(&node[4..])).trim_end_matches('\0').into()),
            _ => {}
        }
        i += len;
    }
    Some(e)
}

pub fn entry(n: u16) -> Option<Entry> {
    parse(&get(&boot_name(n), &GLOBAL)?)
}
