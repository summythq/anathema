use crate::macho::KBASE;
use alloc::vec::Vec;

pub struct Patch {
    pub va: u64,
    pub expect: &'static [u8],
    pub replace: &'static [u8],
    pub why: &'static str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PatchOutcome {
    Applied,
    /// the site already holds `replace` (the xkernel was patched the same way on disk)
    AlreadyApplied,
    SkippedBytesDiffer,
    OutOfBounds,
}

pub const CP_PA: u64 = 0xc4_da00;
pub const CP_INIT_PA: u64 = 0x39_e3d0;
pub const CP_TEXT_INIT_PA: u64 = 0x39_e330;

pub const CP2_PA: u64 = 0xc4_dc40;
pub const VM_MAP_EXEC_PA: u64 = 0x35_1e80;
pub const FIXED_LOCATOR_PA: u64 = 0x34_43d0;

pub const LOAD_INIT_PA: u64 = 0x7e_7bc0;

pub const AMD_CAVE_PA: u64 = 0xc4_dc00;
pub const CPUID_FAMILY_PA: u64 = 0x10b_f14c;
pub const CPUID_MODEL_PA: u64 = 0x10b_f14d;
pub const CPUID_STEPPING_PA: u64 = 0x10b_f150;
pub const AMD_SITE_PA: u64 = 0x3e_7ca5;
pub const AMD_BACK_PA: u64 = 0x3e_7cae;

pub const TSC_RATIO_SITE_PA: u64 = 0x40_3d8d;

// _gIOPlatformUUIDAndSerialDone, set by the loader (main.rs)
pub const PLATFORM_UUID_DONE_PA: u64 = 0x10_536e0;

// the early-boot marker caves (xmark.bin) write a few counter bytes here: one page below the log area, outside
// kernel and kext collection (0x400_0000 lies inside a kext collection over 32 MiB, which starts at 0x200_0000)
pub const LOG_PA: u64 = LOG_AREA_PA - 0x1000;
pub const MARKER_MAGIC: u32 = 0x4b52_414d;
// macOS 27.3, xnu-13432.61.2 RELEASE_X86_64: `struct msgbuf msgbuf` (magic, size, bufx, bufr, bufc) and
// `debug_buf_base`/`debug_buf_ptr` (panic text) sit at fixed places in the kernel's __DATA, and so do the
// buffers they point to, so the next loader start can read the previous run's log out of RAM.
pub const MSGBUF_PA: u64 = 0xe9_0ee8;
pub const MSG_MAGIC: u32 = 0x06_3061;
pub const DEBUG_BUF_BASE_PA: u64 = 0xe9_ab48;
// initial value of debug_buf_base and debug_buf_ptr in the 27.3 kernel file: &debug_buf + 0x38
pub const DEBUG_BUF_INIT_VA: u64 = 0xffff_ff80_00ea_3d28;
// the loader points both buffers at this area instead (and reports it as part of the kernel image), away from
// the static ones that firmware reuses while it starts again. layout: 4 KB header with LOG_AREA_MAGIC, the
// msgbuf ring, then the panic buffer.
// It must lie behind the end of the kext collection (xkc.bin loads at 0x200_0000; a collection with extra GPU and
// wifi kexts reaches 0x42b_0000): when the collection reaches the area, the loader leaves the whole area off.
pub const LOG_AREA_PA: u64 = 0x600_0000;
pub const LOG_AREA_MAGIC: &[u8; 8] = b"ANXLOG01";
pub const LOG_RING_LEN: u64 = 0x8_0000;
pub const LOG_PANIC_LEN: u64 = 0x4000;
// kprintf text (what a serial port would show), a power-of-two ring; its byte count sits at header + 8
pub const LOG_SERIAL_LEN: u64 = 0x4_0000;
// header: magic, counters, checkpoint ring and trampolines (see report.rs), then the three text buffers
pub const LOG_HDR_LEN: u64 = 0x8000;
pub const LOG_AREA_LEN: u64 = LOG_HDR_LEN + LOG_RING_LEN + LOG_PANIC_LEN + LOG_SERIAL_LEN;
// kprintf passes PE_kputc to _doprnt with `mov PE_kputc(%rip), %rdx`; the loader makes it `lea cave(%rip), %rdx`
pub const KPUTC_SITE_PA: u64 = 0xab_fabb;
pub const KPUTC_SITE_BYTES: [u8; 7] = [0x48, 0x8b, 0x15, 0xce, 0xce, 0x59, 0x00];
pub const PE_KPUTC_PA: u64 = 0x105_c990;
// zero padding at the end of __TEXT on 27.3 (0xc4d200..0xc4d700); the loader's other users of that page start
// at 0xc4d700
pub const KPUTC_CAVE_PA: u64 = 0xc4_d200;

