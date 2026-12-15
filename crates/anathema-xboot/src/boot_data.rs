use crate::macho::rd32;
use alloc::vec;
use alloc::string::String;
use alloc::vec::Vec;

pub const DEFAULT_ARGS: &str =
    "-v serial=3 debug=0x14e cpus=1 kt_fixed_zones=200 kt_var_heaps=6";
pub const AMFI_GLOBAL_PA: u64 = 0x118_0828;
/// macOS 27.3 (26C5056a) addresses for the AMFI stand-in's entitlement stub, from the KDK symbol table
pub const AMFI_SYMS: AmfiSyms = AmfiSyms {
    kalloc_data: 0xffffff8000284a30,
    kfree_data: 0xffffff8000285240,
    ubc_cs_blob_get: 0xffffff8000851a30,
    os_unserialize_xml: 0xffffff80009a0560,
    safe_meta_cast: 0xffffff800096c190,
    osdict_metaclass: 0xffffff8001051f08,
    osdict_get_object: 0xffffff80009732d0,
    os_boolean_true: 0xffffff8001186e68,
};

/// `args` without its `serial=` boot-arg.
pub fn without_serial_arg(args: &str) -> String {
    args.split_whitespace().filter(|t| !t.starts_with("serial=")).collect::<Vec<_>>().join(" ")
}

/// The spinlock and TLB-shootdown timeout, in microseconds, the kernel picks for itself under a hypervisor: its
/// bare-metal 0.5 s shifted left by the default `vti` of 6 (ml_init_lock_timeout).
pub const VM_LOCK_TIMEOUT_US: u32 = 500_000 << 6;

/// `args` with `slto_us=VM_LOCK_TIMEOUT_US` added when running under a hypervisor and `args` set no `slto_us`.
///
/// The kernel inflates its lock and TLB-shootdown timeouts 64 times when CPUID.1:ECX bit 31 says it runs in a VM,
/// because the host may not run a vcpu in time. The cpuid cave in xmark.bin clears that bit, so in a VM the kernel
/// kept the bare-metal 0.5 s, and a vcpu the host held up that long (faulting in a never-touched guest page while
/// the host was reclaiming memory) did not answer a TLB shootdown: "IPI timeout, unresponsive CPU bitmap" from
/// pmap_flush_tlbs with more than one cpu. slto_us sets LockTimeOut, LockTimeOutTSC and LockTimeOutUsec, and
/// TLBTimeOut follows LockTimeOut unless `tlbto_us` is given. Real hardware (no hypervisor bit) is left alone.
pub fn with_vm_lock_timeout(args: &str, hypervisor: bool) -> String {
    if !hypervisor || args.split_whitespace().any(|t| t.starts_with("slto_us=")) {
        return args.into();
    }
    let sep = if args.is_empty() { "" } else { " " };
    alloc::format!("{}{}slto_us={}", args, sep, VM_LOCK_TIMEOUT_US)
}

pub fn align_up(v: u64, a: u64) -> u64 {
    (v + a - 1) & !(a - 1)
}

pub fn pages(bytes: u64) -> usize {
    (align_up(bytes, 4096) / 4096) as usize
}

/// Computes the standard IEEE 802.3 CRC-32 checksum (used for UEFI table headers).
pub fn crc32(data: &[u8]) -> u32 {
    let mut c = 0xffff_ffffu32;
    for &b in data {
        c ^= b as u32;
        for _ in 0..8 {
            c = if c & 1 != 0 { (c >> 1) ^ 0xedb8_8320 } else { c >> 1 };
        }
    }
    !c
}

/// Converts a 100 ms TSC delta into a 100 MHz bus ratio, clamped to `[8, 80]`.
pub fn tsc_ratio_from_delta(delta_ticks: u64) -> u32 {
    let hz = delta_ticks.saturating_mul(10);
    let r = (hz.saturating_add(50_000_000) / 100_000_000) as u32;
    r.clamp(8, 80)
}

/// Bus frequency and TSC ratio for the kernel when the local APIC timer does not run at 100 MHz (AMD Krackan:
/// about 24 MHz). XNU converts every timer deadline to APIC timer counts with the FSBFrequency it is given and
/// takes the TSC speed as FSBFrequency times the ratio, so the bus becomes the APIC timer speed, rounded so that
/// bus times ratio is the TSC speed again.
pub fn bus_for_lapic(tsc_hz: u64, lapic_hz: u64) -> (u64, u32) {
    let ratio = ((tsc_hz + lapic_hz / 2) / lapic_hz.max(1)).max(1);
    (tsc_hz / ratio, ratio as u32)
}

