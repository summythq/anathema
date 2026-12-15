#![cfg_attr(target_os = "uefi", no_std)]
#![cfg_attr(target_os = "uefi", no_main)]

#[cfg(target_os = "uefi")]
extern crate alloc;

#[cfg(target_os = "uefi")]
#[uefi::prelude::entry]
fn main() -> uefi::Status {
    uefi_app::run()
}

#[cfg(not(target_os = "uefi"))]
fn main() {}

#[cfg(target_os = "uefi")]
mod uefi_app {
    // Console output that cannot panic: uefi's print!/println! panic when ConOut's OutputString fails, and some firmware
    // consoles do (a Zenbook died mid-line on an acpi message, a Dell somewhere after the acpi dump). A failed write is
    // dropped and the text goes to the serial port instead.
    macro_rules! print {
        ($($a:tt)*) => { con_write(&alloc::format!($($a)*)) };
    }
    macro_rules! println {
        () => { con_write("\n") };
        ($($a:tt)*) => {{ con_write(&alloc::format!($($a)*)); con_write("\n"); }};
    }

    fn con_write(s: &str) {
        let usable = uefi::table::system_table_raw().is_some_and(|st| {
            let st = unsafe { st.as_ref() };
            !st.boot_services.is_null() && !st.stdout.is_null()
        });
        let sent = usable && uefi::system::with_stdout(|o| core::fmt::Write::write_str(o, s).is_ok());
        if !sent {
            com1(s);
        }
    }

    use alloc::string::String;
    use alloc::vec::Vec;
    use anathema_xboot::acpi::{
        append_table_to_xsdt, build_amd_cpu_ssdt, check_file_table, scan_aml_for_cpus, update_rsdp_xsdt,
        xsdt_block_len, xsdt_with_tables,
    };
    use anathema_xboot::ivrs::{self, Iommu};
    use anathema_xboot::boot_data::{
        align_up, build_fake_system_table, finalize_boot_args_mmap, init_boot_args, pages,
        efi_memory_map_len, prepare_efi_memory_map, ring_text, set_boot_args_video, tsc_ratio_from_delta, bus_for_lapic, write_amfi_standin,
        without_serial_arg, write_identity_tables_and_gdt, write_runtime_stub, AMFI_GLOBAL_PA, AMFI_SYMS, DEFAULT_ARGS,
    };
    use anathema_xboot::dt::{boot_uuid_arg, build_device_tree_with_display_props, display_pci_path, usb_map_node};
    use anathema_xboot::usbmap;
    use anathema_xboot::tco;
    use anathema_xboot::xhci;
    use anathema_xboot::macho::{
        fake_kc, parse_kernel, parse_xkc_header, patch_prelink_text_segment, rd32, rd64, sandbox_tables_va, KBASE,
    };
    use anathema_xboot::macho::find_symbols;
    use anathema_xboot::report::{
        after_call_tramp, checkpoint_site, checkpoint_tramp, prologue_len, reset_tramp, sanitize, tail_lines, CHECKPOINTS, HDR_COUNTS, HDR_HOOKED,
        HDR_RING, HDR_SEQ, HDR_TRAMPS, HDR_WATCHDOG_DEADLINE, HDR_WATCHDOG_MSG, MAX_CHECKPOINTS, RESET_HOOKS, RING_LEN,
        watchdog, WATCHDOG_MSG,
    };
    use core::fmt::Write;
    use anathema_xboot::patches::{
        apply_dyn_patch_in_buf, apply_patch_in_buf, amd_topology, amd_topology_patches, AmdTopology, build_amd_cpuid_spoof_cave, patch_jmp_rel32, patch_pci_10bit_tags, patch_xhci_intx,
        commpage_enter_blob_fits, loadkexts_blob_fits, patch_tsc_ratio_site,
        relocate_marker_cave_in_place, relocate_placeholder, COMMPAGE_ENTER_PLACEHOLDER,
        LOADKEXTS_PLACEHOLDER, MARKER_CAVE_MAX, Patch, PatchOutcome, AMD_BACK_PA, AMD_CAVE_PA, AMD_PATCHES,
        AMD_SITE_PA, CP2_PA, DEBUG_BUF_BASE_PA, DEBUG_BUF_INIT_VA, LOG_AREA_LEN, LOG_AREA_MAGIC, LOG_HDR_LEN, LOG_AREA_PA, LOG_PANIC_LEN, LOG_RING_LEN, LOG_SERIAL_LEN, KPUTC_CAVE_PA, KPUTC_SITE_BYTES, KPUTC_SITE_PA, PE_KPUTC_PA, build_kputc_cave, kputc_site_patch, MSGBUF_PA, MSG_MAGIC, CPUID_FAMILY_PA, CPUID_MODEL_PA, CPUID_STEPPING_PA, CP_INIT_PA,
        CP_PA, CP_TEXT_INIT_PA, EARLY_VM_PATCHES, FIXED_LOCATOR_PA, AMFI_STANDIN_PATCHES, CSR_INTERNAL_PATCHES, KEXTD_BUSY_PATCHES, LOAD_INIT_PA, LOG_PA,
        MARKER_MAGIC, NOKEXT_PATCHES, TSC_RATIO_SITE_PA, VM_MAP_EXEC_PA, WORK_INTERVAL_PATCHES,
    };
    use core::arch::asm;
    use uefi::boot::{self, AllocateType, MemoryType};
    use uefi::fs::FileSystem;
    use uefi::mem::memory_map::MemoryMap;
    use uefi::prelude::*;
    use uefi::cstr16;

    #[target_feature(enable = "rdrand")]
    unsafe fn rdrand64() -> u64 {
        let mut v = 0u64;
        for _ in 0..16 {
            if core::arch::x86_64::_rdrand64_step(&mut v) == 1 {
                return v;
            }
        }
        core::arch::x86_64::_rdtsc()
    }

    fn random_seed() -> [u8; 64] {
        let mut out = [0u8; 64];
        let mut x = unsafe { core::arch::x86_64::_rdtsc() } | 1;
        for i in 0..8 {
            let r = unsafe { rdrand64() };
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            out[i * 8..i * 8 + 8].copy_from_slice(&(r ^ x).to_le_bytes());
        }
        out
    }

