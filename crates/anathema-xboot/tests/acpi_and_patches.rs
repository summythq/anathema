use anathema_xboot::acpi::{
    acpi_sum, append_table_to_xsdt, build_amd_cpu_ssdt, scan_aml_for_cpus, update_rsdp_xsdt,
};
use anathema_xboot::macho::KBASE;
use anathema_xboot::patches::{
    apply_patch_in_buf, build_amd_cpuid_spoof_cave, cpuid_family_model, intel_needs_cpuid_spoof, intel_takes_msr_patches, intel_topology, patches_out_of_place, tsc_leaf15_patch, IntelCpu, IntelTopology, commpage_enter_blob_fits, loadkexts_blob_fits,
    patch_analytics_hub, patch_jmp_rel32, patch_pci_10bit_tags, patch_tsc_ratio_site, patch_xhci_intx, patch_xhci_read64_split, patch_xhci_write64_split, prepare_commpage_enter_blob,
    prepare_loadkexts_blob, relocate_marker_cave, relocate_marker_cave_in_place, relocate_placeholder, Patch,
    PatchOutcome, AMD_PATCHES, AMFI_STANDIN_PATCHES, COMMPAGE_ENTER_PLACEHOLDER, CSR_INTERNAL_PATCHES,
    EARLY_NMI_PATCHES, EARLY_VM_PATCHES, KEXTD_BUSY_PATCHES, KPRINTF_PATCHES, LOADKEXTS_PLACEHOLDER, LOG_PA, MARKER_CAVE_MAX, NOKEXT_PATCHES,
    qtn_wait_ms, write_qtn_mailbox, QTN_SIGNAL_TEXT, vm_patches, LOCK_PANIC_TIMEOUT, LOCK_PANIC_TIMEOUT_PA, VM_LOCK_PANIC_PATCHES, VM_TIMEOUT_SHIFT, WORK_INTERVAL_PATCHES,
};

#[test]
fn acpi_checksum_and_aml_cpu_scan() {
    let mut tbl = vec![0u8; 40];
    tbl[..4].copy_from_slice(b"TEST");
    tbl[4..8].copy_from_slice(&40u32.to_le_bytes());
    tbl[10] = 0x12;
    tbl[39] = 0xef;
    tbl[9] = acpi_sum(&tbl);
    assert_eq!(tbl.iter().fold(0u8, |a, &b| a.wrapping_add(b)), 0);

    // Too short -> empty scan
    let short = scan_aml_for_cpus(&[0u8; 36]);
    assert!(!short.has_processor);
    assert_eq!(short.pltf_cpus, 0);

    // ACPI0007 without PLTF/C000 -> ignored
    let mut no_pltf = vec![0u8; 64];
    no_pltf[36..44].copy_from_slice(b"ACPI0007");
    assert_eq!(scan_aml_for_cpus(&no_pltf).pltf_cpus, 0);

    // Valid B550-style DSDT body with PLTF, C000, and 4 ACPI0007 devices
    let mut b550 = vec![0u8; 36];
    b550.extend_from_slice(b"PLTF");
    b550.extend_from_slice(b"C000");
    for _ in 0..4 {
        b550.extend_from_slice(b"ACPI0007");
    }
    let s1 = scan_aml_for_cpus(&b550);
    assert!(!s1.has_processor);
    assert_eq!(s1.pltf_cpus, 4);

    // Existing ProcessorOp (0x5b 0x83) is reported
    b550.extend_from_slice(&[0x5b, 0x83]);
    let s2 = scan_aml_for_cpus(&b550);
    assert!(s2.has_processor);
    assert_eq!(s2.pltf_cpus, 4);

    // Thread count is capped at 32
    let mut many = vec![0u8; 36];
    many.extend_from_slice(b"PLTF C000 ");
    for _ in 0..40 {
        many.extend_from_slice(b"ACPI0007 ");
    }
    assert_eq!(scan_aml_for_cpus(&many).pltf_cpus, 32);
}

#[test]
fn builds_valid_amd_cpu_ssdt_and_updates_xsdt_rsdp() {
    let ssdt = build_amd_cpu_ssdt(16);
    assert_eq!(&ssdt[..4], b"SSDT");
    assert_eq!(u32::from_le_bytes(ssdt[4..8].try_into().unwrap()) as usize, ssdt.len());
    assert_eq!(&ssdt[10..16], b"ANTHMA");
    assert_eq!(&ssdt[16..24], b"CPUR\0\0\0\0");
    assert_eq!(ssdt.iter().fold(0u8, |a, &b| a.wrapping_add(b)), 0);
    // ScopeOp (0x10), 2-byte PkgLength, \_SB_
    assert_eq!(ssdt[36], 0x10);
    assert_eq!(&ssdt[39..44], b"\\_SB_");
    let pkg_len = ((ssdt[38] as usize) << 4) | ((ssdt[37] as usize) & 0x0f);
    assert_eq!(pkg_len, ssdt.len() - 37);
    assert!(ssdt.windows(16).any(|w| w == b"PR00\x00\x10\x08\x00\x00\x06\xa4\\\x2f\x03_S"));
    assert!(ssdt.windows(12).any(|w| w == b"_SB_PLTFC000"));
    assert!(ssdt.windows(12).any(|w| w == b"_SB_PLTFC00F"));

    // XSDT append
    let mut xsdt = vec![0u8; 44];
    xsdt[..4].copy_from_slice(b"XSDT");
    xsdt[4..8].copy_from_slice(&44u32.to_le_bytes());
    xsdt[36..44].copy_from_slice(&0x1000_0000u64.to_le_bytes());
    xsdt[9] = acpi_sum(&xsdt);

    let new_xsdt = append_table_to_xsdt(&xsdt, 0x2000_1000).unwrap();
    assert_eq!(new_xsdt.len(), 52);
    assert_eq!(u32::from_le_bytes(new_xsdt[4..8].try_into().unwrap()), 52);
    assert_eq!(
        u64::from_le_bytes(new_xsdt[44..52].try_into().unwrap()),
        0x2000_1000
    );
    assert_eq!(new_xsdt.iter().fold(0u8, |a, &b| a.wrapping_add(b)), 0);
    assert!(append_table_to_xsdt(b"BAD!", 0x1000).is_none());

    // RSDP v1 rejected, v2 updated with valid extended checksum
    let mut rsdp_v1 = vec![0u8; 36];
    assert!(!update_rsdp_xsdt(&mut rsdp_v1, 0x2000_0000));

    let mut rsdp_v2 = vec![0u8; 36];
    rsdp_v2[..8].copy_from_slice(b"RSD PTR ");
    rsdp_v2[15] = 2;
    assert!(update_rsdp_xsdt(&mut rsdp_v2, 0x3000_4000));
    assert_eq!(
        u64::from_le_bytes(rsdp_v2[24..32].try_into().unwrap()),
        0x3000_4000
    );
    assert_eq!(rsdp_v2.iter().fold(0u8, |a, &b| a.wrapping_add(b)), 0);
}