/// Writes the stub EFI runtime services table (every service returns `EFI_NOT_FOUND`) into a 4 KiB page.
pub fn write_runtime_stub(buf: &mut [u8], rt_va: u64) {
    assert!(buf.len() >= 0x1000);
    buf[..0x1000].fill(0);
    let stub_va = rt_va + 0x100;
    let code: [u8; 11] = [0x48, 0xb8, 0x0e, 0, 0, 0, 0, 0, 0, 0x80, 0xc3];
    buf[0x100..0x100 + code.len()].copy_from_slice(&code);
    let mut t = [0u8; 24 + 14 * 8];
    t[0..8].copy_from_slice(&0x5652_4553_544e_5552u64.to_le_bytes());
    t[8..12].copy_from_slice(&0x0002_0000u32.to_le_bytes());
    let tl = t.len() as u32;
    t[12..16].copy_from_slice(&tl.to_le_bytes());
    for i in 0..14 {
        t[24 + i * 8..32 + i * 8].copy_from_slice(&stub_va.to_le_bytes());
    }
    let c = crc32(&t);
    t[16..20].copy_from_slice(&c.to_le_bytes());
    buf[..t.len()].copy_from_slice(&t);
}

/// Kernel addresses the slot-`0x1e8` stub calls (`tools/amfi_entitlement.c`), one set per kernel build.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AmfiSyms {
    /// `_kalloc_data_external`, also the base the other addresses are encoded against
    pub kalloc_data: u64,
    pub kfree_data: u64,
    pub ubc_cs_blob_get: u64,
    /// `OSUnserializeXML(const char*, size_t, OSString**)`
    pub os_unserialize_xml: u64,
    pub safe_meta_cast: u64,
    /// `OSDictionary::gMetaClass`
    pub osdict_metaclass: u64,
    /// `OSDictionary::getObject(const char*) const`
    pub osdict_get_object: u64,
    /// `_kOSBooleanTrue`, which holds the address of the variable (for the slot-`0x1c8` query, not this stub)
    pub os_boolean_true: u64,
}