// applied only when \\anathema\\xpatch-amd exists or on AuthenticAMD CPUs: the kernel's cpu
// identification refuses anything that is not an intel cpu ("Unsupported CPU" in cpuid_set_info).
pub const AMD_PATCHES: &[Patch] = &[
    Patch {
        va: 0xffff_ff80_003e_7c9b,
        expect: &[0x0f, 0x85, 0x04, 0x03, 0x00, 0x00],
        replace: &[0x90, 0x90, 0x90, 0x90, 0x90, 0x90],
        why: "cpuid_set_info vendor check",
    },
    // the cache line size comes from intel's cpuid leaf 4, which amd cpus don't have: use 64
    Patch {
        va: 0xffff_ff80_003e_8967,
        expect: &[0x8b, 0x5d, 0xbc, 0x85, 0xdb, 0x75, 0x0b, 0x8b, 0x5d, 0xb8, 0x85, 0xdb],
        replace: &[0xbb, 0x40, 0x00, 0x00, 0x00, 0xeb, 0x0b, 0x90, 0x90, 0x90, 0x90, 0x90],
        why: "cpuid cache line size fallback",
    },
    Patch {
        va: 0xffff_ff80_003e_8200,
        expect: &[0x55],
        replace: &[0xc3],
        why: "cpuid mitigation setup uses intel only tsx/spec ctrl msrs, return at once",
    },
    Patch {
        va: 0xffffff800041e020,
        expect: &[0x55],
        replace: &[0xc3],
        why: "xcpm_bootstrap: intel xcpm power management (rapl, hwp, tsc deadline msrs) does not exist on amd, return at once",
    },
    Patch {
        va: 0xffffff800041eb00,
        expect: &[0x55],
        replace: &[0xc3],
        why: "xcpm_init: intel xcpm power management (rapl, hwp, tsc deadline msrs) does not exist on amd, return at once",
    },
    Patch {
        va: 0xffffff8000403b19,
        expect: &[0xb9, 0x98, 0x01, 0x00, 0x00, 0x0f, 0x32],
        replace: &[0x31, 0xc0, 0x31, 0xd2, 0x90, 0x90, 0x90],
        why: "tsc_init: rdmsr 0x198 is intel only and faults on amd, return zero (tsc ratio is patched in separately)",
    },
    Patch {
        va: 0xffffff8000403b55,
        expect: &[0xb9, 0x94, 0x01, 0x00, 0x00, 0x0f, 0x32],
        replace: &[0x31, 0xc0, 0x31, 0xd2, 0x90, 0x90, 0x90],
        why: "tsc_init: rdmsr 0x194 is intel only and faults on amd, return zero (tsc ratio is patched in separately)",
    },
    Patch {
        va: 0xffffff8000403b5e,
        expect: &[0xb9, 0xce, 0x00, 0x00, 0x00, 0x0f, 0x32],
        replace: &[0x31, 0xc0, 0x31, 0xd2, 0x90, 0x90, 0x90],
        why: "tsc_init: rdmsr 0xce is intel only and faults on amd, return zero (tsc ratio is patched in separately)",
    },
    Patch {
        va: 0xffffff80003e59c4,
        expect: &[0x0f, 0x30],
        replace: &[0x66, 0x90],
        why: "cpu_syscall_init: wrmsr 0x174 SYSENTER_CS faults on amd (64 bit sysenter address), unused on x86_64",
    },
    Patch {
        va: 0xffffff80003e59fe,
        expect: &[0x0f, 0x30],
        replace: &[0x66, 0x90],
        why: "cpu_syscall_init: wrmsr 0x176 SYSENTER_EIP faults on amd (64 bit sysenter address), unused on x86_64",
    },
    Patch {
        va: 0xffffff80003e5a1b,
        expect: &[0x0f, 0x30],
        replace: &[0x66, 0x90],
        why: "cpu_syscall_init: wrmsr 0x175 SYSENTER_ESP faults on amd (64 bit sysenter address), unused on x86_64",
    },
    Patch {
        va: 0xffffff80004043fc,
        expect: &[0xb9, 0xa0, 0x01, 0x00, 0x00, 0x0f, 0x32],
        replace: &[0x66, 0x90, 0x66, 0x90, 0x66, 0x90, 0x90],
        why: "commpage_populate: remove rdmsr 0x1a0 (amd_vanilla)",
    },
    Patch {
        va: 0xffffff80003e89e3,
        expect: &[0xb8, 0x04, 0x00, 0x00, 0x00, 0x44, 0x89, 0xf1, 0x44, 0x89],
        replace: &[0xb8, 0x1d, 0x00, 0x00, 0x80, 0x44, 0x89, 0xf1, 0x44, 0x89],
        why: "cpuid_set_cache_info: use leaf 0x8000001d instead of 4 (amd_vanilla)",
    },
    Patch {
        va: 0xffffff80003e6ec5,
        expect: &[0xb9, 0x8b, 0x00, 0x00, 0x00, 0x31, 0xc0, 0x31, 0xd2, 0x0f, 0x30],
        replace: &[0x66, 0x90, 0x66, 0x90, 0x66, 0x90, 0x66, 0x90, 0x66, 0x90, 0x90],
        why: "cpuid_set_generic_info: remove wrmsr 0x8b (amd_vanilla)",
    },
    Patch {
        va: 0xffffff80003e6f0d,
        expect: &[0xb9, 0x8b, 0x00, 0x00, 0x00, 0x0f, 0x32],
        replace: &[0xba, 0xba, 0x00, 0x00, 0x00, 0x66, 0x90],
        why: "cpuid_set_generic_info: rdmsr 0x8b -> constant (amd_vanilla)",
    },
    Patch {
        va: 0xffffff80003e6f85,
        expect: &[0xb9, 0x17, 0x00, 0x00, 0x00, 0x0f, 0x32, 0xc1, 0xea, 0x12, 0x80, 0xe2, 0x07],
        replace: &[0xb2, 0x01, 0x66, 0x0f, 0x1f, 0x84, 0x00, 0x00, 0x00, 0x00, 0x00, 0x66, 0x90],
        why: "cpuid_set_generic_info: platform id flag = 1 (amd_vanilla)",
    },
    Patch {
        va: 0xffffff80003e72c4,
        expect: &[0x00, 0x05, 0x0f, 0x82],
        replace: &[0x00, 0x00, 0x0f, 0x82],
        why: "cpuid_set_generic_info: allow leaf 7 (amd_vanilla)",
    },
    Patch {
        va: 0xffffff80003e7ca5,
        expect: &[0x80, 0x3d, 0xa0, 0x74, 0xcd, 0x00, 0x06, 0x75],
        replace: &[0xba, 0xbc, 0x4f, 0xea, 0x78, 0x31, 0xdb, 0xeb],
        why: "cpuid_set_cpufamily: force PENRYN (amd_vanilla)",
    },
    Patch {
        va: 0xffffff80003f28b4,
        expect: &[0xb9, 0x99, 0x01, 0x00, 0x00, 0x0f, 0x32, 0x48, 0xc1, 0xe2, 0x20, 0x89, 0xc6, 0x48, 0x09, 0xd6, 0xb9, 0x98, 0x01, 0x00, 0x00, 0x0f, 0x32, 0x48, 0xc1, 0xe2, 0x20, 0x89, 0xc0, 0x48, 0x09, 0xc2, 0xbf, 0x58, 0x02, 0x31, 0x05, 0x31, 0xc9, 0x45, 0x31, 0xc0],
        replace: &[0x66, 0x0f, 0x1f, 0x84, 0x00, 0x00, 0x00, 0x00, 0x00, 0x66, 0x0f, 0x1f, 0x84, 0x00, 0x00, 0x00, 0x00, 0x00, 0x66, 0x0f, 0x1f, 0x84, 0x00, 0x00, 0x00, 0x00, 0x00, 0x66, 0x0f, 0x1f, 0x84, 0x00, 0x00, 0x00, 0x00, 0x00, 0x66, 0x0f, 0x1f, 0x44, 0x00, 0x00],
        why: "i386_vm_init: remove 3 rdmsr (amd_vanilla)",
    },
    Patch {
        va: 0xffffff8000b0b54b,
        expect: &[0xb9, 0x99, 0x01, 0x00, 0x00, 0x0f, 0x32, 0x48, 0xc1, 0xe2, 0x20, 0x89, 0xc6, 0x48, 0x09, 0xd6, 0xb9, 0x98, 0x01, 0x00, 0x00, 0x0f, 0x32, 0x48, 0xc1, 0xe2, 0x20, 0x89, 0xc0, 0x48, 0x09, 0xc2, 0xbf, 0x58, 0x02, 0x31, 0x05, 0x31, 0xc9, 0x45, 0x31, 0xc0],
        replace: &[0x66, 0x0f, 0x1f, 0x84, 0x00, 0x00, 0x00, 0x00, 0x00, 0x66, 0x0f, 0x1f, 0x84, 0x00, 0x00, 0x00, 0x00, 0x00, 0x66, 0x0f, 0x1f, 0x84, 0x00, 0x00, 0x00, 0x00, 0x00, 0x66, 0x0f, 0x1f, 0x84, 0x00, 0x00, 0x00, 0x00, 0x00, 0x66, 0x0f, 0x1f, 0x44, 0x00, 0x00],
        why: "i386_init: remove 3 rdmsr (amd_vanilla)",
    },
    Patch {
        va: 0xffffff8000b0ba2b,
        expect: &[0xb9, 0x99, 0x01, 0x00, 0x00, 0x0f, 0x32, 0x48, 0xc1, 0xe2, 0x20, 0x89, 0xc6, 0x48, 0x09, 0xd6, 0xb9, 0x98, 0x01, 0x00, 0x00, 0x0f, 0x32, 0x48, 0xc1, 0xe2, 0x20, 0x89, 0xc0, 0x48, 0x09, 0xc2, 0xbf, 0x58, 0x02, 0x31, 0x05, 0x31, 0xc9, 0x45, 0x31, 0xc0],
        replace: &[0x66, 0x0f, 0x1f, 0x84, 0x00, 0x00, 0x00, 0x00, 0x00, 0x66, 0x0f, 0x1f, 0x84, 0x00, 0x00, 0x00, 0x00, 0x00, 0x66, 0x0f, 0x1f, 0x84, 0x00, 0x00, 0x00, 0x00, 0x00, 0x66, 0x0f, 0x1f, 0x84, 0x00, 0x00, 0x00, 0x00, 0x00, 0x66, 0x0f, 0x1f, 0x44, 0x00, 0x00],
        why: "i386_init: remove 3 rdmsr #2 (amd_vanilla)",
    },
    Patch {
        va: 0xffffff800040885a,
        expect: &[0x25, 0xfc, 0x00, 0x00, 0x00, 0x83, 0xf8, 0x13],
        replace: &[0x25, 0xfc, 0x00, 0x00, 0x00, 0x0f, 0x1f, 0x00],
        why: "remove version check and panic (amd_vanilla)",
    },
    Patch {
        va: 0xffffff80004100ba,
        expect: &[0x89, 0xc0, 0x81, 0xe2, 0xff, 0xff, 0x00, 0xff, 0x81, 0xca, 0x00, 0x00, 0x01, 0x00, 0x0f, 0x30],
        replace: &[0x89, 0xc0, 0xb8, 0x06, 0x01, 0x07, 0x00, 0xba, 0x06, 0x01, 0x07, 0x00, 0x0f, 0x30, 0x90, 0x90],
        why: "mtrr_update_action: fix PAT (amd_vanilla)",
    },
    Patch {
        va: 0xffffff800041074a,
        expect: &[0x89, 0xc0, 0x81, 0xe2, 0xff, 0xff, 0x00, 0xff, 0x81, 0xca, 0x00, 0x00, 0x01, 0x00, 0x0f, 0x30],
        replace: &[0x89, 0xc0, 0xb8, 0x06, 0x01, 0x07, 0x00, 0xba, 0x06, 0x01, 0x07, 0x00, 0x0f, 0x30, 0x90, 0x90],
        why: "mtrr_update_action: fix PAT #2 (amd_vanilla)",
    },
    // serial_init takes any address that keeps a value for a uart. 0xfe034000 is the debug uart of intel's chipsets; on
    // a Lenovo 83JN (Krackan) something unknown there keeps it, and got every kprintf character. `mmio_uart=` still works
    Patch {
        va: 0xffff_ff80_00ab_feaa,
        expect: &[0xbb, 0x00, 0x40, 0x03, 0xfe],
        replace: &[0xe9, 0xe9, 0x00, 0x00, 0x00],
        why: "serial_init: go straight to com1, the fixed addresses of intel's lpss uart are something else on amd",
    },
];

/// What the AMD kernel is told about the processor. Intel's MSR_CORE_THREAD_COUNT and CPUID leaf 4 don't exist on
/// AMD, so the loader reads AMD's own leaves and writes the answers into the kernel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AmdTopology {
    /// physical cores in the package
    pub cores: u32,
    /// logical processors in the package
    pub threads: u32,
    /// logical processors sharing one last level cache
    pub llc_threads: u32,
}

impl AmdTopology {
    /// one core, one thread: every logical processor looks like its own package (\\anathema\\xamdflat)
    pub const FLAT: AmdTopology = AmdTopology { cores: 1, threads: 1, llc_threads: 1 };
}

/// Makes the counts consistent, so that none of the kernel's divisions can give zero.
/// `threads`: CPUID 80000008 ECX[7:0]+1. `per_core`: 8000001E EBX[15:8]+1. `llc`: 8000001D EAX[25:14]+1 of the
/// highest cache level.
pub fn amd_topology(threads: u32, per_core: u32, llc: u32) -> AmdTopology {
    let threads = threads.max(1);
    let per_core = if threads % per_core.max(1) == 0 { per_core.max(1) } else { 1 };
    let llc = llc.clamp(1, threads);
    let llc_threads = if threads % llc == 0 && llc % per_core == 0 { llc } else { threads };
    AmdTopology { cores: threads / per_core, threads, llc_threads }
}

/// A patch whose replacement is made at boot.
pub struct DynPatch {
    pub va: u64,
    pub expect: &'static [u8],
    pub replace: Vec<u8>,
    pub why: &'static str,
}

fn mov_imm(op: u8, value: u32, tail: &[u8]) -> Vec<u8> {
    let mut v = Vec::with_capacity(5 + tail.len());
    v.push(op);
    v.extend_from_slice(&value.to_le_bytes());
    v.extend_from_slice(tail);
    v
}

/// The 27.3 (KDK 26C60) sites that take the processor's core and thread counts. AMD processors only.
pub fn amd_topology_patches(t: &AmdTopology) -> Vec<DynPatch> {
    // `mov $0x35,%ecx; rdmsr; or %eax,%edx` becomes `mov $count,%eax; test %eax,%eax`
    const MSR: &[u8] = &[0xb9, 0x35, 0x00, 0x00, 0x00, 0x0f, 0x32, 0x09, 0xc2];
    let count = t.cores << 16 | t.threads;
    let msr = |va| DynPatch {
        va,
        expect: MSR,
        replace: mov_imm(0xb8, count, &[0x85, 0xc0, 0x66, 0x90]),
        why: "cpuid_set_info: core and thread count (msr 0x35 is intel only)",
    };
    let llc = |va, expect| DynPatch {
        va,
        expect,
        replace: mov_imm(0xb9, t.llc_threads, &[0x90]),
        why: "cpu_thread_alloc: threads sharing the last level cache",
    };
    alloc::vec![
        msr(0xffff_ff80_003e_7e84),
        msr(0xffff_ff80_003e_7ea0),
        DynPatch {
            va: 0xffff_ff80_003e_8a35,
            expect: &[0xc1, 0xea, 0x1a, 0xff, 0xc2],
            replace: mov_imm(0xba, t.cores, &[]),
            why: "cpuid_set_cache_info: cores per package (leaf 0x8000001d has no core count)",
        },
        llc(0xffff_ff80_003e_a4ee, &[0x8b, 0x88, 0xdc, 0x00, 0x00, 0x00]),
        llc(0xffff_ff80_003e_a502, &[0x8b, 0x88, 0xe0, 0x00, 0x00, 0x00]),
        DynPatch {
            va: 0xffff_ff80_003e_a5c2,
            expect: &[0x41, 0x8b, 0x86, 0xcc, 0x00, 0x00, 0x00],
            replace: mov_imm(0xb8, t.threads, &[0x66, 0x90]),
            why: "cpu_thread_alloc: logical processors per package (cpuid's figure can be an id range)",
        },
        // apic ids have gaps on parts with several core complexes, which the check takes for extra processors
        DynPatch {
            va: 0xffff_ff80_003e_b9f0,
            expect: &[0x55],
            replace: alloc::vec![0xc3],
            why: "x86_validate_topology: return at once (amd_vanilla)",
        },
    ]
}