#[test]
fn static_patch_tables_are_consistent_and_non_overlapping() {
    for (name, table) in [
        ("AMD_PATCHES", AMD_PATCHES),
        ("NOKEXT_PATCHES", NOKEXT_PATCHES),
        ("EARLY_VM_PATCHES", EARLY_VM_PATCHES),
        ("EARLY_NMI_PATCHES", EARLY_NMI_PATCHES),
        ("KEXTD_BUSY_PATCHES", KEXTD_BUSY_PATCHES),
        ("WORK_INTERVAL_PATCHES", WORK_INTERVAL_PATCHES),
        ("KPRINTF_PATCHES", KPRINTF_PATCHES),
        ("CSR_INTERNAL_PATCHES", CSR_INTERNAL_PATCHES),
        ("VM_LOCK_PANIC_PATCHES", VM_LOCK_PANIC_PATCHES),
    ] {
        assert!(!table.is_empty(), "{name} should not be empty");
        let mut ranges: Vec<(u64, u64, &str)> = Vec::new();
        for p in table {
            assert!(p.va >= KBASE, "{name}: {} below KBASE", p.why);
            assert!(!p.expect.is_empty(), "{name}: {} empty expect", p.why);
            assert_eq!(
                p.expect.len(),
                p.replace.len(),
                "{name}: {} length mismatch",
                p.why
            );
            assert!(!p.why.is_empty(), "{name}: missing reason");
            ranges.push((p.va, p.va + p.expect.len() as u64, p.why));
        }
        ranges.sort_by_key(|r| r.0);
        for w in ranges.windows(2) {
            assert!(
                w[0].1 <= w[1].0,
                "{name}: overlapping patches `{}` ({:#x}..{:#x}) and `{}` ({:#x}..{:#x})",
                w[0].2,
                w[0].0,
                w[0].1,
                w[1].2,
                w[1].0,
                w[1].1,
            );
        }
    }
}

/// main.rs applies the amd patches that name msr or xcpm on intel cpus too, where the lpss uart can be real
#[test]
fn intel_keeps_its_lpss_uart() {
    let p = AMD_PATCHES.iter().find(|p| p.va == KBASE + 0xab_feaa).unwrap();
    assert!(!p.why.contains("msr") && !p.why.contains("xcpm"), "{}", p.why);
}

#[test]
fn applies_skips_and_bounds_checks_patches() {
    let p = Patch {
        va: KBASE + 0x10,
        expect: &[0x55, 0x48, 0x89, 0xe5],
        replace: &[0xc3, 0x90, 0x90, 0x90],
        why: "test patch",
    };

    let mut buf = vec![0xaa; 32];
    buf[0x10..0x14].copy_from_slice(&[0x55, 0x48, 0x89, 0xe5]);
    assert_eq!(apply_patch_in_buf(&mut buf, KBASE, &p), PatchOutcome::Applied);
    assert_eq!(&buf[0x10..0x14], &[0xc3, 0x90, 0x90, 0x90]);

    // Running again sees the replaced bytes, reports them as done without mutating
    assert_eq!(
        apply_patch_in_buf(&mut buf, KBASE, &p),
        PatchOutcome::AlreadyApplied
    );
    let mut other = vec![0xaa; 32];
    assert_eq!(apply_patch_in_buf(&mut other, KBASE, &p), PatchOutcome::SkippedBytesDiffer);
    assert_eq!(&buf[0x10..0x14], &[0xc3, 0x90, 0x90, 0x90]);

    // Out-of-bounds checks
    assert_eq!(
        apply_patch_in_buf(&mut buf, KBASE + 0x20, &p),
        PatchOutcome::OutOfBounds
    );
    assert_eq!(
        apply_patch_in_buf(&mut buf[..0x12], KBASE, &p),
        PatchOutcome::OutOfBounds
    );
}