/// AMFI vtable slot `0x1e8` (`IOUserClient::copyClientEntitlement` / `IOTaskGet*Entitlement`).
/// Reads the process's unverified XML entitlement blob (`cs_blob + 0xc0`) via `_ubc_cs_blob_get`
/// and looks up `key` via `_OSUnserializeXML` + `OSDictionary::getObject`.
/// Source: `tools/amfi_entitlement.c` (compiled freestanding `-Os -mno-red-zone`, 0 relocations), built with the
/// 27.2 (26B131) addresses; `write_amfi_standin` re-encodes them per kernel (`amfi_copy_entitlement_addrs`).
/// proc +0x5d8/+0x5e0 (text vnode/offset) and cs_blob +0xc0 are the same in 27.2 and 27.3.
const AMFI_COPY_ENTITLEMENT_SLOT: usize = 0x1e8 / 8;
const AMFI_COPY_ENTITLEMENT_OFF: usize = 0x810;
const AMFI_COPY_ENTITLEMENT_CODE: [u8; 385] = [
    0x55, 0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x53, 0x50, 0x48, 0x85, 0xff, 0x0f, 0x94,
    0xc0, 0x48, 0x85, 0xf6, 0x0f, 0x94, 0xc1, 0x08, 0xc1, 0x48, 0x85, 0xd2, 0x0f, 0x94, 0xc0, 0xbb,
    0x01, 0x00, 0x00, 0x00, 0x08, 0xc8, 0x0f, 0x85, 0x44, 0x01, 0x00, 0x00, 0x49, 0x89, 0xd6, 0x48,
    0xc7, 0x02, 0x00, 0x00, 0x00, 0x00, 0x48, 0x8b, 0x87, 0xd8, 0x05, 0x00, 0x00, 0x48, 0x85, 0xc0,
    0x0f, 0x84, 0x2a, 0x01, 0x00, 0x00, 0x49, 0x89, 0xf7, 0x49, 0xbd, 0x60, 0x48, 0x28, 0x00, 0x80,
    0xff, 0xff, 0xff, 0x48, 0x8b, 0x8f, 0xe0, 0x05, 0x00, 0x00, 0x4d, 0x8d, 0x85, 0x30, 0x5c, 0x5c,
    0x00, 0x48, 0x89, 0xc7, 0xbe, 0xff, 0xff, 0xff, 0xff, 0xba, 0xff, 0xff, 0xff, 0xff, 0x41, 0xff,
    0xd0, 0x48, 0x85, 0xc0, 0x0f, 0x84, 0xf6, 0x00, 0x00, 0x00, 0x4c, 0x8b, 0xa0, 0xc0, 0x00, 0x00,
    0x00, 0x4d, 0x85, 0xe4, 0x0f, 0x84, 0xe6, 0x00, 0x00, 0x00, 0x41, 0x81, 0x3c, 0x24, 0xfa, 0xde,
    0x71, 0x71, 0x0f, 0x85, 0xd8, 0x00, 0x00, 0x00, 0x41, 0x8b, 0x6c, 0x24, 0x04, 0x0f, 0xcd, 0x8d,
    0x85, 0xff, 0xff, 0xef, 0xff, 0x3d, 0x08, 0x00, 0xf0, 0xff, 0x0f, 0x82, 0xc0, 0x00, 0x00, 0x00,
    0x83, 0xc5, 0xf8, 0x48, 0x8d, 0x7d, 0x01, 0x48, 0x89, 0x3c, 0x24, 0x31, 0xf6, 0x41, 0xff, 0xd5,
    0x48, 0x85, 0xc0, 0x0f, 0x84, 0xa7, 0x00, 0x00, 0x00, 0x49, 0x89, 0xc5, 0x31, 0xc0, 0x41, 0x8a,
    0x4c, 0x04, 0x08, 0x41, 0x88, 0x4c, 0x05, 0x00, 0x48, 0xff, 0xc0, 0x48, 0x39, 0xc5, 0x75, 0xee,
    0x41, 0xc6, 0x44, 0x2d, 0x00, 0x00, 0x48, 0xbd, 0x60, 0x48, 0x28, 0x00, 0x80, 0xff, 0xff, 0xff,
    0x48, 0x8d, 0x85, 0xe0, 0x3c, 0x71, 0x00, 0x4c, 0x89, 0xef, 0x4c, 0x8b, 0x24, 0x24, 0x4c, 0x89,
    0xe6, 0x31, 0xd2, 0xff, 0xd0, 0x48, 0x8d, 0x8d, 0x10, 0x08, 0x00, 0x00, 0x4c, 0x89, 0xef, 0x49,
    0x89, 0xc5, 0x4c, 0x89, 0xe6, 0xff, 0xd1, 0x4d, 0x85, 0xed, 0x74, 0x54, 0x48, 0x8d, 0x85, 0x10,
    0xf9, 0x6d, 0x00, 0x48, 0x8d, 0xb5, 0x98, 0xc6, 0xdc, 0x00, 0x4c, 0x89, 0xef, 0xff, 0xd0, 0xbb,
    0x01, 0x00, 0x00, 0x00, 0x48, 0x85, 0xc0, 0x74, 0x2a, 0x49, 0x89, 0xc4, 0x48, 0x81, 0xc5, 0x50,
    0x6a, 0x6e, 0x00, 0x48, 0x89, 0xc7, 0x4c, 0x89, 0xfe, 0xff, 0xd5, 0x48, 0x85, 0xc0, 0x74, 0x16,
    0x49, 0x89, 0xc7, 0x48, 0x8b, 0x00, 0x4c, 0x89, 0xff, 0xff, 0x50, 0x20, 0x4d, 0x89, 0x3e, 0x31,
    0xdb, 0xeb, 0x03, 0x4d, 0x89, 0xec, 0x49, 0x8b, 0x04, 0x24, 0x4c, 0x89, 0xe7, 0xff, 0x50, 0x28,
    0x89, 0xd8, 0x48, 0x83, 0xc4, 0x08, 0x5b, 0x41, 0x5c, 0x41, 0x5d, 0x41, 0x5e, 0x41, 0x5f, 0x5d,
    0xc3,
];

/// Where `AMFI_COPY_ENTITLEMENT_CODE` holds kernel addresses: two `movabs reg, kalloc_data` (imm64 at 0x4b, 0xe8),
/// then six `lea`/`add` disp32 relative to that base.
fn amfi_copy_entitlement_addrs(s: &AmfiSyms) -> [(usize, u64); 6] {
    [
        (0x5d, s.ubc_cs_blob_get),
        (0xf3, s.os_unserialize_xml),
        (0x108, s.kfree_data),
        (0x11f, s.safe_meta_cast),
        (0x126, s.osdict_metaclass),
        (0x13f, s.osdict_get_object),
    ]
}