// used only when no corecrypto image (xkc.bin) is staged
pub const NOKEXT_PATCHES: &[Patch] = &[Patch {
    va: 0xffff_ff80_00b0_c73d,
    expect: &[0x55, 0x48, 0x89, 0xe5],
    replace: &[0xc3, 0x90, 0x90, 0x90],
    why: "skip exe boothash salt check (no corecrypto image)",
}];

// always applied, before KEXTD_BUSY_PATCHES (the platform uuid patch rewrites the code around that site and
// keeps its bytes). recovered from the loader on rift's stick (2026-11-28 build), not yet in the repo.
pub const AMFI_STANDIN_PATCHES: &[Patch] = &[
    Patch {
        va: 0xffffff80008a9ee9,
        expect: &[0x0f, 0x84, 0x9a, 0x0c, 0x00, 0x00],
        replace: &[0x90, 0x90, 0x90, 0x90, 0x90, 0x90],
        why: "shared_region_map_and_slide_setup: map a shared cache whose file lacks the SF_RESTRICTED flag. nothing here sets SIP file flags, the root is unpacked from a tar",
    },
    Patch {
        va: 0xffffff80007c05db,
        expect: &[0x31, 0xd2, 0x40, 0xf6, 0xc6, 0x08, 0x74, 0x18, 0x8b, 0x80, 0x98, 0x04, 0x00, 0x00, 0x89, 0xc6, 0x81, 0xe6, 0xff, 0x1f, 0x00, 0x00, 0x89, 0xf2, 0x83, 0xca, 0x08, 0xa8, 0x11, 0x0f, 0x44, 0xd6],
        replace: &[0xba, 0x02, 0x00, 0x00, 0x00, 0x90, 0x90, 0x90, 0x90, 0x90, 0x90, 0x90, 0x90, 0x90, 0x90, 0x90, 0x90, 0x90, 0x90, 0x90, 0x90, 0x90, 0x90, 0x90, 0x90, 0x90, 0x90, 0x90, 0x90, 0x90, 0x90, 0x90],
        why: "csrctl: programs are told allow-unrestricted-fs, else launchd refuses apple daemons and notifyd crashes. the kernel's own csr checks are unchanged",
    },
    Patch {
        va: 0xffffff80007e6895,
        expect: &[0x0f, 0x83, 0x23, 0x02, 0x00, 0x00],
        replace: &[0x90, 0x90, 0x90, 0x90, 0x90, 0x90],
        why: "exec: never send the code signature upcall to taskgated, same path as when no task access port is set. with the port set every exec waits on it, including taskgated's own",
    },
    Patch {
        va: 0xffffff80007fe1be,
        expect: &[0x81, 0xe2, 0x00, 0x00, 0x00, 0x20, 0x0f, 0x84, 0xf3, 0x03, 0x00, 0x00],
        // the same nopw tools/m27/kpatch_csvalid.py writes into the xkernel (site 0x7fe1c4, _csops+0xa34), so the loader sees it done
        replace: &[0x81, 0xe2, 0x00, 0x00, 0x00, 0x20, 0x66, 0x0f, 0x1f, 0x44, 0x00, 0x00],
        why: "csops: let programs read their own entitlements. nothing marks processes CS_SIGNED without amfi, so every program was told it has none. the kernel still checks the entitlements hash against the code directory, nothing checks the signature itself",
    },
    Patch {
        va: 0xffffff8000a3e465,
        expect: &[0x48, 0x8b, 0x03, 0x48, 0x8d, 0x35, 0x0a, 0x7b, 0x20, 0x00, 0x48, 0x89, 0xdf, 0x4c, 0x89, 0xfa, 0xff, 0x90, 0x68, 0x02, 0x00, 0x00, 0xc6, 0x05, 0x5e, 0x52, 0x61, 0x00, 0x01, 0x49, 0x8b, 0x07, 0x4c, 0x89, 0xff, 0xff, 0x50, 0x28],
        replace: &[0x48, 0x8b, 0x03, 0x48, 0x8d, 0x35, 0x0a, 0x7b, 0x20, 0x00, 0x48, 0x89, 0xdf, 0x4c, 0x89, 0xfa, 0xff, 0x90, 0x68, 0x02, 0x00, 0x00, 0x48, 0x8d, 0x3d, 0xf7, 0x7a, 0x20, 0x00, 0x4c, 0x89, 0xfe, 0xe8, 0x76, 0xd5, 0xfb, 0xff, 0x90],
        why: "platform uuid: publish it as soon as it is made. normally only the nvram driver publishes it, there is none here, so gethostuuid waited forever and the keychain timed out into a reboot",
    },
    Patch {
        va: 0xffffff80009dcb79,
        expect: &[
            0x48, 0x85, 0xc0, 0x74, 0x2c, 0x48, 0x8b, 0x03, 0x48, 0x89, 0xdf, 0x31, 0xf6, 0xff, 0x90, 0xb0,
            0x05, 0x00, 0x00, 0x48, 0x8b, 0x3d, 0x9d, 0x84, 0x70, 0x00, 0x48, 0x8b, 0x07, 0x48, 0x8b, 0x80,
            0x30, 0x06, 0x00, 0x00, 0xbe, 0x01, 0x00, 0x00, 0x00, 0x48, 0x83, 0xc4, 0x08, 0x5b, 0x5d, 0xff,
            0xe0, 0x48, 0x8d, 0x3d, 0xbe, 0xf7, 0x25, 0x00, 0x48, 0x8d, 0x35, 0x7b, 0xf7, 0x25, 0x00, 0xba,
            0xbb, 0x00, 0x00, 0x00, 0x31, 0xc0, 0xe8, 0x98, 0x04, 0x12, 0x00,
        ],
        replace: &[
            0x48, 0x85, 0xc0, 0x90, 0x90, 0xe8, 0x27, 0x00, 0x00, 0x00, 0x90, 0x90, 0x90, 0xff, 0x90, 0xb0,
            0x05, 0x00, 0x00, 0x48, 0x8b, 0x3d, 0x9d, 0x84, 0x70, 0x00, 0x48, 0x8b, 0x07, 0x48, 0x8b, 0x80,
            0x30, 0x06, 0x00, 0x00, 0xbe, 0x01, 0x00, 0x00, 0x00, 0x48, 0x83, 0xc4, 0x08, 0x5b, 0x5d, 0xff,
            0xe0, 0x48, 0x83, 0xec, 0x08, 0x48, 0x89, 0xdf, 0xe8, 0xaa, 0x14, 0x06, 0x00, 0x48, 0x83, 0xc4,
            0x08, 0x48, 0x8b, 0x03, 0x48, 0x89, 0xdf, 0x31, 0xf6, 0xc3, 0xcc,
        ],
        why: "platform uuid: make it before iokit matching starts. nothing in the kernel calls ConfigureIOKit, so the uuid was never made. the unused panic path below holds the call",
    },
    Patch {
        va: 0xffffff8000266e0a,
        expect: &[0xb8, 0x2e, 0x00, 0x00, 0x00],
        replace: &[0xb8, 0x14, 0x00, 0x00, 0x00],
        why: "mach_port_is_connection_for_service: with no sandbox message filter answer 20 (no label) not 46 (not supported), libxpc drops every service check-in on 46. the port origin check this stands for is not done",
    },
    Patch {
        va: 0xffffff80007e6e04,
        expect: &[0xe8, 0x27, 0x19, 0x2e, 0x00],
        replace: &[0x31, 0xc0, 0x90, 0x90, 0x90],
        why: "exec: skip the sandbox jit question asked while the new process is not current yet (the real sandbox panics on that). the answer only picked which discarded entitlement lookups ran, the result is the large-file-virtual-addressing entitlement either way",
    },
    Patch {
        va: 0xffffff8000830067,
        expect: &[0x75, 0x21],
        replace: &[0xeb, 0x21],
        why: "get_lockdown_mode_state: do not sleep until lockdown mode init is done. on x86 that init waits for the IONVRAM resource, there is no nvram driver here, so every caller (getifaddrs in mDNSResponder, so all name lookups) slept forever. the state stays 0 (off)",
    },
    Patch {
        va: 0xffffff800082ff97,
        expect: &[0x75, 0x21],
        replace: &[0xeb, 0x21],
        why: "security.mac.lockdown_mode_state_public sysctl handler: the same wait, inlined. os_lockdown_mode_enabled() in launchd goes through it, so launchd blocked in __sysctl after early boot",
    },
];

// always applied: StartIOKitMatching() ends with getRegistryRoot()->adjustBusy(1), a busy count the kernel
// holds until the kext daemon reports that it finished launching. on this boot that report never comes, so
// the registry root stays busy and every IOKitWaitQuiet caller without a timeout (WindowServer, bluetoothd)
// blocks forever in IOService::waitQuiet. the patch turns the tail call into adjustBusy(0).
pub const KEXTD_BUSY_PATCHES: &[Patch] = &[Patch {
    va: 0xffff_ff80_009d_cb9d,
    expect: &[0xbe, 0x01, 0x00, 0x00, 0x00],
    replace: &[0xbe, 0x00, 0x00, 0x00, 0x00],
    why: "StartIOKitMatching: do not hold the registry root busy waiting for the kext daemon",
}];

// always applied: the nmi and debug entries load cr3 from cpu_shadowtask_cr3 in the per-cpu shadow page. only a switch
// to another address space sets it, so until a cpu has run its first process it is 0 and an nmi there ends in a triple
// fault. the kernel sends nmis to cpus that do not answer (tlb flush and spinlock timeouts), so such a panic early in
// the boot was a reset without a word. pmap_cpu_init now starts it with the kernel's cr3, like cpu_kernel_cr3 beside it.
// the room comes from the lookup of cpu_data_ptr[cpu_number], which is the pointer already in rax.
pub const EARLY_NMI_PATCHES: &[Patch] = &[
    Patch {
        // movslq 0x20(%rax), %rdx; movq (%r14,%rdx,8), %rdx; movq 0x140(%rdx), %rdx; movq %rcx, 0xf0(%rdx)
        // becomes movq 0x140(%rax), %rdx; movq %rcx, 0xf0(%rdx); movq %rcx, 0x100(%rdx); nop
        va: 0xffff_ff80_003d_773e,
        expect: &[0x48, 0x63, 0x50, 0x20, 0x49, 0x8b, 0x14, 0xd6, 0x48, 0x8b, 0x92, 0x40, 0x01, 0x00, 0x00, 0x48, 0x89, 0x8a, 0xf0, 0x00, 0x00, 0x00],
        replace: &[0x48, 0x8b, 0x90, 0x40, 0x01, 0x00, 0x00, 0x48, 0x89, 0x8a, 0xf0, 0x00, 0x00, 0x00, 0x48, 0x89, 0x8a, 0x00, 0x01, 0x00, 0x00, 0x90],
        why: "pmap_bootstrap: give the nmi entry a cr3 before the first process, an nmi early in the boot was a triple fault",
    },
    Patch {
        // the same for the other cpus, with leaq cpu_data_ptr(%rip), %rsi in front of the lookup
        va: 0xffff_ff80_003d_6cd8,
        expect: &[0x48, 0x63, 0x50, 0x20, 0x48, 0x8d, 0x35, 0x7d, 0x43, 0xaa, 0x00, 0x48, 0x8b, 0x14, 0xd6, 0x48, 0x8b, 0x92, 0x40, 0x01, 0x00, 0x00, 0x48, 0x89, 0x8a, 0xf0, 0x00, 0x00, 0x00],
        replace: &[0x48, 0x8b, 0x90, 0x40, 0x01, 0x00, 0x00, 0x48, 0x89, 0x8a, 0xf0, 0x00, 0x00, 0x00, 0x48, 0x89, 0x8a, 0x00, 0x01, 0x00, 0x00, 0x0f, 0x1f, 0x84, 0x00, 0x00, 0x00, 0x00, 0x00],
        why: "pmap_cpu_init: the same for the other cpus",
    },
];