#[test]
fn vm_lock_panic_timeout_is_the_kernels_own_vm_value() {
    let [p] = VM_LOCK_PANIC_PATCHES else { panic!("one patch") };
    assert_eq!(p.va, KBASE + LOCK_PANIC_TIMEOUT_PA);
    // xnu's x86 default (osfmk/i386/locks_i386.c), and what ml_init_lock_timeout makes of it under a hypervisor
    // with the default vti of 6: 64 times as long, about 4.5 s at 3.6 GHz instead of 70 ms
    assert_eq!(LOCK_PANIC_TIMEOUT, 251_658_240);
    assert_eq!(VM_TIMEOUT_SHIFT, 6);
    assert_eq!(u64::from_le_bytes(p.expect.try_into().unwrap()), 0xf00_0000);
    assert_eq!(u64::from_le_bytes(p.replace.try_into().unwrap()), 0x3_c000_0000);

    // the data word as the kernel file has it, between two neighbours that must not change
    let mut buf = [0x11u8; 24];
    buf[8..16].copy_from_slice(&0xf00_0000u64.to_le_bytes());
    assert_eq!(apply_patch_in_buf(&mut buf, p.va - 8, p), PatchOutcome::Applied);
    assert_eq!(u64::from_le_bytes(buf[8..16].try_into().unwrap()), 0xf00_0000 << 6);
    assert_eq!((&buf[..8], &buf[16..]), (&[0x11u8; 8][..], &[0x11u8; 8][..]));

    // fails closed: any other value (another kernel, or one the kernel scaled itself) is left alone
    for other in [0u64, 0xf00_0001, 0x1e00_0000, 0x3c_0000_0000] {
        let mut word = other.to_le_bytes();
        assert_eq!(apply_patch_in_buf(&mut word, p.va, p), PatchOutcome::SkippedBytesDiffer, "{other:#x}");
        assert_eq!(u64::from_le_bytes(word), other);
    }
}

#[test]
fn lock_panic_timeout_patch_only_under_a_hypervisor() {
    let at_site = |l: &[Patch]| l.iter().any(|p| p.va == KBASE + LOCK_PANIC_TIMEOUT_PA);
    // real hardware: nothing from the vm list, so the kernel keeps its bare-metal value
    assert!(vm_patches(false).is_empty());
    assert!(!at_site(vm_patches(false)));
    let mut word = LOCK_PANIC_TIMEOUT.to_le_bytes();
    for p in vm_patches(false) {
        apply_patch_in_buf(&mut word, KBASE + LOCK_PANIC_TIMEOUT_PA, p);
    }
    assert_eq!(u64::from_le_bytes(word), LOCK_PANIC_TIMEOUT);
    // under a hypervisor: the lock_panic_timeout patch, and it scales the word
    assert!(at_site(vm_patches(true)));
    // a const has no fixed address, so compare what the list holds
    let on: Vec<_> = vm_patches(true).iter().map(|p| (p.va, p.expect, p.replace)).collect();
    let want: Vec<_> = VM_LOCK_PANIC_PATCHES.iter().map(|p| (p.va, p.expect, p.replace)).collect();
    assert_eq!(on, want);
    for p in vm_patches(true) {
        assert_eq!(apply_patch_in_buf(&mut word, KBASE + LOCK_PANIC_TIMEOUT_PA, p), PatchOutcome::Applied);
    }
    assert_eq!(u64::from_le_bytes(word), LOCK_PANIC_TIMEOUT << 6);
}

#[test]
fn csr_internal_patch_stacks_on_the_csrctl_standin() {
    let opt_in = &CSR_INTERNAL_PATCHES[0];
    let standin = AMFI_STANDIN_PATCHES
        .iter()
        .find(|p| p.va == opt_in.va)
        .expect("the csrctl stand-in patches the same site");

    let mut buf = standin.expect.to_vec();
    assert_eq!(apply_patch_in_buf(&mut buf, standin.va, standin), PatchOutcome::Applied);
    assert_eq!(apply_patch_in_buf(&mut buf, standin.va, opt_in), PatchOutcome::Applied);
    // mov edx, 0x12: allow-unrestricted-fs (0x2) | allow-apple-internal (0x10)
    assert_eq!(&buf[..5], &[0xba, 0x12, 0x00, 0x00, 0x00]);
}

#[test]
fn patches_pci_10bit_tags_tsc_ratio_and_jumps() {
    const SIG: [u8; 12] = [0x0f, 0xba, 0xe3, 0x11, 0x73, 0x4d, 0x48, 0x8b, 0x81, 0x80, 0x00, 0x00];

    // Zero hits -> untouched
    let mut none = vec![0u8; 64];
    assert_eq!(patch_pci_10bit_tags(&mut none), 0);

    // Unique hit -> byte +4 changed from 0x73 (jnc) to 0xeb (jmp)
    let mut one = vec![0u8; 64];
    one[16..28].copy_from_slice(&SIG);
    assert_eq!(patch_pci_10bit_tags(&mut one), 1);
    assert_eq!(one[20], 0xeb);

    // Duplicate hits -> untouched
    let mut two = vec![0u8; 64];
    two[8..20].copy_from_slice(&SIG);
    two[32..44].copy_from_slice(&SIG);
    assert_eq!(patch_pci_10bit_tags(&mut two), 2);
    assert_eq!(two[12], 0x73);
    assert_eq!(two[36], 0x73);

    // TSC ratio site
    let mut tsc_site = [0x48, 0x8b, 0x0d, 0x11, 0x22, 0x33, 0x44];
    assert!(patch_tsc_ratio_site(&mut tsc_site, 36));
    assert_eq!(tsc_site, [0xb9, 36, 0, 0, 0, 0x90, 0x90]);
    assert!(!patch_tsc_ratio_site(&mut tsc_site, 36));
    assert!(!patch_tsc_ratio_site(&mut [0x48, 0x8b, 0x0d], 36));

    // Relative jump + NOP padding
    let mut site = [0x55, 0x48, 0x89, 0xe5, 0x41, 0x57, 0x99];
    assert!(patch_jmp_rel32(
        &mut site,
        &[0x55, 0x48, 0x89, 0xe5, 0x41, 0x57],
        0x1000,
        0x1205,
        6,
    ));
    assert_eq!(site[0], 0xe9);
    assert_eq!(i32::from_le_bytes(site[1..5].try_into().unwrap()), 0x200);
    assert_eq!(site[5], 0x90);
    assert_eq!(site[6], 0x99);
    // 5-byte site (nop_to == 5) must not panic
    let mut site5 = [0x55, 0x48, 0x89, 0xe5, 0x83];
    assert!(patch_jmp_rel32(
        &mut site5,
        &[0x55, 0x48, 0x89, 0xe5, 0x83],
        0x2000,
        0x1005,
        5,
    ));
    assert_eq!(i32::from_le_bytes(site5[1..5].try_into().unwrap()), -0x1000);
}