/// AMFI vtable slot `0x1a8` (called from `_ubc_cs_blob_add` with `rsi = &local_blob`).
/// Sets `csb_validation_category` (`+0xe0`) to `CS_VALIDATION_CATEGORY_PLATFORM` (1) and returns 0.
const AMFI_VALIDATION_CAT_SLOT: usize = 0x1a8 / 8;
const AMFI_VALIDATION_CAT_OFF: usize = 0x9a0;
const AMFI_VALIDATION_CAT_CODE: [u8; 18] = [
    0x48, 0x85, 0xf6, // test rsi, rsi
    0x74, 0x0a, // je +10
    0xc7, 0x86, 0xe0, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, // mov dword [rsi+0xe0], 1
    0x31, 0xc0, // xor eax, eax
    0xc3, // ret
];

/// AMFI vtable slot `0x1c8`: the boolean entitlement query behind `IOTaskHasEntitlement` (0 = the process has it).
const AMFI_QUERY_BOOL_SLOT: usize = 0x1c8 / 8;
const AMFI_DENY_OFF: usize = 0x9c0;
/// Source: `tools/amfi_deny.s` (0 relocations, no kernel addresses). Hashes the key (FNV-1a 64). In the first of the
/// two zero-terminated tables behind the code: the program's own entitlements decide (it calls the slot-`0x1e8`
/// lookup and wants a real `true`). In the second: answers 1. Else 0. Two pointers sit between the code and the
/// tables: the slot-`0x1e8` stub and the kernel's `_kOSBooleanTrue`, both 0 without kernel addresses (then nobody
/// holds the first table's keys).
const AMFI_DENY_CODE: [u8; 168] = [
    0x31, 0xc0, 0x48, 0x85, 0xf6, 0x74, 0x59, 0x48, 0xba, 0x25, 0x23, 0x22, 0x84, 0xe4, 0x9c, 0xf2, 0xcb, 0x48, 0xb9, 0xb3,
    0x01, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x49, 0x89, 0xf1, 0x45, 0x0f, 0xb6, 0x01, 0x45, 0x85, 0xc0, 0x74, 0x0c, 0x4c,
    0x31, 0xc2, 0x48, 0x0f, 0xaf, 0xd1, 0x49, 0xff, 0xc1, 0xeb, 0xeb, 0x4c, 0x8d, 0x0d, 0x7e, 0x00, 0x00, 0x00, 0x49, 0x8b,
    0x09, 0x49, 0x83, 0xc1, 0x08, 0x48, 0x85, 0xc9, 0x74, 0x07, 0x48, 0x39, 0xd1, 0x75, 0xef, 0xeb, 0x14, 0x49, 0x8b, 0x09,
    0x48, 0x85, 0xc9, 0x74, 0x0b, 0x49, 0x83, 0xc1, 0x08, 0x48, 0x39, 0xd1, 0x75, 0xef, 0xff, 0xc0, 0xc3, 0x53, 0x48, 0x83,
    0xec, 0x10, 0xbb, 0x01, 0x00, 0x00, 0x00, 0x48, 0x8b, 0x05, 0x36, 0x00, 0x00, 0x00, 0x48, 0x85, 0xc0, 0x74, 0x29, 0x48,
    0x89, 0xe2, 0x48, 0x83, 0x22, 0x00, 0xff, 0xd0, 0x48, 0x8b, 0x3c, 0x24, 0x48, 0x85, 0xff, 0x74, 0x17, 0x48, 0x8b, 0x05,
    0x20, 0x00, 0x00, 0x00, 0x48, 0x8b, 0x00, 0x48, 0x3b, 0x38, 0x75, 0x02, 0x31, 0xdb, 0x48, 0x8b, 0x07, 0xff, 0x50, 0x28,
    0x89, 0xd8, 0x48, 0x83, 0xc4, 0x10, 0x5b, 0xc3,
];
const AMFI_DENY_TABLES_OFF: usize = AMFI_DENY_OFF + AMFI_DENY_CODE.len() + 16;

/// Boolean entitlements the stand-in looks up in the program's own (unverified) entitlements, as a real system does:
/// capabilities that a handful of system services cannot work without and that would change every other process.
/// `fileproviderd` exits when the kernel refuses it long paths (`setiopolicy_np` gives EPERM), and Finder then waits
/// for it for ever with a lock its main thread needs.
pub const AMFI_ASKED_ENTITLEMENTS: &[&str] = &[
    // asked at every exec and by setiopolicy_np: fileproviderd, filecoordinationd, fileproviderctl, FPCKService
    "com.apple.private.vfs.support-long-paths",
    // files without content are handed over as they are instead of being fetched: filecoordinationd, usermanagerd,
    // keybagd; the second also fileproviderd, bird and the APFS tools
    "com.apple.private.vfs.dataless-resolver",
    "com.apple.private.vfs.dataless-manipulation",
];