// always applied: work_interval_ctl() asks priv_check_cred(PRIV_WORK_INTERVAL) before creating a work
// interval. the privilege is normally granted by a MAC policy from the caller's entitlements; with the amfi
// stand-in nothing grants it, the call returns EPERM, and WindowServer (which does not check) passes the null
// handle to work_interval_instance_alloc and crashes. the patch replaces that one call with "xor eax, eax".
pub const WORK_INTERVAL_PATCHES: &[Patch] = &[Patch {
    va: 0xffff_ff80_0084_10e2,
    expect: &[0xe8, 0x19, 0x6b, 0xfb, 0xff],
    replace: &[0x31, 0xc0, 0x90, 0x90, 0x90],
    why: "work_interval_ctl: allow creating work intervals without the PRIV_WORK_INTERVAL grant (no amfi to grant it)",
}];

// always applied: without a serial port PE_init_kprintf sends kprintf to the screen, which takes a lock. "TSC sync for
// cpu" is printed while the other processors are held in a rendezvous: if one of them has that lock, the lock times out
// and the kernel panics, this early often as a silent reset. Without the jump PE_kputc stays pal_serial_putc, which
// returns at once when there is no port.
pub const KPRINTF_PATCHES: &[Patch] = &[Patch {
    va: 0xffff_ff80_00b1_566f,
    expect: &[0x85, 0xc0, 0x74, 0xde],
    replace: &[0x85, 0xc0, 0x90, 0x90],
    why: "PE_init_kprintf: no kprintf on the screen without a serial port, its lock can stop the start of the other cpus",
}];

// always applied: necp drops socket traffic on interfaces it treats as management interfaces unless the
// process holds the management entitlement. with the amfi stand-in no process holds it, so every send fails with
// EHOSTUNREACH (ping, curl) and nothing reaches the NIC. necp_drop_management_level starts at 3 in __DATA;
// 0 turns the drop off, the same as `sysctl net.necp.drop_management_level=0`.
pub const NECP_PATCHES: &[Patch] = &[Patch {
    va: 0xffff_ff80_00e8_abf0,
    expect: &[0x03, 0x00, 0x00, 0x00],
    replace: &[0x00, 0x00, 0x00, 0x00],
    why: "necp_drop_management_level: 0, so programs without the management entitlement can use the network",
}];

// always applied: the stock macOS 27 x86_64 kernel runs its early memory reservations before
// virtual_space_start/end are set (they stay 0), so the first reserved range is mapped at address 0.
// the stub asks pmap_virtual_space() for the real range first, then continues into the original code.
pub const EARLY_VM_PATCHES: &[Patch] = &[
    Patch {
        va: 0xffff_ff80_0040_52a0,
        expect: &[0x55, 0x48, 0x89, 0xe5],
        replace: &[0xc3, 0x90, 0x90, 0x90],
        why: "skip commpage_update_mach_approximate_time (interrupt-time write that faults sporadically)",
    },
    Patch {
        va: 0xffff_ff80_0040_52f0,
        expect: &[0x55, 0x48, 0x89, 0xe5],
        replace: &[0xc3, 0x90, 0x90, 0x90],
        why: "skip commpage_update_mach_continuous_time",
    },
    Patch {
        va: 0xffff_ff80_0026_7e60,
        expect: &[0x55, 0x48, 0x89, 0xe5],
        replace: &[0xc3, 0x90, 0x90, 0x90],
        why: "skip arcade_ast (kills user processes that never register with the arcade daemon)",
    },
    Patch {
        va: 0xffff_ff80_003d_8f20,
        expect: &[0x55, 0x48, 0x89, 0xe5],
        replace: &[0xc3, 0x90, 0x90, 0x90],
        why: "skip x86_64_protect_data_const (kexts that start late write to constant data)",
    },
    Patch {
        va: 0xffff_ff80_0082_dbd0,
        expect: &[0x55, 0x48, 0x89, 0xe5],
        replace: &[0xc3, 0x90, 0x90, 0x90],
        why: "skip trust_cache_runtime_init (needs the 27 amfi interface, absent with Tahoe's amfi)",
    },
    Patch {
        va: 0xffffff8000c4d700,
        expect: &[0u8; 37],
        replace: &[
            0x50, 0x48, 0x8d, 0x3d, 0xf8, 0xa1, 0x28, 0x00, 0x48, 0x8d, 0x35, 0xf9, 0xa1, 0x28, 0x00, 0xe8,
            0x6c, 0xa2, 0x78, 0xff, 0x58, 0x48, 0xc7, 0x05, 0x98, 0xf7, 0x57, 0x00, 0x00, 0x40, 0x00, 0x00,
            0xe9, 0x28, 0xaf, 0xeb, 0xff,
        ],
        why: "early vm stub",
    },
    Patch {
        va: 0xffffff8000b08642,
        expect: &[0x48, 0xc7, 0x05, 0x6b, 0x48],
        replace: &[0xe9, 0xb9, 0x50, 0x14, 0x00],
        why: "early vm entry",
    },
    Patch {
        va: 0xffff_ff80_00b0_7144,
        expect: &[0x48, 0x89, 0xde, 0x4c, 0x89, 0xf2],
        replace: &[0x4c, 0x89, 0xf6, 0x48, 0x89, 0xda],
        why: "early kernel map range bounds",
    },
    // The kernel maps its first seven vm map pages, kernel_map's among them, before pmap_init has made the table that says
    // which page is mapped where, and unmaps them again when it moves them. Unmapping a managed page that is not in the table
    // is a panic. pmap_init fills the table in for its other early pages, so do the same for these: for each page of the
    // range that is managed and has no entry, pv_head_table[page] = { linked to itself, va, pmap }. This used to
    // clear the managed bit instead, for good, and the kernel maps an unmanaged page as a device: uncached. kernel_map's lock
    // was in one of them, and each lock or unlock took about 7 us instead of 8 ns (thinkpad p1, 31 december).
    // The bit is still cleared for a page that has an entry already, which has not been seen.
    Patch {
        va: 0xffffff8000c4d800,
        expect: &[0u8; 232],
        replace: &[
            0x57, 0x56, 0x52, 0x51, 0x41, 0x50, 0x41, 0x51, 0x50, 0x41, 0x52, 0x41, 0x53, 0xe8, 0x19, 0x00,
            0x00, 0x00, 0x41, 0x5b, 0x41, 0x5a, 0x58, 0x41, 0x59, 0x41, 0x58, 0x59, 0x5a, 0x5e, 0x5f, 0x48,
            0xb8, 0xe0, 0x0a, 0x3e, 0x00, 0x80, 0xff, 0xff, 0xff, 0xff, 0xe0, 0x48, 0x89, 0xd0, 0x48, 0x29,
            0xf0, 0x0f, 0x86, 0xb0, 0x00, 0x00, 0x00, 0x48, 0x3d, 0x01, 0x00, 0x00, 0x10, 0x0f, 0x83, 0xa4,
            0x00, 0x00, 0x00, 0x55, 0x48, 0x89, 0xe5, 0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x53,
            0x50, 0x48, 0x89, 0xd3, 0x49, 0x89, 0xf6, 0x49, 0x89, 0xff, 0x49, 0xbc, 0x08, 0x90, 0xff, 0x00,
            0x80, 0xff, 0xff, 0xff, 0x49, 0xbd, 0x30, 0xce, 0x3d, 0x00, 0x80, 0xff, 0xff, 0xff, 0x49, 0x81,
            0xe6, 0x00, 0xf0, 0xff, 0xff, 0xeb, 0x07, 0x49, 0x81, 0xc6, 0x00, 0x10, 0x00, 0x00, 0x49, 0x39,
            0xde, 0x73, 0x56, 0x4c, 0x89, 0xff, 0x4c, 0x89, 0xf6, 0x41, 0xff, 0xd5, 0x48, 0x3d, 0x00, 0x10,
            0x00, 0x00, 0x72, 0xe3, 0x48, 0xc1, 0xe8, 0x0c, 0x41, 0x8b, 0x0c, 0x24, 0x48, 0x39, 0xc8, 0x77,
            0xd6, 0x49, 0x8b, 0x54, 0x24, 0x08, 0xf6, 0x04, 0x02, 0x01, 0x74, 0xcb, 0x48, 0x89, 0xc1, 0x48,
            0xc1, 0xe1, 0x05, 0x49, 0x03, 0x8c, 0x24, 0x80, 0xf3, 0xed, 0xff, 0x48, 0x83, 0x79, 0x18, 0x00,
            0x75, 0x11, 0x48, 0x89, 0x09, 0x48, 0x89, 0x49, 0x08, 0x4c, 0x89, 0x71, 0x10, 0x4c, 0x89, 0x79,
            0x18, 0xeb, 0xa4, 0x80, 0x24, 0x02, 0xfe, 0xeb, 0x9e, 0x48, 0x83, 0xc4, 0x08, 0x5b, 0x41, 0x5c,
            0x41, 0x5d, 0x41, 0x5e, 0x41, 0x5f, 0x5d, 0xc3,
        ],
        why: "early pv repair code",
    },
    Patch {
        va: 0xffffff8000b04876,
        expect: &[0xe8, 0x65, 0xc2, 0x8d, 0xff],
        replace: &[0xe8, 0x85, 0x8f, 0x14, 0x00],
        why: "early pv repair hook",
    },
    Patch {
        va: 0xffff_ff80_00ab_eac0,
        expect: &[0xb8, 0x02, 0x00, 0x00, 0x00],
        replace: &[0xb8, 0x01, 0x00, 0x00, 0x00],
        why: "standalone kernel counts as a static collection",
    },
    Patch {
        va: 0xffff_ff80_0020_0018,
        expect: &[0x01, 0x80, 0x21, 0x00],
        replace: &[0x01, 0x80, 0x21, 0x80],
        why: "kernel header says it is in a collection",
    },
];

