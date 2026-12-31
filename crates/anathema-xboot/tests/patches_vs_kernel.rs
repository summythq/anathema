//! Checks the loader's patch tables, hook sites and caves against a real kernel, the way the loader meets them at boot.
//!
//! Set `ANATHEMA_KERNEL` to the kernel Mach-O the stick carries as `xkernel` (the KDK
//! `System/Library/Kernels/kernel` is byte-identical). Without it every test prints a note and passes, so a plain
//! `cargo test` stays offline. Set `ANATHEMA_XMARK` too to check an early-marker blob (`tools/m27/debian/xmark-273.bin`).
//! Set `ANATHEMA_XKC` to a stick's `xkc.bin` to check the patches of Apple's kexts the same way.
//! The tables in this tree are for the macOS 27.3 kernel of KDK 26C60 (26C62's xnu); a bump to another kernel starts by
//! running these.
//! `ADDRESSES` ties every address to a symbol and an offset: add an entry with every new patch or hook.
//!
//!   ANATHEMA_KERNEL=.../k_26C60/kdk_files/System/Library/Kernels/kernel \
//!   ANATHEMA_XMARK=tools/m27/debian/xmark-273.bin cargo test -p anathema-xboot --test patches_vs_kernel

use anathema_xboot::macho::{find_symbols, parse_kernel, rd32, rd64, KBASE};
use anathema_xboot::patches::{
    amd_topology, amd_topology_patches, apply_dyn_patch_in_buf, apply_patch_in_buf, patch_tsc_ratio_site, Patch, PatchOutcome, AMD_CAVE_PA, AMD_PATCHES, AMFI_STANDIN_PATCHES,
    CP2_PA, CP_INIT_PA, CP_PA, CP_TEXT_INIT_PA, CSR_INTERNAL_PATCHES, DEBUG_BUF_BASE_PA, DEBUG_BUF_INIT_VA,
    EARLY_NMI_PATCHES, EARLY_VM_PATCHES, FIXED_LOCATOR_PA, KEXTD_BUSY_PATCHES, KPRINTF_PATCHES, KPUTC_CAVE_PA, KPUTC_SITE_BYTES, KPUTC_SITE_PA,
    LOAD_INIT_PA, MARKER_MAGIC, MSGBUF_PA, MSG_MAGIC, NOKEXT_PATCHES, PE_KPUTC_PA, TSC_RATIO_SITE_PA, VM_MAP_EXEC_PA,
    WORK_INTERVAL_PATCHES, AMD_BACK_PA, AMD_SITE_PA, CPUID_FAMILY_PA, CPUID_MODEL_PA, CPUID_STEPPING_PA,
    PLATFORM_UUID_DONE_PA, tsc_leaf15_patch, AmdTopology, LOCK_PANIC_TIMEOUT, LOCK_PANIC_TIMEOUT_PA, VM_LOCK_PANIC_PATCHES,
};

use anathema_xboot::zerodiv::GUARDED_DIVS;
use anathema_xboot::ssealign::{SSE_CAVE_LEN, SSE_CAVE_PA, USER_TRAP_BYTES, USER_TRAP_PA};