/// Boolean entitlements the stand-in answers "not held" for every process. Every other key keeps the stand-in's
/// "held" (there is no AMFI to read real entitlements for this query). These are the ones where holding it
/// restricts the holder or changes what kind of process the kernel takes it for, so "everybody has it" is wrong on a
/// real system. The list is a manual pass over the keys in the 27.3 kernel (26C5056a), not Apple's per-program
/// truth: the few programs that really hold one (JavaScriptCore's `jsc` and WebKit's WebContent hold single-jit)
/// lose that hardening here.
pub const AMFI_DENIED_ENTITLEMENTS: &[&str] = &[
    // asked at every exec: one JIT region per process (mmap(MAP_JIT) then fails with EINVAL on the second: V8)
    "com.apple.security.cs.single-jit",
    // asked at every exec: every non-platform thread is queued for an Arcade licence upcall
    "com.apple.developer.arcade-operations",
    // asked at every exec: per-process behaviour only a few programs opt into
    "com.apple.private.no-read-procargs",
    "com.apple.kernel.large-file-virtual-addressing",
    "com.apple.developer.kernel.extended-virtual-addressing",
    // exception ports and personas: the holder is restricted
    "com.apple.security.only-one-exception-port",
    "com.apple.security.fatal-exceptions",
    "com.apple.private.personas.no.inherit",
    "com.apple.private.personas.no.propagate",
    // hardened-process family: opt-in restrictions on the holder
    "com.apple.security.hardened-process",
    "com.apple.developer.hardened-process",
    "com.apple.security.hardened-process.hardened-heap",
    "com.apple.developer.hardened-process.hardened-heap",
    "com.apple.security.hardened-process.containment.ipc",
    "com.apple.security.hardened-process.containment.vm.cow-defeatured",
    "com.apple.security.hardened-process.dyld-ro",
    "com.apple.security.hardened-process.platform-restrictions",
    "com.apple.security.hardened-process.vfs.resolve-flags",
    "com.apple.security.hardened-process.no-guard-objects",
    "com.apple.security.script-restrictions",
    // sanitizer address-space layouts
    "com.apple.security.developer-tools.address-sanitizer",
    "com.apple.security.developer-tools.thread-sanitizer",
    // process kinds: a driver, a browser-engine helper, an app clip, a network extension of some kind
    "com.apple.developer.driverkit",
    "com.apple.private.driverkit.test-driver",
    "com.apple.developer.web-browser-engine.host",
    "com.apple.developer.web-browser-engine.webcontent",
    "com.apple.developer.web-browser-engine.network",
    "com.apple.developer.web-browser-engine.networking",
    "com.apple.developer.web-browser-engine.gpu",
    "com.apple.developer.on-demand-install-capable",
    "com.apple.developer.CaptiveNetworkPlugin",
    "com.apple.developer.media-device-discovery-extension",
    // iOS memory accounting variants
    "com.apple.developer.memory.ios13extended_footprint",
    "com.apple.private.memory.legacy_footprint",
];

/// FNV-1a 64, as `tools/amfi_deny.s` computes it over the key.
pub const fn amfi_key_hash(key: &str) -> u64 {
    let b = key.as_bytes();
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    let mut i = 0;
    while i < b.len() {
        h = (h ^ b[i] as u64).wrapping_mul(0x100_0000_01b3);
        i += 1;
    }
    h
}