#[test]
fn relocates_stub_blobs_amd_cpuid_cave_and_markers() {
    // commpage_enter (xcp2.bin)
    assert!(prepare_commpage_enter_blob(&[0u8; 0x3f], 0x1000).is_none());
    assert!(prepare_commpage_enter_blob(&[0u8; 0x3c1], 0x1000).is_none());
    assert!(prepare_commpage_enter_blob(&[0u8; 0x50], 0).is_none());
    let mut xcp2 = vec![0u8; 0x80];
    xcp2[16..24].copy_from_slice(&0x1122_3344_5566_7788u64.to_le_bytes());
    let cp2_out = prepare_commpage_enter_blob(&xcp2, KBASE + 0x200_8800).unwrap();
    assert_eq!(
        u64::from_le_bytes(cp2_out[16..24].try_into().unwrap()),
        KBASE + 0x200_8800
    );

    // loadkexts (xcp3.bin)
    assert!(prepare_loadkexts_blob(&[0u8; 0x3f], 0x1000, 0x2000).is_none());
    assert!(prepare_loadkexts_blob(&[0u8; 0x701], 0x1000, 0x2000).is_none());
    assert!(prepare_loadkexts_blob(&[0u8; 0x50], 0, 0x2000).is_none());
    let mut xcp3 = vec![0u8; 0x100];
    xcp3[32..40].copy_from_slice(&0xaabb_ccdd_eeff_1122u64.to_le_bytes());
    let cp3_out = prepare_loadkexts_blob(&xcp3, KBASE + 0x200_8800, KBASE + 0x207_e000).unwrap();
    assert_eq!(
        u64::from_le_bytes(cp3_out[32..40].try_into().unwrap()),
        KBASE + 0x207_e000
    );

    // the loader relocates in place after exit_boot_services (no allocator there): same bytes as the
    // Vec helpers, and the size and address checks agree with them
    let mut in_place = xcp2.clone();
    relocate_placeholder(&mut in_place, COMMPAGE_ENTER_PLACEHOLDER, KBASE + 0x200_8800);
    assert_eq!(in_place, cp2_out);
    let mut in_place = xcp3.clone();
    relocate_placeholder(&mut in_place, LOADKEXTS_PLACEHOLDER, KBASE + 0x207_e000);
    assert_eq!(in_place, cp3_out);
    assert!(commpage_enter_blob_fits(0x40, 1) && commpage_enter_blob_fits(0x3c0, 1));
    assert!(!commpage_enter_blob_fits(0x3f, 1) && !commpage_enter_blob_fits(0x3c1, 1));
    assert!(!commpage_enter_blob_fits(0x80, 0));
    assert!(loadkexts_blob_fits(0x40, 1) && loadkexts_blob_fits(0x700, 1));
    assert!(!loadkexts_blob_fits(0x701, 1) && !loadkexts_blob_fits(0x80, 0));
    // the real stubs shipped with setup
    let xcp2_real = include_bytes!("../../anathema-setup/assets/xcp2.bin");
    let xcp3_real = include_bytes!("../../anathema-setup/assets/xcp3.bin");
    assert!(commpage_enter_blob_fits(xcp2_real.len(), 1));
    assert!(loadkexts_blob_fits(xcp3_real.len(), 1));
    // xcp3 no longer carries the sandbox stand-in (AnathemaSandbox replaced it), so it names no table base: the
    // loader's relocation finds nothing to change
    let ph = LOADKEXTS_PLACEHOLDER.to_le_bytes();
    assert_eq!(xcp3_real.windows(8).filter(|w| *w == ph).count(), 0);
    let mut real = xcp3_real.to_vec();
    relocate_placeholder(&mut real, LOADKEXTS_PLACEHOLDER, KBASE + 0x207_e000);
    assert_eq!(&real[..], &xcp3_real[..]);

    // launchd waits for AnathemaAMFI's policies only if the collection's kext says when they are in
    let mut kc = vec![0u8; 0x400];
    assert_eq!(qtn_wait_ms(&kc, "-v anx_qtn_wait=60"), 0);
    kc[0x155..0x155 + QTN_SIGNAL_TEXT.len()].copy_from_slice(QTN_SIGNAL_TEXT);
    for (args, ms) in [("", 30_000), ("-v anx_qtn_wait=0", 0), ("anx_qtn_wait=5 -v", 5_000), ("anx_qtn_wait=x", 30_000), ("anx_qtn_wait=99999999", 120_000)] {
        assert_eq!(qtn_wait_ms(&kc, args), ms, "{args}");
    }
    // the same text, offset and magic on the other two sides
    let kext = kext("AnathemaAMFI/launchd_wait.c");
    assert!(kext.contains(core::str::from_utf8(QTN_SIGNAL_TEXT).unwrap()) && kext.contains("\"ANXQTNMB\"") && kext.contains("#define ANX_NOTE_OFF 0xff0"), "the pinned drivers (tools/m27/kext) do not match the loader: launchd_wait.c and the loader's mailbox");
    let stub = include_str!("../../../tools/xcp/loadkexts.c");
    assert!(stub.contains("#define NOTE_OFF 0xff0") && stub.contains(&format!("#define NOTE_MAGIC {:#x}ul", u64::from_le_bytes(*b"ANXQTNMB"))));
    // the shipped stub looks for the note
    assert!(xcp3_real.windows(8).any(|w| w == b"ANXQTNMB"));
    let (mut tables, mut page) = (vec![0u8; 0x2000], vec![0u8; 0x1000]);
    write_qtn_mailbox(&mut tables, KBASE + 0x207_e000, &mut page, 30_000);
    assert_eq!(tables[0x1880..0x1884], 30_000i32.to_le_bytes());
    assert_eq!(&page[0xff0..0xff8], b"ANXQTNMB");
    assert_eq!(page[0xff8..0x1000], (KBASE + 0x207_f880).to_le_bytes());

    // AMD CPUID Haswell spoof cave
    let mut site = [0x80u8, 0x3d, 0, 0, 0, 0, 0x06];
    let mut cave = [0u8; 26];
    assert!(build_amd_cpuid_spoof_cave(
        &mut site, &mut cave, 0xc4_dc00, 0x3e_7db5, 0x3e_7dbe, 0x10b_f14c, 0x10b_f14d, 0x10b_f150,
    ));
    assert_eq!(site[0], 0xe9);
    assert_eq!(site[5..7], [0x90, 0x90]);
    assert_eq!(
        i32::from_le_bytes(site[1..5].try_into().unwrap()),
        (0xc4_dc00i64 - (0x3e_7db5i64 + 5)) as i32
    );
    assert_eq!((cave[0], cave[1], cave[6]), (0xc6, 0x05, 0x06));
    assert_eq!((cave[7], cave[8], cave[13]), (0xc6, 0x05, 0x3c));
    assert_eq!((cave[14], cave[15], cave[20]), (0xc6, 0x05, 0x03));
    assert_eq!(cave[21], 0xe9);
    assert_eq!(
        i32::from_le_bytes(cave[22..26].try_into().unwrap()),
        (0x3e_7dbei64 - (0xc4_dc00i64 + 26)) as i32
    );

    // which intel cpus the kernel refuses (leaf 1 eax values)
    assert_eq!(cpuid_family_model(0x000b_0671), (6, 0xb7));
    assert!(intel_needs_cpuid_spoof(0x000b_0671)); // i9-14900KF, raptor lake
    assert!(intel_needs_cpuid_spoof(0x0009_0672)); // alder lake
    assert!(!intel_needs_cpuid_spoof(0x0003_06c3)); // haswell
    assert!(!intel_needs_cpuid_spoof(0x0005_06e3)); // i7-6700, skylake
    assert!(!intel_needs_cpuid_spoof(0x000a_0655)); // comet lake

    // Early marker cave relocations
    assert!(relocate_marker_cave(&[0u8; 161], 0xe000_0000, 1024, LOG_PA).is_none());
    let mut raw = Vec::new();
    raw.extend_from_slice(&0xdead_0001u32.to_le_bytes());
    raw.extend_from_slice(&0x3322_1102u32.to_le_bytes());
    raw.extend_from_slice(&0x5566_7788_99aa_0700u64.to_le_bytes());
    raw.extend_from_slice(&0x1122_3344_5566_0300u64.to_le_bytes());
    raw.extend_from_slice(&0x1122_3344_5566_0301u64.to_le_bytes());
    let reloc = relocate_marker_cave(&raw, 0xe000_0000, 1024, LOG_PA).unwrap();
    assert_eq!(u32::from_le_bytes(reloc[0..4].try_into().unwrap()), 6 * 1024);
    assert_eq!(
        u32::from_le_bytes(reloc[4..8].try_into().unwrap()),
        0xe000_0000 + (2 * 10 + 4) * 1024 * 4
    );
    assert_eq!(
        u64::from_le_bytes(reloc[8..16].try_into().unwrap()),
        KBASE + LOG_PA + 7
    );
    assert_eq!(
        u64::from_le_bytes(reloc[16..24].try_into().unwrap()),
        0xe000_0000 + (3 * 10 + 4) * 1024 * 4
    );
    assert_eq!(
        u64::from_le_bytes(reloc[24..32].try_into().unwrap()),
        KBASE + 0xe000_0000 + (3 * 10 + 4) * 1024 * 4
    );

    // the loader's allocation-free variant gives the same bytes and refuses the same oversized cave
    let mut in_place = raw.clone();
    assert!(relocate_marker_cave_in_place(&mut in_place, 0xe000_0000, 1024, LOG_PA));
    assert_eq!(in_place, reloc);
    let mut too_big = [0u8; MARKER_CAVE_MAX + 1];
    assert!(!relocate_marker_cave_in_place(&mut too_big, 0xe000_0000, 1024, LOG_PA));
    assert!(too_big.iter().all(|&b| b == 0));
}