/// Every kernel address the loader and its stubs use: (physical address, symbol, offset into it). Many patches expect a
/// bare function prologue, which matches wherever a function starts, so the address is checked against the symbol
/// table as well. Functions without a symbol of their own are offsets from the one before them.
const ADDRESSES: &[(u64, &str, u64)] = &[
    (0x200018, "__mh_execute_header", 0x18),
    (0x266e0a, "_mach_port_is_connection_for_service", 0x10a),
    (0x267e60, "_arcade_ast", 0x0),
    (0x2848e0, "_kalloc_data", 0x0),
    (0x284c20, "_kfree_ext", 0x0),
    (0x2850f0, "_kfree_data", 0x0),
    (0x299620, "_printf", 0x0),
    (0x342720, "_vm_map_create_options", 0x0),
    (0x3443d0, "_vm_map_enter_impl", 0x10d0),
    (0x3443e5, "_vm_map_enter_impl", 0x10e5),
    (0x345030, "_vm_map_enter_mem_object", 0x0),
    (0x351e80, "_vm_map_exec", 0x0),
    (0x351e86, "_vm_map_exec", 0x6),
    (0x3644a0, "_mach_make_memory_entry", 0x0),
    (0x39e330, "_vm_commpage_text_init", 0x0),
    (0x39e3d0, "_vm_commpage_init", 0x0),
    (0x3a4c00, "_vm_protect", 0x0),
    (0x3b5800, "_strlen", 0x0),
    (0x3d6810, "_pmap_create_options", 0x0),
    (0x3d6cd8, "_pmap_cpu_init", 0x28),
    (0x3d773e, "_pmap_bootstrap", 0x27e),
    (0x3d8f20, "_x86_64_protect_data_const", 0x0),
    (0x3e59c4, "_cpu_syscall_init", 0x14),
    (0x3e59fe, "_cpu_syscall_init", 0x4e),
    (0x3e5a1b, "_cpu_syscall_init", 0x6b),
    (0x3e6ec5, "_cpuid_set_info", 0x475),
    (0x3e6f0d, "_cpuid_set_info", 0x4bd),
    (0x3e6f85, "_cpuid_set_info", 0x535),
    (0x3e72c4, "_cpuid_set_info", 0x874),
    (0x3e7c9b, "_cpuid_set_info", 0x124b),
    (0x3e7ca5, "_cpuid_set_info", 0x1255),
    (0x3e7cae, "_cpuid_set_info", 0x125e),
    (0x3e7e84, "_cpuid_set_info", 0x1434),
    (0x3e7ea0, "_cpuid_set_info", 0x1450),
    (0x3e8200, "_cpuid_set_info", 0x17b0),
    (0x3e8967, "_cpuid_wa_required", 0x4a7),
    (0x3e89e3, "_cpuid_wa_required", 0x523),
    (0x3e8a35, "_cpuid_wa_required", 0x575),
    (0x3ea4ee, "_cpu_thread_alloc", 0x10e),
    (0x3ea502, "_cpu_thread_alloc", 0x122),
    (0x3ea5c2, "_cpu_thread_alloc", 0x1e2),
    (0x3eb9f0, "_x86_validate_topology", 0x0),
    (0x3f28b4, "_pstate_trace", 0x4),
    (0x3f56c0, "_copyin", 0x0),
    (0x3f5870, "_copyout", 0x0),
    (0x400880, "_user_trap", 0x0),
    (0x403b19, "_tsc_init", 0x1f9),
    (0x403b55, "_tsc_init", 0x235),
    (0x403b5e, "_tsc_init", 0x23e),
    (0x403c60, "_tsc_init", 0x340),
    (0x403d8d, "_tsc_init", 0x46d),
    (0x4043fc, "_commpage_post_ucode_update", 0x38c),
    (0x404440, "_commpage_populate", 0x0),
    (0x404ed0, "_commpage_text_populate", 0x0),
    (0x4052a0, "_commpage_update_mach_approximate_time", 0x0),
    (0x4052f0, "_commpage_update_mach_continuous_time", 0x0),
    (0x40885a, "_lapic_init", 0x20a),
    (0x4100ba, "_mtrr_update_all_cpus", 0x28a),
    (0x41074a, "_pat_init", 0x6a),
    (0x41e020, "_xcpm_bootstrap", 0x0),
    (0x41eb00, "_xcpm_init", 0x0),
    (0x45f2e0, "_random", 0x0),
    (0x6c7702, "_tcp_prr_update", 0xb2),
    (0x7c05db, "_csrctl", 0x7b),
    (0x7e6895, "_proc_exec_switch_task", 0x1045),
    (0x7e6e04, "_proc_exec_switch_task", 0x15b4),
    (0x7e7bc0, "_load_init_program", 0x0),
    (0x7e7bc6, "_load_init_program", 0x6),
    (0x7f7f20, "_proc_uniqueid", 0x0),
    (0x7f8330, "_proc_find", 0x0),
    (0x7f85f0, "_proc_rele", 0x0),
    (0x7f8d00, "_proc_pid", 0x0),
    (0x7faf20, "_proc_task", 0x0),
    (0x7fe1be, "_csops", 0xa2e),
    (0x816c10, "_sysctl_register_oid", 0x0),
    (0x817470, "_sysctl_handle_string", 0x0),
    (0x82dbd0, "_trust_cache_runtime_init", 0x0),
    (0x82ff97, "_usrctl", 0x197),
    (0x830067, "_get_lockdown_mode_state", 0x17),
    (0x8410e2, "_work_interval_ctl", 0x422),
    (0x851900, "_ubc_cs_blob_get", 0x0),
    (0x7bf8d0, "_csproc_get_platform_binary", 0x0),
    (0x7bf250, "_csblob_get_platform_binary", 0x0),
    (0x7bf240, "_csblob_get_addr", 0x0),
    (0x7bf230, "_csblob_get_size", 0x0),
    (0x7bf680, "_csblob_get_code_directory", 0x0),
    (0x8a9ee9, "_shared_region_map_and_slide_2_np", 0x2059),
    (0x96c060, "__ZN15OSMetaClassBase12safeMetaCastEPKS_PK11OSMetaClass", 0x0),
    (0x9731a0, "__ZNK12OSDictionary9getObjectEPKc", 0x0),
    (0x98cfe0, "__ZN6OSKext22loadKextWithIdentifierEPKcbbhhP7OSArray", 0x0),
    (0x9a0430, "__Z16OSUnserializeXMLPKcmPP8OSString", 0x0),
    (0x9dac60, "_IOSleep", 0x0),
    (0x9dcb79, "_StartIOKitMatching", 0x19),
    (0x9dcb9d, "_StartIOKitMatching", 0x3d),
    (0xa3e465, "__ZN22IOPlatformExpertDevice20generatePlatformUUIDEv", 0x405),
    (0xa8ce30, "_IOTaskGetEntitlement", 0x0),
    (0xabeac0, "_PE_get_primary_kc_format", 0x20),
    (0xabfabb, "_kprintf", 0x27b),
    (0xabfeaa, "_serial_init", 0xba),
    (0xac25b0, "_mac_policy_register", 0x0),
    (0xb04876, "_thread_corpse_continue", 0x12c6),
    (0xb07144, "_device_pager_data_initialize", 0x674),
    (0xb08642, "_vm_packing_pointer_invalid", 0x4f8),
    (0xb0b54b, "_i386_init", 0x7b),
    (0xb0ba2b, "_i386_init", 0x55b),
    (0xb0c73d, "_csblob_entitlements_dictionary_set", 0x11d),
    (0xb1566f, "__ZN14IOPMrootDomain20panicWithShutdownLogEj", 0x133),
    (0xe78de8, "_lock_panic_timeout", 0x0),
    (0xe90ee8, "_msgbuf", 0x0),
    (0xe9ab48, "_debug_buf_base", 0x0),
    (0xea3d28, "_debug_buf", 0x38),
    (0xff9288, "_commPagePtr32", 0x0),
    (0x1051f08, "__ZN12OSDictionary10gMetaClassE", 0x0),
    (0x10536e0, "_gIOPlatformUUIDAndSerialDone", 0x0),
    (0x105c990, "_PE_kputc", 0x0),
    (0x10bf14c, "_osversion", 0x6241c),
    (0x10bf14d, "_osversion", 0x6241d),
    (0x10bf150, "_osversion", 0x62420),
    (0x10f7ec8, "_commpage32_map", 0x0),
    (0x10f7ed0, "_commpage64_map", 0x0),
    (0x10f7ed8, "_commpage_text32_map", 0x0),
    (0x10f7ee0, "_commpage_text64_map", 0x0),
    (0x1110650, "_commpage_text64_location", 0x0),
    (0x1110658, "_commpage_text32_location", 0x0),
    (0x1184c98, "_kernel_map", 0x0),
    (0x11885c8, "_sysctl__security_mac_children", 0x0),
    (0x1188e00, "_KHEAP_DATA_PRIVATE", 0x0),
];