// opt-in (boot argument anx_apple_internal=1; the old name anxcsrint=1 is in every installed xargs.txt and does nothing now), applied after AMFI_STANDIN_PATCHES since it rewrites its csrctl stub. Off by
// default, for tests: it tells every program that this is a Mac inside Apple (os_variant_allows_internal_security_policies),
// which also sends mobileassetd to servers that only exist there, so no dictionary, voice or other asset ever arrives.
// It dates from 3 December, when a loginwindow of our own had to get past SecurityAgent's check of its caller.
pub const CSR_INTERNAL_PATCHES: &[Patch] = &[Patch {
    va: 0xffff_ff80_007c_05db,
    expect: &[0xba, 0x02, 0x00, 0x00, 0x00],
    replace: &[0xba, 0x12, 0x00, 0x00, 0x00],
    why: "csrctl: programs are also told allow-apple-internal",
}];

// applied only under a hypervisor (CPUID.1:ECX bit 31, the same test that adds slto_us). xnu's x86 spin limit for
// lck_rw, lck_mtx interlocks, hw_lock_t/hw_lock_bit_t, hw_lck_ptr and hw_wait_while_equals is the __DATA global
// `uint64_t _Atomic lock_panic_timeout = 0xf000000` TSC ticks (osfmk/i386/locks_i386.c): about 70 ms at 3.6 GHz.
// ml_init_lock_timeout (osfmk/i386/machine_routines.c) shifts it left by vti (default 6) only when it sees the
// hypervisor bit, which xmark's cpuid cave hides, and no x86 boot-arg sets it (slto_us does not). So a vcpu the host
// holds up past 70 ms while it owns a kernel lock panics another vcpu ("RWLock ... timeout after 251658240 ticks",
// "wait_while_equals32 timeout"). The patch writes the value the kernel would pick itself in a VM: 0xf000000 << 6.
pub const LOCK_PANIC_TIMEOUT_PA: u64 = 0xe7_8de8;
pub const LOCK_PANIC_TIMEOUT: u64 = 0xf00_0000;
pub const VM_TIMEOUT_SHIFT: u32 = 6;
const LOCK_PANIC_TIMEOUT_BYTES: [u8; 8] = LOCK_PANIC_TIMEOUT.to_le_bytes();
const LOCK_PANIC_TIMEOUT_VM_BYTES: [u8; 8] = (LOCK_PANIC_TIMEOUT << VM_TIMEOUT_SHIFT).to_le_bytes();
pub const VM_LOCK_PANIC_PATCHES: &[Patch] = &[Patch {
    va: KBASE + LOCK_PANIC_TIMEOUT_PA,
    expect: &LOCK_PANIC_TIMEOUT_BYTES,
    replace: &LOCK_PANIC_TIMEOUT_VM_BYTES,
    why: "lock_panic_timeout: 0xf000000 << 6 tsc ticks under a hypervisor, the kernel's own vm value (xmark hides the hypervisor bit)",
}];

/// The patches only a VM gets: `hypervisor` is CPUID.1:ECX bit 31, as the loader reads it before xmark hides it.
/// Real hardware gets none of them.
pub fn vm_patches(hypervisor: bool) -> &'static [Patch] {
    if hypervisor {
        VM_LOCK_PANIC_PATCHES
    } else {
        &[]
    }
}

// \anathema\xpat-wc: the "fix PAT" value above is Linux's PAT layout (PA1/PA5 WC, PA6 UC-), but xnu's pat_init sets
// PA6 to WC and its pmap maps VM_WIMG_WCOMB pages (PAT+PCD) through entry 6, so with it every write-combined mapping,
// the framebuffer first of all, is uncached. Byte 10 of both replacements is PA6 (edx imm32 byte 2).
pub const PAT_PA6_OFF: usize = 10;
pub const PAT_WC: u8 = 0x01;

/// Makes PA6 write-combining in a "fix PAT" site that holds the patch's replacement; false if it does not.
pub fn pat_pa6_wc(site: &mut [u8], pt: &Patch) -> bool {
    if site != pt.replace || !pt.why.contains("fix PAT") {
        return false;
    }
    site[PAT_PA6_OFF] = PAT_WC;
    true
}

/// Applies a single `Patch` inside a flat memory slice whose start maps to `buf_base_va`.
pub fn apply_dyn_patch_in_buf(buf: &mut [u8], buf_base_va: u64, patch: &DynPatch) -> PatchOutcome {
    apply_bytes(buf, buf_base_va, patch.va, patch.expect, &patch.replace)
}

pub fn apply_patch_in_buf(buf: &mut [u8], buf_base_va: u64, patch: &Patch) -> PatchOutcome {
    apply_bytes(buf, buf_base_va, patch.va, patch.expect, patch.replace)
}

/// The patches whose place in the kernel file holds neither the bytes they expect nor their own, asked before the
/// firmware is gone: while they are applied, only the serial port can say so.
pub fn patches_out_of_place<'p, 'f>(lists: &[&'p [Patch]], file_bytes: impl Fn(u64, usize) -> Option<&'f [u8]>) -> Vec<&'p Patch> {
    lists
        .iter()
        .flat_map(|l| l.iter())
        .filter(|p| {
            let there = file_bytes(p.va - KBASE, p.expect.len());
            there != Some(p.expect) && there != Some(p.replace)
        })
        .collect()
}

fn apply_bytes(buf: &mut [u8], buf_base_va: u64, va: u64, expect: &[u8], replace: &[u8]) -> PatchOutcome {
    let Some(off_u64) = va.checked_sub(buf_base_va) else {
        return PatchOutcome::OutOfBounds;
    };
    let Ok(off) = usize::try_from(off_u64) else {
        return PatchOutcome::OutOfBounds;
    };
    if off > buf.len() || buf.len() - off < expect.len() || expect.len() != replace.len() {
        return PatchOutcome::OutOfBounds;
    }
    if &buf[off..off + expect.len()] != expect {
        if &buf[off..off + replace.len()] == replace {
            return PatchOutcome::AlreadyApplied;
        }
        return PatchOutcome::SkippedBytesDiffer;
    }
    buf[off..off + replace.len()].copy_from_slice(replace);
    PatchOutcome::Applied
}

/// Disables PCIe 10-bit tags in `IOPCIeFamily::probeBusGated` when uniquely matched in `xkc.bin`.
pub fn patch_pci_10bit_tags(kext_blob: &mut [u8]) -> usize {
    // the 27.3 KDK (26C60): btl $17, %ebx; jae past the write of the enable bit; movq 0x80(%rcx), %rax
    const SIG: [u8; 12] = [0x0f, 0xba, 0xe3, 0x11, 0x73, 0x4d, 0x48, 0x8b, 0x81, 0x80, 0x00, 0x00];
    let hits: Vec<usize> = kext_blob
        .windows(SIG.len())
        .enumerate()
        .filter(|(_, w)| *w == SIG)
        .map(|(i, _)| i)
        .collect();
    if hits.len() == 1 {
        kext_blob[hits[0] + 4] = 0xeb;
    }
    hits.len()
}

/// The two xHCI reset routines of AppleUSBXHCI each contain a debug log block that is skipped unless the driver's debug mask
/// has bit 14 set (`bt reg, 0xe; jae +0xf8`); on a normal boot it never runs. Returns the blob offsets of the two blocks,
/// counted from the end of the 29-byte signature that finds them (so that later patches can still find both), each
/// `XHCI_LOG_BLOCK_LEN` bytes long: the xHCI patches below reuse those bytes for their small routines.
fn xhci_log_blocks(kext_blob: &[u8]) -> Option<[usize; 2]> {
    const RESET_SIG: [u8; 29] = [
        0x41, 0xff, 0x90, 0xf0, 0x0c, 0x00, 0x00, 0x8b, 0x83, 0x34, 0x05, 0x00, 0x00, 0x0f, 0xba, 0xe0, 0x0e, 0x0f, 0x83, 0xf8, 0x00,
        0x00, 0x00, 0x0f, 0xba, 0xe0, 0x1e, 0x73, 0x6e,
    ];
    let (usb, _) = xhci_images(kext_blob)?;
    let hits = [usb + 0xf9cc + RESET_SIG.len(), usb + 0x1069c + RESET_SIG.len()];
    if hits.iter().any(|&h| kext_blob[h - RESET_SIG.len()..h] != RESET_SIG) {
        return None;
    }
    Some([hits[0], hits[1]])
}

// The 26C60 collection contains calls from both AppleUSBXHCI and its PCI
// driver. Other roots can move either image. Use each image's own coordinates.
// Require the expected Mach-O kind and LC_UUID at its known header position.
fn xhci_images(blob: &[u8]) -> Option<(usize, usize)> {
    if blob.len() > i32::MAX as usize || blob.get(..8)? != 0x434b_5841_4e41u64.to_le_bytes() { return None; }
    let n = u64::from_le_bytes(blob.get(16..24)?.try_into().ok()?) as usize;
    let images = blob.get(64..64usize.checked_add(n)?)?;
    let find = |uuid: [u8; 16], pos: usize, size: usize| {
        let mut found = None;
        for at in (0..images.len()).step_by(0x4000) {
            let Some(m) = images.get(at..at + size) else { break };
            if m[..8] == [0xcf, 0xfa, 0xed, 0xfe, 7, 0, 0, 1] && m[12..16] == 11u32.to_le_bytes()
                && m[pos..pos+8] == [0x1b, 0, 0, 0, 24, 0, 0, 0] && m[pos+8..pos+24] == uuid {
                if found.is_some() { return None; }
                found = Some(at + 64);
            }
        }
        found
    };
    let usb = find(0x6d2eb23d3ca534479fe74008dcd0fac5u128.to_be_bytes(), 1384, 0x48000)?;
    let pci = find(0x0812582be6963d959aa3b385494dacbau128.to_be_bytes(), 1224, 0x44000)?;
    if usb < pci + 0x44000 && pci < usb + 0x48000 { return None; }
    Some((usb, pci))
}

// A partial read or write conversion can leave the controller unusable on
// resume. Preflight both groups before changing a byte.
pub fn patch_xhci_registers(blob: &mut [u8]) -> (usize, usize) {
    if write_split(blob, false) != 14 || read_split(blob, false) != 17 { return (0, 0); }
    (write_split(blob, true), read_split(blob, true))
}

/// Length of the debug log blocks `xhci_log_blocks` finds.
const XHCI_LOG_BLOCK_LEN: usize = 0xf8 - 6;