    unsafe fn acpi_table(at: u64) -> &'static [u8] {
        let len = core::ptr::read_unaligned((at + 4) as *const u32) as usize;
        core::slice::from_raw_parts(at as *const u8, len.min(0x40_0000))
    }

    unsafe fn mmio64(at: u64) -> u64 {
        core::ptr::read_volatile(at as *const u64)
    }

    unsafe fn iommu_log(out: &mut String, when: &str, u: &Iommu) {
        let (c, st) = (mmio64(u.mmio_base + ivrs::REG_CONTROL), mmio64(u.mmio_base + ivrs::REG_STATUS));
        let _ = writeln!(
            out,
            "iommu {:#x} {}: control {:#x} [{}], status {:#x} [{}], devtab {:#x}, efr {:#x}",
            u.mmio_base,
            when,
            c,
            ivrs::control_names(c),
            st,
            ivrs::status_names(st),
            mmio64(u.mmio_base + ivrs::REG_DEVTAB),
            mmio64(u.mmio_base + ivrs::REG_EXT_FEATURE)
        );
    }

    /// Turns one IOMMU off and waits (bounded) for its engines to stop. No boot services, no allocation: also runs
    /// after exit_boot_services. A unit that reads all ones is not there and is left alone.
    unsafe fn iommu_off(base: u64) {
        let control = mmio64(base + ivrs::REG_CONTROL);
        if control == u64::MAX {
            return;
        }
        for v in ivrs::disable_steps(control) {
            core::ptr::write_volatile((base + ivrs::REG_CONTROL) as *mut u64, v);
            for _ in 0..100_000 {
                // the log and command engines take a moment to drain; each status read is about a microsecond
                if v & ivrs::CTRL_IOMMU_EN != 0 || mmio64(base + ivrs::REG_STATUS) & ivrs::STATUS_RUNNING == 0 {
                    break;
                }
                core::hint::spin_loop();
            }
        }
    }

    // the first ACPI table with this signature, through the 2.0 root pointer in the uefi configuration table
    fn acpi_find(sig: &[u8; 4]) -> Option<&'static [u8]> {
        const ACPI20: [u8; 16] = [
            0x71, 0xe8, 0x68, 0x88, 0xf1, 0xe4, 0xd3, 0x11, 0xbc, 0x22, 0x00, 0x80, 0xc7, 0x3c, 0x88, 0x81,
        ];
        let st = uefi::table::system_table_raw()?;
        unsafe {
            let src = st.as_ptr() as *const u8;
            let n = core::ptr::read_unaligned(src.add(104) as *const u64) as usize;
            let cfg = core::ptr::read_unaligned(src.add(112) as *const u64) as *const u8;
            let rsdp = (0..n.min(64))
                .map(|i| cfg.add(i * 24))
                .find(|e| core::slice::from_raw_parts(*e, 16) == ACPI20)
                .map(|e| core::ptr::read_unaligned(e.add(16) as *const u64))?;
            if *((rsdp + 15) as *const u8) < 2 {
                return None;
            }
            let xsdt = acpi_table(core::ptr::read_unaligned((rsdp + 24) as *const u64));
            xsdt.get(36..)?
                .chunks_exact(8)
                .map(|e| acpi_table(u64::from_le_bytes(e.try_into().unwrap())))
                .find(|t| &t[..4] == sig)
        }
    }

    // every table the XSDT lists
    fn acpi_xsdt_tables() -> Vec<&'static [u8]> {
        const ACPI20: [u8; 16] = [
            0x71, 0xe8, 0x68, 0x88, 0xf1, 0xe4, 0xd3, 0x11, 0xbc, 0x22, 0x00, 0x80, 0xc7, 0x3c, 0x88, 0x81,
        ];
        let Some(st) = uefi::table::system_table_raw() else { return Vec::new() };
        unsafe {
            let src = st.as_ptr() as *const u8;
            let n = core::ptr::read_unaligned(src.add(104) as *const u64) as usize;
            let cfg = core::ptr::read_unaligned(src.add(112) as *const u64) as *const u8;
            let Some(rsdp) = (0..n.min(64))
                .map(|i| cfg.add(i * 24))
                .find(|e| core::slice::from_raw_parts(*e, 16) == ACPI20)
                .map(|e| core::ptr::read_unaligned(e.add(16) as *const u64))
            else {
                return Vec::new();
            };
            if *((rsdp + 15) as *const u8) < 2 {
                return Vec::new();
            }
            let xsdt = acpi_table(core::ptr::read_unaligned((rsdp + 24) as *const u64));
            xsdt.get(36..)
                .unwrap_or(&[])
                .chunks_exact(8)
                .map(|e| u64::from_le_bytes(e.try_into().unwrap()))
                .filter(|&a| a != 0)
                .map(|a| acpi_table(a))
                .filter(|t| t.len() >= 36)
                .collect()
        }
    }

    // the DSDT (through the FADT) and every SSDT, named for a file in \anathema\acpi
    fn acpi_aml_tables() -> Vec<(String, &'static [u8])> {
        let mut out: Vec<(String, &'static [u8])> = Vec::new();
        if let Some(fadt) = acpi_find(b"FACP") {
            let x = fadt.get(140..148).map(|b| u64::from_le_bytes(b.try_into().unwrap())).unwrap_or(0);
            let d32 = fadt.get(40..44).map(|b| u32::from_le_bytes(b.try_into().unwrap()) as u64).unwrap_or(0);
            let at = if x != 0 { x } else { d32 };
            if at != 0 {
                out.push((String::from("DSDT"), unsafe { acpi_table(at) }));
            }
        }
        for t in acpi_xsdt_tables().into_iter().filter(|t| &t[..4] == b"SSDT") {
            let id: String = t[16..24]
                .iter()
                .filter(|c| c.is_ascii_alphanumeric() || **c == b'_' || **c == b'-')
                .map(|&c| c as char)
                .collect();
            let n = out.len() - out.iter().take_while(|o| o.0 == "DSDT").count();
            out.push((alloc::format!("SSDT-{}-{}", n, id), t));
        }
        out
    }

    fn read_amd_topology() -> AmdTopology {
        use core::arch::x86_64::{__cpuid, __cpuid_count};
        let max = __cpuid(0x8000_0000).eax;
        let threads = if max >= 0x8000_0008 { (__cpuid(0x8000_0008).ecx & 0xff) + 1 } else { 1 };
        let per_core = if max >= 0x8000_001e { (__cpuid(0x8000_001e).ebx >> 8 & 0xff) + 1 } else { 1 };
        // leaf 0x8000001d lists the caches like intel's leaf 4: take the one of the highest level
        let (mut level, mut llc) = (0, 1);
        if max >= 0x8000_001d {
            for i in 0..8 {
                let eax = __cpuid_count(0x8000_001d, i).eax;
                if eax & 0x1f == 0 {
                    break;
                }
                if eax >> 5 & 7 >= level {
                    level = eax >> 5 & 7;
                    llc = (eax >> 14 & 0xfff) + 1;
                }
            }
        }
        amd_topology(threads, per_core, llc)
    }


    // \anathema\xnosmt: cpus=N starts the first N enabled MADT entries, and the firmware lists a core's threads next to
    // each other (cpus=4 = two cores with both threads). A MADT copy, behind a new xsdt, without the second threads
    // leaves one thread per core. Which APIC ID bits number the threads comes from cpuid, not from "odd ids".
    fn madt_without_smt_threads() -> String {
        use anathema_xboot::acpi::{madt_without_smt, smt_id_bits, update_rsdp_xsdt, xsdt_repoint};
        use core::arch::x86_64::{__cpuid, __cpuid_count};
        let leaf = |l: u32| {
            let r = __cpuid_count(l, 0);
            [r.eax, r.ebx, r.ecx, r.edx]
        };
        let b0 = (__cpuid(0).eax >= 0xb).then(|| leaf(0xb));
        let e1e = (__cpuid(0x8000_0000).eax >= 0x8000_001e).then(|| leaf(0x8000_001e));
        let bits = match smt_id_bits(b0, e1e) {
            Some(0) => return String::from("nosmt: one thread per core, MADT left alone\n"),
            Some(b) => b,
            None => return String::from("nosmt: cpuid names no thread bits, MADT left alone\n"),
        };
        // the boot cpu must stay enabled
        let bsp = b0.map_or(__cpuid(1).ebx >> 24, |r| r[3]);
        if bsp & ((1 << bits) - 1) != 0 {
            return alloc::format!("nosmt: boot cpu has APIC ID {:#x}, a second thread; MADT left alone\n", bsp);
        }
        let (Some(rsdp), Some(madt)) = (unsafe { acpi_rsdp() }, acpi_find(b"APIC")) else {
            return String::from("nosmt: no XSDT or MADT, left alone\n");
        };
        let xsdt = unsafe { acpi_table(core::ptr::read_unaligned((rsdp + 24) as *const u64)) };
        let Some((copy, kept, off)) = madt_without_smt(madt, bits) else {
            return String::from("nosmt: MADT malformed, left alone\n");
        };
        if off.is_empty() {
            return String::from("nosmt: no second threads in the MADT\n");
        }
        let madt_off = align_up(xsdt.len() as u64, 64) as usize;
        let Ok(mem) = boot::allocate_pages(
            AllocateType::MaxAddress(0xffff_ffff),
            MemoryType::ACPI_RECLAIM,
            pages((madt_off + copy.len()) as u64),
        ) else {
            return String::from("nosmt: no memory for the MADT copy, left alone\n");
        };
        let base = mem.as_ptr() as u64;
        let mut nx = xsdt.to_vec();
        if !xsdt_repoint(&mut nx, madt.as_ptr() as u64, base + madt_off as u64) {
            return String::from("nosmt: MADT not in the XSDT, left alone\n");
        }
        unsafe {
            core::ptr::copy_nonoverlapping(nx.as_ptr(), base as *mut u8, nx.len());
            core::ptr::copy_nonoverlapping(copy.as_ptr(), (base + madt_off as u64) as *mut u8, copy.len());
            update_rsdp_xsdt(core::slice::from_raw_parts_mut(rsdp as *mut u8, 36), base);
        }
        alloc::format!(
            "nosmt: {} thread bit(s) per APIC ID; new xsdt at {:#x} with a MADT copy that keeps APIC IDs {:?} and turns off {:?}\n",
            bits, base, kept, off
        )
    }

    // the ACPI 2.0 root pointer from the uefi configuration table
    unsafe fn acpi_rsdp() -> Option<u64> {
        const ACPI20: [u8; 16] = [
            0x71, 0xe8, 0x68, 0x88, 0xf1, 0xe4, 0xd3, 0x11, 0xbc, 0x22, 0x00, 0x80, 0xc7, 0x3c,
            0x88, 0x81,
        ];
        let st = uefi::table::system_table_raw()?;
        let src = st.as_ptr() as *const u8;
        let n = core::ptr::read_unaligned(src.add(104) as *const u64) as usize;
        let cfg = core::ptr::read_unaligned(src.add(112) as *const u64) as *const u8;
        let mut rsdp = 0u64;
        for i in 0..n.min(64) {
            let e = cfg.add(i * 24);
            if core::slice::from_raw_parts(e, 16) == ACPI20 {
                rsdp = core::ptr::read_unaligned(e.add(16) as *const u64);
            }
        }
        (rsdp != 0 && *((rsdp + 15) as *const u8) >= 2).then_some(rsdp)
    }

    // puts the tables into ACPI memory behind a copy of the xsdt that lists them and points the root pointer there
    unsafe fn add_acpi_tables(rsdp: u64, tables: &[&[u8]]) -> Option<u64> {
        let xsdt = acpi_table(core::ptr::read_unaligned((rsdp + 24) as *const u64));
        let mem = boot::allocate_pages(
            AllocateType::MaxAddress(0xffff_ffff),
            MemoryType::ACPI_RECLAIM,
            pages(xsdt_block_len(xsdt.len(), tables) as u64),
        )
        .ok()?;
        let base = mem.as_ptr() as u64;
        let block = xsdt_with_tables(xsdt, tables, base)?;
        core::ptr::copy_nonoverlapping(block.as_ptr(), base as *mut u8, block.len());
        update_rsdp_xsdt(core::slice::from_raw_parts_mut(rsdp as *mut u8, 36), base).then_some(base)
    }

    // b550/a520 firmware declares cpus only as ACPI0007 devices under \_SB.PLTF, macos needs Processor objects.
    // same fix as dortania's ssdt-cpur: add one ssdt with a Processor per thread, through a new xsdt.
    fn add_amd_cpu_ssdt(force: bool) {
        let Some(st) = uefi::table::system_table_raw() else { return };
        const ACPI20: [u8; 16] = [
            0x71, 0xe8, 0x68, 0x88, 0xf1, 0xe4, 0xd3, 0x11, 0xbc, 0x22, 0x00, 0x80, 0xc7, 0x3c,
            0x88, 0x81,
        ];
        unsafe {
            let src = st.as_ptr() as *const u8;
            let n = core::ptr::read_unaligned(src.add(104) as *const u64) as usize;
            let cfg = core::ptr::read_unaligned(src.add(112) as *const u64) as *const u8;
            let mut rsdp = 0u64;
            for i in 0..n.min(64) {
                let e = cfg.add(i * 24);
                if core::slice::from_raw_parts(e, 16) == ACPI20 {
                    rsdp = core::ptr::read_unaligned(e.add(16) as *const u64);
                }
            }
            if rsdp == 0 || *((rsdp + 15) as *const u8) < 2 {
                println!("acpi: no 2.0 root pointer, cpu table not added");
                return;
            }
            let xsdt = acpi_table(core::ptr::read_unaligned((rsdp + 24) as *const u64));
            let mut has_processor = false;
            let mut threads = 0usize;
            for e in xsdt[36..].chunks_exact(8) {
                let at = u64::from_le_bytes(e.try_into().unwrap());
                let t = acpi_table(at);
                let mut aml: &[u8] = &[];
                if &t[..4] == b"SSDT" {
                    aml = t;
                } else if &t[..4] == b"FACP" && t.len() >= 148 {
                    let x = u64::from_le_bytes(t[140..148].try_into().unwrap());
                    let d = if x != 0 {
                        x
                    } else {
                        u32::from_le_bytes(t[40..44].try_into().unwrap()) as u64
                    };
                    aml = acpi_table(d);
                }
                let scan = scan_aml_for_cpus(aml);
                has_processor |= scan.has_processor;
                if scan.pltf_cpus > 0 {
                    threads = scan.pltf_cpus;
                }
            }
            if threads == 0 || (has_processor && !force) {
                println!(
                    "acpi: cpu table not needed (processor objects {}, pltf cpus {})",
                    has_processor, threads
                );
                return;
            }
            let ssdt = build_amd_cpu_ssdt(threads);
            let ssdt_off = align_up((xsdt.len() + 8) as u64, 64) as usize;
            let total = ssdt_off + ssdt.len();
            let Ok(mem) = boot::allocate_pages(
                AllocateType::MaxAddress(0xffff_ffff),
                MemoryType::ACPI_RECLAIM,
                pages(total as u64),
            ) else {
                println!("acpi: no memory for the cpu table");
                return;
            };
            let base = mem.as_ptr() as u64;
            let Some(nx) = append_table_to_xsdt(xsdt, base + ssdt_off as u64) else {
                return;
            };
            core::ptr::copy_nonoverlapping(nx.as_ptr(), base as *mut u8, nx.len());
            core::ptr::copy_nonoverlapping(
                ssdt.as_ptr(),
                (base as usize + ssdt_off) as *mut u8,
                ssdt.len(),
            );
            let rsdp_slice = core::slice::from_raw_parts_mut(rsdp as *mut u8, 36);
            let _ = update_rsdp_xsdt(rsdp_slice, base);
            let now = core::ptr::read_unaligned((rsdp + 24) as *const u64);
            println!(
                "acpi: added cpu table for {} threads at {:#x}, root pointer updated {}",
                threads,
                base,
                now == base
            );
        }
    }

    /// Local APIC timer speed at divide-by-1, counted against the tsc for 10 ms with the timer masked; the
    /// firmware's own timer settings are put back. None in x2apic mode or with the apic off.
    unsafe fn lapic_timer_hz(tsc_hz: u64) -> Option<u64> {
        let (lo, hi): (u32, u32);
        core::arch::asm!("rdmsr", in("ecx") 0x1bu32, out("eax") lo, out("edx") hi, options(nomem, nostack));
        let base = lo as u64 | (hi as u64) << 32;
        if base & (1 << 11) == 0 || base & (1 << 10) != 0 || tsc_hz == 0 {
            return None;
        }
        let reg = |off: u64| ((base & !0xfff) + off) as *mut u32;
        let (lvt, dcr, icr, ccr) = (reg(0x320), reg(0x3e0), reg(0x380), reg(0x390));
        let _tpl = boot::raise_tpl(boot::Tpl::HIGH_LEVEL);
        let (old_lvt, old_dcr, old_icr, old_ccr) =
            (lvt.read_volatile(), dcr.read_volatile(), icr.read_volatile(), ccr.read_volatile());
        lvt.write_volatile((old_lvt | 1 << 16) & !(3 << 17));
        dcr.write_volatile(0xb);
        icr.write_volatile(u32::MAX);
        let t0 = core::arch::x86_64::_rdtsc();
        while core::arch::x86_64::_rdtsc() - t0 < tsc_hz / 100 {}
        let left = ccr.read_volatile();
        let t1 = core::arch::x86_64::_rdtsc();
        dcr.write_volatile(old_dcr);
        lvt.write_volatile(old_lvt);
        // periodic mode reloads from the initial count, one-shot goes on with what was left
        icr.write_volatile(if old_lvt >> 17 & 3 == 1 { old_icr } else { old_ccr });
        let counted = (u32::MAX - left) as u64;
        (counted > 0).then(|| counted * tsc_hz / (t1 - t0))
    }

    // every \anathema\acpi\*.aml on the boot volume joins the firmware's tables, in name order: machine-specific
    // SSDTs (a device macos wants, a rename) without a loader change. returns what it did, for the boot log.
    fn add_file_acpi_tables(fs: &mut FileSystem) -> String {
        let mut names: Vec<String> = match fs.read_dir(cstr16!("\\anathema\\acpi")) {
            Ok(dir) => dir
                .flatten()
                .filter(|i| i.is_regular_file())
                .map(|i| String::from(i.file_name()))
                .filter(|n| n.to_ascii_lowercase().ends_with(".aml"))
                .collect(),
            Err(_) => return String::new(),
        };
        names.sort();
        let mut note = String::new();
        let mut tables: Vec<Vec<u8>> = Vec::new();
        for n in names {
            let path = alloc::format!("\\anathema\\acpi\\{}", n);
            let full = tables.len() == 16;
            let data = uefi::CString16::try_from(path.as_str())
                .ok()
                .and_then(|p| fs.read(p.as_ref() as &uefi::CStr16).ok())
                .ok_or("cannot read")
                .and_then(|d| if full { Err("more than 16 tables") } else { check_file_table(&d).map(|_| d) });
            match data {
                Ok(d) => {
                    note.push_str(&alloc::format!(
                        "acpi: table {} from {}, {} bytes, oem {} {}\n",
                        String::from_utf8_lossy(&d[..4]),
                        path,
                        d.len(),
                        String::from_utf8_lossy(&d[10..16]),
                        String::from_utf8_lossy(&d[16..24]).trim_end_matches('\0')
                    ));
                    tables.push(d);
                }
                Err(why) => note.push_str(&alloc::format!("acpi: {} left out: {}\n", path, why)),
            }
        }
        if !tables.is_empty() {
            let refs: Vec<&[u8]> = tables.iter().map(|t| t.as_slice()).collect();
            let done = unsafe { acpi_rsdp().and_then(|r| add_acpi_tables(r, &refs)) };
            note.push_str(&match done {
                Some(base) => alloc::format!("acpi: {} file tables added, new xsdt at {:#x}\n", refs.len(), base),
                None => String::from("acpi: file tables NOT added: no 2.0 root pointer or no memory\n"),
            });
        }
        print!("{}", note);
        note
    }

    /// The PCI device path of the display behind a graphics output protocol, for AAPL,boot-display: the first
    /// GOP handle whose device path has a PCI root and a PCI node. None in QEMU setups without one (the device
    /// tree then keeps QEMU's -vga std slot).
    fn gop_display_path() -> Option<Vec<u8>> {
        use uefi::proto::console::gop::GraphicsOutput;
        use uefi::proto::device_path::DevicePath;
        use uefi::Identify;
        let handles = boot::locate_handle_buffer(boot::SearchType::ByProtocol(&GraphicsOutput::GUID)).ok()?;
        for &h in handles.iter() {
            let params = boot::OpenProtocolParams { handle: h, agent: boot::image_handle(), controller: None };
            let Ok(dp) = (unsafe { boot::open_protocol::<DevicePath>(params, boot::OpenProtocolAttributes::GetProtocol) }) else {
                continue;
            };
            // the protocol interface is the first node; copy nodes up to the end node (at most 1 KiB)
            let p = (&*dp) as *const DevicePath as *const u8;
            let mut raw = Vec::new();
            let mut off = 0usize;
            unsafe {
                while off + 4 <= 1024 {
                    let t = *p.add(off);
                    let len = u16::from_le_bytes([*p.add(off + 2), *p.add(off + 3)]) as usize;
                    if len < 4 || off + len > 1024 {
                        break;
                    }
                    raw.extend_from_slice(core::slice::from_raw_parts(p.add(off), len));
                    off += len;
                    if t == 0x7f {
                        break;
                    }
                }
            }
            if let Some(path) = display_pci_path(&raw) {
                return Some(path);
            }
        }
        None
    }

    fn device_tree(boot_uuid: Option<&str>, fsb_hz: u64, display_dp: Option<&[u8]>, display_extra: &[(&str, &[u8])], extra: &[Vec<u8>]) -> Vec<u8> {
        let seed = random_seed();
        let (sa, sb) = unsafe { (rdrand64(), rdrand64()) };
        let mut sysid = [0u8; 16];
        sysid[..8].copy_from_slice(&sa.to_le_bytes());
        sysid[8..].copy_from_slice(&sb.to_le_bytes());
        let mut cfg_tables: Vec<([u8; 16], u64)> = Vec::new();
        if let Some(st) = uefi::table::system_table_raw() {
            unsafe {
                let src = st.as_ptr() as *const u8;
                let n = core::ptr::read_unaligned(src.add(104) as *const u64) as usize;
                let cfg = core::ptr::read_unaligned(src.add(112) as *const u64) as *const u8;
                for i in 0..n.min(64) {
                    let e = cfg.add(i * 24);
                    let mut g = [0u8; 16];
                    core::ptr::copy_nonoverlapping(e, g.as_mut_ptr(), 16);
                    let addr = core::ptr::read_unaligned(e.add(16) as *const u64);
                    cfg_tables.push((g, addr));
                }
            }
        }
        build_device_tree_with_display_props(&seed, &sysid, &cfg_tables, boot_uuid, fsb_hz, display_dp, display_extra, extra)
    }

    // the DSDT (through the FADT) and every SSDT. None: no ACPI 2.0 tables or no DSDT, so nothing can be said
    fn aml_tables() -> Option<Vec<&'static [u8]>> {
        const ACPI20: [u8; 16] = [
            0x71, 0xe8, 0x68, 0x88, 0xf1, 0xe4, 0xd3, 0x11, 0xbc, 0x22, 0x00, 0x80, 0xc7, 0x3c, 0x88, 0x81,
        ];
        let st = uefi::table::system_table_raw()?;
        unsafe {
            let src = st.as_ptr() as *const u8;
            let n = core::ptr::read_unaligned(src.add(104) as *const u64) as usize;
            let cfg = core::ptr::read_unaligned(src.add(112) as *const u64) as *const u8;
            let rsdp = (0..n.min(64))
                .map(|i| cfg.add(i * 24))
                .find(|e| core::slice::from_raw_parts(*e, 16) == ACPI20)
                .map(|e| core::ptr::read_unaligned(e.add(16) as *const u64))?;
            if *((rsdp + 15) as *const u8) < 2 {
                return None;
            }
            let xsdt = acpi_table(core::ptr::read_unaligned((rsdp + 24) as *const u64));
            let mut aml = Vec::new();
            let mut dsdt = false;
            for e in xsdt.get(36..)?.chunks_exact(8) {
                let t = acpi_table(u64::from_le_bytes(e.try_into().unwrap()));
                if &t[..4] == b"SSDT" {
                    aml.push(t);
                } else if &t[..4] == b"FACP" && t.len() >= 44 {
                    let x = t.get(140..148).map_or(0, |b| u64::from_le_bytes(b.try_into().unwrap()));
                    let d = if x != 0 { x } else { u32::from_le_bytes(t[40..44].try_into().unwrap()) as u64 };
                    if d != 0 {
                        aml.push(acpi_table(d));
                        dsdt = true;
                    }
                }
            }
            dsdt.then_some(aml)
        }
    }

    static mut CP_STORE_VA: u64 = 0;
    static mut FB_BASE: u64 = 0;
    static mut FB_STRIDE: u64 = 0;
    static mut SBX_VA: u64 = 0;

    unsafe fn install_kc(blob: &[u8]) {
        let base_va = rd64(blob, 8);
        let total = rd64(blob, 16);
        let blen = rd64(blob, 56) as usize;
        let pa = base_va - KBASE;
        core::ptr::copy(blob.as_ptr().add(64), pa as *mut u8, blen);
        let hdr = core::slice::from_raw_parts_mut(0x20_0000u64 as *mut u8, 0x4000);
        let _ = patch_prelink_text_segment(
            hdr,
            base_va,
            ((blen as u64 + 0xfff) & !0xfff).max(total),
        );
        let rt_va = base_va + blen as u64 - 0x2000;
        write_runtime_stub(
            core::slice::from_raw_parts_mut((rt_va - KBASE) as *mut u8, 0x1000),
            rt_va,
        );
        CP_STORE_VA = rt_va + 0x800;
        // the last 8 KB of the plist reserve are unused and rwx: room for the stand-in sandbox policy's tables
        SBX_VA = sandbox_tables_va(blob);
        let amfi_va = base_va + blen as u64 - 0x1000;
        write_amfi_standin(
            core::slice::from_raw_parts_mut((amfi_va - KBASE) as *mut u8, 0x1000),
            amfi_va,
            Some(&AMFI_SYMS),
        );
        core::ptr::copy_nonoverlapping(amfi_va.to_le_bytes().as_ptr(), AMFI_GLOBAL_PA as *mut u8, 8);
        com1("anathema-xboot: kext block installed\n");
    }

    // maps the commpage into every exec'd user task: the 27 intel kernel has no code that does it
    // runs after exit_boot_services: nothing here may allocate or free (a Vec here powered real
    // hardware off through the uefi panic handler), so the blob is relocated where it is installed
    unsafe fn install_commpage_enter(blob: &[u8]) {
        if !commpage_enter_blob_fits(blob.len(), CP_STORE_VA) {
            com1("anathema-xboot: commpage enter stub not installed\n");
            return;
        }
        let want = [0x55u8, 0x48, 0x89, 0xe5, 0x41, 0x57];
        let site = core::slice::from_raw_parts_mut(VM_MAP_EXEC_PA as *mut u8, 6);
        if site[..want.len()] != want {
            com1("anathema-xboot: vm_map_exec bytes differ, commpage enter not installed\n");
            return;
        }
        let code = core::slice::from_raw_parts_mut(CP2_PA as *mut u8, blob.len());
        code.copy_from_slice(blob);
        relocate_placeholder(code, COMMPAGE_ENTER_PLACEHOLDER, CP_STORE_VA);
        let _ = patch_jmp_rel32(site, &want, VM_MAP_EXEC_PA, CP2_PA, 6);
        com1("anathema-xboot: commpage enter hook installed\n");
        let want2 = [
            0x55u8, 0x48, 0x89, 0xe5, 0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x53, 0x48,
            0x83, 0xec, 0x38, 0x4c, 0x8b, 0x57, 0x18,
        ];
        let site2 = core::slice::from_raw_parts_mut(FIXED_LOCATOR_PA as *mut u8, want2.len());
        if patch_jmp_rel32(site2, &want2, FIXED_LOCATOR_PA, CP2_PA + 0x40, 6) {
            com1("anathema-xboot: commpage fixed locator hook installed\n");
        } else {
            com1("anathema-xboot: fixed locator bytes differ, hook not installed\n");
        }
    }

    // starts kexts that have no matching personality (tmpfs, the fs compression types) by calling the kernel's own
    // OSKext::loadKextWithIdentifier right before launchd starts. code lives in the spare part of the kext block.
    // after exit_boot_services too: relocated in place, no allocation
    unsafe fn install_loadkexts(blob: &[u8]) {
        if !loadkexts_blob_fits(blob.len(), CP_STORE_VA) {
            com1("anathema-xboot: loadkexts stub not installed\n");
            return;
        }
        let want = [0x55u8, 0x48, 0x89, 0xe5, 0x41, 0x57, 0x41, 0x56];
        let site = core::slice::from_raw_parts_mut(LOAD_INIT_PA as *mut u8, want.len());
        if site[..want.len()] != want {
            com1("anathema-xboot: load_init_program bytes differ, loadkexts not installed\n");
            return;
        }
        let dst_va = CP_STORE_VA - 0x800 + 0x900;
        core::ptr::write_bytes(SBX_VA.wrapping_sub(KBASE) as *mut u8, 0, 0x2000);
        let code = core::slice::from_raw_parts_mut(dst_va.wrapping_sub(KBASE) as *mut u8, blob.len());
        code.copy_from_slice(blob);
        relocate_placeholder(code, LOADKEXTS_PLACEHOLDER, SBX_VA);
        let _ = patch_jmp_rel32(site, &want, KBASE + LOAD_INIT_PA, dst_va, 6);
        com1("anathema-xboot: loadkexts hook installed\n");
    }

    // early-boot progress markers: tiny kernel hooks paint colored bands on the framebuffer, so a photo shows how far
    // the kernel got on hardware without a serial port
    unsafe fn install_markers(blob: &[u8]) {
        // no FB_BASE (framebuffer above 4 GiB): the caves that draw are left out, the rest (amfi constraint match
        // answer) is no marker and must still go in
        if blob.len() < 8 || rd32(blob, 0) != MARKER_MAGIC {
            return;
        }
        let count = rd32(blob, 4) as usize;
        let mut o = 8usize;
        let stride = FB_STRIDE;
        for _ in 0..count {
            if o + 27 > blob.len() {
                return;
            }
            let site = rd64(blob, o);
            let slen = blob[o + 8] as usize;
            let mut expect = [0u8; 8];
            expect.copy_from_slice(&blob[o + 9..o + 17]);
            let cave = rd64(blob, o + 17);
            let clen = u16::from_le_bytes([blob[o + 25], blob[o + 26]]) as usize;
            o += 27;
            if o + clen > blob.len() {
                return;
            }
            // this runs after exit_boot_services: relocate on the stack, never through the allocator
            if clen > MARKER_CAVE_MAX {
                return;
            }
            let mut cave_buf = [0u8; MARKER_CAVE_MAX];
            let buf = &mut cave_buf[..clen];
            buf.copy_from_slice(&blob[o..o + clen]);
            o += clen;
            if !relocate_marker_cave_in_place(buf, FB_BASE, stride, LOG_PA) {
                com1("xmark: skipped site ");
                com1_hex(site);
                com1(if FB_BASE == 0 { " (draws, no framebuffer below 4 GiB)\n" } else { " (cave too long)\n" });
                continue;
            }
            let sp = core::slice::from_raw_parts_mut(site as *mut u8, slen.max(5));
            let cmp_len = slen.min(8);
            if sp[..cmp_len] != expect[..cmp_len] {
                com1("xmark: skipped site ");
                com1_hex(site);
                com1(" (bytes differ)\n");
                continue;
            }
            // a cave must be empty padding: a blob built for another kernel (a 27.2.1 xmark.bin on a 27.3 stick) can
            // have its site bytes match by chance while its cave now sits on real code or data, or on a stub the
            // loader installed itself (boot186/187)
            let room = core::slice::from_raw_parts(cave as *const u8, buf.len());
            if room.iter().any(|&b| b != 0) {
                com1("xmark: skipped site ");
                com1_hex(site);
                com1(" (cave ");
                com1_hex(cave);
                com1(" is not empty)\n");
                continue;
            }
            core::ptr::copy_nonoverlapping(buf.as_ptr(), cave as *mut u8, buf.len());
            let _ = patch_jmp_rel32(sp, &expect[..cmp_len], site, cave, slen);
        }
        com1("anathema-xboot: early markers installed\n");
    }

    unsafe fn paint_band(row: u64, color: u32) {
        if FB_BASE == 0 {
            return;
        }
        let p = (FB_BASE + row * FB_STRIDE * 4) as *mut u32;
        for i in 0..(6 * FB_STRIDE) {
            *p.add(i as usize) = color;
        }
    }

    /// Walks the firmware's 4-level page tables (identity mapped, so table addresses can be read
    /// directly) for `va`: None if a level is not present, else whether every level allows writes.
    unsafe fn fw_page_writable(cr3: u64, va: u64) -> Option<bool> {
        const ADDR: u64 = 0x000f_ffff_ffff_f000;
        let mut table = cr3 & ADDR;
        let mut writable = true;
        for (level, shift) in [(4u32, 39u32), (3, 30), (2, 21), (1, 12)] {
            let e = *((table + ((va >> shift) & 0x1ff) * 8) as *const u64);
            if e & 1 == 0 {
                return None;
            }
            writable &= e & 2 != 0;
            // bit 7 marks a 1 GB (level 3) or 2 MB (level 2) page
            if level == 1 || (level < 4 && e & 0x80 != 0) {
                break;
            }
            table = e & ADDR;
        }
        Some(writable)
    }

    unsafe fn install_commpage(blob: &[u8]) {
        let n = blob.len().min(0x400);
        core::ptr::copy_nonoverlapping(blob.as_ptr(), CP_PA as *mut u8, n);
        let sites = [(CP_INIT_PA, CP_PA), (CP_TEXT_INIT_PA, CP_PA + 0x100)];
        let want = [0x55u8, 0x48, 0x89, 0xe5, 0x83];
        for (site, target) in sites {
            let hook = core::slice::from_raw_parts_mut(site as *mut u8, want.len());
            if patch_jmp_rel32(hook, &want, site, target, 5) {
                com1("anathema-xboot: commpage map stub installed\n");
            } else {
                com1("anathema-xboot: commpage site bytes differ, not patched\n");
            }
        }
    }

    unsafe fn install_amd_cpuid_spoof() {
        let site = core::slice::from_raw_parts_mut(AMD_SITE_PA as *mut u8, 7);
        let cave = core::slice::from_raw_parts_mut(AMD_CAVE_PA as *mut u8, 26);
        if build_amd_cpuid_spoof_cave(
            site,
            cave,
            AMD_CAVE_PA,
            AMD_SITE_PA,
            AMD_BACK_PA,
            CPUID_FAMILY_PA,
            CPUID_MODEL_PA,
            CPUID_STEPPING_PA,
        ) {
            com1("anathema-xboot: amd cpuid spoofed to haswell\n");
        } else {
            com1("anathema-xboot: amd cpuid site bytes differ, not patched\n");
        }
    }

    fn fake_system_table(at: u64, rt_va: u64) -> Vec<u8> {
        if let Some(st) = uefi::table::system_table_raw() {
            let src = st.as_ptr() as *const u8;
            unsafe {
                let hs = core::ptr::read_unaligned(src.add(12) as *const u32) as usize;
                let n = core::ptr::read_unaligned(src.add(104) as *const u64) as usize;
                let cfg = core::ptr::read_unaligned(src.add(112) as *const u64) as *const u8;
                let src_slice = core::slice::from_raw_parts(src, hs.max(120).min(0x100));
                let cfg_bytes = (n * 24).min(0x800);
                let cfg_slice = if cfg_bytes > 0 && !cfg.is_null() {
                    core::slice::from_raw_parts(cfg, cfg_bytes)
                } else {
                    &[]
                };
                return build_fake_system_table(src_slice, cfg_slice, at, rt_va);
            }
        }
        alloc::vec![0u8; 0x2000]
    }

    /// PCI config through ports 0xcf8/0xcfc for the LPC bridge at 0:31:0, plus port and mmio access for the iTCO
    struct LpcHw;
    impl tco::Hw for LpcHw {
        fn cfg_read32(&mut self, off: u16) -> u32 {
            let addr = 0x8000_0000u32 | 31 << 11 | (off as u32 & 0xfc);
            unsafe {
                let v: u32;
                asm!("out dx, eax", in("dx") 0xcf8u16, in("eax") addr, options(nomem, nostack));
                asm!("in eax, dx", out("eax") v, in("dx") 0xcfcu16, options(nomem, nostack));
                v
            }
        }
        fn io_read16(&mut self, port: u16) -> u16 {
            let v: u16;
            unsafe { asm!("in ax, dx", out("ax") v, in("dx") port, options(nomem, nostack)) };
            v
        }
        fn io_write16(&mut self, port: u16, v: u16) {
            unsafe { asm!("out dx, ax", in("dx") port, in("ax") v, options(nomem, nostack)) };
        }
        fn io_read32(&mut self, port: u16) -> u32 {
            let v: u32;
            unsafe { asm!("in eax, dx", out("eax") v, in("dx") port, options(nomem, nostack)) };
            v
        }
        fn mmio_read32(&mut self, addr: u64) -> u32 {
            unsafe { core::ptr::read_volatile(addr as *const u32) }
        }
        fn mmio_write32(&mut self, addr: u64, v: u32) {
            unsafe { core::ptr::write_volatile(addr as *mut u32, v) }
        }
    }

    static COM1_OFF: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

    // the firmware's divisor can be anything (a few baud on a biostar a520), so set 115200 8n1 ourselves
    fn com1_init() {
        for (port, v) in [(0x3f9u16, 0u8), (0x3fb, 0x80), (0x3f8, 1), (0x3f9, 0), (0x3fb, 0x03), (0x3fa, 0xc7), (0x3fc, 0x03)] {
            unsafe { asm!("out dx, al", in("dx") port, in("al") v, options(nomem, nostack)) };
        }
    }

    /// A 16550 at 0x3f8 keeps what is written to its scratch register; with no port the reads come back 0xff.
    fn com1_present() -> bool {
        [0x5au8, 0xa5].iter().all(|&v| unsafe {
            let r: u8;
            asm!("out dx, al", in("dx") 0x3ffu16, in("al") v, options(nomem, nostack));
            asm!("in al, dx", out("al") r, in("dx") 0x3ffu16, options(nomem, nostack));
            r == v
        })
    }

    fn com1_byte(b: u8) {
        if COM1_OFF.load(core::sync::atomic::Ordering::Relaxed) {
            return;
        }
        unsafe {
            let mut tries = 0u32;
            loop {
                let status: u8;
                asm!("in al, dx", out("al") status, in("dx") 0x3fdu16, options(nomem, nostack));
                if status & 0x20 != 0 {
                    break;
                }
                tries += 1;
                if tries > 200_000 {
                    COM1_OFF.store(true, core::sync::atomic::Ordering::Relaxed);
                    return;
                }
            }
            asm!("out dx, al", in("dx") 0x3f8u16, in("al") b, options(nomem, nostack));
        }
    }

    /// `{:#x}` of `v` on COM1 without formatting into a String (usable after exit_boot_services).
    fn com1_hex(v: u64) {
        com1("0x");
        let digits = ((64 - v.leading_zeros() + 3) / 4).max(1);
        for i in (0..digits).rev() {
            com1_byte(b"0123456789abcdef"[((v >> (i * 4)) & 0xf) as usize]);
        }
    }

    fn com1(s: &str) {
        for b in s.bytes() {
            if b == b'\n' {
                com1_byte(b'\r');
            }
            com1_byte(b);
        }
    }

    core::arch::global_asm!(
        ".global anx_tramp_start",
        ".global anx_tramp_end",
        "anx_tramp_start:",
        "cli",
        "mov cr3, rdx",
        "lgdt [rcx]",
        "lea rax, [rip + 2f]",
        "push 0x08",
        "push rax",
        "retfq",
        ".code32",
        "2:",
        "mov ax, 0x10",
        "mov ds, ax",
        "mov es, ax",
        "mov ss, ax",
        "mov fs, ax",
        "mov gs, ax",
        "mov eax, cr0",
        "and eax, 0x7fffffff",
        "mov cr0, eax",
        "mov ecx, 0xC0000080",
        "rdmsr",
        "and eax, 0xfffffeff",
        "wrmsr",
        "mov eax, cr4",
        "and eax, 0xffffffdf",
        "mov cr4, eax",
        "mov eax, edi",
        "jmp esi",
        ".code64",
        "anx_tramp_end:",
    );

    unsafe extern "C" {
        static anx_tramp_start: u8;
        static anx_tramp_end: u8;
    }

    static mut TRAMP: *mut u8 = core::ptr::null_mut();

    unsafe fn handoff(pml4: u64, gdtr: u64, entry: u32, bootargs: u32) -> ! {
        let f: extern "sysv64" fn(u64, u64, u64, u64) -> ! = core::mem::transmute(TRAMP);
        f(bootargs as u64, entry as u64, pml4, gdtr)
    }

    /// What the previous kernel run left in the log area (it survives a warm reset): the header page with the
    /// reset hook id and checkpoint counters, and the three text buffers.
    struct PrevRun {
        hdr: Vec<u8>,
        msgbuf: Vec<u8>,
        panic: Vec<u8>,
        kprintf: Vec<u8>,
    }

    impl PrevRun {
        fn raw_log(&self) -> Vec<u8> {
            let mut out = Vec::new();
            out.extend_from_slice(alloc::format!("== reset hook: {} (0 = none of ours) ==\n", self.hdr[16]).as_bytes());
            out.extend_from_slice(b"== kernel log (msgbuf) ==\n");
            out.extend_from_slice(&self.msgbuf);
            out.extend_from_slice(b"\n== panic / debug buffer ==\n");
            out.extend_from_slice(&self.panic);
            out.extend_from_slice(b"\n== kprintf (serial) ==\n");
            out.extend_from_slice(&self.kprintf);
            out
        }
    }

    fn cpu_summary() -> String {
        // unsafe before rust 1.86, safe after: the wrapper builds on both
        #[allow(unused_unsafe)]
        let __cpuid = |leaf: u32| unsafe { core::arch::x86_64::__cpuid(leaf) };
        let mut brand = Vec::new();
        for leaf in 0x8000_0002u32..=0x8000_0004 {
            let r = __cpuid(leaf);
            for v in [r.eax, r.ebx, r.ecx, r.edx] {
                brand.extend_from_slice(&v.to_le_bytes());
            }
        }
        let brand: String = String::from_utf8_lossy(&brand).trim_matches(char::from(0)).trim().into();
        let r1 = __cpuid(1);
        let base = (r1.eax >> 8) & 0xf;
        let family = base + if base == 0xf { (r1.eax >> 20) & 0xff } else { 0 };
        let model = ((r1.eax >> 4) & 0xf) | if base >= 0x6 { ((r1.eax >> 16) & 0xf) << 4 } else { 0 };
        alloc::format!(
            "{} (family {:#x}, model {:#x}, stepping {}), x2apic {}, hypervisor {}",
            brand,
            family,
            model,
            r1.eax & 0xf,
            if r1.ecx & (1 << 21) != 0 { "on" } else { "off (firmware or cpu)" },
            if r1.ecx & (1 << 31) != 0 { "yes" } else { "no" },
        )
    }

    /// The shareable report about the previous run, sanitized.
    fn build_report(prev: &PrevRun, cp_status: &[&str], extra_names: &[String], reset_names: &[String], args: &str, fb_note: &str) -> String {
        let mut r = String::new();
        let rd32 = |o: u64| u32::from_le_bytes(prev.hdr[o as usize..o as usize + 4].try_into().unwrap());
        let _ = writeln!(r, "# Anathema boot report");
        let _ = writeln!(r, "Written by anathema-xboot {} at the start after the run it describes.", env!("CARGO_PKG_VERSION"));
        let _ = writeln!(r, "Network hardware addresses and unique IDs are replaced, lines naming device numbers are dropped.\n");
        let _ = writeln!(r, "## Machine");
        let _ = writeln!(r, "cpu: {}", cpu_summary());
        let _ = writeln!(r, "firmware: {} revision {:#x}, UEFI {}", uefi::system::firmware_vendor(), uefi::system::firmware_revision(), uefi::system::uefi_revision());
        if let Ok(mm) = boot::memory_map(MemoryType::LOADER_DATA) {
            let pages: u64 = mm.entries().filter(|e| matches!(e.ty.0, 1..=7)).map(|e| e.page_count).sum();
            let _ = writeln!(r, "memory: {} MiB usable", pages * 4096 >> 20);
        }
        let _ = writeln!(r, "{}", fb_note);
        let _ = writeln!(r, "boot args: {}\n", args);

        let _ = writeln!(r, "## How the previous run ended");
        let hook = prev.hdr[16] as usize;
        match hook {
            0 => {
                let _ = writeln!(r, "No reset hook ran. The machine reset itself (often a triple fault: a fault while the");
                let _ = writeln!(r, "kernel could not handle faults yet), or it hung and was switched off.");
            }
            n => {
                let name = reset_names.get(n - 1).map(|s| s.as_str()).unwrap_or("unknown");
                let why = if name.starts_with("xstop") { "a reset placed with xstop" } else { "the kernel panicked or halted; see the panic text" };
                let _ = writeln!(r, "Reset hook {} ran: {} ({}).", n, name, why);
            }
        }

        let seq = rd32(HDR_SEQ);
        let ring: Vec<u8> = (0..RING_LEN.min(seq as u64))
            .map(|k| prev.hdr[(HDR_RING + (seq as u64 - RING_LEN.min(seq as u64) + k) % RING_LEN) as usize])
            .collect();
        let name_of = |id: u8| {
            let i = id as usize - 1;
            CHECKPOINTS.get(i).copied().or_else(|| extra_names.get(i - CHECKPOINTS.len()).map(|s| s.as_str())).unwrap_or("?")
        };
        match ring.last() {
            Some(&id) if id != 0 => {
                let _ = writeln!(r, "Last checkpoint entered: {}", name_of(id));
            }
            _ => {
                let _ = writeln!(r, "No checkpoint was entered.");
            }
        }
        if !ring.is_empty() {
            // runs of the same checkpoint collapse to "name xN"
            let mut order: Vec<String> = Vec::new();
            let mut run = (0u8, 0usize);
            for &id in ring.iter().filter(|&&id| id != 0).chain(core::iter::once(&0)) {
                if id == run.0 {
                    run.1 += 1;
                    continue;
                }
                if run.1 > 0 {
                    order.push(if run.1 == 1 { String::from(name_of(run.0)) } else { alloc::format!("{} x{}", name_of(run.0), run.1) });
                }
                run = (id, 1);
            }
            let _ = writeln!(r, "Last {} checkpoint entries, oldest first: {}", ring.len(), order.join(" > "));
        }
        let _ = writeln!(r, "\n## Checkpoints (boot path, roughly in order)");
        let names = CHECKPOINTS.iter().copied().chain(extra_names.iter().map(|s| s.as_str()));
        for (i, name) in names.enumerate() {
            let state = if prev.hdr[(HDR_HOOKED + i as u64) as usize] == 1 {
                match rd32(HDR_COUNTS + 4 * i as u64) {
                    0 => String::from("not reached"),
                    n => alloc::format!("reached, {} time(s)", n),
                }
            } else {
                alloc::format!("not hooked: {}", cp_status.get(i).copied().unwrap_or("?"))
            };
            let _ = writeln!(r, "- {}: {}", name, state);
        }
        // only the kernel's own text can carry machine identifiers; the lines above are the loader's
        let text = |b: &[u8]| sanitize(&String::from_utf8_lossy(b));
        let _ = writeln!(r, "\n## Panic text\n```\n{}\n```", text(&prev.panic).trim_end());
        let _ = writeln!(r, "\n## kprintf, last 80 lines\n```\n{}\n```", tail_lines(&text(&prev.kprintf), 80).trim_end());
        let _ = writeln!(r, "\n## Kernel log, last 80 lines\n```\n{}\n```", tail_lines(&text(&prev.msgbuf), 80).trim_end());
        r
    }

    /// Must run before anything big is allocated over LOG_AREA_PA.
    fn previous_run() -> Option<PrevRun> {
        unsafe {
            let bytes = |pa: u64, n: u64| core::slice::from_raw_parts(pa as *const u8, n as usize);
            if bytes(LOG_AREA_PA, 8) != LOG_AREA_MAGIC {
                return None;
            }
            let count = core::ptr::read_volatile((LOG_AREA_PA + 8) as *const u64);
            // full ring: oldest byte is the next one to be written
            let oldest = if count > LOG_SERIAL_LEN { (count % LOG_SERIAL_LEN) as usize } else { 0 };
            Some(PrevRun {
                hdr: bytes(LOG_AREA_PA, HDR_TRAMPS).to_vec(),
                // shortcut: msgbuf read as not wrapped (512 KB ring, a boot writes far less), upgrade if logs get longer
                msgbuf: ring_text(bytes(LOG_AREA_PA + LOG_HDR_LEN, LOG_RING_LEN), 0),
                panic: ring_text(bytes(LOG_AREA_PA + LOG_HDR_LEN + LOG_RING_LEN, LOG_PANIC_LEN), 0),
                kprintf: ring_text(bytes(LOG_AREA_PA + LOG_HDR_LEN + LOG_RING_LEN + LOG_PANIC_LEN, LOG_SERIAL_LEN), oldest),
            })
        }
    }

    fn fail(msg: &str) -> Status {
        println!("anathema-xboot: {}", msg);
        com1("anathema-xboot: ");
        com1(msg);
        com1("\n");
        boot::stall(10_000_000);
        Status::LOAD_ERROR
    }

    // one test boot: the try file is renamed to its "tried" name before the kernel starts, so a run that crashes or
    // resets comes back on the stable file. uefi has no rename (FileSystem::rename is copy + delete), so: write the
    // tried copy (replacing an old one), delete the try file, and use it only if it is really gone; otherwise this boot
    // stays on the stable file and the try file is left alone.
    fn take_try(fs: &mut FileSystem, try_path: &uefi::CStr16, tried_path: &uefi::CStr16, note: &mut String) -> Option<Vec<u8>> {
        let data = fs.read(try_path).ok()?;
        let why = if fs.write(tried_path, &data).is_err() {
            "cannot write the tried copy (ESP full?)"
        } else if {
            let _ = fs.remove_file(try_path);
            fs.try_exists(try_path).unwrap_or(true)
        } {
            "cannot delete it"
        } else {
            let _ = writeln!(note, "TEST BOOT: {} ({} bytes) used once, now {}; the next boot is back on the stable file", try_path, data.len(), tried_path);
            return Some(data);
        };
        let _ = writeln!(note, "test boot: {} NOT used ({}), stable file booted", try_path, why);
        None
    }

    /// Appends one line to \anathema\boot-progress.log on the ESP, written through at once, so that a machine that
    /// dies or powers off mid-boot still shows the last stage it reached (the kernel's own log is only in RAM).
    fn crumb(fs: &mut FileSystem, what: &str) {
        let path = cstr16!("\\anathema\\boot-progress.log");
        let mut log = fs.read(path).unwrap_or_default();
        log.extend_from_slice(what.as_bytes());
        log.push(b'\n');
        let _ = fs.write(path, &log);
        com1("crumb: ");
        com1(what);
        com1("\n");
    }

    /// Guard files: written just before a step that touches hardware the loader has never met (the usb map's xHCI
    /// registers, the usb handoff) and deleted right after it. One still there at the next start means that boot died
    /// inside the step (a panic, a cpu exception the firmware turned into a reset, a hung bus read), so the step is
    /// skipped from then on until the file is deleted.
    const GUARD_USBMAP: &uefi::CStr16 = cstr16!("\\anathema\\guard-usbmap");
    const GUARD_USBHANDOFF: &uefi::CStr16 = cstr16!("\\anathema\\guard-usbhandoff");
    const GUARD_IOMMU: &uefi::CStr16 = cstr16!("\\anathema\\guard-iommu");

    /// The ESP without owning it: `run` holds the exclusive file system protocol, a panic must still reach the disk
    fn esp_fs_shared() -> Option<FileSystem> {
        use uefi::proto::loaded_image::LoadedImage;
        use uefi::proto::media::fs::SimpleFileSystem;
        let image = boot::image_handle();
        let device = {
            let li = unsafe {
                boot::open_protocol::<LoadedImage>(
                    boot::OpenProtocolParams { handle: image, agent: image, controller: None },
                    boot::OpenProtocolAttributes::GetProtocol,
                )
            }
            .ok()?;
            li.device()?
        };
        let p = unsafe {
            boot::open_protocol::<SimpleFileSystem>(
                boot::OpenProtocolParams { handle: device, agent: image, controller: None },
                boot::OpenProtocolAttributes::GetProtocol,
            )
        };
        p.ok().map(FileSystem::new)
    }

    #[panic_handler]
    fn panic(info: &core::panic::PanicInfo) -> ! {
        let msg = alloc::format!("PANIC: {}", info);
        println!("[{}]", msg);
        com1(&msg);
        com1("\n");
        let mut guarded = false;
        let boot_services = uefi::table::system_table_raw().is_some_and(|st| !unsafe { st.as_ref().boot_services }.is_null());
        if boot_services {
            if let Some(mut fs) = esp_fs_shared() {
                crumb(&mut fs, &msg);
                guarded = fs.read(GUARD_USBMAP).is_ok() || fs.read(GUARD_USBHANDOFF).is_ok();
            }
            // time to read it on the screen
            boot::stall(10_000_000);
            // a panic inside a guarded step: reset, the next start skips the step. Any other panic: power off, as the
            // uefi crate's handler does, so a panic never turns into a boot loop
            let how = if guarded { uefi::runtime::ResetType::COLD } else { uefi::runtime::ResetType::SHUTDOWN };
            uefi::runtime::reset(how, Status::ABORTED, None);
        }
        loop {
            unsafe { asm!("hlt", options(nomem, nostack)) };
        }
    }

    pub(super) fn run() -> Status {
        let _ = boot::set_watchdog_timer(0, 0x10000, None);
        com1_init();
        println!("anathema-xboot: native x86_64 macOS kernel loader");
        let mut prev_trail = String::new();
        unsafe {
            let mut v: u8;
            asm!("out dx, al", in("dx") 0x70u16, in("al") 1u8, options(nomem, nostack));
            asm!("in al, dx", out("al") v, in("dx") 0x71u16, options(nomem, nostack));
            asm!("out dx, al", in("dx") 0x70u16, in("al") 1u8, options(nomem, nostack));
            asm!("out dx, al", in("dx") 0x71u16, in("al") 0u8, options(nomem, nostack));
            if v == 0 {
                println!("previous boot trail: none");
            } else {
                println!("previous boot trail: last marker {}", v);
                prev_trail = alloc::format!("last marker {}", v);
            }
        }
        com1("anathema-xboot: start\n");
        let prev = previous_run();
        let prev_log = prev.as_ref().map(|p| p.raw_log()).unwrap_or_default();
        println!("previous kernel log: {} bytes", prev_log.len());

        let fs_proto = match boot::get_image_file_system(boot::image_handle()) {
            Ok(p) => p,
            Err(_) => return fail("cannot open the boot file system"),
        };
        let mut fs = FileSystem::new(fs_proto);
        let note: &[u8] = b"no kernel log from a previous run found in RAM\n";
        let _ = fs.write(
            cstr16!("\\anathema\\kernel-prev.log"),
            if prev_log.is_empty() { note } else { &prev_log[..] },
        );
        // switch the machine off: macos cannot (its shutdown ends in the _halt_all_cpus reset hook, no acpi s5).
        // a) \anathema\xpoweroff: deleted first, so a failed delete never turns into a power-off on every start;
        // b) the last run was a shutdown: halt_all_cpus(reboot = 0) set HDR_HALT (only its reset hook does), no panic.
        // Right after kernel-prev.log is saved and before anything else reads the ESP.
        if let Ok(old) = fs.read(cstr16!("\\anathema\\boot-progress.log")) {
            let _ = fs.write(cstr16!("\\anathema\\boot-progress-prev.log"), &old);
        }
        let _ = fs.remove_file(cstr16!("\\anathema\\boot-progress.log"));
        // a boot.log left from an earlier run must not pass for this one when the loader dies before it writes its own
        let _ = fs.write(cstr16!("\\anathema\\boot.log"), b"this boot has not reached the end of the loader's setup: see boot-progress.log (and panic text in it)\n");
        crumb(&mut fs, "1 loader started, previous kernel log saved");
        let off = cstr16!("\\anathema\\xpoweroff");
        let halted = prev.as_ref().is_some_and(|p| {
            p.hdr.get(anathema_xboot::report::HDR_HALT as usize) == Some(&1) && !p.panic.windows(6).any(|w| w == b"panic(")
        });
        let why = if anathema_xboot::consume_once(&mut fs, |fs| fs.try_exists(off).ok(), |fs| {
            let _ = fs.remove_file(off);
        }) {
            Some("\\anathema\\xpoweroff found and deleted")
        } else if halted {
            Some("previous run was a shutdown (_halt_all_cpus, reboot = 0)")
        } else {
            None
        };
        if let Some(why) = why {
            if halted {
                // wbinvd: the cleared flag must reach RAM, or a quick power-on with RAM intact would switch off again
                unsafe {
                    core::ptr::write_volatile((LOG_AREA_PA + anathema_xboot::report::HDR_HALT) as *mut u8, 0);
                    asm!("wbinvd", options(nostack));
                }
            }
            let line = alloc::format!("{}: powering off (ResetType::SHUTDOWN)\n", why);
            let mut blog = fs.read(cstr16!("\\anathema\\boot.log")).unwrap_or_default();
            blog.extend_from_slice(line.as_bytes());
            let _ = fs.write(cstr16!("\\anathema\\boot.log"), &blog);
            println!("{}", line.trim_end());
            com1(&line);
            boot::stall(2_000_000);
            uefi::runtime::reset(uefi::runtime::ResetType::SHUTDOWN, Status::SUCCESS, None);
        }
        let poweroff_note = if fs.try_exists(off).unwrap_or(false) {
            "\\anathema\\xpoweroff NOT deleted (read-only ESP?), so no power-off: normal boot\n"
        } else {
            ""
        };
        if !poweroff_note.is_empty() {
            println!("{}", poweroff_note.trim_end());
        }
        let kernel_file: Vec<u8> = match fs.read(cstr16!("\\anathema\\xkernel")) {
            Ok(d) => d,
            Err(_) => return fail("cannot read \\anathema\\xkernel"),
        };
        crumb(&mut fs, "2 xkernel read");
        let mut try_note = String::new();
        let kc_try = take_try(&mut fs, cstr16!("\\anathema\\xkc-try.bin"), cstr16!("\\anathema\\xkc-tried.bin"), &mut try_note);
        let args_try = take_try(&mut fs, cstr16!("\\anathema\\xargs-try.txt"), cstr16!("\\anathema\\xargs-tried.txt"), &mut try_note);
        if !try_note.is_empty() {
            println!("{}", try_note.trim_end());
        }
        let test_boot = kc_try.is_some() || args_try.is_some();
        let args: String = match args_try.map(Ok).unwrap_or_else(|| fs.read(cstr16!("\\anathema\\xargs.txt"))) {
            Ok(d) => String::from_utf8_lossy(&d).trim().into(),
            Err(_) => String::from(DEFAULT_ARGS),
        };
        // with serial=N the kernel stops drawing boot text after "kdp_core zlib memory" and writes only to com1;
        // without a com1 port (most laptops) the screen then freezes there while the kernel goes on
        let args = if !com1_present() && args.split_whitespace().any(|t| t.starts_with("serial=")) {
            println!("no com1 port: serial= left out of the command line, boot text stays on screen");
            without_serial_arg(&args)
        } else {
            args
        };
        let want_csr_internal = args.split_whitespace().any(|a| a == "anxcsrint=1");
        // \anathema\xwatchdog: panic this many seconds after the kernel starts, for runs that stall without one
        // \anathema\xwatchdog-try: the same, but only on a test boot, so an unattended test that hangs still ends in a
        // panic, a report and a reset back to the stable files. Both need \anathema\xreport (the log area hooks).
        let watchdog_secs: Option<u64> = fs
            .read(cstr16!("\\anathema\\xwatchdog"))
            .ok()
            .or_else(|| if test_boot { fs.read(cstr16!("\\anathema\\xwatchdog-try")).ok() } else { None })
            .and_then(|b| core::str::from_utf8(&b).ok().and_then(|t| t.trim().parse().ok()))
            .filter(|&n: &u64| (10..=7200).contains(&n));
        let want_tsc_patch = fs.read(cstr16!("\\anathema\\xpatch-tsc")).is_ok();
        // \anathema\xpat-wc: PAT entry 6 write-combining in the amd "fix PAT" patches (framebuffer no longer uncached)
        let want_pat_wc = fs.read(cstr16!("\\anathema\\xpat-wc")).is_ok();
        // "AuthenticAMD": the intel kernel needs its cpu identification patched on amd processors
        let is_amd = {
            let r = core::arch::x86_64::__cpuid(0);
            r.ebx == 0x6874_7541 && r.edx == 0x6974_6e65 && r.ecx == 0x444d_4163
        };
        let want_amd_patch = is_amd
            || fs.read(cstr16!("\\anathema\\xpatch-amd")).is_ok()
            || fs.read(cstr16!("\\anathema\\xpatch-spoof")).is_ok();
        // core, thread and cache counts for the kernel; \\anathema\\xamdflat reports every thread as its own package
        let topo = if !is_amd {
            None
        } else if fs.read(cstr16!("\\anathema\\xamdflat")).is_ok() {
            Some(AmdTopology::FLAT)
        } else {
            Some(read_amd_topology())
        };
        // Build the vectors before ExitBootServices. The kernel patch loop
        // runs after the UEFI allocator is gone and must only borrow them.
        let topo_patches = topo.as_ref().map(amd_topology_patches).unwrap_or_default();
        if let Some(t) = topo {
            println!(
                "amd cpu detected: {} cores, {} threads, {} threads per last level cache",
                t.cores, t.threads, t.llc_threads
            );
        }
        // tsc speed in units of the 100 MHz bus, measured against the firmware timer: the kernel's tsc_init
        // reads it from MSR_PLATFORM_INFO, which qemu leaves at zero and amd cpus don't have
        let t_tsc0 = unsafe { core::arch::x86_64::_rdtsc() };
        boot::stall(100_000);
        let t_tsc1 = unsafe { core::arch::x86_64::_rdtsc() };
        let tsc_ratio: u32 = if want_tsc_patch || want_amd_patch || true {
            let r = tsc_ratio_from_delta(t_tsc1 - t_tsc0);
            println!("tsc: about {} MHz, ratio {}", (t_tsc1 - t_tsc0) / 100_000, r);
            r
        } else {
            0
        };
        // the kernel converts every apic timer deadline with FSBFrequency; amd krackan's apic timer runs at about
        // 24 MHz, so with 100 MHz each timer fired about four times late
        let (fsb_hz, tsc_ratio) = match unsafe { lapic_timer_hz((t_tsc1 - t_tsc0) * 10) } {
            Some(hz) if tsc_ratio != 0 => {
                let (bus, r) = bus_for_lapic((t_tsc1 - t_tsc0) * 10, hz);
                println!("apic timer: {} kHz, passed as FSBFrequency {} Hz with tsc ratio {}", hz / 1000, bus, r);
                (bus, r)
            }
            _ => (100_000_000, tsc_ratio),
        };
        // the kext collection's file: \anathema\xkc.bin, or XBOOT_KC_FILE at build time (a gpu test build loads its own)
        let kc_name = uefi::CString16::try_from(option_env!("XBOOT_KC_FILE").unwrap_or("\\anathema\\xkc.bin"))
            .unwrap_or_else(|_| uefi::CString16::try_from("\\anathema\\xkc.bin").unwrap());
        let kc_path: &uefi::CStr16 = &kc_name;
        let mut kext_blob: Vec<u8> = kc_try.or_else(|| fs.read(kc_path).ok()).unwrap_or_default();
        if want_amd_patch {
            // iopcifamily probeBusGated: never turn on pcie 10-bit tags, amd_vanilla needs this on b550/x570
            let hits = patch_pci_10bit_tags(&mut kext_blob);
            if hits == 1 {
                println!("amd: pci 10-bit tags disabled");
            } else {
                println!("amd: pci 10-bit tag site found {} times, not patched", hits);
            }
        }
        // xhcis with a single interrupt vector only signal interrupter 0, where apple's driver expects transfer
        // events on interrupters 1-7: make the driver use the INTx pin, which ORs all interrupters
        let mut vectors = Vec::new();
        let mut xhci_note = String::new();
        if let Some((ecam, first, last)) = acpi_find(b"MCFG").and_then(xhci::mcfg_segment0) {
            for (b, d, f, cfg) in unsafe { xhci::functions(ecam, first, last) } {
                let n = xhci::msi_vectors(cfg);
                println!("xhci {:02x}:{:02x}.{}: {} msi vector(s)", b, d, f, n);
                let _ = writeln!(
                    xhci_note,
                    "xhci {:02x}:{:02x}.{} {:02x}{:02x}:{:02x}{:02x}: {} msi/msi-x vector(s)",
                    b, d, f, cfg[1], cfg[0], cfg[3], cfg[2], n
                );
                vectors.push(n);
            }
        }
        // \anathema\xintx: take intx on every xhci even when another one has more than one vector (a laptop whose boot
        // disk hangs off a one-vector xhci next to a multi-vector one, where every transfer otherwise waits 2 s for the
        // next MFINDEX wrap). \anathema\no-xintx: never.
        // XBOOT_FORCE_INTX at build time: the Zenbook variant forces intx without the marker file
        let force_intx = option_env!("XBOOT_FORCE_INTX").is_some() || fs.read(cstr16!("\\anathema\\xintx")).is_ok();
        let never_intx = fs.read(cstr16!("\\anathema\\no-xintx")).is_ok();
        let _ = writeln!(xhci_note, "xhci vectors {:?}, IVRS {}", vectors, if acpi_find(b"IVRS").is_some() { "present" } else { "absent" });
        if vectors.contains(&1) && !xhci::intx_wanted(&vectors) {
            println!("xhci: another xhci has more msi vectors, AppleUSBXHCIPCI keeps msi");
        }
        if never_intx {
            xhci_note.push_str("xhci: \\anathema\\no-xintx exists, AppleUSBXHCIPCI keeps msi\n");
        } else if xhci::intx_wanted(&vectors) || (force_intx && !vectors.is_empty()) {
            let hits = patch_xhci_intx(&mut kext_blob);
            let why = if xhci::intx_wanted(&vectors) { "single msi vector" } else { "forced by \\anathema\\xintx" };
            if hits == 1 {
                println!("xhci: {}, AppleUSBXHCIPCI takes intx", why);
                let _ = writeln!(xhci_note, "xhci: {}, AppleUSBXHCIPCI takes intx", why);
            } else {
                println!("xhci: {}, but the AppleUSBXHCIPCI sites matched {} times, not patched", why, hits);
                let _ = writeln!(xhci_note, "xhci: {}, but the AppleUSBXHCIPCI sites matched {} times, NOT patched", why, hits);
            }
        } else if vectors.contains(&1) {
            xhci_note.push_str("xhci: one xhci has a single msi vector but another has more, so AppleUSBXHCIPCI keeps msi (\\anathema\\xintx forces intx)\n");
        } else {
            xhci_note.push_str("xhci: every xhci has more than one msi vector, AppleUSBXHCIPCI keeps msi\n");
        }
        let xkc = parse_xkc_header(&kext_blob);
        let have_kext = xkc.is_some();
        crumb(&mut fs, "3 kext collection read and parsed");
        let cp_blob: Vec<u8> = fs.read(cstr16!("\\anathema\\xcp.bin")).unwrap_or_default();
        let cp2_blob: Vec<u8> = fs.read(cstr16!("\\anathema\\xcp2.bin")).unwrap_or_default();
        let cp3_blob: Vec<u8> = fs.read(cstr16!("\\anathema\\xcp3.bin")).unwrap_or_default();
        let mark_blob: Vec<u8> = fs.read(cstr16!("\\anathema\\xmark.bin")).unwrap_or_default();
        let kern = match parse_kernel(&kernel_file) {
            Ok(k) => k,
            Err(e) => return fail(e),
        };
        println!(
            "kernel: {} segments, entry {:#x}, image end {:#x}",
            kern.segs.len(),
            kern.entry_pa,
            kern.end_pa
        );
        // \anathema\xskip: whitespace-separated kernel VAs (hex) of entries in the built-in patch lists to leave
        // out, or "none". without the file the build's default applies (XBOOT_DEFAULT_SKIP at build time; the
        // coffee lake build once left out the two platform uuid patches of AMFI_STANDIN_PATCHES). read here, before
        // exit_boot_services, into a fixed array: the patch loop that uses it runs after boot services are gone.
        // default "none": with the entitlement shim in the collection the whole AMFI list boots the coffee lake test machine's
        // recovery, and without the platform uuid pair opendirectoryd keeps failing its lookups
        let skip_text: String = fs
            .read(cstr16!("\\anathema\\xskip"))
            .ok()
            .and_then(|b| String::from_utf8(b).ok())
            .unwrap_or_else(|| String::from(option_env!("XBOOT_DEFAULT_SKIP").unwrap_or("none")));
        let mut skip_vas = [0u64; 32];
        let mut skip_n = 0usize;
        for t in skip_text.split_whitespace() {
            if let Ok(v) = u64::from_str_radix(t.trim_start_matches("0x"), 16) {
                if skip_n < skip_vas.len() {
                    skip_vas[skip_n] = v;
                    skip_n += 1;
                }
            }
        }
        println!("patches left out ({}): {}", skip_n, skip_text.trim());
        // bisect aid without screen or serial: \anathema\xstop holds whitespace-separated tokens.
        //   <va>    `jmp $` at that kernel VA (hex): machine hangs = it got that far, powers off = died before
        //   R<va>   reset there: machine reboots = it got that far; the next start saves the kernel's log
        //   P<va>   ud2 there, to test the panic path
        //   L<n>    spin at loader stage n after boot services are gone
        let stop_text: String = fs
            .read(cstr16!("\\anathema\\xstop"))
            .ok()
            .and_then(|b| String::from_utf8(b).ok())
            .unwrap_or_default();
        let mut stop_stage: u8 = 0;
        // B<va>=<hex bytes>: write those bytes over kernel code at va (up to 16), after every other patch
        let mut byte_patches: Vec<(u64, Vec<u8>)> = Vec::new();
        let mut stops: Vec<(u64, u8)> = Vec::new();
        for t in stop_text.split_whitespace() {
            let (kind, hex) = match t.as_bytes()[0] {
                b'L' => {
                    stop_stage = t[1..].parse().unwrap_or(0);
                    continue;
                }
                b'B' => {
                    let (va, hex) = t[1..].split_once('=').unwrap_or(("", ""));
                    let bytes: Option<Vec<u8>> = (hex.len() % 2 == 0 && hex.len() <= 32)
                        .then(|| (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).ok()).collect())
                        .flatten();
                    let pa = u64::from_str_radix(va.trim_start_matches("0x"), 16).ok().and_then(|v| v.checked_sub(KBASE));
                    match (pa, bytes) {
                        (Some(pa), Some(b)) if !b.is_empty() && kern.segs.iter().any(|s| pa >= s.pa && pa + b.len() as u64 <= s.pa + s.fsize.min(s.vmsize)) => {
                            println!("stop: B writes {} bytes at kernel pa {:#x}", b.len(), pa);
                            byte_patches.push((pa, b));
                        }
                        _ => println!("stop: ignoring {}", t),
                    }
                    continue;
                }
                b'R' | b'P' | b'A' => (t.as_bytes()[0], &t[1..]),
                _ => (b'J', t),
            };
            let pa = u64::from_str_radix(hex.trim_start_matches("0x"), 16)
                .ok()
                .filter(|&va| va >= KBASE)
                .map(|va| va - KBASE)
                .filter(|&pa| kern.segs.iter().any(|s| pa >= s.pa && pa + 40 <= s.pa + s.fsize.min(s.vmsize)));
            match pa {
                Some(pa) => {
                    println!("stop: {} at kernel pa {:#x}", kind as char, pa);
                    stops.push((pa, kind));
                }
                None => println!("stop: ignoring {}", t),
            }
        }
        if stop_stage != 0 {
            println!("stop: spin at loader stage L{}", stop_stage);
        }
        // report mode: reset hooks on the panic exits (ids 1.., before any xstop R tokens) and checkpoints on the boot
        // path, both found by symbol name; everything is prepared here because nothing may allocate after exit
        let report_mode = fs.read(cstr16!("\\anathema\\xreport")).is_ok();
        let file_bytes = |pa: u64, n: usize| -> Option<&[u8]> {
            let s = kern.segs.iter().find(|s| pa >= s.pa && pa + n as u64 <= s.pa + s.fsize.min(s.vmsize))?;
            let o = (s.off + pa - s.pa) as usize;
            kernel_file.get(o..o + n)
        };
        let mut report_hook_names: Vec<&str> = Vec::new();
        let mut cp_status: Vec<&str> = alloc::vec!["report mode off"; CHECKPOINTS.len()];
        let mut tramps: Vec<u8> = Vec::new();
        let mut cp_sites: Vec<(usize, u64, Vec<u8>, Vec<u8>)> = Vec::new();
        let mut watchdog_hooked = false;
        if report_mode {
            let mut hooks: Vec<(u64, u8)> = Vec::new();
            for (name, va) in RESET_HOOKS.iter().zip(find_symbols(&kernel_file, RESET_HOOKS)) {
                if let Some(pa) = va.and_then(|v| v.checked_sub(KBASE)).filter(|&pa| file_bytes(pa, 40).is_some()) {
                    hooks.push((pa, b'R'));
                    report_hook_names.push(name);
                }
            }
            hooks.extend(stops.drain(..));
            stops = hooks;
            for (i, va) in find_symbols(&kernel_file, CHECKPOINTS).into_iter().enumerate().take(MAX_CHECKPOINTS) {
                let Some(pa) = va.and_then(|v| v.checked_sub(KBASE)) else {
                    cp_status[i] = "symbol not found";
                    continue;
                };
                let Some(code) = file_bytes(pa, 16) else {
                    cp_status[i] = "outside the kernel image";
                    continue;
                };
                let Some(len) = prologue_len(code) else {
                    cp_status[i] = "its first instructions cannot be moved";
                    continue;
                };
                let tramp_pa = LOG_AREA_PA + HDR_TRAMPS + tramps.len() as u64;
                let mut t = Vec::new();
                // the watchdog runs in front of the interrupt entry's checkpoint
                if CHECKPOINTS[i] == "_lapic_interrupt" && watchdog_secs.is_some() {
                    if let Some(panic_va) = find_symbols(&kernel_file, &["_panic"])[0] {
                        t = watchdog(tramp_pa, LOG_AREA_PA + HDR_WATCHDOG_DEADLINE, LOG_AREA_PA + HDR_WATCHDOG_MSG, panic_va - KBASE);
                        watchdog_hooked = true;
                    }
                }
                let cp_pa = tramp_pa + t.len() as u64;
                t.extend(checkpoint_tramp(cp_pa, pa, &code[..len], (i + 1) as u8, LOG_AREA_PA));
                if HDR_TRAMPS + (tramps.len() + t.len()) as u64 > LOG_HDR_LEN {
                    cp_status[i] = "no room left for its trampoline";
                    continue;
                }
                tramps.extend(t);
                cp_sites.push((i, pa, code[..len].to_vec(), checkpoint_site(pa, len, tramp_pa)));
                cp_status[i] = "another loader patch already changed its start";
            }
            println!("report mode: {} checkpoints, {} panic reset hooks", cp_sites.len(), report_hook_names.len());
        }
        // a watchdog the checkpoint at _lapic_interrupt did not take in (no xreport, symbol or room) never fires
        let watchdog_secs = watchdog_secs.filter(|_| watchdog_hooked && cp_sites.iter().any(|c| CHECKPOINTS[c.0] == "_lapic_interrupt"));
        let watchdog_note = match (watchdog_secs, watchdog_hooked) {
            (Some(s), _) => alloc::format!("watchdog: panic {} s after the kernel starts\n", s),
            (None, true) => String::from("watchdog: NOT armed, the _lapic_interrupt checkpoint was not installed\n"),
            (None, false) => String::new(),
        };
        print!("{}", watchdog_note);
        // A tokens: checkpoints right after a `call rel32` returns, numbered after CHECKPOINTS
        let mut extra_names: Vec<String> = Vec::new();
        for &(pa, _) in stops.iter().filter(|s| s.1 == b'A') {
            let idx = CHECKPOINTS.len() + extra_names.len();
            let call: Option<[u8; 5]> = file_bytes(pa, 5).and_then(|b| b.try_into().ok());
            let tramp_pa = LOG_AREA_PA + HDR_TRAMPS + tramps.len() as u64;
            let t = call.and_then(|c| after_call_tramp(tramp_pa, pa, &c, (idx + 1) as u8, LOG_AREA_PA));
            match t {
                Some(t) if idx < MAX_CHECKPOINTS && HDR_TRAMPS + (tramps.len() + t.len()) as u64 <= LOG_HDR_LEN => {
                    tramps.extend(t);
                    cp_sites.push((idx, pa, call.unwrap().to_vec(), checkpoint_site(pa, 5, tramp_pa)));
                    extra_names.push(alloc::format!("after the call at kernel pa {:#x}", pa));
                }
                _ => println!("stop: A at {:#x} not placed (no call there, or no room)", pa),
            }
        }
        let reset_names: Vec<String> = stops
            .iter()
            .filter(|s| s.1 == b'R')
            .enumerate()
            .map(|(j, s)| match report_hook_names.get(j) {
                Some(n) => String::from(*n),
                None => alloc::format!("xstop R token at kernel pa {:#x}", s.0),
            })
            .collect();
        // R tokens: a 5-byte jmp at the function into a reset routine in the log area, so short functions keep their
        // neighbours intact (a longer inline stub once overwrote panic-path code after the 16-byte PEHaltRestart)
        let mut r_sites: Vec<(u64, Vec<u8>)> = Vec::new();
        for (j, &(pa, _)) in stops.iter().filter(|s| s.1 == b'R').enumerate() {
            let tramp_pa = LOG_AREA_PA + HDR_TRAMPS + tramps.len() as u64;
            // halt_all_cpus(boolean_t reboot): note a shutdown (reboot = 0) before the reset, the next start powers off
            let mut t = if report_hook_names.get(j) == Some(&"_halt_all_cpus") {
                anathema_xboot::report::halt_flag(tramp_pa, LOG_AREA_PA)
            } else {
                Vec::new()
            };
            t.extend(reset_tramp(tramp_pa + t.len() as u64, (j + 1) as u8, LOG_AREA_PA));
            if HDR_TRAMPS + (tramps.len() + t.len()) as u64 > LOG_HDR_LEN {
                println!("stop: no room for reset hook {}", j + 1);
                continue;
            }
            tramps.extend(t);
            r_sites.push((pa, checkpoint_site(pa, 5, tramp_pa)));
        }
        let probe = |stage: u8| {
            if stage == stop_stage {
                loop {
                    core::hint::spin_loop();
                }
            }
        };

        crumb(&mut fs, "4 kernel parsed, patches and device tree built, starting acpi work");
        let base = align_up(kern.end_pa, 4096);
        let nosmt_note = if fs.read(cstr16!("\\anathema\\xnosmt")).is_ok() { madt_without_smt_threads() } else { String::new() };
        if !nosmt_note.is_empty() {
            println!("{}", nosmt_note.trim_end());
        }
        if want_amd_patch {
            add_amd_cpu_ssdt(fs.read(cstr16!("\\anathema\\xacpiforce")).is_ok());
        }
        // usb port map: AppleUSBXHCI creates at most 15 root ports per xhci, so pick the ones to keep from ACPI _UPC/_PLD
        let mut usb_log: Vec<String> = Vec::new();
        let mut usb_maps: Vec<(u32, Vec<usbmap::MapPort>)> = Vec::new();
        let fw_aml = acpi_aml_tables();
        // on real hardware keep a copy of the firmware's AML for later analysis
        if core::arch::x86_64::__cpuid(1).ecx >> 31 & 1 == 0 && fs.read(cstr16!("\\anathema\\acpi\\DSDT.aml")).is_err() {
            let mut note = |s: &str| {
                println!("acpi dump: {}", s);
                usb_log.push(alloc::format!("acpi dump: {}", s));
            };
            match fs.create_dir_all(cstr16!("\\anathema\\acpi")) {
                Ok(()) => {
                    for (name, t) in &fw_aml {
                        let path = alloc::format!("\\anathema\\acpi\\{}.aml", name);
                        let res = uefi::CString16::try_from(path.as_str())
                            .map_err(|_| String::from("bad name"))
                            .and_then(|c| fs.write(uefi::fs::PathBuf::from(c), t).map_err(|e| alloc::format!("{}", e)));
                        match res {
                            Ok(()) => note(&alloc::format!("{} ({} bytes)", path, t.len())),
                            Err(e) => note(&alloc::format!("{}: {}", path, e)),
                        }
                    }
                }
                Err(e) => note(&alloc::format!("cannot create \\anathema\\acpi: {}", e)),
            }
        }
        crumb(&mut fs, "5 acpi tables read, firmware aml dump done, usb map next");
        let map_died = fs.read(GUARD_USBMAP).is_ok();
        if map_died {
            crumb(&mut fs, "5! guard-usbmap exists: an earlier boot died inside the usb map, skipping it (delete \\anathema\\guard-usbmap to try again)");
        }
        if map_died || fs.read(cstr16!("\\anathema\\no-usb-map")).is_ok() {
            println!("usb map: skipped, a guard or \\anathema\\no-usb-map exists");
            usb_log.push(String::from("usb map: skipped by marker or guard"));
        } else if let Some((ecam, first, last)) = acpi_find(b"MCFG").and_then(xhci::mcfg_segment0) {
            let _ = fs.write(GUARD_USBMAP, b"the usb map was running when this file was written\n");
            if fs.read(cstr16!("\\anathema\\test-panic")).is_ok() {
                // proves the guard: panic inside the usb map, reset, next start skips it
                panic!("test panic requested by \\anathema\\test-panic");
            }
            crumb(&mut fs, &alloc::format!("5a usb map: ecam {:#x} buses {}..={}", ecam, first, last));
            let tables: Vec<&[u8]> = fw_aml.iter().map(|t| t.1).collect();
            let keep_text: Option<String> = fs.read(cstr16!("\\anathema\\usbmap.txt")).ok().and_then(|v| String::from_utf8(v).ok());
            for (b, d, f, cfg) in unsafe { xhci::functions(ecam, first, last) } {
                let pre = alloc::format!("usb map {:02x}:{:02x}.{}: ", b, d, f);
                let mut say = |s: &str| {
                    println!("{}{}", pre, s);
                    com1(&pre);
                    com1(s);
                    com1("\n");
                    usb_log.push(alloc::format!("{}{}", pre, s));
                };
                let cmd = u16::from_le_bytes([cfg[4], cfg[5]]);
                let bar0 = u32::from_le_bytes(cfg[0x10..0x14].try_into().unwrap());
                let bar1 = u32::from_le_bytes(cfg[0x14..0x18].try_into().unwrap());
                let base = if bar0 & 6 == 4 { (bar0 as u64 & !0xf) | (bar1 as u64) << 32 } else { bar0 as u64 & !0xf };
                crumb(&mut fs, &alloc::format!(
                    "5b usb map {:02x}:{:02x}.{} id {:02x}{:02x}:{:02x}{:02x} command {:#06x} bar0 {:#x} bar1 {:#x} base {:#x}",
                    b, d, f, cfg[1], cfg[0], cfg[3], cfg[2], cmd, bar0, bar1, base
                ));
                if bar0 & 1 != 0 || base == 0 || cmd & 2 == 0 {
                    say(&alloc::format!("no usable bar0 (bar {:#x}, command {:#06x}), skipped", bar0, cmd));
                    continue;
                }
                let rd = |o: u64| unsafe { core::ptr::read_volatile((base + o) as *const u32) };
                crumb(&mut fs, "5c reading HCSPARAMS1 and HCCPARAMS1 from the bar");
                let max_ports = rd(4) >> 24;
                let xecp = rd(0x10) >> 16;
                crumb(&mut fs, &alloc::format!("5d maxports {} xecp {:#x}, walking the extended capabilities", max_ports, xecp));
                let protos = usbmap::xhci_protocols(xecp, &mut |o| rd(o as u64));
                crumb(&mut fs, &alloc::format!("5e {} protocol range(s), parsing acpi port objects", protos.len()));
                let ranges: Vec<String> =
                    protos.iter().map(|r| alloc::format!("usb{} {}+{}", r.major, r.first, r.count)).collect();
                say(&alloc::format!("MaxPorts {}, protocols [{}]", max_ports, ranges.join(", ")));
                let acpi = if b == first { usbmap::acpi_ports(&tables, (d as u32) << 16 | f as u32) } else { Vec::new() };
                say(&alloc::format!("{} ACPI port node(s)", acpi.len()));
                crumb(&mut fs, &alloc::format!("5f {} acpi port node(s)", acpi.len()));
                let keep = keep_text.as_deref().and_then(|t| usbmap::parse_keep_list(t, b, d, f));
                if let Some(k) = keep.as_ref() {
                    say(&alloc::format!("override from usbmap.txt: {}", usbmap::fmt_ports(k)));
                }
                match usbmap::select_ports(&protos, &acpi, keep.as_deref(), &mut say) {
                    Some(ports) => usb_maps.push(((b as u32) << 16 | (d as u32) << 8 | f as u32, ports)),
                    None => say("no change"),
                }
            }
        } else {
            println!("usb map: no MCFG, skipped");
            usb_log.push(String::from("usb map: no MCFG, skipped"));
        }
        if !map_died {
            let _ = fs.remove_file(GUARD_USBMAP);
        }
        crumb(&mut fs, &alloc::format!("5g usb map step done, {} controller(s) mapped", usb_maps.len()));
        let usb_extra: Vec<Vec<u8>> = if usb_maps.is_empty() { Vec::new() } else { alloc::vec![usb_map_node(&usb_maps)] };
        crumb(&mut fs, "5i adding acpi tables from files");
        let acpi_note = add_file_acpi_tables(&mut fs);
        crumb(&mut fs, "5j looking up the display device path");
        let display_dp = gop_display_path();
        let dp_note = match &display_dp {
            Some(dp) => {
                let mut txt = String::new();
                for b in dp.iter() {
                    txt.push_str(&alloc::format!("{:02x}", b));
                }
                alloc::format!("boot display device path (from the GOP): {}", txt)
            }
            None => String::from("boot display device path: none found, QEMU default PciRoot(0x0)/Pci(0x1,0x0)"),
        };
        println!("{}", dp_note);
        // \anathema\xigpu: the Intel framebuffer's AAPL,ig-platform-id for the boot display, as hex (3e9b0007); "none"
        // or no file and no XBOOT_DEFAULT_IGPU at build time: none is set and IONDRV keeps the display
        let igpu_text: String = fs
            .read(cstr16!("\\anathema\\xigpu"))
            .ok()
            .and_then(|b| String::from_utf8(b).ok())
            .unwrap_or_else(|| String::from(option_env!("XBOOT_DEFAULT_IGPU").unwrap_or("none")));
        let igpu_id = u32::from_str_radix(igpu_text.trim().trim_start_matches("0x"), 16).ok();
        let igpu_bytes = igpu_id.map(|v| v.to_le_bytes());
        let mut display_extra: Vec<(&str, &[u8])> = Vec::new();
        if let Some(b) = igpu_bytes.as_ref() {
            display_extra.push(("AAPL,ig-platform-id", &b[..]));
        }
        let igpu_note = match igpu_id {
            Some(v) => alloc::format!("AAPL,ig-platform-id {:#010x}", v),
            None => String::from("AAPL,ig-platform-id: none"),
        };
        println!("{}", igpu_note);
        crumb(&mut fs, "5k building the device tree");
        let dt = device_tree(boot_uuid_arg(&args), fsb_hz, display_dp.as_deref(), &display_extra, &usb_extra);
        // no _S3 (Modern Standby laptops have S0ix only) or \anathema\xnosleep: macOS must not try an S3 the firmware
        // cannot do, so the tree gets /defaults/sleep-disabled. After the loader's own ACPI tables are in.
        let force_nosleep = fs.read(cstr16!("\\anathema\\xnosleep")).is_ok();
        crumb(&mut fs, "5l device tree built, checking for S3");
        let s3 = aml_tables().map(|t| anathema_xboot::acpi::aml_names_s3(&t));
        let sleep_note = alloc::format!("sleep: {}\n", match (force_nosleep, s3) {
            (true, _) => "\\anathema\\xnosleep: /defaults/sleep-disabled = 1",
            (false, Some(false)) => "no _S3 in the DSDT/SSDTs: /defaults/sleep-disabled = 1",
            (false, Some(true)) => "firmware has _S3, sleep left to macOS",
            (false, None) => "no DSDT found, sleep left to macOS",
        });
        println!("{}", sleep_note.trim_end());
        let mut dt = dt;
        if force_nosleep || s3 == Some(false) {
            anathema_xboot::dt::add_sleep_disabled(&mut dt);
        }
        let boot_args_pa = base;
        let dt_pa = base + 0x1000;
        let mmap_pa = align_up(dt_pa + dt.len() as u64, 0x1000);
        let mmap_cap = 0x10000u64;
        let kc_pa = mmap_pa + mmap_cap;
        let (kc_plist_va, kc_plist_len) = match xkc {
            Some(ref h) => (h.base_va + h.plist_off, h.plist_len),
            None => (0, 0),
        };
        crumb(&mut fs, "5m placing kernel and boot data in memory");
        let kc = fake_kc(kc_plist_va, kc_plist_len);
        let est_pa = kc_pa + 0x1000;
        let rt_va = match xkc {
            Some(ref h) => h.base_va + h.blob_len - 0x2000,
            None => 0,
        };
        let est = fake_system_table(est_pa, rt_va);
        let final_end = kc_pa + 0x3000;
        let ksize_end = match xkc {
            Some(ref h) => final_end.max(h.base_va - KBASE + h.blob_len),
            None => final_end,
        };
        // the log area joins the kernel image, so the kernel maps it and never hands its pages out
        let log_area = ksize_end <= LOG_AREA_PA;
        let log_area_note = if log_area {
            String::new()
        } else {
            alloc::format!(
                "LOG AREA OFF: the kernel image and kext collection end at {:#x}, behind the log area at {:#x}; no kernel log, checkpoints or reset hooks this run\n",
                ksize_end, LOG_AREA_PA
            )
        };
        print!("{}", log_area_note);
        let ksize_end = if log_area { LOG_AREA_PA + LOG_AREA_LEN } else { ksize_end };
        let kaddr = 0x100000u64;
        println!(
            "boot data: args {:#x}, tree {:#x} ({} bytes), map {:#x}, end {:#x}",
            boot_args_pa,
            dt_pa,
            dt.len(),
            mmap_pa,
            final_end
        );

        let src_lo = kernel_file.as_ptr() as u64;
        let src_hi = src_lo + kernel_file.len() as u64;
        if src_lo < ksize_end && src_hi > kaddr {
            return fail("the kernel file buffer overlaps the load area");
        }
        if have_kext {
            let k_lo = kext_blob.as_ptr() as u64;
            let k_hi = k_lo + kext_blob.len() as u64;
            if k_lo < ksize_end && k_hi > kaddr {
                return fail("the kext buffer overlaps the load area");
            }
        }

        crumb(&mut fs, "5n staging identity tables and trampoline");
        // identity map of the first 4 GB with 2 MB pages, plus a small GDT, both below 4 GB
        let table_ptr = match boot::allocate_pages(
            AllocateType::MaxAddress(0xffff_ffff),
            MemoryType::LOADER_DATA,
            7,
        ) {
            Ok(p) => p.as_ptr(),
            Err(_) => return fail("cannot allocate page tables"),
        };
        let tables = table_ptr as u64;
        unsafe {
            let start = core::ptr::addr_of!(anx_tramp_start) as usize;
            let end = core::ptr::addr_of!(anx_tramp_end) as usize;
            match boot::allocate_pages(
                AllocateType::MaxAddress(0xffff_ffff),
                MemoryType::LOADER_CODE,
                1,
            ) {
                Ok(pg) => {
                    TRAMP = pg.as_ptr();
                    core::ptr::copy_nonoverlapping(start as *const u8, TRAMP, end - start);
                }
                Err(_) => return fail("no low page for the handoff code"),
            }
            println!("image code at {:#x}, handoff code at {:#x}", start, TRAMP as usize);
        }
        if tables < ksize_end {
            return fail("page tables landed inside the load area");
        }
        unsafe {
            write_identity_tables_and_gdt(core::slice::from_raw_parts_mut(table_ptr, 7 * 4096), tables);
        }
        let pml4_pa = tables;
        let gdtr_pa = tables + 6 * 4096 + 0x40;

        // boot_args staged in memory, patched with the memory map after boot services end
        crumb(&mut fs, "5o initialising boot args");
        let mut ba = init_boot_args(
            &args,
            dt_pa,
            dt.len() as u32,
            kaddr,
            (ksize_end - kaddr) as u32,
            KBASE + kc_pa,
            est_pa,
        );

        crumb(&mut fs, "5p boot args staged, framebuffer next");
        let mut fb_note = String::from("framebuffer: no graphics output protocol found");
        let mut gop_note = String::new();
        // uefi framebuffer -> boot_args.Video so the kernel's console draws on the real screen
        if let Ok(h) = boot::get_handle_for_protocol::<uefi::proto::console::gop::GraphicsOutput>()
        {
            let params = boot::OpenProtocolParams {
                handle: h,
                agent: boot::image_handle(),
                controller: None,
            };
            if let Ok(mut gop) = unsafe {
                boot::open_protocol::<uefi::proto::console::gop::GraphicsOutput>(
                    params,
                    boot::OpenProtocolAttributes::GetProtocol,
                )
            } {
                // \anathema\xgop (e.g. 1440x900) switches the mode first; the kernel then gets the new mode's size,
                // stride and framebuffer, read below. Only a mode in the current pixel format; none found: unchanged.
                let cur = gop.current_mode_info();
                let mut list = String::new();
                let mut pick = None;
                let want = fs.read(cstr16!("\\anathema\\xgop")).ok().map(|b| anathema_xboot::boot_data::parse_gop_mode(&String::from_utf8_lossy(&b)));
                for m in gop.modes() {
                    let (mw, mh) = m.info().resolution();
                    let _ = write!(list, " {}x{}/{:?}", mw, mh, m.info().pixel_format());
                    if pick.is_none()
                        && want == Some(Some((mw, mh)))
                        && m.info().pixel_format() == cur.pixel_format()
                        && cur.pixel_format() != uefi::proto::console::gop::PixelFormat::BltOnly
                    {
                        pick = Some(m);
                    }
                }
                gop_note = alloc::format!("gop: modes{}\n", list);
                match (want, pick) {
                    (None, _) => {}
                    (Some(None), _) => gop_note.push_str("gop: \\anathema\\xgop is not WIDTHxHEIGHT, mode unchanged\n"),
                    (Some(Some((ww, wh))), None) => {
                        let _ = writeln!(gop_note, "gop: \\anathema\\xgop {}x{}: no such mode, unchanged", ww, wh);
                    }
                    (Some(Some((ww, wh))), Some(m)) => {
                        let r = gop.set_mode(&m);
                        let _ = writeln!(gop_note, "gop: \\anathema\\xgop {}x{}: set_mode {:?}", ww, wh, r.map_err(|e| e.status()));
                    }
                }
                print!("{}", gop_note);
                let info = gop.current_mode_info();
                let (w, hgt) = info.resolution();
                let stride = info.stride();
                let fb = gop.frame_buffer().as_mut_ptr() as u64;
                if set_boot_args_video(
                    &mut ba,
                    fb,
                    stride as u32,
                    w as u32,
                    hgt as u32,
                    args.split_whitespace().any(|a| a == "-v"),
                ) {
                    // the loader's own band and marker caves address the framebuffer with 32 bits
                    if fb < 0x1_0000_0000 {
                        unsafe {
                            FB_BASE = fb;
                            FB_STRIDE = stride as u64;
                        }
                    }
                    println!("framebuffer: {}x{} stride {} at {:#x}", w, hgt, stride, fb);
                    fb_note = alloc::format!(
                        "framebuffer: {}x{} stride {} at {:#x} (passed to kernel)",
                        w,
                        hgt,
                        stride,
                        fb
                    );
                } else {
                    println!("framebuffer missing, not passed ({:#x})", fb);
                    fb_note = alloc::format!(
                        "framebuffer: {}x{} at {:#x} is missing, NOT passed to kernel",
                        w,
                        hgt,
                        fb
                    );
                }
            }
        }
        if !args.is_empty() {
            println!("command line: {}", args);
        }
        crumb(&mut fs, "5q framebuffer and gop done, hardware report next");
        let mut hw = String::new();
        for l in &usb_log {
            hw.push_str(l);
            hw.push('\n');
        }
        hw.push_str(&log_area_note);
        hw.push_str(&try_note);
        hw.push_str(&watchdog_note);
        unsafe {
        crumb(&mut fs, "5r hw report: reading cr and msrs");
            let rdm = |msr: u32| -> u64 {
                let lo: u32;
                let hi: u32;
                asm!("rdmsr", in("ecx") msr, out("eax") lo, out("edx") hi, options(nomem, nostack));
                ((hi as u64) << 32) | lo as u64
            };
            let cr0: u64;
            let cr3: u64;
            let cr4: u64;
            asm!("mov {}, cr0", out(reg) cr0, options(nomem, nostack));
            asm!("mov {}, cr3", out(reg) cr3, options(nomem, nostack));
            asm!("mov {}, cr4", out(reg) cr4, options(nomem, nostack));
            hw.push_str(&alloc::format!("cr0 {:#x} cr3 {:#x} cr4 {:#x}\n", cr0, cr3, cr4));
            let msrs = [
                ("APIC_BASE", 0x1bu32),
                ("EFER", 0xc000_0080),
                ("PAT", 0x277),
                ("MTRRdefType", 0x2ff),
                ("SYSCFG", 0xc001_0010),
                ("HWCR", 0xc001_0015),
                ("TSC_AUX", 0xc000_0103),
            ];
            for &(n, m) in &msrs[..if is_amd { msrs.len() } else { 4 }] {
                hw.push_str(&alloc::format!("msr {} = {:#x}\n", n, rdm(m)));
            }
            for (l, s) in [
                (0u32, 0u32),
                (1, 0),
                (7, 0),
                (0xb, 0),
                (0xb, 1),
                (0x8000_0001, 0),
                (0x8000_0008, 0),
                (0x8000_001e, 0),
            ] {
                let r = core::arch::x86_64::__cpuid_count(l, s);
                hw.push_str(&alloc::format!(
                    "cpuid {:#x}.{} = {:#x} {:#x} {:#x} {:#x}\n",
                    l,
                    s,
                    r.eax,
                    r.ebx,
                    r.ecx,
                    r.edx
                ));
            }
            // the kernel is copied over [kaddr, ksize_end) with the firmware's page tables still live. real
            // firmware can map loaded images read-only (cr0.wp is on), so list the pages there that would fault
            hw.push_str(&alloc::format!(
                "load area {:#x}..{:#x}, cr0.wp {}\n",
                kaddr,
                ksize_end,
                (cr0 >> 16) & 1
            ));
        crumb(&mut fs, "5s hw report: cpuid done, walking the firmware page tables");
            let mut run: Option<(u64, Option<bool>)> = None;
            let mut bad = 0u32;
            let mut page = kaddr & !0xfff;
            let end = (ksize_end + 0xfff) & !0xfff;
            // one step past the end with state None closes the last run
            while page <= end {
                let state = if page < end { Some(fw_page_writable(cr3, page)) } else { None };
                if let Some((start, s)) = run {
                    if state != Some(s) {
                        if s != Some(true) {
                            bad += 1;
                            hw.push_str(&alloc::format!(
                                "  {:#x}..{:#x} {}\n",
                                start,
                                page,
                                if s.is_none() { "not mapped" } else { "read-only" }
                            ));
                        }
                        run = state.map(|st| (page, st));
                    }
                } else {
                    run = state.map(|st| (page, st));
                }
                page += 0x1000;
            }
            if bad == 0 {
                hw.push_str("  every page is mapped writable\n");
            }
        }
        crumb(&mut fs, "5t hw report: page walk done");
        hw.push_str(&sleep_note);
        if let Ok(mm) = boot::memory_map(MemoryType::LOADER_DATA) {
            hw.push_str(&alloc::format!("memory map entries: {}\n", mm.entries().count()));
            for e in mm.entries() {
                hw.push_str(&alloc::format!(
                    "  type {:?} phys {:#x} pages {:#x} attr {:#x}\n",
                    e.ty,
                    e.phys_start,
                    e.page_count,
                    e.att.bits()
                ));
            }
        }
        crumb(&mut fs, "6 usb map and the rest of the setup done, usb handoff next");
        hw.push_str(poweroff_note);
        if let Some(p) = prev.as_ref() {
            let report = build_report(p, &cp_status, &extra_names, &reset_names, &args, &fb_note);
            let _ = fs.write(cstr16!("\\anathema\\report.txt"), report.as_bytes());
            println!("report about the previous run: \\anathema\\report.txt ({} bytes)", report.len());
        }
        // take the usb controllers from the firmware's smm legacy support, like OpenCore's ReleaseUsbOwnership
        let handoff_died = fs.read(GUARD_USBHANDOFF).is_ok();
        if handoff_died {
            crumb(&mut fs, "6! guard-usbhandoff exists: an earlier boot died inside the usb handoff, skipping it (delete \\anathema\\guard-usbhandoff to try again)");
        }
        if handoff_died || fs.read(cstr16!("\\anathema\\no-usb-handoff")).is_ok() {
            println!("usb handoff: skipped, a guard or \\anathema\\no-usb-handoff exists");
            hw.push_str("usb handoff: skipped by marker or guard\n");
        } else if let Some((ecam, first, last)) = acpi_find(b"MCFG").and_then(xhci::mcfg_segment0) {
            let _ = fs.write(GUARD_USBHANDOFF, b"the usb handoff was running when this file was written\n");
            crumb(&mut fs, "6a usb handoff started");
            let t0 = unsafe { core::arch::x86_64::_rdtsc() };
            let mut note = |s: &str| {
                crumb(&mut fs, &alloc::format!("6b {}", s));
                println!("{}", s);
                com1("usb handoff: ");
                com1(s);
                com1("\n");
                hw.push_str("usb handoff: ");
                hw.push_str(s);
                hw.push('\n');
            };
            unsafe { xhci::usb_handoff(ecam, first, last, &|us| boot::stall(us), &mut note) };
            let t1 = unsafe { core::arch::x86_64::_rdtsc() };
            let line = alloc::format!("done in about {} ms", (t1 - t0) / (tsc_ratio.max(1) as u64 * 100_000_000 / 1000));
            note(&line);
            if !handoff_died {
                let _ = fs.remove_file(GUARD_USBHANDOFF);
            }
        } else {
            println!("usb handoff: no MCFG, skipped");
            hw.push_str("usb handoff: no MCFG, skipped\n");
        }
        crumb(&mut fs, "7 usb handoff done");
        // opt-in hardware watchdog: a hung boot resets the machine, and so does a good one after the set time
        match fs.read(cstr16!("\\anathema\\watchdog")) {
            Ok(content) => {
                let secs = tco::parse_secs(&content);
                let mut note = |s: &str| {
                    println!("{}", s);
                    com1(s);
                    com1("\n");
                    hw.push_str(s);
                    hw.push('\n');
                };
                note(&alloc::format!("watchdog: marker found, {} s", secs));
                if !tco::arm(&mut LpcHw, secs, &mut note) {
                    note("watchdog: not armed");
                }
            }
            Err(_) => {}
        }
        // AMD IOMMU. Firmware with pre-boot DMA protection leaves it on, and macos has no driver that would take it
        // over. Read only, unless \anathema\no-iommu exists. A machine without IVRS skips all of it.
        let no_iommu = fs.read(cstr16!("\\anathema\\no-iommu")).is_ok();
        let mut iommus: Vec<Iommu> = Vec::new();
        if let Some(v) = acpi_find(b"IVRS").and_then(ivrs::parse) {
            let _ = writeln!(
                hw,
                "iommu: IVRS ivinfo {:#x} (pre-boot dma remap {}), {} unit(s)",
                v.ivinfo,
                v.preboot_dma_remap(),
                v.iommus.len()
            );
            if fs.read(GUARD_IOMMU).is_ok() {
                hw.push_str("iommu: \\anathema\\guard-iommu exists (an earlier boot died reading the registers), skipped\n");
            } else {
                crumb(&mut fs, "7a reading iommu registers");
                let _ = fs.write(GUARD_IOMMU, b"the iommu registers were being read when this file was written\n");
                for u in &v.iommus {
                    let _ = writeln!(
                        hw,
                        "iommu {:#x}: ivhd type {:#x} flags {:#x} device {:#x} segment {}",
                        u.mmio_base, u.kind, u.flags, u.device_id, u.segment
                    );
                    unsafe { iommu_log(&mut hw, "before", u) };
                }
                let _ = fs.remove_file(GUARD_IOMMU);
                iommus = v.iommus;
                hw.push_str(if no_iommu {
                    "iommu: \\anathema\\no-iommu exists, turning off before exit_boot_services. IVRS stays in ACPI (macos has no amd-vi driver and does not read it)\n"
                } else {
                    "iommu: left as the firmware set it (\\anathema\\no-iommu turns it off)\n"
                });
            }
        }
        hw.push_str(&xhci_note);
        hw.push_str(&acpi_note);
        hw.push_str(&nosmt_note);
        hw.push_str(&gop_note);
        if want_pat_wc {
            let _ = writeln!(hw, "pat: \\anathema\\xpat-wc: {}", if want_amd_patch {
                "the amd fix PAT patches write PAT 0x0001010600070106 (PA6 write-combining)"
            } else {
                "no amd patches, xnu's own pat_init makes PA6 write-combining anyway"
            });
        }
        let blog = alloc::format!(
            "anathema-xboot boot log\nprevious boot trail: {}\nprevious kernel log: {} bytes\ncommand line: {}\n{}\n{}\npatches left out: {}\nkernel entry {:#x}\nstops (pa, J/R/P/A): {:x?} stage L{}\n{}leaving boot services next\n",
            prev_trail, prev_log.len(), args, fb_note, alloc::format!("{}\nkext collection: {}\n{}", dp_note, kc_name, igpu_note), skip_text.trim(), kern.entry_pa, stops, stop_stage, hw
        );
        let _ = fs.write(cstr16!("\\anathema\\boot.log"), blog.as_bytes());
        crumb(&mut fs, "8 boot.log written, leaving boot services in 4 s");
        // the next (stable) boot overwrites boot.log; this copy keeps what the test boot did
        if test_boot {
            let _ = fs.write(cstr16!("\\anathema\\boot-try.log"), blog.as_bytes());
        }
        println!("leaving boot services (pausing 4 s)");
        boot::stall(4_000_000);
        // as late as possible: everything before this ran with the firmware's own setup
        if no_iommu && !iommus.is_empty() {
            crumb(&mut fs, "8a turning the iommu off");
            let mut after = String::from(blog.as_str());
            for u in &iommus {
                unsafe {
                    iommu_off(u.mmio_base);
                    iommu_log(&mut after, "after disable", u);
                }
            }
            let _ = fs.write(cstr16!("\\anathema\\boot.log"), after.as_bytes());
            if test_boot {
                let _ = fs.write(cstr16!("\\anathema\\boot-try.log"), after.as_bytes());
            }
            crumb(&mut fs, "8b iommu off, boot.log updated");
        }
        crumb(&mut fs, "9 calling exit_boot_services");
        com1("anathema-xboot: exiting boot services\n");

        // nothing may allocate after exit_boot_services
        let kputc_cave = build_kputc_cave(
            KPUTC_CAVE_PA,
            LOG_AREA_PA + 8,
            LOG_AREA_PA + LOG_HDR_LEN + LOG_RING_LEN + LOG_PANIC_LEN,
            LOG_SERIAL_LEN,
            PE_KPUTC_PA,
        );
        let mmap = unsafe { boot::exit_boot_services(Some(MemoryType::LOADER_DATA)) };
        probe(1);
        // a firmware exit_boot_services hook may turn dma protection back on: check again, red band if it did
        if no_iommu {
            for u in &iommus {
                unsafe {
                    let c = mmio64(u.mmio_base + ivrs::REG_CONTROL);
                    if c != u64::MAX && c & ivrs::CTRL_IOMMU_EN != 0 {
                        iommu_off(u.mmio_base);
                        paint_band(4, 0x00ff_0000);
                        com1("anathema-xboot: the firmware turned the iommu back on at exit_boot_services, turned off again\n");
                    }
                }
            }
        }
        let raw = mmap.buffer();
        let meta = mmap.meta();
        let mut phys: u64 = 0;
        for d in mmap.entries() {
            let t = d.ty.0;
            if (1..=7).contains(&t) || t == 9 {
                phys += d.page_count * 4096;
            }
        }
        // only the descriptors the firmware filled in: the buffer behind them is uninitialised pool memory
        let copy_len = efi_memory_map_len(raw.len(), meta.map_size, mmap_cap as usize);
        if copy_len < raw.len().min(mmap_cap as usize) {
            com1("anathema-xboot: dropped the unused tail of the memory map buffer\n");
        }

        // real firmware (seen on a coffee lake hp desktop) can leave loaded images mapped read-only with cr0.wp on,
        // and the kernel load area can cover one of them. the firmware is gone now: allow the writes
        unsafe {
            let cr0: u64;
            asm!("mov {}, cr0", out(reg) cr0, options(nomem, nostack));
            asm!("mov cr0, {}", in(reg) cr0 & !(1u64 << 16), options(nostack));
        }
        // progress bands under the magenta handoff band, for hardware without a serial port: a photo of
        // a hang shows which step after exit_boot_services did not finish
        unsafe {
            paint_band(16, 0x0000_00ff); // blue: boot services left, cr0.wp off
        }

        unsafe {
            for s in kern.segs.iter() {
                let dst = s.pa as *mut u8;
                let take = s.fsize.min(s.vmsize) as usize;
                core::ptr::copy_nonoverlapping(kernel_file.as_ptr().add(s.off as usize), dst, take);
                if s.vmsize as usize > take {
                    core::ptr::write_bytes(dst.add(take), 0, s.vmsize as usize - take);
                }
            }
            paint_band(28, 0x0000_ff00); // green: kernel segments copied
            probe(2);
            if have_kext {
                install_kc(&kext_blob);
            }
            paint_band(40, 0x00ff_ff00); // yellow: kext block installed
            if want_amd_patch && is_amd {
                install_amd_cpuid_spoof();
            }
            if tsc_ratio != 0 {
                let site = core::slice::from_raw_parts_mut(TSC_RATIO_SITE_PA as *mut u8, 7);
                if patch_tsc_ratio_site(site, tsc_ratio) {
                    com1("anathema-xboot: tsc ratio patched\n");
                } else {
                    com1("anathema-xboot: tsc ratio site differs, not patched\n");
                }
            }
            // gIOPlatformUUIDAndSerialDone: on intel the platform uuid is only published once the nvram
            // driver registers, and the security-extension step waits forever for it. until nvram has
            // runtime services behind it, mark it done so the kernel moves on.
            *((0x10_536e0u64) as *mut u8) = 1;
            if cp_blob.len() >= 0x100 {
                install_commpage(&cp_blob);
            }
            if !cp2_blob.is_empty() {
                install_commpage_enter(&cp2_blob);
            }
            if !cp3_blob.is_empty() {
                install_loadkexts(&cp3_blob);
            }
            if !mark_blob.is_empty() {
                install_markers(&mark_blob);
            }
            for pt in &topo_patches {
                let dst = core::slice::from_raw_parts_mut((pt.va - KBASE) as *mut u8, pt.expect.len());
                match apply_dyn_patch_in_buf(dst, pt.va, pt) {
                    PatchOutcome::Applied => com1("anathema-xboot: patched "),
                    _ => com1("anathema-xboot: patch skipped (bytes differ): "),
                }
                com1(pt.why);
                com1("\n");
            }
            let empty: &[Patch] = &[];
            // NECP_PATCHES is left out: its address is from the 27.2 kernel, and a 4-byte expect could match by
            // chance on 27.3. Re-add it with a 27.3 address once someone finds the 27.3 site.
            let lists: [&[Patch]; 7] = [
                EARLY_VM_PATCHES,
                AMFI_STANDIN_PATCHES,
                if want_csr_internal { CSR_INTERNAL_PATCHES } else { empty },
                KEXTD_BUSY_PATCHES,
                WORK_INTERVAL_PATCHES,
                if have_kext { empty } else { NOKEXT_PATCHES },
                if want_amd_patch { AMD_PATCHES } else { empty },
            ];
            for pt in lists.iter().flat_map(|l| l.iter()) {
                // on an intel cpu (a kvm guest with no intel power-management msrs) only the msr patches of the amd
                // set are wanted
                if !is_amd
                    && core::ptr::eq(*lists.last().unwrap(), AMD_PATCHES)
                    && AMD_PATCHES.iter().any(|a| core::ptr::eq(a, pt))
                    && !(pt.why.contains("msr") || pt.why.contains("xcpm"))
                {
                    continue;
                }
                // \anathema\xskip (see above): patches from the built-in lists to leave out, for bisecting on a stick
                if skip_vas[..skip_n].contains(&pt.va) {
                    com1("anathema-xboot: patch left out (xskip): ");
                    com1(pt.why);
                    com1("\n");
                    continue;
                }
                let dst = core::slice::from_raw_parts_mut((pt.va - KBASE) as *mut u8, pt.expect.len());
                match apply_patch_in_buf(dst, pt.va, pt) {
                    PatchOutcome::Applied => {
                        com1("anathema-xboot: patched ");
                        com1(pt.why);
                        com1("\n");
                    }
                    PatchOutcome::AlreadyApplied => {
                        com1("anathema-xboot: already patched in the kernel file: ");
                        com1(pt.why);
                        com1("\n");
                    }
                    PatchOutcome::SkippedBytesDiffer | PatchOutcome::OutOfBounds => {
                        com1("anathema-xboot: patch skipped (bytes differ): ");
                        com1(pt.why);
                        com1("\n");
                    }
                }
            }
            if want_pat_wc {
                for pt in AMD_PATCHES.iter() {
                    let site = core::slice::from_raw_parts_mut((pt.va - KBASE) as *mut u8, pt.replace.len());
                    if anathema_xboot::patches::pat_pa6_wc(site, pt) {
                        com1("anathema-xboot: PAT entry 6 write-combining: ");
                        com1(pt.why);
                        com1("\n");
                    }
                }
            }
            paint_band(52, 0x0000_ffff); // cyan: stubs and kernel patches applied
            probe(3);
            core::ptr::write_bytes(base as *mut u8, 0, (final_end - base) as usize);
            core::ptr::copy_nonoverlapping(dt.as_ptr(), dt_pa as *mut u8, dt.len());
            core::ptr::copy_nonoverlapping(kc.as_ptr(), kc_pa as *mut u8, kc.len());
            core::ptr::copy_nonoverlapping(est.as_ptr(), est_pa as *mut u8, est.len());
            core::ptr::copy_nonoverlapping(raw.as_ptr(), mmap_pa as *mut u8, copy_len);
            prepare_efi_memory_map(
                core::slice::from_raw_parts_mut(mmap_pa as *mut u8, copy_len),
                meta.desc_size,
            );
            finalize_boot_args_mmap(
                &mut ba,
                mmap_pa as u32,
                copy_len as u32,
                meta.desc_size as u32,
                meta.desc_version,
                phys,
            );
            core::ptr::copy_nonoverlapping(ba.as_ptr(), boot_args_pa as *mut u8, 4096);
        }
        if log_area {
            unsafe {
                let r32 = |pa: u64| core::ptr::read_volatile(pa as *const u32);
                core::ptr::write_bytes(LOG_AREA_PA as *mut u8, 0, LOG_AREA_LEN as usize);
                core::ptr::copy_nonoverlapping(LOG_AREA_MAGIC.as_ptr(), LOG_AREA_PA as *mut u8, 8);
                // never (u64::MAX) unless armed: the trampoline only compares
                let deadline = match watchdog_secs {
                    Some(secs) => core::arch::x86_64::_rdtsc() + secs * (t_tsc1 - t_tsc0) * 10,
                    None => u64::MAX,
                };
                core::ptr::write_volatile((LOG_AREA_PA + HDR_WATCHDOG_DEADLINE) as *mut u64, deadline);
                core::ptr::copy_nonoverlapping(WATCHDOG_MSG.as_ptr(), (LOG_AREA_PA + HDR_WATCHDOG_MSG) as *mut u8, WATCHDOG_MSG.len());
                if r32(MSGBUF_PA) == MSG_MAGIC {
                    core::ptr::write_volatile((MSGBUF_PA + 4) as *mut u32, LOG_RING_LEN as u32);
                    core::ptr::write_volatile((MSGBUF_PA + 16) as *mut u64, KBASE + LOG_AREA_PA + LOG_HDR_LEN);
                    com1("anathema-xboot: kernel log moved to the log area\n");
                }
                let panic_va = KBASE + LOG_AREA_PA + LOG_HDR_LEN + LOG_RING_LEN;
                // both words must still hold the value from the kernel file: anything else means the constants are
                // for another kernel, and the write would land on unrelated data
                let r64 = |pa: u64| core::ptr::read_volatile(pa as *const u64);
                if r64(DEBUG_BUF_BASE_PA) == DEBUG_BUF_INIT_VA && r64(DEBUG_BUF_BASE_PA + 8) == DEBUG_BUF_INIT_VA {
                    core::ptr::write_volatile(DEBUG_BUF_BASE_PA as *mut u64, panic_va);
                    core::ptr::write_volatile((DEBUG_BUF_BASE_PA + 8) as *mut u64, panic_va);
                } else {
                    com1("anathema-xboot: panic buffer not moved (debug_buf_base differs)\n");
                }
                let site = core::slice::from_raw_parts_mut(KPUTC_SITE_PA as *mut u8, 7);
                let cave = &kputc_cave;
                // the cave must be empty padding, as in install_markers
                let room = core::slice::from_raw_parts(KPUTC_CAVE_PA as *const u8, cave.len());
                if site != KPUTC_SITE_BYTES {
                    com1("anathema-xboot: kprintf hook skipped (bytes differ)\n");
                } else if room.iter().any(|&b| b != 0) {
                    com1("anathema-xboot: kprintf hook skipped (cave is not empty)\n");
                } else {
                    core::ptr::copy_nonoverlapping(cave.as_ptr(), KPUTC_CAVE_PA as *mut u8, cave.len());
                    site.copy_from_slice(&kputc_site_patch(KPUTC_SITE_PA, KPUTC_CAVE_PA));
                    com1("anathema-xboot: kprintf copied to the log area\n");
                }
                core::ptr::copy_nonoverlapping(tramps.as_ptr(), (LOG_AREA_PA + HDR_TRAMPS) as *mut u8, tramps.len());
                for (i, pa, orig, site) in cp_sites.iter() {
                    let mem = core::slice::from_raw_parts_mut(*pa as *mut u8, orig.len());
                    if mem == &orig[..] {
                        mem.copy_from_slice(site);
                        core::ptr::write_volatile((LOG_AREA_PA + HDR_HOOKED + *i as u64) as *mut u8, 1);
                    }
                }
                for (pa, site) in r_sites.iter() {
                    core::ptr::copy_nonoverlapping(site.as_ptr(), *pa as *mut u8, site.len());
                }
            }
        }
        probe(4);
        // R tokens were installed with the log area (their reset routines live there)
        for &(pa, kind) in stops.iter() {
            unsafe {
                match kind {
                    b'R' | b'A' => {}
                    b'P' => core::ptr::write_volatile(pa as *mut [u8; 2], [0x0f, 0x0b]),
                    _ => core::ptr::write_volatile(pa as *mut [u8; 2], [0xeb, 0xfe]),
                }
            }
        }
        for (pa, b) in byte_patches.iter() {
            unsafe { core::ptr::copy_nonoverlapping(b.as_ptr(), *pa as *mut u8, b.len()) };
        }
        com1("anathema-xboot: kernel copied, jumping\n");
        unsafe { paint_band(4, 0x00ff_00ff); }
        unsafe { handoff(pml4_pa, gdtr_pa, kern.entry_pa as u32, boot_args_pa as u32) }
    }
}