/// the addresses in use: patch tables, hook constants, the AMFI stand-in's functions and the literals in tools/xcp
fn addresses_in_use() -> Vec<u64> {
    let mut va: Vec<u64> = [
        EARLY_VM_PATCHES, EARLY_NMI_PATCHES, AMFI_STANDIN_PATCHES, CSR_INTERNAL_PATCHES, KEXTD_BUSY_PATCHES, WORK_INTERVAL_PATCHES, AMD_PATCHES,
        NOKEXT_PATCHES, VM_LOCK_PANIC_PATCHES, KPRINTF_PATCHES,
    ]
    .iter()
    .flat_map(|l| l.iter())
    // the early vm stubs are written into padding, not onto a symbol
    .filter(|p| p.expect.iter().any(|&b| b != 0))
    .map(|p| p.va)
    .chain(amd_topology_patches(&amd_topology(12, 2, 12)).iter().map(|p| p.va))
    .chain(tsc_leaf15_patch(0xa0655, 0, 0, 0, 1).iter().map(|p| p.va))
    .collect();
    va.extend(
        [
            VM_MAP_EXEC_PA, FIXED_LOCATOR_PA, LOAD_INIT_PA, CP_INIT_PA, CP_TEXT_INIT_PA, AMD_SITE_PA, AMD_BACK_PA,
            TSC_RATIO_SITE_PA, KPUTC_SITE_PA, PE_KPUTC_PA, MSGBUF_PA, DEBUG_BUF_BASE_PA, PLATFORM_UUID_DONE_PA,
            CPUID_FAMILY_PA, CPUID_MODEL_PA, CPUID_STEPPING_PA, USER_TRAP_PA,
        ]
        .map(|pa| KBASE + pa),
    );
    va.push(DEBUG_BUF_INIT_VA);
    va.extend(GUARDED_DIVS.iter().map(|d| d.site_va()));
    for f in ["commpage_stub.c", "commpage_enter.c", "loadkexts.c"] {
        let path = format!("{}/../../tools/xcp/{f}", env!("CARGO_MANIFEST_DIR"));
        let c = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("cannot read {path}: {e}"));
        va.extend(c.match_indices("0xffffff80").map(|(at, _)| u64::from_str_radix(&c[at + 2..at + 18], 16).expect("a kernel address")));
    }
    va
}