/// Bytes at the end of the second log block that `patch_xhci_write64_split` uses for its routine.
const XHCI_W64_ROUTINE_LEN: usize = 79;

/// The Intel 51ed xHCI (Raptor Lake) freezes the whole machine on the first 64-bit register write macOS's driver does (the
/// event ring's dequeue pointer); Linux never does one: it writes 64-bit registers as two 32-bit halves, low first. This
/// replaces every call of the driver's 64-bit write method (vtable slot 0xcf8) by a call to a small routine that makes two
/// calls of its 32-bit write method (slot 0xcf0). The routine lives at the end of the second reset routine's dead debug
/// log block. Returns how many call sites were patched (0 when the build is not the expected one).
pub fn patch_xhci_write64_split(kext_blob: &mut [u8]) -> usize {
    write_split(kext_blob, true)
}

fn write_split(kext_blob: &mut [u8], apply: bool) -> usize {
    // (offset from the collection's base address, bytes of the call)
    const SITES: [(u64, &[u8]); 14] = [
        (0x350967, &[0x41, 0xff, 0x90, 0xf8, 0x0c, 0x00, 0x00]),
        (0x3512a0, &[0xff, 0x90, 0xf8, 0x0c, 0x00, 0x00]),
        (0x353e20, &[0xff, 0x90, 0xf8, 0x0c, 0x00, 0x00]),
        (0x353e41, &[0xff, 0x90, 0xf8, 0x0c, 0x00, 0x00]),
        (0x353ea1, &[0xff, 0x90, 0xf8, 0x0c, 0x00, 0x00]),
        (0x353ed6, &[0x41, 0xff, 0x90, 0xf8, 0x0c, 0x00, 0x00]),
        (0x3540d4, &[0xff, 0x90, 0xf8, 0x0c, 0x00, 0x00]),
        (0x35a82f, &[0xff, 0x90, 0xf8, 0x0c, 0x00, 0x00]),
        (0x35ab62, &[0xff, 0x90, 0xf8, 0x0c, 0x00, 0x00]),
        (0x35ace2, &[0xff, 0x90, 0xf8, 0x0c, 0x00, 0x00]),
        (0x35f881, &[0xff, 0x90, 0xf8, 0x0c, 0x00, 0x00]),
        (0x38cecd, &[0xff, 0x90, 0xf8, 0x0c, 0x00, 0x00]),
        (0x390e6d, &[0x41, 0xff, 0x90, 0xf8, 0x0c, 0x00, 0x00]),
        (0x39659b, &[0x41, 0xff, 0x90, 0xf8, 0x0c, 0x00, 0x00]),
    ];
    // write64(this = rdi, base = rsi, offset = rdx, value = rcx): write32(this, base, offset, lo); write32(this, base, offset + 4, hi)
    const ROUTINE: [u8; XHCI_W64_ROUTINE_LEN] = [
        0x55, 0x48, 0x89, 0xe5, 0x53, 0x41, 0x54, 0x41, 0x55, 0x41, 0x56, // push rbp; mov rbp,rsp; push rbx, r12, r13, r14
        0x48, 0x89, 0xfb, 0x49, 0x89, 0xf4, 0x49, 0x89, 0xd5, 0x49, 0x89, 0xce, // mov rbx,rdi; r12,rsi; r13,rdx; r14,rcx
        0x48, 0x8b, 0x03, 0x48, 0x89, 0xdf, 0x4c, 0x89, 0xe6, 0x4c, 0x89, 0xea, 0x44, 0x89, 0xf1, // rax=[rbx]; rdi=rbx; rsi=r12; rdx=r13; ecx=r14d
        0xff, 0x90, 0xf0, 0x0c, 0x00, 0x00, // call [rax+0xcf0]
        0x48, 0x8b, 0x03, 0x48, 0x89, 0xdf, 0x4c, 0x89, 0xe6, 0x49, 0x8d, 0x55, 0x04, 0x4c, 0x89, 0xf1, 0x48, 0xc1, 0xe9, 0x20, // rax=[rbx]; rdi=rbx; rsi=r12; rdx=r13+4; rcx=r14>>32
        0xff, 0x90, 0xf0, 0x0c, 0x00, 0x00, // call [rax+0xcf0]
        0x41, 0x5e, 0x41, 0x5d, 0x41, 0x5c, 0x5b, 0x5d, 0xc3, // pop r14, r13, r12, rbx, rbp; ret
    ];
    let Some((usb, pci)) = xhci_images(kext_blob) else { return 0 };
    let Some(blocks) = xhci_log_blocks(kext_blob) else { return 0 };
    let cave = blocks[1] + XHCI_LOG_BLOCK_LEN - ROUTINE.len();
    let mut sites: Vec<usize> = Vec::new();
    for (rel, bytes) in SITES.iter() {
        let o = if *rel >= 0x388000 { pci + (*rel - 0x388000) as usize } else { usb + (*rel - 0x340000) as usize };
        if kext_blob.get(o..o + bytes.len()) != Some(*bytes) {
            return 0;
        }
        sites.push(o);
    }
    if !apply { return SITES.len(); }
    kext_blob[cave..cave + ROUTINE.len()].copy_from_slice(&ROUTINE);
    for (o, (_, bytes)) in sites.iter().zip(SITES.iter()) {
        let rel = cave as i64 - (*o as i64 + 5);
        kext_blob[*o] = 0xe8;
        kext_blob[*o + 1..*o + 5].copy_from_slice(&(rel as i32).to_le_bytes());
        for b in kext_blob[*o + 5..*o + bytes.len()].iter_mut() {
            *b = 0x90;
        }
    }
    sites.len()
}

/// Bytes at the start of the first log block that `patch_xhci_read64_split` uses for its routine.
const XHCI_R64_ROUTINE_LEN: usize = 78;

/// The 51ed's registers also answer a 64-bit read with junk. AppleUSBXHCI saves interrupter 0's ERSTBA and ERDP (and other
/// registers) with its 64-bit register read (vtable slot 0xce8) before a power change and writes them back afterwards, so
/// it restored junk addresses and the controller failed a memory access ("command failure", no device ever found).
/// This replaces every call of that read by a call to a routine that does two 32-bit reads (slot 0xce0), low half first.
/// The routine lives at the start of the first reset routine's dead debug log block. Returns how many call sites were
/// patched (0 when the build is not the expected one).
pub fn patch_xhci_read64_split(kext_blob: &mut [u8]) -> usize {
    read_split(kext_blob, true)
}

fn read_split(kext_blob: &mut [u8], apply: bool) -> usize {
    // virtual addresses of the calls: `ff 90 e8 0c 00 00` through rax, or `ff 91 ...` through rcx
    const SITES: [u64; 17] = [
        0xffffff8002350bda, 0xffffff800235385c, 0xffffff80023538e2, 0xffffff8002353f68, 0xffffff8002353f89, 0xffffff800235429e,
        0xffffff80023542c0, 0xffffff8002354310, 0xffffff8002354330, 0xffffff800235440c, 0xffffff800235a803, 0xffffff800235a925,
        0xffffff800235aa18, 0xffffff800235ab01, 0xffffff800235adc6, 0xffffff800235aeac, 0xffffff800235f7be,
    ];
    // read64(this = rdi, base = rsi, offset = rdx) -> rax: read32 low, read32 high
    const ROUTINE: [u8; XHCI_R64_ROUTINE_LEN] = [
        0x55, 0x48, 0x89, 0xe5, 0x53, 0x41, 0x54, 0x41, 0x55, 0x41, 0x56, // push rbp; mov rbp,rsp; push rbx, r12, r13, r14
        0x48, 0x89, 0xfb, 0x49, 0x89, 0xf4, 0x49, 0x89, 0xd5, // mov rbx,rdi; mov r12,rsi; mov r13,rdx
        0x48, 0x8b, 0x03, 0x48, 0x89, 0xdf, 0x4c, 0x89, 0xe6, 0x4c, 0x89, 0xea, // rax=[rbx]; rdi=rbx; rsi=r12; rdx=r13
        0xff, 0x90, 0xe0, 0x0c, 0x00, 0x00, // call [rax+0xce0]
        0x41, 0x89, 0xc6, // mov r14d,eax
        0x48, 0x8b, 0x03, 0x48, 0x89, 0xdf, 0x4c, 0x89, 0xe6, 0x49, 0x8d, 0x55, 0x04, // rax=[rbx]; rdi=rbx; rsi=r12; rdx=r13+4
        0xff, 0x90, 0xe0, 0x0c, 0x00, 0x00, // call [rax+0xce0]
        0x89, 0xc0, 0x48, 0xc1, 0xe0, 0x20, 0x4c, 0x09, 0xf0, // mov eax,eax; shl rax,32; or rax,r14
        0x41, 0x5e, 0x41, 0x5d, 0x41, 0x5c, 0x5b, 0x5d, 0xc3, // pop r14, r13, r12, rbx, rbp; ret
    ];
    let Some((usb, _)) = xhci_images(kext_blob) else { return 0 };
    let off = |va: u64| usb + (va - 0xffffff8002340000) as usize;
    let Some(blocks) = xhci_log_blocks(kext_blob) else { return 0 };
    let cave = blocks[0];
    for va in SITES.iter() {
        let o = off(*va);
        let Some(b) = kext_blob.get(o..o + 6) else { return 0 };
        if b != [0xff, 0x90, 0xe8, 0x0c, 0x00, 0x00] && b != [0xff, 0x91, 0xe8, 0x0c, 0x00, 0x00] {
            return 0;
        }
    }
    if !apply { return SITES.len(); }
    kext_blob[cave..cave + ROUTINE.len()].copy_from_slice(&ROUTINE);
    for va in SITES.iter() {
        let o = off(*va);
        let rel = (cave as i64 - (o as i64 + 5)) as i32;
        kext_blob[o] = 0xe8;
        kext_blob[o + 1..o + 5].copy_from_slice(&rel.to_le_bytes());
        kext_blob[o + 5] = 0x90;
    }
    SITES.len()
}