/// Writes the AMFI interface stand-in (table of 256 pointers to `xor eax, eax; ret`, plus the boolean entitlement
/// query with its two lists at slot `0x1c8`, the validation-category setter at slot `0x1a8` and XML entitlement
/// lookup at slot `0x1e8`) into a 4 KiB page.
///
/// `ext` = the kernel addresses for the slot-`0x1e8` stub (`AMFI_SYMS` for 27.3); `None` gives the plain table (every
/// slot `xor eax, eax; ret`). Never hand one kernel's addresses to another: the stub then calls into the void.
pub fn write_amfi_standin(buf: &mut [u8], va: u64, ext: Option<&AmfiSyms>) {
    assert!(buf.len() >= 0x1000);
    buf[..0x1000].fill(0);
    let stub_va = va + 0x800;
    let code: [u8; 3] = [0x31, 0xc0, 0xc3];
    buf[0x800..0x800 + code.len()].copy_from_slice(&code);
    for i in 0..(0x800 / 8) {
        buf[i * 8..i * 8 + 8].copy_from_slice(&stub_va.to_le_bytes());
    }
    // the boolean entitlement query: "held" for every key but the listed ones
    let keys = AMFI_ASKED_ENTITLEMENTS.len() + AMFI_DENIED_ENTITLEMENTS.len();
    assert!(AMFI_DENY_TABLES_OFF + (keys + 2) * 8 <= 0x1000, "amfi entitlement tables do not fit the page");
    buf[AMFI_DENY_OFF..AMFI_DENY_OFF + AMFI_DENY_CODE.len()].copy_from_slice(&AMFI_DENY_CODE);
    let mut at = AMFI_DENY_TABLES_OFF;
    for list in [AMFI_ASKED_ENTITLEMENTS, AMFI_DENIED_ENTITLEMENTS] {
        for key in list {
            let h = amfi_key_hash(key);
            assert!(h != 0);
            buf[at..at + 8].copy_from_slice(&h.to_le_bytes());
            at += 8;
        }
        at += 8; // the terminating zero
    }
    let deny_va = va + AMFI_DENY_OFF as u64;
    buf[AMFI_QUERY_BOOL_SLOT * 8..AMFI_QUERY_BOOL_SLOT * 8 + 8].copy_from_slice(&deny_va.to_le_bytes());
    let Some(syms) = ext else {
        return;
    };
    let code = &mut buf[AMFI_COPY_ENTITLEMENT_OFF..AMFI_COPY_ENTITLEMENT_OFF + AMFI_COPY_ENTITLEMENT_CODE.len()];
    code.copy_from_slice(&AMFI_COPY_ENTITLEMENT_CODE);
    for at in [0x4b, 0xe8] {
        code[at..at + 8].copy_from_slice(&syms.kalloc_data.to_le_bytes());
    }
    for (at, a) in amfi_copy_entitlement_addrs(syms) {
        let d = a.wrapping_sub(syms.kalloc_data) as i64;
        assert!(i32::try_from(d).is_ok(), "amfi stub: {a:#x} out of disp32 range");
        code[at..at + 4].copy_from_slice(&(d as i32).to_le_bytes());
    }
    buf[AMFI_VALIDATION_CAT_OFF..AMFI_VALIDATION_CAT_OFF + AMFI_VALIDATION_CAT_CODE.len()]
        .copy_from_slice(&AMFI_VALIDATION_CAT_CODE);
    let copy_va = va + AMFI_COPY_ENTITLEMENT_OFF as u64;
    buf[AMFI_COPY_ENTITLEMENT_SLOT * 8..AMFI_COPY_ENTITLEMENT_SLOT * 8 + 8]
        .copy_from_slice(&copy_va.to_le_bytes());
    buf[AMFI_DENY_TABLES_OFF - 16..AMFI_DENY_TABLES_OFF - 8].copy_from_slice(&copy_va.to_le_bytes());
    buf[AMFI_DENY_TABLES_OFF - 8..AMFI_DENY_TABLES_OFF].copy_from_slice(&syms.os_boolean_true.to_le_bytes());
    let val_cat_va = va + AMFI_VALIDATION_CAT_OFF as u64;
    buf[AMFI_VALIDATION_CAT_SLOT * 8..AMFI_VALIDATION_CAT_SLOT * 8 + 8]
        .copy_from_slice(&val_cat_va.to_le_bytes());
}

/// Builds a copy of the UEFI system table with `RuntimeServices` replaced by `rt_va` and updated CRC-32.
pub fn build_fake_system_table(
    src_st: &[u8],
    cfg_table: &[u8],
    at: u64,
    rt_va: u64,
) -> Vec<u8> {
    let mut out = vec![0u8; 0x2000];
    if src_st.len() < 120 {
        return out;
    }
    let hs = (rd32(src_st, 12) as usize).min(0x100).min(src_st.len());
    out[..hs].copy_from_slice(&src_st[..hs]);
    let bytes = cfg_table.len().min(0x800);
    let count = bytes / 24;
    let copy_bytes = count * 24;
    out[0x800..0x800 + copy_bytes].copy_from_slice(&cfg_table[..copy_bytes]);
    out[88..96].copy_from_slice(&rt_va.to_le_bytes());
    out[104..112].copy_from_slice(&(count as u64).to_le_bytes());
    out[112..120].copy_from_slice(&(at + 0x800).to_le_bytes());
    out[16..20].copy_from_slice(&0u32.to_le_bytes());
    let c = crc32(&out[..hs]);
    out[16..20].copy_from_slice(&c.to_le_bytes());
    out
}

