#![cfg_attr(target_os = "uefi", no_std)]

extern crate alloc;

pub mod acpi;
pub mod boot_data;
pub mod builtin;
pub mod dt;
pub mod early;
pub mod fwcfg;
pub mod fwvars;
pub mod hwdump;
pub mod irq;
pub mod macho;
pub mod patches;
pub mod platform_uuid;
pub mod pci64;
pub mod rebar;
pub mod report;
pub mod s3;
pub mod screen;
pub mod ssealign;
pub mod stops;
pub mod tco;
pub mod trustlist;
pub mod tsc;
pub mod twin;
pub mod update;
pub mod usbmap;
pub mod xhci;

/// A one-shot switch file (`\anathema\xpoweroff`): true only if it was there and is really gone after the delete,
/// so a file the loader cannot delete (read-only or broken FAT) never makes it act on every start. `exists` gives None
/// when it cannot tell.
pub fn consume_once<T>(fs: &mut T, exists: impl Fn(&mut T) -> Option<bool>, remove: impl FnOnce(&mut T)) -> bool {
    exists(fs) == Some(true) && {
        remove(fs);
        exists(fs) == Some(false)
    }
}

/// The features listed in `\anathema\xcpu.txt` (what the system's programs were recompiled to use) that a processor
/// with this CPUID leaf 1 ECX lacks. A name the loader does not know counts as missing.
pub fn missing_cpu_features(needed: &str, leaf1_ecx: u32) -> alloc::vec::Vec<&str> {
    needed
        .split_whitespace()
        .filter(|f| {
            let bit = match *f {
                "fma" => 12,
                "avx" => 28,
                _ => return true,
            };
            leaf1_ecx >> bit & 1 == 0
        })
        .collect()
}

#[cfg(test)]
mod cpu_tests {
    use super::missing_cpu_features;

    #[test]
    fn fma_and_avx_against_cpuid() {
        let both = 1 << 12 | 1 << 28;
        assert!(missing_cpu_features("fma avx\n", both).is_empty());
        assert!(missing_cpu_features("", 0).is_empty());
        assert_eq!(missing_cpu_features("fma avx", 1 << 28), ["fma"]);
        assert_eq!(missing_cpu_features("fma avx", 0), ["fma", "avx"]);
        assert_eq!(missing_cpu_features("sha9", both), ["sha9"]);
    }
}