/// Makes `AppleUSBXHCIPCI::start` skip its MSI interrupt and take the INTx one, when both sites match exactly once in
/// `xkc.bin` (see xhci.rs for why). Returns 1 when patched, otherwise the larger hit count (0 or 2 and up).
pub fn patch_xhci_intx(kext_blob: &mut [u8]) -> usize {
    // the driver of the 27.3 KDK (26C60):
    // testb $1, -0x32(%rbp) (type has kIOInterruptTypePCIMessaged); jne to the MSI path; leal 2(%r15), %esi
    const SIG: [u8; 10] = [0xf6, 0x45, 0xce, 0x01, 0x75, 0x2a, 0x41, 0x8d, 0x77, 0x02];
    let hits: Vec<usize> = kext_blob
        .windows(SIG.len())
        .enumerate()
        .filter(|(_, w)| *w == SIG)
        .map(|(i, _)| i)
        .collect();
    // the fallback then takes the last index it saw, the MSI one: make it index 0, the INTx pin.
    // movl %r15d, %r8d; call filterInterruptEventSource; movq %rax, 0xef8(%r13); testq %rax, %rax
    let index_sites: Vec<usize> = (0..kext_blob.len().saturating_sub(18))
        .filter(|&i| kext_blob[i..i + 4] == [0x45, 0x89, 0xf8, 0xe8] && kext_blob[i + 8..i + 18] == [0x49, 0x89, 0x85, 0xf8, 0x0e, 0, 0, 0x48, 0x85, 0xc0])
        .collect();
    if hits.len() == 1 && index_sites.len() == 1 {
        kext_blob[hits[0] + 4..hits[0] + 6].copy_from_slice(&[0x66, 0x90]);
        kext_blob[index_sites[0]..index_sites[0] + 3].copy_from_slice(&[0x45, 0x31, 0xc0]); // xorl %r8d, %r8d
        return 1;
    }
    hits.len().max(index_sites.len()).max(2)
}

/// Leaves `CoreAnalyticsHub` closed when its site matches exactly once in `xkc.bin`; returns the hit count. analyticsd is
/// off here, so nobody fetches the kernel's events: open, the hub queues them, looks for a client every 500 ms for good and
/// logs each try, which takes over the kernel log. Closed, it turns events away.
pub fn patch_analytics_hub(kext_blob: &mut [u8]) -> usize {
    // end of CoreAnalyticsHub::start in the 27.3 KDK (26C60): movb $1, 0x140(%rbx); leaq (string), %rdi
    const SIG: [u8; 10] = [0xc6, 0x83, 0x40, 0x01, 0x00, 0x00, 0x01, 0x48, 0x8d, 0x3d];
    let hits: Vec<usize> = kext_blob
        .windows(SIG.len())
        .enumerate()
        .filter(|(_, w)| *w == SIG)
        .map(|(i, _)| i)
        .collect();
    if hits.len() == 1 {
        kext_blob[hits[0] + 6] = 0;
    }
    hits.len()
}

/// Patches `tsc_init`'s `mov rcx, [rip + ...]` to `mov ecx, tsc_ratio; nop; nop`.
pub fn patch_tsc_ratio_site(site: &mut [u8], tsc_ratio: u32) -> bool {
    if site.len() < 7 || site[0..3] != [0x48, 0x8b, 0x0d] {
        return false;
    }
    site[0] = 0xb9;
    site[1..5].copy_from_slice(&tsc_ratio.to_le_bytes());
    site[5] = 0x90;
    site[6] = 0x90;
    true
}

/// Installs an `e9 <rel32>` jump at `site` after verifying `want` bytes, padding with `0x90` up to `nop_to`.
pub fn patch_jmp_rel32(
    site: &mut [u8],
    want: &[u8],
    site_addr: u64,
    target_addr: u64,
    nop_to: usize,
) -> bool {
    let need = want.len().max(nop_to).max(5);
    if site.len() < need || &site[..want.len()] != want {
        return false;
    }
    let rel = (target_addr as i64 - (site_addr as i64 + 5)) as i32;
    site[0] = 0xe9;
    site[1..5].copy_from_slice(&rel.to_le_bytes());
    if nop_to > 5 {
        for b in &mut site[5..nop_to] {
            *b = 0x90;
        }
    }
    true
}

/// The placeholder in `xcp2.bin` that becomes the commpage store address.
pub const COMMPAGE_ENTER_PLACEHOLDER: u64 = 0x1122_3344_5566_7788;
/// The placeholder in `xcp3.bin` that becomes the sandbox stand-in's table address.
pub const LOADKEXTS_PLACEHOLDER: u64 = 0xaabb_ccdd_eeff_1122;

/// The mailbox between `xcp3.bin` and AnathemaAMFI, in the page of the older sandbox stand-in's tables (an `xcp3.bin`
/// from before AnathemaSandbox knows it by this offset, tools/xcp/loadkexts.c of 0.1.3's first builds; the present one and the kext
/// go by [`QTN_NOTE_OFF`]): an i32, how many ms launchd may still wait for the kext's policy. The kext stores 0 once it
/// is registered.
pub const QTN_MAILBOX_OFF: usize = 0x1880;
/// Where the loader's AMFI interface table page (`write_amfi_standin`) names that mailbox: magic, then its address.
pub const QTN_NOTE_OFF: usize = 0xff0;
pub const QTN_NOTE_MAGIC: [u8; 8] = *b"ANXQTNMB";
/// AnathemaAMFI's log line when it writes to the mailbox (tools/m27/kext/AnathemaAMFI/launchd_wait.c). A collection
/// without it never would: then nothing waits.
pub const QTN_SIGNAL_TEXT: &[u8] = b"AnathemaAMFI: launchd may start: policies are in";
/// How long launchd waits at most, in seconds (boot argument anx_qtn_wait, 0 = not at all, 120 at most). After that
/// programs start without AnathemaAMFI's policy: no Developer ID check, and framebuffers are guarded another way (screen.cpp).
pub const QTN_WAIT_SECS: u32 = 30;

/// How many ms `xcp3.bin` may wait for this collection's AnathemaAMFI.
pub fn qtn_wait_ms(kc: &[u8], boot_args: &str) -> i32 {
    if !kc.windows(QTN_SIGNAL_TEXT.len()).any(|w| w == QTN_SIGNAL_TEXT) {
        return 0;
    }
    let secs = boot_args.split_whitespace().rev().find_map(|a| a.strip_prefix("anx_qtn_wait=")?.parse::<u32>().ok());
    (secs.unwrap_or(QTN_WAIT_SECS).min(120) * 1000) as i32
}

/// Sets the mailbox in `tables` (the sandbox stand-in's, at `sbx_va`) and names it in the AMFI table page. No
/// allocation: runs after exit_boot_services.
pub fn write_qtn_mailbox(tables: &mut [u8], sbx_va: u64, amfi_page: &mut [u8], wait_ms: i32) {
    tables[QTN_MAILBOX_OFF..QTN_MAILBOX_OFF + 4].copy_from_slice(&wait_ms.to_le_bytes());
    amfi_page[QTN_NOTE_OFF..QTN_NOTE_OFF + 8].copy_from_slice(&QTN_NOTE_MAGIC);
    amfi_page[QTN_NOTE_OFF + 8..QTN_NOTE_OFF + 16].copy_from_slice(&(sbx_va + QTN_MAILBOX_OFF as u64).to_le_bytes());
}

/// Replaces every 8-byte little-endian `placeholder` in `buf` with `value`, in place. It does not
/// allocate: the loader runs it after exit_boot_services, when there is no allocator any more.
pub fn relocate_placeholder(buf: &mut [u8], placeholder: u64, value: u64) {
    let ph = placeholder.to_le_bytes();
    let mut i = 0;
    while i + 8 <= buf.len() {
        if buf[i..i + 8] == ph {
            buf[i..i + 8].copy_from_slice(&value.to_le_bytes());
            i += 8;
        } else {
            i += 1;
        }
    }
}

/// Whether an `xcp2.bin` of `len` bytes can be installed with this commpage store address.
pub fn commpage_enter_blob_fits(len: usize, cp_store_va: u64) -> bool {
    cp_store_va != 0 && (0x40..=0x3c0).contains(&len)
}

/// Whether an `xcp3.bin` of `len` bytes can be installed with this commpage store address.
pub fn loadkexts_blob_fits(len: usize, cp_store_va: u64) -> bool {
    cp_store_va != 0 && (0x40..=0x700).contains(&len)
}

/// Relocates the `xcp2.bin` placeholder with `cp_store_va` into a new buffer (for tools and tests;
/// the loader relocates in place with `relocate_placeholder`).
pub fn prepare_commpage_enter_blob(blob: &[u8], cp_store_va: u64) -> Option<Vec<u8>> {
    if !commpage_enter_blob_fits(blob.len(), cp_store_va) {
        return None;
    }
    let mut code = blob.to_vec();
    relocate_placeholder(&mut code, COMMPAGE_ENTER_PLACEHOLDER, cp_store_va);
    Some(code)
}

/// Relocates the `xcp3.bin` placeholder with `sbx_va` into a new buffer (for tools and tests; the
/// loader relocates in place with `relocate_placeholder`).
pub fn prepare_loadkexts_blob(blob: &[u8], cp_store_va: u64, sbx_va: u64) -> Option<Vec<u8>> {
    if !loadkexts_blob_fits(blob.len(), cp_store_va) {
        return None;
    }
    let mut buf = blob.to_vec();
    relocate_placeholder(&mut buf, LOADKEXTS_PLACEHOLDER, sbx_va);
    Some(buf)
}

/// Intel family 6 models that cpuid_set_cpufamily's jump table (26B131, at 0xffffff80003e58bf) maps to
/// a cpu family. Any other model, or any other family, panics with "Unsupported CPU" (cpuid.c:1183).
pub const KERNEL_INTEL_MODELS: &[u8] = &[
    0x17, 0x1a, 0x1e, 0x1f, 0x2e, 0x25, 0x2c, 0x2f, 0x2a, 0x2d, 0x3a, 0x3e, 0x3c, 0x3f, 0x45, 0x46,
    0x3d, 0x47, 0x4e, 0x55, 0x5e, 0x7d, 0x7e, 0x9f, 0x8e, 0x9e, 0xa5,
];

/// Display family and model from cpuid leaf 1 eax, extended fields folded in as the kernel does.
pub fn cpuid_family_model(leaf1_eax: u32) -> (u32, u32) {
    let base_family = (leaf1_eax >> 8) & 0xf;
    let mut model = (leaf1_eax >> 4) & 0xf;
    let family = if base_family == 0xf { base_family + ((leaf1_eax >> 20) & 0xff) } else { base_family };
    if base_family == 0x6 || base_family == 0xf {
        model |= ((leaf1_eax >> 16) & 0xf) << 4;
    }
    (family, model)
}

/// True when the kernel would refuse this Intel cpu, so the loader has to spoof it to Haswell.
pub fn intel_needs_cpuid_spoof(leaf1_eax: u32) -> bool {
    let (family, model) = cpuid_family_model(leaf1_eax);
    family != 6 || !KERNEL_INTEL_MODELS.contains(&(model as u8))
}

/// Whether an Intel processor takes the "msr" and "xcpm" patches of the AMD set. `asked`: \\anathema\\xpatch-amd, which
/// every install carries. A processor the kernel does not know takes them always: spoofed to Haswell it runs the code
/// that reads MSRs 0x198, 0x194 and 0xce in tsc_init and sets up Haswell's power management.
pub fn intel_takes_msr_patches(leaf1_eax: u32, asked: bool) -> bool {
    asked || intel_needs_cpuid_spoof(leaf1_eax)
}