#[test]
fn xhci_intx_patch_skips_the_msi_branch_once() {
    let site = [0xf6, 0x45, 0xce, 0x01, 0x75, 0x2a, 0x41, 0x8d, 0x77, 0x02];
    let index = [0x45, 0x89, 0xf8, 0xe8, 1, 2, 3, 4, 0x49, 0x89, 0x85, 0xf8, 0x0e, 0, 0, 0x48, 0x85, 0xc0];
    let mut one = vec![0u8; 96];
    one[20..30].copy_from_slice(&site);
    one[50..68].copy_from_slice(&index);
    assert_eq!(patch_xhci_intx(&mut one), 1);
    assert_eq!(&one[24..26], &[0x66, 0x90]);
    assert_eq!(&one[50..53], &[0x45, 0x31, 0xc0]);
    // the branch alone, without the index site: nothing changes
    let mut half = vec![0u8; 96];
    half[20..30].copy_from_slice(&site);
    assert_ne!(patch_xhci_intx(&mut half), 1);
    assert_eq!(&half[24..26], &[0x75, 0x2a]);
}

#[test]
fn analytics_hub_stays_closed_when_the_site_is_unique() {
    let site = [0xc6, 0x83, 0x40, 0x01, 0x00, 0x00, 0x01, 0x48, 0x8d, 0x3d];
    let mut one = vec![0u8; 64];
    one[20..30].copy_from_slice(&site);
    assert_eq!(patch_analytics_hub(&mut one), 1);
    assert_eq!(&one[20..30], &[0xc6, 0x83, 0x40, 0x01, 0x00, 0x00, 0x00, 0x48, 0x8d, 0x3d]);
    let mut two = vec![0u8; 64];
    two[10..20].copy_from_slice(&site);
    two[40..50].copy_from_slice(&site);
    let before = two.clone();
    assert_eq!(patch_analytics_hub(&mut two), 2);
    assert_eq!(two, before);
}