#[test]
fn every_address_in_use_names_its_symbol() {
    let missing: Vec<String> = addresses_in_use()
        .iter()
        .filter(|&&va| !ADDRESSES.iter().any(|a| KBASE + a.0 == va))
        .map(|va| format!("{va:#x}"))
        .collect();
    assert!(missing.is_empty(), "not in ADDRESSES: {missing:?}");
}

#[test]
fn addresses_are_at_their_symbols() {
    let Some(path) = env_path("ANATHEMA_KERNEL") else {
        eprintln!("ANATHEMA_KERNEL not set, skipping");
        return;
    };
    let k = std::fs::read(&path).unwrap_or_else(|e| panic!("cannot read {path}: {e}"));
    let names: Vec<&str> = ADDRESSES.iter().map(|a| a.1).collect();
    let bad: Vec<String> = ADDRESSES
        .iter()
        .zip(find_symbols(&k, &names))
        .filter_map(|(&(at, name, off), sym)| match sym {
            Some(s) if s + off == KBASE + at => None,
            Some(s) => Some(format!("{at:#x}: {name}+{off:#x} is at {:#x} in this kernel", s + off - KBASE)),
            None => Some(format!("{at:#x}: no symbol {name}")),
        })
        .collect();
    assert!(bad.is_empty(), "addresses that moved:\n{}", bad.join("\n"));
}

/// the kernel laid out as the loader leaves it in memory: index = physical address = virtual address - KBASE
fn kernel_image() -> Option<Vec<u8>> {
    let Some(path) = env_path("ANATHEMA_KERNEL") else {
        eprintln!("ANATHEMA_KERNEL not set, skipping");
        return None;
    };
    let k = std::fs::read(&path).unwrap_or_else(|e| panic!("cannot read {path}: {e}"));
    let info = parse_kernel(&k).expect("kernel parses");
    let mut img = vec![0u8; info.end_pa as usize];
    for s in &info.segs {
        let n = s.fsize.min(s.vmsize) as usize;
        img[s.pa as usize..s.pa as usize + n].copy_from_slice(&k[s.off as usize..s.off as usize + n]);
    }
    Some(img)
}