/// What the loader reads from an Intel processor to decide on its topology.
#[derive(Debug, Clone, Copy)]
pub struct IntelCpu {
    pub leaf1_eax: u32,
    /// leaf 7 EDX bit 15: performance and efficiency cores in one package
    pub hybrid: bool,
    /// leaf 0xb: threads of the core the loader runs on, and logical processors in the package
    pub per_core: u32,
    pub threads: u32,
    /// processors the MADT lists as enabled, None if it could not be read
    pub listed: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IntelTopology {
    /// the kernel reads it by itself
    Kernel,
    /// every logical processor its own package (`AmdTopology::FLAT`)
    Flat,
}

/// The kernel takes every core for equal: packages x threads per package has to give the number of processors the MADT
/// lists, else x86_validate_topology panics. Performance cores with two threads beside efficiency cores with one never
/// fit that. Processors the kernel knows are left alone.
pub fn intel_topology(c: &IntelCpu) -> IntelTopology {
    let per_core = c.per_core.max(1);
    if !intel_needs_cpuid_spoof(c.leaf1_eax) {
        IntelTopology::Kernel
    } else if c.hybrid || c.threads % per_core != 0 || c.listed.is_some_and(|n| n != c.threads) {
        IntelTopology::Flat
    } else {
        IntelTopology::Kernel
    }
}

/// From Skylake on tsc_init takes the TSC speed from cpuid leaf 0x15 (EBX/EAX x crystal) and divides by EAX. Firmware
/// and hypervisors may leave the leaf empty, which is a divide error before the kernel can print. Then its quotient is
/// replaced by the speed the loader measured. None where the leaf is filled or the kernel does not read it.
pub fn tsc_leaf15_patch(leaf1_eax: u32, max_leaf: u32, eax: u32, ebx: u32, tsc_hz: u64) -> Option<DynPatch> {
    let (family, model) = cpuid_family_model(leaf1_eax);
    let reads_it = family == 6 && [0x4e, 0x5e, 0x55, 0x8e, 0x9e, 0x7d, 0x7e, 0x9f, 0xa5].contains(&model);
    if !reads_it || (max_leaf >= 0x15 && eax != 0 && ebx != 0) || tsc_hz == 0 {
        return None;
    }
    // mov $hz,%rax; jmp past both divisions
    let mut replace = alloc::vec![0x48, 0xb8];
    replace.extend_from_slice(&tsc_hz.to_le_bytes());
    replace.extend_from_slice(&[0xeb, 0x10]);
    replace.extend_from_slice(&TSC_LEAF15_SITE[replace.len()..]);
    Some(DynPatch {
        va: 0xffff_ff80_0040_3c60,
        expect: TSC_LEAF15_SITE,
        replace,
        why: "tsc_init: cpuid leaf 0x15 is empty, use the measured tsc speed instead of dividing by zero",
    })
}

const TSC_LEAF15_SITE: &[u8] = &[
    0x4c, 0x89, 0xf8, 0x48, 0x0f, 0xaf, 0xc3, 0x48, 0x89, 0xc1, 0x48, 0xc1, 0xe9, 0x20, 0x74, 0x07, 0x31, 0xd2, 0x49,
    0xf7, 0xf6, 0xeb, 0x05, 0x31, 0xd2, 0x41, 0xf7, 0xf6,
];

/// Writes the CPUID Haswell spoof cave and patches the check site to jump through it.
pub fn build_amd_cpuid_spoof_cave(
    site: &mut [u8],
    cave: &mut [u8],
    cave_pa: u64,
    site_pa: u64,
    back_pa: u64,
    family_pa: u64,
    model_pa: u64,
    stepping_pa: u64,
) -> bool {
    if site.len() < 7 || cave.len() < 26 || site[0] != 0x80 || site[1] != 0x3d || site[6] != 0x06 {
        return false;
    }
    let r1 = (family_pa as i64 - (cave_pa as i64 + 7)) as i32;
    let r2 = (model_pa as i64 - (cave_pa as i64 + 14)) as i32;
    let r3 = (stepping_pa as i64 - (cave_pa as i64 + 21)) as i32;
    let r4 = (back_pa as i64 - (cave_pa as i64 + 26)) as i32;
    let mut code = [0u8; 26];
    code[0] = 0xc6;
    code[1] = 0x05;
    code[2..6].copy_from_slice(&r1.to_le_bytes());
    code[6] = 0x06;
    code[7] = 0xc6;
    code[8] = 0x05;
    code[9..13].copy_from_slice(&r2.to_le_bytes());
    code[13] = 0x3c;
    code[14] = 0xc6;
    code[15] = 0x05;
    code[16..20].copy_from_slice(&r3.to_le_bytes());
    code[20] = 0x03;
    code[21] = 0xe9;
    code[22..26].copy_from_slice(&r4.to_le_bytes());
    cave[..26].copy_from_slice(&code);
    let to_cave = (cave_pa as i64 - (site_pa as i64 + 5)) as i32;
    site[0] = 0xe9;
    site[1..5].copy_from_slice(&to_cave.to_le_bytes());
    site[5] = 0x90;
    site[6] = 0x90;
    true
}

/// Relocates one early-boot marker cave blob for the active framebuffer and log buffer.
/// `fb_base == 0` (no framebuffer the caves can address): None for a cave that draws, others still relocate.
pub fn relocate_marker_cave(
    raw_cave: &[u8],
    fb_base: u64,
    fb_stride: u64,
    log_pa: u64,
) -> Option<Vec<u8>> {
    let mut buf = raw_cave.to_vec();
    relocate_marker_cave_in_place(&mut buf, fb_base, fb_stride, log_pa).then_some(buf)
}

/// The largest marker cave `relocate_marker_cave_in_place` takes.
pub const MARKER_CAVE_MAX: usize = 160;

/// `relocate_marker_cave` without allocating, for the loader after exit_boot_services: relocates
/// `buf` where it is. False (and `buf` untouched) if it is longer than `MARKER_CAVE_MAX`.
pub fn relocate_marker_cave_in_place(buf: &mut [u8], fb_base: u64, fb_stride: u64, log_pa: u64) -> bool {
    let clen = buf.len();
    if clen > MARKER_CAVE_MAX {
        return false;
    }
    let mut i = 0;
    while i + 4 <= clen {
        let v4 = u32::from_le_bytes([buf[i], buf[i + 1], buf[i + 2], buf[i + 3]]);
        let draws = v4 == 0xdead_0001
            || v4 & 0xffff_ff00 == 0x3322_1100
            || (i + 8 <= clen && u64::from_le_bytes(buf[i..i + 8].try_into().unwrap()) & 0xffff_ffff_ffff_0000 == 0x1122_3344_5566_0000);
        if draws && fb_base == 0 {
            return false;
        }
        if v4 == 0xdead_0001 {
            buf[i..i + 4].copy_from_slice(&((6 * fb_stride) as u32).to_le_bytes());
            i += 4;
            continue;
        }
        if v4 & 0xffff_ff00 == 0x3322_1100 {
            let k = (v4 & 0xff) as u64;
            let v = (fb_base + (k * 10 + 4) * fb_stride * 4) as u32;
            buf[i..i + 4].copy_from_slice(&v.to_le_bytes());
            i += 4;
            continue;
        }
        if i + 8 <= clen {
            let mut e = [0u8; 8];
            e.copy_from_slice(&buf[i..i + 8]);
            let v8 = u64::from_le_bytes(e);
            if v8 & 0xffff_ffff_ffff_0000 == 0x5566_7788_99aa_0000 {
                let k = (v8 >> 8) & 0xff;
                let v = KBASE + log_pa + k;
                buf[i..i + 8].copy_from_slice(&v.to_le_bytes());
                i += 8;
                continue;
            }
            if v8 & 0xffff_ffff_ffff_0000 == 0x1122_3344_5566_0000 {
                let k = (v8 >> 8) & 0xff;
                let mode = v8 & 0xff;
                let mut v = fb_base + (k * 10 + 4) * fb_stride * 4;
                if mode == 1 {
                    v += KBASE;
                }
                buf[i..i + 8].copy_from_slice(&v.to_le_bytes());
                i += 8;
                continue;
            }
        }
        i += 1;
    }
    true
}

fn rel32(from_next: u64, to: u64) -> [u8; 4] {
    ((to as i64 - from_next as i64) as i32).to_le_bytes()
}

/// putc stand-in for kprintf: appends `dil` to the serial ring at `ring_pa` (count at `count_pa`, ring length a power
/// of two), then tail-calls the kernel's own PE_kputc if it is set. All addresses are physical; code runs at
/// KBASE + pa, so the rip-relative offsets are the same. Clobbers only rax, rcx, rdx (caller-saved).
pub fn build_kputc_cave(cave_pa: u64, count_pa: u64, ring_pa: u64, ring_len: u64, kputc_ptr_pa: u64) -> Vec<u8> {
    let mut c: Vec<u8> = Vec::new();
    let at = |c: &Vec<u8>, extra: usize| cave_pa + (c.len() + extra) as u64;
    c.extend([0x48, 0x8b, 0x05]); // mov rax, [rip+count]
    let r = rel32(at(&c, 4), count_pa);
    c.extend(r);
    c.extend([0x89, 0xc1]); // mov ecx, eax
    c.extend([0x81, 0xe1]); // and ecx, ring_len - 1
    c.extend(((ring_len - 1) as u32).to_le_bytes());
    c.extend([0x48, 0x8d, 0x15]); // lea rdx, [rip+ring]
    let r = rel32(at(&c, 4), ring_pa);
    c.extend(r);
    c.extend([0x40, 0x88, 0x3c, 0x0a]); // mov [rdx+rcx], dil
    c.extend([0x48, 0xff, 0xc0]); // inc rax
    c.extend([0x48, 0x89, 0x05]); // mov [rip+count], rax
    let r = rel32(at(&c, 4), count_pa);
    c.extend(r);
    c.extend([0x48, 0x8b, 0x05]); // mov rax, [rip+PE_kputc]
    let r = rel32(at(&c, 4), kputc_ptr_pa);
    c.extend(r);
    c.extend([0x48, 0x85, 0xc0, 0x74, 0x02, 0xff, 0xe0, 0xc3]); // test rax,rax; jz ret; jmp rax; ret
    c
}

/// `lea cave(%rip), %rdx` for the kprintf site, replacing `mov PE_kputc(%rip), %rdx` (both 7 bytes).
pub fn kputc_site_patch(site_pa: u64, cave_pa: u64) -> [u8; 7] {
    let r = rel32(site_pa + 7, cave_pa);
    [0x48, 0x8d, 0x15, r[0], r[1], r[2], r[3]]
}