/// Initializes a 4 KiB x86-64 `boot_args` page before boot services exit.
pub fn init_boot_args(
    args: &str,
    dt_pa: u64,
    dt_len: u32,
    kaddr: u64,
    ksize: u32,
    kc_va: u64,
    est_pa: u64,
) -> Vec<u8> {
    let mut ba = vec![0u8; 4096];
    ba[0..2].copy_from_slice(&1u16.to_le_bytes());
    ba[2..4].copy_from_slice(&2u16.to_le_bytes());
    ba[4] = 64;
    // kBootArgsFlagBlackBg, as boot.efi sets it on current Macs: when Apple's framebuffer driver takes the display
    // it redraws the boot logo from these flags, black on grey without it
    ba[6..8].copy_from_slice(&(1u16 << 6).to_le_bytes());
    let cl = args.as_bytes();
    let n = cl.len().min(1023);
    ba[8..8 + n].copy_from_slice(&cl[..n]);
    ba[1072..1076].copy_from_slice(&(dt_pa as u32).to_le_bytes());
    ba[1076..1080].copy_from_slice(&dt_len.to_le_bytes());
    ba[1080..1084].copy_from_slice(&(kaddr as u32).to_le_bytes());
    ba[1084..1088].copy_from_slice(&ksize.to_le_bytes());
    ba[1152..1160].copy_from_slice(&100_000_000u64.to_le_bytes());
    ba[1256..1264].copy_from_slice(&kc_va.to_le_bytes());
    ba[1104..1108].copy_from_slice(&(est_pa as u32).to_le_bytes());
    ba
}

/// GOP's frame_buffer() panics in BltOnly mode. Use the same zero base as a missing framebuffer.
pub fn gop_framebuffer_base(blt_only: bool, read_base: impl FnOnce() -> u64) -> u64 {
    if blt_only {
        return 0;
    }
    read_base()
}

/// Writes UEFI GOP framebuffer parameters into `boot_args.Video` (64-bit base, at 1192) and, when the
/// framebuffer is below 4 GiB, also into the legacy `VideoV1` (32-bit base, at 1048).
/// PE_init_platform takes `Video` whenever its v_baseAddr (1240) is nonzero, else `VideoV1`.
pub fn set_boot_args_video(
    ba: &mut [u8],
    fb: u64,
    stride_pixels: u32,
    width: u32,
    height: u32,
    verbose: bool,
) -> bool {
    if ba.len() < 1248 || fb == 0 {
        return false;
    }
    let disp: u32 = if verbose { 2 } else { 1 };
    let row = stride_pixels * 4;
    if fb < 0x1_0000_0000 {
        ba[1048..1052].copy_from_slice(&(fb as u32).to_le_bytes());
        ba[1052..1056].copy_from_slice(&disp.to_le_bytes());
        ba[1056..1060].copy_from_slice(&row.to_le_bytes());
        ba[1060..1064].copy_from_slice(&width.to_le_bytes());
        ba[1064..1068].copy_from_slice(&height.to_le_bytes());
        ba[1068..1072].copy_from_slice(&32u32.to_le_bytes());
    }
    ba[1192..1196].copy_from_slice(&disp.to_le_bytes());
    ba[1196..1200].copy_from_slice(&row.to_le_bytes());
    ba[1200..1204].copy_from_slice(&width.to_le_bytes());
    ba[1204..1208].copy_from_slice(&height.to_le_bytes());
    ba[1208..1212].copy_from_slice(&32u32.to_le_bytes());
    ba[1212] = 0; // v_rotate
    ba[1240..1248].copy_from_slice(&fb.to_le_bytes());
    true
}

/// How many bytes of the buffer `exit_boot_services` returns hold memory map descriptors, at most `cap`.
///
/// The buffer is `map_size` bytes of descriptors plus room for a few more the firmware may need for itself, and
/// `MemoryMapOwned::buffer()` returns all of it. That tail is never initialised: pool memory that OVMF zeroes but
/// real firmware leaves with stale data. The kernel walks `MemoryMapSize / DescriptorSize` descriptors and takes
/// every one with a usable type as free memory. On a Dell OptiPlex 9020 (16 GB) it counted 41 GB, with phantom
/// regions over the real ones above 8 GB: `pmap_next_page_hi` took the early kernel pages from a phantom region,
/// the real one still listed them as free and `vm_free_delayed_pages` panicked on the first ("pmap_recycle_page:
/// page 0x3f5b79000 is referenced"). Only `map_size` bytes are real.
pub fn efi_memory_map_len(buffer_len: usize, map_size: usize, cap: usize) -> usize {
    map_size.min(buffer_len).min(cap)
}