#[test]
fn kputc_cave_and_site_point_where_they_should() {
    use anathema_xboot::patches::{
        build_kputc_cave, kputc_site_patch, KPUTC_CAVE_PA, KPUTC_SITE_BYTES, KPUTC_SITE_PA, PE_KPUTC_PA,
    };
    let rel = |b: &[u8], at: usize, base: u64| {
        (base + at as u64 + 4).wrapping_add(i32::from_le_bytes(b[at..at + 4].try_into().unwrap()) as i64 as u64)
    };
    let cave = build_kputc_cave(0xc4_d200, 0x300_0008, 0x308_5000, 0x4_0000, 0x105_c990);
    assert_eq!(cave.len(), 51);
    assert_eq!(rel(&cave, 3, 0xc4_d200), 0x300_0008); // load count
    assert_eq!(u32::from_le_bytes(cave[11..15].try_into().unwrap()), 0x3_ffff); // ring mask
    assert_eq!(rel(&cave, 18, 0xc4_d200), 0x308_5000); // ring
    assert_eq!(rel(&cave, 32, 0xc4_d200), 0x300_0008); // store count
    assert_eq!(rel(&cave, 39, 0xc4_d200), 0x105_c990); // PE_kputc
    assert_eq!(&cave[43..], &[0x48, 0x85, 0xc0, 0x74, 0x02, 0xff, 0xe0, 0xc3]);
    // the displacements themselves, for the 27.3 addresses
    assert_eq!(&cave[3..7], &[0x01, 0x2e, 0x3b, 0x02]);
    assert_eq!(&cave[18..22], &[0xea, 0x7d, 0x43, 0x02]);
    assert_eq!(&cave[32..36], &[0xe4, 0x2d, 0x3b, 0x02]);
    assert_eq!(&cave[39..43], &[0x65, 0xf7, 0x40, 0x00]);
    let site = kputc_site_patch(0xab_fabb, 0xc4_d200);
    assert_eq!(site, [0x48, 0x8d, 0x15, 0x3e, 0xd7, 0x18, 0x00]);
    assert_eq!(rel(&site, 3, 0xab_fabb), 0xc4_d200);
    // the site as the 27.3 kernel has it loads PE_kputc; the literals above are the crate's constants
    assert_eq!((KPUTC_SITE_PA, KPUTC_CAVE_PA, PE_KPUTC_PA), (0xab_fabb, 0xc4_d200, 0x105_c990));
    assert_eq!(rel(&KPUTC_SITE_BYTES, 3, KPUTC_SITE_PA), PE_KPUTC_PA);
}