fn asset(name: &str) -> Vec<u8> {
    let p = format!("{}/../anathema-setup/assets/{name}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read(&p).unwrap_or_else(|e| panic!("cannot read {p}: {e}"))
}

/// no two of the (name, start, end) ranges overlap
fn disjoint(r: &[(&str, u64, u64)]) {
    for (i, x) in r.iter().enumerate() {
        for y in &r[i + 1..] {
            assert!(x.2 <= y.1 || y.2 <= x.1, "{} {:#x}..{:#x} overlaps {} {:#x}..{:#x}", x.0, x.1, x.2, y.0, y.1, y.2);
        }
    }
}

/// a path from the environment; a relative one is taken from the workspace root, not the crate directory
fn env_path(var: &str) -> Option<String> {
    let v = std::env::var(var).ok()?;
    if std::path::Path::new(&v).is_absolute() {
        return Some(v);
    }
    Some(format!("{}/../../{v}", env!("CARGO_MANIFEST_DIR")))
}

fn is_zero(img: &[u8], pa: u64, len: usize) -> bool {
    img[pa as usize..pa as usize + len].iter().all(|&b| b == 0)
}

/// the patch lists in the order main.rs applies them
fn apply_lists(img: &mut [u8], lists: &[&[Patch]]) -> Vec<String> {
    let mut bad = Vec::new();
    for pt in lists.iter().flat_map(|l| l.iter()) {
        let r = apply_patch_in_buf(&mut img[..], KBASE, pt);
        // the stick's xkernel already carries kpatch_csvalid.py's csops patch
        if r != PatchOutcome::Applied && r != PatchOutcome::AlreadyApplied {
            bad.push(format!("{:#x} {:?}: {}", pt.va, r, &pt.why[..pt.why.len().min(60)]));
        }
    }
    bad
}

#[test]
fn every_patch_applies_in_loader_order() {
    let Some(mut img) = kernel_image() else { return };
    // kernel with a kext collection (the normal case): NOKEXT_PATCHES not wanted, csr internal wanted (anx_apple_internal=1)
    let bad = apply_lists(
        &mut img,
        &[
            EARLY_VM_PATCHES,
            EARLY_NMI_PATCHES,
            AMFI_STANDIN_PATCHES,
            CSR_INTERNAL_PATCHES,
            KEXTD_BUSY_PATCHES,
            WORK_INTERVAL_PATCHES,
            KPRINTF_PATCHES,
            VM_LOCK_PANIC_PATCHES,
            AMD_PATCHES,
        ],
    );
    // "force PENRYN" shares its site with the AMD cpuid spoof cave, which the loader writes first: it logs a skip
    let bad: Vec<_> = bad.into_iter().filter(|b| !b.contains("force PENRYN")).collect();
    assert!(bad.is_empty(), "patches that do not apply:\n{}", bad.join("\n"));
}

/// the loader scales lock_panic_timeout only from the kernel's own initial value: it is a plain data word, so it is
/// read at the symbol and checked against xnu's 0xf000000
#[test]
fn lock_panic_timeout_holds_the_bare_metal_value() {
    let Some(img) = kernel_image() else { return };
    assert_eq!(rd64(&img, LOCK_PANIC_TIMEOUT_PA as usize), LOCK_PANIC_TIMEOUT);
}

#[test]
fn nokext_patch_applies() {
    let Some(mut img) = kernel_image() else { return };
    let bad = apply_lists(&mut img, &[NOKEXT_PATCHES]);
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

#[test]
fn hook_sites_match_and_caves_are_empty() {
    let Some(img) = kernel_image() else { return };
    let at = |pa: u64, n: usize| &img[pa as usize..pa as usize + n];
    // vm_map_exec, fixed locator and load_init_program prologues, and the two commpage init functions
    assert_eq!(at(VM_MAP_EXEC_PA, 6), [0x55, 0x48, 0x89, 0xe5, 0x41, 0x57]);
    assert_eq!(
        at(FIXED_LOCATOR_PA, 21),
        [0x55, 0x48, 0x89, 0xe5, 0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x53, 0x48, 0x83, 0xec, 0x38, 0x4c, 0x8b, 0x57, 0x18]
    );
    assert_eq!(at(LOAD_INIT_PA, 8), [0x55, 0x48, 0x89, 0xe5, 0x41, 0x57, 0x41, 0x56]);
    assert_eq!(at(USER_TRAP_PA, 6), USER_TRAP_BYTES);
    for d in GUARDED_DIVS {
        assert_eq!(&img[d.site as usize..d.site as usize + d.expect.len()], d.expect, "{}", d.why);
        assert!(is_zero(&img, d.cave, d.code.len()), "the cave of a guarded division is not empty");
    }
    assert!(is_zero(&img, SSE_CAVE_PA, SSE_CAVE_LEN), "misaligned sse cave is not empty");
    assert_eq!(at(CP_INIT_PA, 5), [0x55, 0x48, 0x89, 0xe5, 0x83]);
    assert_eq!(at(CP_TEXT_INIT_PA, 5), [0x55, 0x48, 0x89, 0xe5, 0x83]);
    let mut site = at(TSC_RATIO_SITE_PA, 7).to_vec();
    assert!(patch_tsc_ratio_site(&mut site, 20), "tsc ratio site bytes changed");
    // the stubs the loader copies in land in padding: the commpage stub, the commpage enter stub and the amd cave
    let (cp, cp2) = (asset("xcp.bin"), asset("xcp2.bin"));
    assert!(is_zero(&img, CP_PA, cp.len().min(0x400)), "commpage stub cave is not empty");
    assert!(is_zero(&img, CP2_PA, cp2.len()), "commpage enter stub cave is not empty");
    assert!(is_zero(&img, AMD_CAVE_PA, 26), "amd cpuid spoof cave is not empty");
    // boot report: the kprintf site loads PE_kputc, its cave (51 bytes of code) is padding, and the log and panic
    // buffer words hold what the loader expects before it repoints them
    assert_eq!(at(KPUTC_SITE_PA, 7), KPUTC_SITE_BYTES);
    let disp = i32::from_le_bytes(at(KPUTC_SITE_PA + 3, 4).try_into().unwrap()) as i64;
    assert_eq!((KPUTC_SITE_PA as i64 + 7 + disp) as u64, PE_KPUTC_PA);
    assert!(is_zero(&img, KPUTC_CAVE_PA, 51), "kprintf cave is not empty");
    assert_eq!(rd32(&img, MSGBUF_PA as usize), MSG_MAGIC);
    assert_eq!(rd64(&img, DEBUG_BUF_BASE_PA as usize), DEBUG_BUF_INIT_VA);
    assert_eq!(rd64(&img, DEBUG_BUF_BASE_PA as usize + 8), DEBUG_BUF_INIT_VA);
    let mut ranges = vec![
        ("misaligned sse cave", SSE_CAVE_PA, SSE_CAVE_PA + SSE_CAVE_LEN as u64),
        ("kprintf cave", KPUTC_CAVE_PA, KPUTC_CAVE_PA + 51),
        ("early vm stubs", 0xc4_d700, 0xc4_d800 + 232),
        ("commpage stub", CP_PA, CP_PA + cp.len() as u64),
        ("commpage enter stub", CP2_PA, CP2_PA + cp2.len() as u64),
        ("amd cpuid spoof cave", AMD_CAVE_PA, AMD_CAVE_PA + 26),
    ];
    ranges.extend(GUARDED_DIVS.iter().map(|d| ("guarded division cave", d.cave, d.cave + d.code.len() as u64)));
    disjoint(&ranges);
}

#[test]
fn early_pv_repair_calls_its_own_function() {
    // the entry saves the registers and calls the function after its last jump. an unresolved call goes to the next
    // instruction instead, which pops the saved registers in the wrong order: the kernel stopped there once
    let code = EARLY_VM_PATCHES.iter().find(|p| p.why == "early pv repair code").unwrap().replace;
    assert_eq!(code[0xd], 0xe8);
    let to = 0x12 + i32::from_le_bytes(code[0xe..0x12].try_into().unwrap()) as usize;
    assert_eq!(&code[to - 2..to], &[0xff, 0xe0], "jmp rax, to pmap_remove_options");
    assert_eq!(&code[to..to + 3], &[0x48, 0x89, 0xd0], "mov rax, rdx: the size of the range");
    // and it ends below the next user of the page, the AMFI marker's cave
    assert!(0xc4_d800 + code.len() <= 0xc4_d900);
}

#[test]
fn xmark_sites_match_and_caves_are_empty() {
    let Some(img) = kernel_image() else { return };
    let Some(path) = env_path("ANATHEMA_XMARK") else {
        eprintln!("ANATHEMA_XMARK not set, skipping");
        return;
    };
    let b = std::fs::read(&path).unwrap_or_else(|e| panic!("cannot read {path}: {e}"));
    assert_eq!(rd32(&b, 0), MARKER_MAGIC);
    let (mut o, mut caves) = (8usize, Vec::new());
    for i in 0..rd32(&b, 4) {
        let site = rd64(&b, o) as usize;
        let slen = b[o + 8] as usize;
        let cmp = slen.min(8);
        let cave = rd64(&b, o + 17);
        let clen = u16::from_le_bytes([b[o + 25], b[o + 26]]) as usize;
        assert_eq!(&img[site..site + cmp], &b[o + 9..o + 9 + cmp], "entry {i}: site {site:#x} bytes differ");
        assert!(is_zero(&img, cave, clen), "entry {i}: cave {cave:#x} is not empty");
        caves.push((cave, cave + clen as u64, i));
        o += 27 + clen;
    }
    caves.sort();
    for w in caves.windows(2) {
        assert!(w[0].1 <= w[1].0, "caves of entries {} and {} overlap", w[0].2, w[1].2);
    }
    // and none of them sits on a stub the loader writes itself (the 0xc4d700 early vm stubs, the commpage stubs)
    let (cp, cp2) = (asset("xcp.bin"), asset("xcp2.bin"));
    let mut loader = vec![(SSE_CAVE_PA, SSE_CAVE_PA + SSE_CAVE_LEN as u64), (KPUTC_CAVE_PA, KPUTC_CAVE_PA + 51), (0xc4_d700u64, 0xc4_d800 + 232), (CP_PA, CP_PA + cp.len() as u64), (CP2_PA, CP2_PA + cp2.len() as u64), (AMD_CAVE_PA, AMD_CAVE_PA + 26)];
    loader.extend(GUARDED_DIVS.iter().map(|d| (d.cave, d.cave + d.code.len() as u64)));
    for (lo, hi, i) in &caves {
        for (a, z) in &loader {
            assert!(hi <= a || z <= lo, "entry {i}: cave {lo:#x} overlaps a loader stub at {a:#x}");
        }
    }
}

#[test]
fn amd_topology_patches_apply_after_the_static_ones() {
    let Some(mut img) = kernel_image() else { return };
    assert!(apply_lists(&mut img, &[AMD_PATCHES]).is_empty());
    for pt in amd_topology_patches(&amd_topology(12, 2, 12)) {
        let r = apply_dyn_patch_in_buf(&mut img[..], KBASE, &pt);
        assert_eq!(r, PatchOutcome::Applied, "{:#x} {}", pt.va, pt.why);
    }
}

#[test]
fn hybrid_intel_patches_apply_with_the_msr_set() {
    let Some(mut img) = kernel_image() else { return };
    let msr: Vec<Patch> = AMD_PATCHES.iter().filter(|p| p.why.contains("msr") || p.why.contains("xcpm")).map(|p| Patch { va: p.va, expect: p.expect, replace: p.replace, why: p.why }).collect();
    // the loader writes the made patches first
    for pt in amd_topology_patches(&AmdTopology::FLAT) {
        assert_eq!(apply_dyn_patch_in_buf(&mut img[..], KBASE, &pt), PatchOutcome::Applied, "{:#x} {}", pt.va, pt.why);
    }
    assert!(apply_lists(&mut img, &[&msr]).is_empty());
}

#[test]
fn leaf15_patch_applies_and_keeps_the_rest_of_the_site() {
    let Some(mut img) = kernel_image() else { return };
    let hz = 3_600_000_000u64;
    let pt = tsc_leaf15_patch(0xa0655, 0x16, 0, 0, hz).unwrap();
    let at = (pt.va - KBASE) as usize;
    let before = img[at..at + 64].to_vec();
    assert_eq!(apply_dyn_patch_in_buf(&mut img[..], KBASE, &pt), PatchOutcome::Applied);
    let now = &img[at..at + 64];
    assert_eq!(now[..2], [0x48, 0xb8]);
    assert_eq!(now[2..10], hz.to_le_bytes());
    // the jump lands behind the second division, on the first byte the patch does not own
    assert_eq!(now[10], 0xeb);
    assert_eq!(12 + now[11] as usize, pt.expect.len());
    assert_eq!(now[12..], before[12..]);
}

/// The AMFI stand-in and AnathemaAMFI's MAC policy fill interface slots by offset, so the offsets must be the ones
/// the kernel loads: a slot that moved would answer for another function.
#[test]
fn interface_slots_are_the_offsets_the_kernel_calls() {
    let mut page = vec![0u8; 0x1000];
    anathema_xboot::boot_data::write_amfi_standin(&mut page, 0);
    let filled: Vec<u32> = (0..256u32).filter(|&i| rd64(&page, i as usize * 8) != 0x800).map(|i| i * 8).collect();
    assert_eq!(filled, [0x1a8, 0x1c8, 0x1d8, 0x1e8]);
    let iface = format!("{}/../../tools/m27/kext/AnathemaAMFI/amfi_iface.c", env!("CARGO_MANIFEST_DIR"));
    let iface = std::fs::read_to_string(&iface).unwrap_or_else(|e| panic!("The drivers are missing (tools/m27/kext is empty). Run: git submodule update --init (cannot read {iface}: {e})"));
    for d in ["SLOT_ADJUST_CONTEXT 0x1a8", "SLOT_ENT_BOOL 0x1c8", "SLOT_ENT_STRING 0x1d8", "SLOT_ENT_OBJECT 0x1e8"] {
        assert!(iface.contains(&format!("#define {d}")), "the pinned drivers (tools/m27/kext) do not match the loader: amfi_iface.c has no {d}");
    }
    let policy = format!("{}/../../tools/m27/kext/AnathemaAMFI/policy.c", env!("CARGO_MANIFEST_DIR"));
    let policy = std::fs::read_to_string(&policy).unwrap_or_else(|e| panic!("cannot read {policy}: {e}"));
    assert!(policy.contains("#define ANX_SLOT_POLICY_SYSCALL (0x3a8 / 8)"), "the pinned drivers (tools/m27/kext) do not match the loader: policy.c's slot");

    let Some(path) = env_path("ANATHEMA_KERNEL") else {
        eprintln!("ANATHEMA_KERNEL not set, skipping");
        return;
    };
    let k = std::fs::read(&path).unwrap_or_else(|e| panic!("cannot read {path}: {e}"));
    let img = kernel_image().unwrap();
    // (function, offset, instruction up to the slot's disp32, slot): call [reg + slot], or mov rax, [rax + slot]
    let sites: [(&str, u64, &[u8], u32); 7] = [
        ("_ubc_cs_blob_add", 0x712, &[0xff, 0x90], 0x1a8),
        ("_IOTaskHasEntitlement", 0x48, &[0xff, 0x91], 0x1c8),
        ("_IOCurrentTaskHasEntitlement", 0x42, &[0xff, 0x91], 0x1c8),
        ("_IOTaskHasStringEntitlement", 0x56, &[0xff, 0x91], 0x1d8),
        ("__ZN12IOUserClient21copyClientEntitlementEP4taskPKc", 0x52, &[0xff, 0x91], 0x1e8),
        ("___mac_syscall", 0x301, &[0x48, 0x8b, 0x80], 0x3a8),
        ("___mac_syscall", 0x523, &[0x48, 0x8b, 0x80], 0x3a8),
    ];
    let names: Vec<&str> = sites.iter().map(|s| s.0).collect();
    for ((name, off, op, slot), sym) in sites.into_iter().zip(find_symbols(&k, &names)) {
        let pa = (sym.unwrap_or_else(|| panic!("no symbol {name}")) + off - KBASE) as usize;
        let want = [op, &slot.to_le_bytes()].concat();
        assert_eq!(&img[pa..pa + want.len()], &want[..], "{name}+{off:#x}");
    }
    // the boolean query's convention: (proc, key) in rdi, rsi and 0 means "has it" (test eax, eax; sete r14b)
    let has = (find_symbols(&k, &["_IOTaskHasEntitlement"])[0].unwrap() + 0x42 - KBASE) as usize;
    assert_eq!(&img[has..has + 6], &[0x48, 0x89, 0xc7, 0x48, 0x89, 0xde]);
    assert_eq!(&img[has + 12..has + 21], &[0x45, 0x31, 0xf6, 0x85, 0xc0, 0x41, 0x0f, 0x94, 0xc6]);
}

/// The sites in Apple's kexts are found by their bytes alone, so a new KDK can lose them without any error: the xhci one
/// was that of macOS 26's driver and matched nothing in 27.3's.
#[test]
fn kext_patches_match_once() {
    use anathema_xboot::patches::{patch_pci_10bit_tags, patch_xhci_intx};
    let Ok(path) = std::env::var("ANATHEMA_XKC") else {
        println!("ANATHEMA_XKC not set, kext patches not checked");
        return;
    };
    let mut kc = std::fs::read(path).unwrap();
    assert_eq!(patch_xhci_intx(&mut kc), 1, "AppleUSBXHCIPCI::start");
    assert_eq!(patch_pci_10bit_tags(&mut kc), 1, "IOPCIFamily probeBusGated");
}

/// The loader's checks of a collection know Apple's real Quarantine.kext of 26C60's KDK (macOS 27.3) by its text, and miss
/// it when it isn't there. A made-up collection (tests/boot_data.rs) can't show that.
#[test]
fn a_real_collection_passes_the_loaders_checks() {
    use anathema_xboot::boot_data::{amfi_pairing, sandbox_pairing, QUARANTINE_POLICY_TEXT};
    let Ok(path) = std::env::var("ANATHEMA_XKC") else {
        println!("ANATHEMA_XKC not set, the loader's checks not tried on a real collection");
        return;
    };
    let xcp3 = include_bytes!("../../anathema-setup/assets/xcp3.bin");
    let mut kc = std::fs::read(path).unwrap();
    amfi_pairing(&kc, true).unwrap();
    assert!(sandbox_pairing(&kc, true, xcp3).unwrap().starts_with("AnathemaSandbox"));
    let at: Vec<usize> = kc.windows(QUARANTINE_POLICY_TEXT.len()).enumerate().filter(|(_, w)| *w == QUARANTINE_POLICY_TEXT).map(|(i, _)| i).collect();
    assert_eq!(at.len(), 1, "one policy of that name");
    kc[at[0] + 1] = b'X';
    assert!(sandbox_pairing(&kc, true, xcp3).unwrap_err().contains("Quarantine.kext"));
}