/// Sorts UEFI memory map descriptors by physical start address and clears `EFI_MEMORY_RUNTIME`.
pub fn prepare_efi_memory_map(raw: &mut [u8], desc_size: usize) {
    if desc_size < 40 || desc_size > 128 {
        return;
    }
    let n = raw.len() / desc_size;
    let mut tmp = [0u8; 128];
    for i in 1..n {
        let mut j = i;
        while j > 0 {
            let a_off = (j - 1) * desc_size;
            let b_off = j * desc_size;
            let ka = u64::from_le_bytes(raw[a_off + 8..a_off + 16].try_into().unwrap());
            let kb = u64::from_le_bytes(raw[b_off + 8..b_off + 16].try_into().unwrap());
            if ka > kb {
                tmp[..desc_size].copy_from_slice(&raw[a_off..a_off + desc_size]);
                raw.copy_within(b_off..b_off + desc_size, a_off);
                raw[b_off..b_off + desc_size].copy_from_slice(&tmp[..desc_size]);
                j -= 1;
            } else {
                break;
            }
        }
    }
    let mut o = 0usize;
    while o + 40 <= raw.len() {
        let mut attr = u64::from_le_bytes(raw[o + 32..o + 40].try_into().unwrap());
        attr &= !(1u64 << 63);
        raw[o + 32..o + 40].copy_from_slice(&attr.to_le_bytes());
        o += desc_size;
    }
}

/// Patches the finalized EFI memory map metadata and total physical memory into `boot_args`.
pub fn finalize_boot_args_mmap(
    ba: &mut [u8],
    mmap_pa: u32,
    mmap_len: u32,
    desc_size: u32,
    desc_version: u32,
    phys_mem: u64,
) {
    ba[1032..1036].copy_from_slice(&mmap_pa.to_le_bytes());
    ba[1036..1040].copy_from_slice(&mmap_len.to_le_bytes());
    ba[1040..1044].copy_from_slice(&desc_size.to_le_bytes());
    ba[1044..1048].copy_from_slice(&desc_version.to_le_bytes());
    ba[1144..1152].copy_from_slice(&phys_mem.to_le_bytes());
}

/// Populates 7 pages (PML4, PDPT, 4x PD for 4 GiB 2 MiB identity pages, plus 32-bit GDT & GDTR).
pub fn write_identity_tables_and_gdt(buf: &mut [u8], tables_pa: u64) {
    assert!(buf.len() >= 7 * 4096);
    buf[..7 * 4096].fill(0);
    let write_u64 = |b: &mut [u8], off: usize, v: u64| {
        b[off..off + 8].copy_from_slice(&v.to_le_bytes());
    };
    write_u64(buf, 0, (tables_pa + 4096) | 3);
    for g in 0..4u64 {
        write_u64(buf, 4096 + g as usize * 8, (tables_pa + 8192 + g * 4096) | 3);
        let pd_off = 8192 + g as usize * 4096;
        for i in 0..512u64 {
            write_u64(
                buf,
                pd_off + i as usize * 8,
                (g * 0x4000_0000 + i * 0x20_0000) | 0x83,
            );
        }
    }
    let gdt_off = 6 * 4096;
    write_u64(buf, gdt_off, 0);
    write_u64(buf, gdt_off + 8, 0x00cf_9a00_0000_ffff);
    write_u64(buf, gdt_off + 16, 0x00cf_9200_0000_ffff);
    let gdtr_off = gdt_off + 0x40;
    buf[gdtr_off..gdtr_off + 2].copy_from_slice(&23u16.to_le_bytes());
    write_u64(buf, gdtr_off + 2, tables_pa + gdt_off as u64);
}

/// The kernel's msgbuf ring in write order (oldest first, from `bufx`), without NUL bytes.
pub fn ring_text(buf: &[u8], bufx: usize) -> Vec<u8> {
    let x = bufx.min(buf.len());
    buf[x..].iter().chain(&buf[..x]).copied().filter(|&b| b != 0).collect()
}

/// Resolution from `\anathema\xgop`, e.g. "1440x900" (whitespace and a capital X allowed).
pub fn parse_gop_mode(s: &str) -> Option<(usize, usize)> {
    let (w, h) = s.trim().split_once(['x', 'X'])?;
    Some((w.trim().parse().ok()?, h.trim().parse().ok()?))
}