/// A file of the pinned drivers (the submodule at tools/m27/kext).
fn kext(rel: &str) -> String {
    let path = format!("{}/../../tools/m27/kext/{rel}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read_to_string(&path).unwrap_or_else(|_| panic!("The drivers are missing (tools/m27/kext is empty). Run: git submodule update --init (no {path})"))
}

const TIGER: u32 = 0x0008_06c1;
const ROCKET: u32 = 0x000a_0671;
const ALDER: u32 = 0x0009_0672;
const RAPTOR_U: u32 = 0x000b_06a3;
const N3710: u32 = 0x0004_06c4;
const HASWELL: u32 = 0x0003_06c3;
const COMET: u32 = 0x000a_0655;

fn intel(leaf1_eax: u32, hybrid: bool, per_core: u32, threads: u32, listed: Option<u32>) -> IntelTopology {
    intel_topology(&IntelCpu { leaf1_eax, hybrid, per_core, threads, listed })
}

#[test]
fn intel_processors_unknown_to_the_kernel_take_the_msr_patches() {
    for eax in [TIGER, 0x0008_06d1, 0x000a_0660, ROCKET, ALDER, 0x0009_06a3, 0x000b_0671, RAPTOR_U, 0x000b_06f2, N3710] {
        assert!(intel_takes_msr_patches(eax, false), "{eax:#x}");
    }
    // the processors the kernel knows: only where the install asks for it, as before
    for eax in [HASWELL, COMET] {
        assert!(!intel_takes_msr_patches(eax, false), "{eax:#x}");
        assert!(intel_takes_msr_patches(eax, true), "{eax:#x}");
    }
}

#[test]
fn hybrid_intel_processors_get_the_flat_topology() {
    // Core 3 100U (2 cores with 2 threads, 4 with one), i9-14900KF (8 with 2, 16 with one)
    assert_eq!(intel(RAPTOR_U, true, 2, 8, Some(8)), IntelTopology::Flat);
    assert_eq!(intel(0x000b_0671, true, 2, 32, Some(32)), IntelTopology::Flat);
    // an odd number of threads, or a MADT that lists others than the package has
    assert_eq!(intel(ALDER, false, 2, 13, None), IntelTopology::Flat);
    assert_eq!(intel(ALDER, false, 2, 16, Some(12)), IntelTopology::Flat);
    // equal cores
    assert_eq!(intel(TIGER, false, 2, 8, Some(8)), IntelTopology::Kernel);
    assert_eq!(intel(ROCKET, false, 2, 16, None), IntelTopology::Kernel);
    // processors the kernel knows are never touched
    assert_eq!(intel(HASWELL, false, 2, 8, Some(4)), IntelTopology::Kernel);
    assert_eq!(intel(COMET, false, 2, 20, Some(8)), IntelTopology::Kernel);
}

#[test]
fn leaf15_patch_only_where_the_kernel_would_divide_by_zero() {
    let hz = 3_600_000_000;
    // Comet Lake with a filled leaf (24 MHz crystal, 300/2) and with an empty or missing one
    assert!(tsc_leaf15_patch(COMET, 0x16, 2, 300, hz).is_none());
    assert!(tsc_leaf15_patch(COMET, 0x16, 0, 300, hz).is_some());
    assert!(tsc_leaf15_patch(COMET, 0x16, 2, 0, hz).is_some());
    assert!(tsc_leaf15_patch(COMET, 0xd, 7, 832, hz).is_some());
    // no measured speed: better the kernel's own stop than a clock of 0 Hz
    assert!(tsc_leaf15_patch(COMET, 0x16, 0, 0, 0).is_none());
    // spoofed to Haswell, or Haswell: the kernel never reads the leaf
    assert!(tsc_leaf15_patch(TIGER, 0x1b, 0, 0, hz).is_none());
    assert!(tsc_leaf15_patch(HASWELL, 0xd, 0, 0, hz).is_none());
}

#[test]
fn madt_counts_enabled_processors() {
    let mut t = vec![0u8; 44];
    t[..4].copy_from_slice(b"APIC");
    for (id, flags) in [(0u8, 1u8), (1, 1), (8, 2), (9, 0)] {
        t.extend_from_slice(&[0, 8, id, id, flags, 0, 0, 0]);
    }
    t.extend_from_slice(&[9, 16, 0, 0, 24, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0]);
    let n = t.len() as u32;
    t[4..8].copy_from_slice(&n.to_le_bytes());
    assert_eq!(anathema_xboot::acpi::madt_enabled_cpus(&t), Some(3));
    assert_eq!(anathema_xboot::acpi::madt_enabled_cpus(&t[..50]), None);
}

#[test]
fn patches_that_do_not_fit_the_kernel_are_named_before_the_start() {
    let lists = [EARLY_NMI_PATCHES, KPRINTF_PATCHES];
    let all: Vec<&Patch> = lists.iter().flat_map(|l| l.iter()).collect();
    let site = |pa: u64| *all.iter().find(|p| p.va - KBASE == pa).unwrap();
    let fits = |pa: u64, _: usize| Some(site(pa).expect);
    assert!(patches_out_of_place(&lists, fits).is_empty());
    // patched in the file already
    assert!(patches_out_of_place(&lists, |pa, _| Some(site(pa).replace)).is_empty());
    // another kernel at one place, and a file that ends before it
    let gone = KPRINTF_PATCHES[0].va;
    for other in [Some(&[0x90u8; 4][..]), None] {
        let bad = patches_out_of_place(&lists, |pa, n| if pa == gone - KBASE { other } else { fits(pa, n) });
        assert_eq!(bad.iter().map(|p| p.va).collect::<Vec<_>>(), [gone]);
    }
}

/// A collection blob with the two xHCI reset routines' log-block signature and every call site of the driver's 64-bit write.
fn xhci_write64_blob() -> (Vec<u8>, usize) {
    const SIG: [u8; 29] = [
        0x41, 0xff, 0x90, 0xf0, 0x0c, 0x00, 0x00, 0x8b, 0x83, 0x34, 0x05, 0x00, 0x00, 0x0f, 0xba, 0xe0, 0x0e, 0x0f, 0x83, 0xf8, 0x00, 0x00,
        0x00, 0x0f, 0xba, 0xe0, 0x1e, 0x73, 0x6e,
    ];
    let mut blob = vec![0u8; 64 + 0x3cc000];
    blob[..8].copy_from_slice(&0x434b_5841_4e41u64.to_le_bytes());
    blob[16..24].copy_from_slice(&0x3cc000u64.to_le_bytes());
    for (off, pos, id) in [(0x340000, 1384, 0x6d2eb23d3ca534479fe74008dcd0fac5u128),
                           (0x388000, 1224, 0x0812582be6963d959aa3b385494dacbau128)] {
        let m = &mut blob[off+64..];
        m[..8].copy_from_slice(&[0xcf,0xfa,0xed,0xfe,7,0,0,1]);
        m[12..16].copy_from_slice(&11u32.to_le_bytes());
        m[pos..pos+8].copy_from_slice(&[27,0,0,0,24,0,0,0]);
        m[pos+8..pos+24].copy_from_slice(&id.to_be_bytes());
    }
    blob[8..16].copy_from_slice(&0xffff_ff80_0200_0000u64.to_le_bytes());
    for at in [0x34fa0cusize, 0x3506dc] {
        blob[at..at + SIG.len()].copy_from_slice(&SIG);
        for b in blob[at + 29..at + 29 + 0xf2].iter_mut() {
            *b = 0xcc;
        }
    }
    let sites: [(usize, &[u8]); 14] = [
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
    for (rel, bytes) in sites {
        blob[rel + 64..rel + 64 + bytes.len()].copy_from_slice(bytes);
    }
    (blob, 0x3506dc + 29)
}

#[test]
fn xhci_write64_split_replaces_every_call_with_a_call_to_the_routine() {
    let (mut blob, second_block) = xhci_write64_blob();
    let before = blob.clone();
    assert_eq!(patch_xhci_write64_split(&mut blob), 14);
    let cave = second_block + 0xf2 - 79;
    // the routine sits at the end of the second block: write32 twice through vtable slot 0xcf0, low half first
    assert_eq!(&blob[cave..cave + 4], &[0x55, 0x48, 0x89, 0xe5]);
    assert_eq!(blob[cave + 78], 0xc3);
    assert_eq!(blob[cave..cave + 79].windows(6).filter(|w| *w == [0xff, 0x90, 0xf0, 0x0c, 0x00, 0x00]).count(), 2);
    // everything before the routine, and the first block, are untouched
    assert_eq!(&blob[second_block..cave], &before[second_block..cave]);
    assert_eq!(&blob[0x34fa0c..0x34fa0c + 29 + 0xf2], &before[0x34fa0c..0x34fa0c + 29 + 0xf2]);
    // every site is now `call routine`, padded with nops
    for (rel, len) in [(0x350967usize, 7usize), (0x3512a0, 6), (0x353ed6, 7), (0x39659b, 7)] {
        let o = rel + 64;
        assert_eq!(blob[o], 0xe8);
        let r = i32::from_le_bytes(blob[o + 1..o + 5].try_into().unwrap()) as i64;
        assert_eq!((o as i64 + 5 + r) as usize, cave);
        assert!(blob[o + 5..o + len].iter().all(|&b| b == 0x90));
    }
}

#[test]
fn xhci_write64_split_leaves_other_builds_alone() {
    let (mut blob, _) = xhci_write64_blob();
    blob[0x3512a0 + 64 + 2] = 0xf0; // a site that is not the 64-bit write call
    let before = blob.clone();
    assert_eq!(patch_xhci_write64_split(&mut blob), 0);
    assert_eq!(blob, before);
    let (mut one_block, _) = xhci_write64_blob();
    one_block[0x3506dc] = 0;
    let before = one_block.clone();
    assert_eq!(patch_xhci_write64_split(&mut one_block), 0);
    assert_eq!(one_block, before);
}

#[test]
fn xhci_read64_split_replaces_every_call_with_a_call_to_the_routine() {
    let (mut blob, _) = xhci_write64_blob();
    let sites: [u64; 17] = [
        0x350bda, 0x35385c, 0x3538e2, 0x353f68, 0x353f89, 0x35429e, 0x3542c0, 0x354310, 0x354330, 0x35440c, 0x35a803, 0x35a925, 0x35aa18,
        0x35ab01, 0x35adc6, 0x35aeac, 0x35f7be,
    ];
    for (i, rel) in sites.iter().enumerate() {
        let at = *rel as usize + 64;
        blob[at..at + 6].copy_from_slice(&[0xff, if i == 9 { 0x91 } else { 0x90 }, 0xe8, 0x0c, 0x00, 0x00]);
    }
    let before = blob.clone();
    assert_eq!(patch_xhci_read64_split(&mut blob), 17);
    let cave = 0x34fa0c + 29;
    // two reads through vtable slot 0xce0, low half first, then the halves are joined
    assert_eq!(&blob[cave..cave + 4], &[0x55, 0x48, 0x89, 0xe5]);
    assert_eq!(blob[cave + 77], 0xc3);
    assert_eq!(blob[cave..cave + 78].windows(6).filter(|w| *w == [0xff, 0x90, 0xe0, 0x0c, 0x00, 0x00]).count(), 2);
    assert_eq!(&blob[0x3506dc..0x3506dc + 29 + 0xf2], &before[0x3506dc..0x3506dc + 29 + 0xf2]);
    for rel in sites {
        let o = rel as usize + 64;
        assert_eq!(blob[o], 0xe8);
        let r = i32::from_le_bytes(blob[o + 1..o + 5].try_into().unwrap()) as i64;
        assert_eq!((o as i64 + 5 + r) as usize, cave);
        assert_eq!(blob[o + 5], 0x90);
    }
    // the signature of both blocks is still there, so the write split can still find them
    assert_eq!(patch_xhci_write64_split(&mut blob), 14);
}

#[test]
fn xhci_read64_split_leaves_other_builds_alone() {
    let (mut blob, _) = xhci_write64_blob();
    let before = blob.clone();
    assert_eq!(patch_xhci_read64_split(&mut blob), 0); // none of the read call sites is there
    assert_eq!(blob, before);
}

#[test]
fn xhci_layout_checks_both_images_before_mutating() {
    use anathema_xboot::patches::patch_xhci_registers;
    let (mut b, _) = xhci_write64_blob();
    let original = b.clone();
    assert_eq!(patch_xhci_registers(&mut b), (0,0));
    assert_eq!(b,original);
    let mut b=original.clone();
    b[64+0x340000+1384+8]^=1;
    assert_eq!(patch_xhci_write64_split(&mut b),0);
    let mut b=original.clone();
    b.copy_within(64+0x340000..64+0x388000,64);
    assert_eq!(patch_xhci_write64_split(&mut b),0);
    let mut b=original;
    b.copy_within(64+0x388000..,64);
    b[64+0x388000..].fill(0);
    b.copy_within(64+0x340000..64+0x388000,64+0x80000);
    b[64+0x340000..64+0x388000].fill(0);
    assert_eq!(patch_xhci_write64_split(&mut b),14);
    for at in [64+0x4ecd,64+0x80000+0x10967] {
        let rel=i32::from_le_bytes(b[at+1..at+5].try_into().unwrap());
        assert_eq!(at as i64+5+rel as i64,64+0x80000+0x1069c+29+0xf2-79);
    }
}
