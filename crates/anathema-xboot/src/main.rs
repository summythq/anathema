// SPDX-License-Identifier: MIT
#![cfg_attr(target_os = "uefi", no_std)]
#![cfg_attr(target_os = "uefi", no_main)]

#[cfg(target_os = "uefi")]
extern crate alloc;

#[cfg(target_os = "uefi")]
mod apple_set_os;
#[cfg(target_os = "uefi")]
mod boot_next;

#[cfg(target_os = "uefi")]
#[uefi::prelude::entry]
fn main() -> uefi::Status {
    uefi_app::run()
}

#[cfg(not(target_os = "uefi"))]
fn main() {}

#[cfg(target_os = "uefi")]
mod size_menu;

#[cfg(target_os = "uefi")]
mod uefi_app {
    use alloc::string::String;
    use alloc::vec::Vec;
    use anathema_xboot::acpi::{
        append_table_to_xsdt, build_amd_cpu_ssdt, save_firmware_tables, saved_table_name, scan_aml_for_cpus,
        tables_to_add, update_rsdp_xsdt, xsdt_block_len, xsdt_entries, xsdt_with_tables, TableDir,
    };
    use anathema_xboot::boot_data::{
        align_up, build_fake_system_table, finalize_boot_args_mmap, gop_framebuffer_base, init_boot_args, pages,
        efi_memory_map_len, prepare_efi_memory_map, ring_text, set_boot_args_video, tsc_ratio_from_delta, bus_for_lapic, cr4_without_cet, x2apic_msr, write_amfi_standin, tsc_hz_by_hypervisor,
        amfi_pairing, sandbox_pairing, write_amfi_trace, AMFI_TRACE_SIZE, AMFI_TRACE_ENTS_OFF,
        with_serial_log, with_vm_lock_timeout, write_identity_tables_and_gdt, write_runtime_stub, AMFI_GLOBAL_PA,
        DEFAULT_ARGS,
    };
    use anathema_xboot::clock;
    use anathema_xboot::dt::{boot_uuid_arg, build_device_tree_with_identity, usb_map_node};
    use anathema_xboot::fwcfg;
    use anathema_xboot::fwvars;
    use anathema_xboot::usbmap;
    use anathema_xboot::tco;
    use anathema_xboot::trustlist;
    use anathema_xboot::{commpage, tsc};
    use anathema_xboot::twin;
    use anathema_xboot::pci64;
    use anathema_xboot::rebar::{self, Config as _};
    use anathema_xboot::screens;
    use anathema_xboot::xhci;
    use anathema_xboot::macho::{
        fake_kc, parse_kernel, parse_xkc_header, patch_prelink_text_segment, rd32, rd64, sandbox_tables_va, KBASE,
    };
    use anathema_xboot::macho::find_symbols;
    use anathema_xboot::report::{
        after_call_tramp, checkpoint_site, checkpoint_tramp, prologue_len, reset_tramp, sanitize, tail_lines, CHECKPOINTS, HDR_COUNTS, HDR_HOOKED,
        HDR_RING, HDR_SEQ, HDR_TRAMPS, HDR_TSC, HDR_WATCHDOG_DEADLINE, HDR_WATCHDOG_MSG, MAX_CHECKPOINTS, RESET_HOOKS, RING_LEN,
        boot_context, previous_context, HDR_CONTEXT, watchdog, WATCHDOG_MSG,
    };
    use core::fmt::Write;
    use anathema_xboot::patches::{
        apply_dyn_patch_in_buf, apply_patch_in_buf, cpuid_family_model, f16c_patches, patches_out_of_place, intel_needs_cpuid_spoof, spoof_model, intel_low_power, core_count_patches, LOW_POWER_PATCHES, HASWELL, WESTMERE, intel_takes_msr_patches, intel_topology, tsc_leaf15_patch, IntelCpu, IntelTopology, amd_topology, amd_topology_patches, AmdTopology, build_amd_cpuid_spoof_cave, patch_analytics_hub, patch_jmp_rel32, patch_pci_10bit_tags, patch_xhci_intx,
        commpage_enter_blob_fits, loadkexts_blob_fits, patch_tsc_ratio_site,
        relocate_marker_cave_in_place, relocate_placeholder, COMMPAGE_ENTER_PLACEHOLDER,
        LOADKEXTS_PLACEHOLDER, MARKER_CAVE_MAX, qtn_wait_ms, write_qtn_mailbox, Patch, PatchOutcome, AMD_BACK_PA, AMD_CAVE_PA, AMD_PATCHES,
        AMD_SITE_PA, CP2_PA, DEBUG_BUF_BASE_PA, DEBUG_BUF_INIT_VA, LOG_AREA_LEN, LOG_AREA_MAGIC, LOG_HDR_LEN, LOG_AREA_PA, LOG_PANIC_LEN, LOG_RING_LEN, LOG_SERIAL_LEN, KPUTC_CAVE_PA, KPUTC_SITE_BYTES, KPUTC_SITE_PA, PE_KPUTC_PA, build_kputc_cave, kputc_site_patch, MSGBUF_PA, MSG_MAGIC, CPUID_FAMILY_PA, CPUID_MODEL_PA, CPUID_STEPPING_PA, CP_INIT_PA,
        CP_PA, CP_TEXT_INIT_PA, EARLY_NMI_PATCHES, EARLY_VM_PATCHES, FIXED_LOCATOR_PA, AMFI_STANDIN_PATCHES, CSR_INTERNAL_PATCHES, KEXTD_BUSY_PATCHES, KPRINTF_PATCHES, LOAD_INIT_PA, LOG_PA,
        MARKER_MAGIC, NOKEXT_PATCHES, PLATFORM_UUID_DONE_PA, TSC_RATIO_SITE_PA, vm_patches, VM_MAP_EXEC_PA, WORK_INTERVAL_PATCHES,
    };
    use core::arch::asm;
    use uefi::boot::{self, AllocateType, MemoryType};
    use uefi::fs::FileSystem;
    use uefi::proto::media::file::{Directory, File, FileAttribute, FileHandle, FileInfo, FileMode};
    use uefi::mem::memory_map::MemoryMap;
    use uefi::prelude::*;
    use anathema_xboot::stops;
    use uefi::cstr16;

    /// A line on the firmware's text console, which may be missing or report an error: a program that started us can hold
    /// the screen (seen on a real PC with our start menu). uefi's own `println!` panics then, before the first log write.
    fn say(args: core::fmt::Arguments) {
        if firmware_there() && console_there() {
            let _ = uefi::system::with_stdout(|o| o.write_fmt(args));
        }
    }
    fn firmware_there() -> bool {
        uefi::table::system_table_raw().is_some_and(|st| !unsafe { st.as_ref() }.boot_services.is_null())
    }
    fn console_there() -> bool {
        uefi::table::system_table_raw().is_some_and(|st| !unsafe { st.as_ref() }.stdout.is_null())
    }
    macro_rules! print {
        ($($arg:tt)*) => { say(format_args!($($arg)*)) };
    }
    macro_rules! println {
        ($($arg:tt)*) => { say(format_args!("{}\n", format_args!($($arg)*))) };
    }

    /// What is wrong is kept in \anathema\boot.log, and whoever started us goes on: the start menu, or the firmware with
    /// its next entry. (uefi's own handler switches the PC off, with nothing written anywhere.)
    #[panic_handler]
    fn panic(info: &core::panic::PanicInfo) -> ! {
        static AGAIN: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
        let first = !AGAIN.swap(true, core::sync::atomic::Ordering::Relaxed);
        com1("anathema-xboot: panic\n");
        if first && firmware_there() {
            let text = alloc::format!("anathema-xboot: {}\n", info);
            com1(&text);
            append_log(&text);
            stop_page(&stops::CRASHED, &text, 10);
            let _ = unsafe { boot::exit(boot::image_handle(), Status::ABORTED, 0, core::ptr::null_mut()) };
        }
        // the firmware is gone, or the panic is one of the lines above
        uefi::runtime::reset(uefi::runtime::ResetType::SHUTDOWN, Status::ABORTED, None);
        loop {
            unsafe { asm!("hlt", options(nomem, nostack)) };
        }
    }

    /// Adds a line to boot.log. The volume is not asked for exclusively: `run` may hold it.
    fn append_log(text: &str) {
        use uefi::proto::media::fs::SimpleFileSystem;
        use boot::OpenProtocolAttributes::GetProtocol;
        let ask = |handle| boot::OpenProtocolParams { handle, agent: boot::image_handle(), controller: None };
        let Ok(image) = (unsafe { boot::open_protocol::<uefi::proto::loaded_image::LoadedImage>(ask(boot::image_handle()), GetProtocol) }) else { return };
        let Some(volume) = image.device() else { return };
        let Ok(mut fs) = (unsafe { boot::open_protocol::<SimpleFileSystem>(ask(volume), GetProtocol) }) else { return };
        let Ok(mut root) = fs.open_volume() else { return };
        let file = root.open(cstr16!("\\anathema\\boot.log"), FileMode::CreateReadWrite, FileAttribute::empty());
        if let Some(mut f) = file.ok().and_then(FileHandle::into_regular_file) {
            let _ = f.set_position(uefi::proto::media::file::RegularFile::END_OF_FILE);
            let _ = f.write(text.as_bytes());
            let _ = f.flush();
        }
    }

    /// How long the page of a stop stays when nobody presses a key. The PC then goes on as it did before: to the
    /// start menu, or the firmware's next entry.
    const PAGE_SECONDS: u64 = 300;

    /// What happened and what to do, on a clean screen, until Enter. D shows the technical reason on its own screen. A test boot, which
    /// nobody may be watching, gives `seconds`; without a keyboard or a screen the wait is just that long too.
    fn stop_page(stop: &stops::Stop, detail: &str, seconds: u64) {
        let keyboard = firmware_there() && uefi::table::system_table_raw().is_some_and(|st| !unsafe { st.as_ref() }.stdin.is_null());
        if !keyboard || !console_there() {
            boot::stall(core::time::Duration::from_secs(seconds.min(10)));
            return;
        }
        let show = |details: bool| {
            let _ = uefi::system::with_stdout(|o| o.clear());
            if details {
                print!("{}{}", stops::Details(detail), stops::BACK_FOOT);
            } else {
                print!("{}{}", stop, stops::PAGE_FOOT);
            }
        };
        show(false);
        // keys pressed before this page do not count
        let _ = uefi::system::with_stdin(|i| i.reset(false));
        let mut left = seconds.saturating_mul(20);
        let mut details = false;
        while left > 0 {
            use uefi::proto::console::text::Key;
            match uefi::system::with_stdin(|i| i.read_key()) {
                Ok(Some(Key::Printable(c))) if matches!(char::from(c), '\r' | '\n') => {
                    if !details {
                        return;
                    }
                    (details, left) = (false, seconds.saturating_mul(20));
                    show(details);
                }
                Ok(Some(Key::Printable(c))) if !details && matches!(char::from(c), 'd' | 'D') => {
                    (details, left) = (true, seconds.saturating_mul(20));
                    show(details);
                }
                _ => {}
            }
            boot::stall(core::time::Duration::from_millis(50));
            left -= 1;
        }
    }

    #[target_feature(enable = "rdrand")]
    unsafe fn rdrand64() -> Option<u64> {
        let mut v = 0u64;
        (0..16).any(|_| core::arch::x86_64::_rdrand64_step(&mut v) == 1).then_some(v)
    }

    // AMD before Excavator and Intel before Ivy Bridge have no rdrand, and the instruction itself is a fault there. Then
    // the firmware's random numbers, if it offers any, over the jitter of the processor's clock
    fn random64() -> u64 {
        use core::arch::x86_64::{__cpuid, _rdtsc};
        if __cpuid(1).ecx >> 30 & 1 == 1 {
            if let Some(v) = unsafe { rdrand64() } {
                return v;
            }
        }
        let mut b = [0u8; 8];
        let firmware = boot::get_handle_for_protocol::<uefi::proto::rng::Rng>()
            .and_then(boot::open_protocol_exclusive::<uefi::proto::rng::Rng>)
            .and_then(|mut r| r.get_rng(None, &mut b));
        if firmware.is_err() {
            b = [0; 8];
        }
        // a port read takes a time of its own each round
        u64::from_le_bytes(b) ^ anathema_xboot::jitter64(|| unsafe {
            core::arch::asm!("in al, 0x61", out("al") _, options(nomem, nostack));
            _rdtsc()
        })
    }

    fn random_seed() -> [u8; 64] {
        let mut out = [0u8; 64];
        let mut x = unsafe { core::arch::x86_64::_rdtsc() } | 1;
        for i in 0..8 {
            let r = random64();
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            out[i * 8..i * 8 + 8].copy_from_slice(&(r ^ x).to_le_bytes());
        }
        out
    }

    // the interrupt sources as the firmware leaves them (anathema_xboot::irq says why they matter)
    mod intc {
        use alloc::string::String;
        use anathema_xboot::irq::{self, IoApic, IoApicRegs, MASKED};
        use core::arch::asm;
        use core::fmt::Write;

        struct Mmio(u32);
        impl IoApicRegs for Mmio {
            fn read(&mut self, register: u8) -> u32 {
                unsafe {
                    core::ptr::write_volatile(self.0 as usize as *mut u32, register as u32);
                    core::ptr::read_volatile((self.0 as usize + 0x10) as *const u32)
                }
            }
            fn write(&mut self, register: u8, value: u32) {
                unsafe {
                    core::ptr::write_volatile(self.0 as usize as *mut u32, register as u32);
                    core::ptr::write_volatile((self.0 as usize + 0x10) as *mut u32, value);
                }
            }
        }

        unsafe fn inb(port: u16) -> u8 {
            let v: u8;
            asm!("in al, dx", out("al") v, in("dx") port, options(nomem, nostack));
            v
        }

        unsafe fn outb(port: u16, v: u8) {
            asm!("out dx, al", in("dx") port, in("al") v, options(nomem, nostack));
        }

        unsafe fn rdmsr(msr: u32) -> u64 {
            let (lo, hi): (u32, u32);
            asm!("rdmsr", in("ecx") msr, out("eax") lo, out("edx") hi, options(nomem, nostack));
            lo as u64 | (hi as u64) << 32
        }

        unsafe fn wrmsr(msr: u32, v: u32) {
            asm!("wrmsr", in("ecx") msr, in("eax") v, in("edx") 0u32, options(nostack));
        }

        /// The local APIC of this processor: registers in memory, or MSRs in x2APIC mode.
        #[derive(Clone, Copy)]
        enum Lapic {
            Memory(usize),
            Msr,
        }

        impl Lapic {
            unsafe fn find() -> Option<Lapic> {
                let base = rdmsr(0x1b);
                if base & (1 << 11) == 0 {
                    return None;
                }
                Some(if base & (1 << 10) != 0 { Lapic::Msr } else { Lapic::Memory((base & 0x000f_ffff_ffff_f000) as usize) })
            }
            unsafe fn read(self, register: usize) -> u32 {
                match self {
                    Lapic::Memory(base) => core::ptr::read_volatile((base + register) as *const u32),
                    Lapic::Msr => rdmsr(0x800 + (register >> 4) as u32) as u32,
                }
            }
            unsafe fn write(self, register: usize, v: u32) {
                match self {
                    Lapic::Memory(base) => core::ptr::write_volatile((base + register) as *mut u32, v),
                    Lapic::Msr => wrmsr(0x800 + (register >> 4) as u32, v),
                }
            }
        }

        const ESR: usize = 0x280;
        const LINT0: usize = 0x350;
        const LINT1: usize = 0x360;
        const ERROR: usize = 0x370;

        /// For boot.log. Changes nothing: the I/O APIC's index register is put back, and the ESR is only read.
        pub fn state(ioapics: &[IoApic], fadt: Option<&[u8]>) -> String {
            let mut out = String::new();
            unsafe {
                let _ = writeln!(out, "interrupts: 8259 masks {:#04x} {:#04x}", inb(0x21), inb(0xa1));
                for a in ioapics {
                    let select = core::ptr::read_volatile(a.address as usize as *const u32);
                    let mut regs = Mmio(a.address);
                    let n = irq::entries(&mut regs);
                    let _ = writeln!(out, "interrupts: i/o apic {} at {:#x}, gsi {}, {} entries", a.id, a.address, a.gsi_base, n);
                    for i in 0..n {
                        let (low, high) = irq::entry(&mut regs, i);
                        let _ = writeln!(out, "  gsi {}: {:#010x} {:#010x}{}", a.gsi_base + i as u32, high, low, if low & MASKED == 0 { " open" } else { "" });
                    }
                    core::ptr::write_volatile(a.address as usize as *mut u32, select);
                }
                match Lapic::find() {
                    Some(l) => {
                        let _ = writeln!(
                            out,
                            "interrupts: {} lint0 {:#x} lint1 {:#x} error {:#x} esr {:#x}",
                            if matches!(l, Lapic::Msr) { "x2apic" } else { "apic" },
                            l.read(LINT0), l.read(LINT1), l.read(ERROR), l.read(ESR)
                        );
                    }
                    None => out.push_str("interrupts: local apic off\n"),
                }
                match fadt.and_then(irq::fadt_acpi_mode) {
                    Some(m) => {
                        let sci_en = (m.pm1a_cnt != 0).then(|| {
                            let v: u16;
                            asm!("in ax, dx", out("ax") v, in("dx") m.pm1a_cnt, options(nomem, nostack));
                            v & 1
                        });
                        let _ = writeln!(
                            out,
                            "interrupts: smi_cmd {:#x} acpi_enable {:#x} sci_int {} sci_en {:?}",
                            m.smi_cmd, m.acpi_enable, m.sci_int, sci_en
                        );
                    }
                    None => out.push_str("interrupts: no FADT\n"),
                }
            }
            out
        }

        /// Masks the 8259s, every I/O APIC entry, LINT0 (the kernel opens it again as ExtINT) and a LINT1 whose
        /// vector would be refused. No allocation: the boot services are gone.
        pub unsafe fn quiet(ioapics: &[IoApic]) {
            asm!("cli", options(nomem, nostack));
            outb(0x21, 0xff);
            outb(0xa1, 0xff);
            for a in ioapics {
                irq::mask_all(&mut Mmio(a.address));
            }
            if let Some(l) = Lapic::find() {
                l.write(LINT0, l.read(LINT0) | MASKED);
                let lint1 = l.read(LINT1);
                if irq::fixed_below_16(lint1) {
                    l.write(LINT1, lint1 | MASKED);
                }
            }
        }
    }

    // empty when the firmware gave no address
    unsafe fn acpi_table(at: u64) -> &'static [u8] {
        if at == 0 {
            return &[];
        }
        let len = core::ptr::read_unaligned((at + 4) as *const u32) as usize;
        core::slice::from_raw_parts(at as *const u8, len.min(0x40_0000))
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
            xsdt_entries(xsdt).map(|at| acpi_table(at)).find(|t| t.starts_with(sig))
        }
    }

    /// What the clock is measured with here: the counter, the port of the ACPI PM timer, the firmware's wait.
    struct PcTimers(Option<u16>);

    impl clock::Timers for PcTimers {
        fn tsc(&mut self) -> u64 {
            // the fence: not before the timer's port has answered
            unsafe {
                core::arch::x86_64::_mm_lfence();
                core::arch::x86_64::_rdtsc()
            }
        }
        fn pm(&mut self) -> Option<u32> {
            let v: u32;
            unsafe { core::arch::asm!("in eax, dx", out("eax") v, in("dx") self.0?, options(nomem, nostack)) };
            Some(v)
        }
        fn stall(&mut self, us: u64) {
            boot::stall(core::time::Duration::from_micros(us));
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
            xsdt_entries(xsdt).map(|at| acpi_table(at)).filter(|t| t.len() >= 36).collect()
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
                out.push((String::from("DSDT.aml"), unsafe { acpi_table(at) }));
            }
        }
        for t in acpi_xsdt_tables().into_iter().filter(|t| &t[..4] == b"SSDT") {
            let n = out.iter().filter(|o| o.0 != "DSDT.aml").count();
            out.push((saved_table_name(t, n), t));
        }
        out
    }

    // cores and threads of the package from cpuid leaf 0xb; without it, leaf 1's count with one thread per core
    fn read_intel_cpu(leaf1_eax: u32) -> IntelCpu {
        use core::arch::x86_64::{__cpuid, __cpuid_count};
        let max = __cpuid(0).eax;
        let (mut per_core, mut threads) = (1, (__cpuid(1).ebx >> 16 & 0xff).max(1));
        if max >= 0xb {
            let (c, t) = (__cpuid_count(0xb, 0).ebx & 0xffff, __cpuid_count(0xb, 1).ebx & 0xffff);
            if c != 0 && t >= c {
                (per_core, threads) = (c, t);
            }
        }
        IntelCpu {
            leaf1_eax,
            hybrid: max >= 7 && __cpuid_count(7, 0).edx & 1 << 15 != 0,
            per_core,
            threads,
            listed: acpi_find(b"APIC").and_then(anathema_xboot::acpi::madt_enabled_cpus),
        }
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
            for at in xsdt_entries(xsdt) {
                let t = acpi_table(at);
                let mut aml: &[u8] = &[];
                if t.starts_with(b"SSDT") {
                    aml = t;
                } else if t.starts_with(b"FACP") && t.len() >= 148 {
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
    /// firmware's own timer settings are put back. In x2apic mode (some firmware turns it on) the registers are MSRs, the
    /// memory window answers nothing. None with the apic off.
    unsafe fn lapic_timer_hz(tsc_hz: u64) -> Option<u64> {
        let (lo, hi): (u32, u32);
        core::arch::asm!("rdmsr", in("ecx") 0x1bu32, out("eax") lo, out("edx") hi, options(nomem, nostack));
        let base = lo as u64 | (hi as u64) << 32;
        if base & (1 << 11) == 0 || tsc_hz == 0 {
            return None;
        }
        let x2apic = base & (1 << 10) != 0;
        let reg = |off: u32| ((base & !0xfff) + off as u64) as *mut u32;
        let read = |off: u32| -> u32 {
            if !x2apic {
                return reg(off).read_volatile();
            }
            let v: u32;
            core::arch::asm!("rdmsr", in("ecx") x2apic_msr(off), out("eax") v, out("edx") _, options(nomem, nostack));
            v
        };
        let write = |off: u32, v: u32| {
            if !x2apic {
                return reg(off).write_volatile(v);
            }
            core::arch::asm!("wrmsr", in("ecx") x2apic_msr(off), in("eax") v, in("edx") 0, options(nostack));
        };
        let (lvt, dcr, icr, ccr) = (0x320, 0x3e0, 0x380, 0x390);
        let _tpl = boot::raise_tpl(boot::Tpl::HIGH_LEVEL);
        let (old_lvt, old_dcr, old_icr, old_ccr) =
            (read(lvt) & !(1 << 12), read(dcr), read(icr), read(ccr)); // bit 12: delivery status, read only
        write(lvt, (old_lvt | 1 << 16) & !(3 << 17));
        write(dcr, 0xb);
        // a pause between reading the one counter and the other makes a look wrong: two have to agree
        let mut looks: Vec<u64> = Vec::new();
        while looks.len() < 9 && clock::largest_group(&looks).is_none_or(|g| g.1 < 2) {
            write(icr, u32::MAX);
            let t0 = core::arch::x86_64::_rdtsc();
            while core::arch::x86_64::_rdtsc() - t0 < tsc_hz / 100 {}
            let left = read(ccr);
            let t1 = core::arch::x86_64::_rdtsc();
            looks.push((u32::MAX - left) as u64 * tsc_hz / (t1 - t0));
        }
        write(dcr, old_dcr);
        write(lvt, old_lvt);
        // periodic mode reloads from the initial count, one-shot goes on with what was left
        write(icr, if old_lvt >> 17 & 3 == 1 { old_icr } else { old_ccr });
        clock::largest_group(&looks).map(|g| g.0).filter(|&hz| hz > 0)
    }

    struct EspDir<'a> {
        fs: &'a mut FileSystem,
        dir: &'static str,
    }

    impl EspDir<'_> {
        fn file(&self, name: &str) -> Result<uefi::fs::PathBuf, String> {
            let p = alloc::format!("{}\\{}", self.dir, name);
            uefi::CString16::try_from(p.as_str()).map(uefi::fs::PathBuf::from).map_err(|_| String::from("bad name"))
        }
    }

    impl TableDir for EspDir<'_> {
        fn path(&self) -> &str {
            self.dir
        }
        fn names(&mut self) -> Vec<String> {
            let Ok(dir) = uefi::CString16::try_from(self.dir) else { return Vec::new() };
            match self.fs.read_dir(dir.as_ref() as &uefi::CStr16) {
                Ok(d) => d.flatten().filter(|i| i.is_regular_file()).map(|i| String::from(i.file_name())).collect(),
                Err(_) => Vec::new(),
            }
        }
        fn read(&mut self, name: &str) -> Option<Vec<u8>> {
            self.fs.read(self.file(name).ok()?).ok()
        }
        fn write(&mut self, name: &str, data: &[u8]) -> Result<(), String> {
            let dir = uefi::CString16::try_from(self.dir).map_err(|_| String::from("bad name"))?;
            self.fs.create_dir_all(dir.as_ref() as &uefi::CStr16).map_err(|e| alloc::format!("{}", e))?;
            self.fs.write(self.file(name)?, data).map_err(|e| alloc::format!("{}", e))
        }
        fn remove(&mut self, name: &str) -> Result<(), String> {
            self.fs.remove_file(self.file(name)?).map_err(|e| alloc::format!("{}", e))
        }
    }

    /// The machine's config space for pci64.rs
    struct EcamPci {
        ecam: u64,
        first: u8,
    }

    impl pci64::Pci for EcamPci {
        fn read32(&mut self, (b, d, f): pci64::Bdf, off: u16) -> u32 {
            unsafe { rebar::Ecam::new(xhci::cfg_addr(self.ecam, self.first, b, d, f)) }.read32(off)
        }
        fn size(&mut self, (b, d, f): pci64::Bdf, off: u16) -> u64 {
            // the console draws through such a BAR: no timer callback may run while its decode is off
            let _tpl = unsafe { boot::raise_tpl(boot::Tpl::HIGH_LEVEL) };
            pci64::size_bar(&mut unsafe { rebar::Ecam::new(xhci::cfg_addr(self.ecam, self.first, b, d, f)) }, off)
        }
    }

    /// End of the RAM below 4 GiB, and what the memory map has besides RAM and devices
    fn memory_below_4g() -> (u64, Vec<pci64::Range>) {
        let Ok(mm) = boot::memory_map(MemoryType::LOADER_DATA) else { return (0, Vec::new()) };
        let end = |e: &uefi::mem::memory_map::MemoryDescriptor| e.phys_start + e.page_count * 4096;
        let ram = |e: &uefi::mem::memory_map::MemoryDescriptor| {
            matches!(e.ty, MemoryType::CONVENTIONAL | MemoryType::BOOT_SERVICES_DATA | MemoryType::LOADER_DATA)
        };
        let ram_end = mm.entries().filter(|&e| ram(e)).map(end).filter(|&e| e <= 1 << 32).max().unwrap_or(0);
        let other = mm.entries().filter(|&e| !ram(e) && !matches!(e.ty, MemoryType::MMIO | MemoryType::MMIO_PORT_SPACE));
        (ram_end, other.filter(|&e| e.page_count > 0).map(|e| (e.phys_start, end(e) - 1)).collect())
    }

    // \anathema\firmware-acpi\variables.txt: the numbers the tables keep in reserved memory. returns a line for the log
    fn save_firmware_variables(dir: &mut EspDir, tables: &[(String, &'static [u8])]) -> String {
        let Ok(mm) = boot::memory_map(MemoryType::LOADER_DATA) else {
            return String::from("firmware variables: no memory map, nothing read");
        };
        // RAM the firmware kept: ACPI's two kinds, and "reserved" where it is cacheable and below the end of the RAM
        // under 4 GiB. above that, reserved ranges are devices, and reading a device can do things
        let ram_end = mm
            .entries()
            .filter(|e| matches!(e.ty, MemoryType::CONVENTIONAL | MemoryType::BOOT_SERVICES_DATA | MemoryType::LOADER_DATA))
            .map(|e| e.phys_start + e.page_count * 4096)
            .filter(|&e| e <= 1 << 32)
            .max()
            .unwrap_or(0);
        let mut spans: Vec<(u64, u64)> = mm
            .entries()
            .filter(|e| match e.ty {
                MemoryType::ACPI_NON_VOLATILE | MemoryType::ACPI_RECLAIM => true,
                MemoryType::RESERVED => {
                    e.att.contains(uefi::mem::memory_map::MemoryAttribute::WRITE_BACK) && e.phys_start < ram_end
                }
                _ => false,
            })
            .map(|e| (e.phys_start, e.phys_start + e.page_count * 4096))
            .collect();
        spans.sort_unstable();
        let may_read = |base: u64, len: u64| {
            let mut at = base;
            for &(start, end) in &spans {
                if start <= at && at < end {
                    at = end;
                }
            }
            base.checked_add(len).is_some_and(|end| at >= end)
        };
        let mut read = |at: u64, buf: &mut [u8]| {
            for (i, b) in buf.iter_mut().enumerate() {
                *b = unsafe { core::ptr::read_volatile((at + i as u64) as *const u8) };
            }
        };
        let refs: Vec<&[u8]> = tables.iter().map(|t| t.1).collect();
        let (ids, unknown) = pc_identifiers();
        let text = fwvars::list(&refs, &may_read, &mut read, &ids, unknown);
        match dir.write("variables.txt", text.as_bytes()) {
            Ok(()) => alloc::format!(
                "firmware variables: {} values from {} regions in \\anathema\\firmware-acpi\\variables.txt",
                text.lines().filter(|l| !l.starts_with('#') && !l.starts_with("region")).count(),
                text.lines().filter(|l| l.starts_with("region")).count()
            ),
            Err(e) => alloc::format!("firmware variables: not saved: {}", e),
        }
    }

    // the SMBIOS structures (without the entry point), 3.0 table first
    fn smbios_table() -> Option<&'static [u8]> {
        use uefi::table::cfg::ConfigTableEntry;
        let table = uefi::system::with_config_table(|t| {
            let find = |g| t.iter().find(|e| e.guid == g).map(|e| e.address as usize);
            unsafe {
                if let Some(p) = find(ConfigTableEntry::SMBIOS3_GUID) {
                    let at = core::ptr::read_unaligned((p + 16) as *const u64);
                    Some((at, core::ptr::read_unaligned((p + 12) as *const u32) as usize))
                } else {
                    find(ConfigTableEntry::SMBIOS_GUID).map(|p| {
                        let at = core::ptr::read_unaligned((p + 24) as *const u32) as u64;
                        (at, core::ptr::read_unaligned((p + 22) as *const u16) as usize)
                    })
                }
            }
        });
        let (at, len) = table.filter(|t| t.0 != 0 && t.1 <= 0x10_0000)?;
        Some(unsafe { core::slice::from_raw_parts(at as *const u8, len) })
    }

    // what identifies this pc: serial numbers and uuid from smbios, the network cards' addresses. and how many network
    // cards have an address that neither the firmware's driver nor the card's serial number tells
    fn pc_identifiers() -> (Vec<Vec<u8>>, usize) {
        use uefi::proto::network::snp::SimpleNetwork;
        let mut ids = Vec::new();
        if let Some(t) = smbios_table() {
            ids.extend(fwvars::smbios_identifiers(t));
        }
        let mut from_drivers = Vec::new();
        for h in boot::find_handles::<SimpleNetwork>().unwrap_or_default() {
            // shared: the firmware's network stack keeps using it
            let params = boot::OpenProtocolParams { handle: h, agent: boot::image_handle(), controller: None };
            if let Ok(n) = unsafe { boot::open_protocol::<SimpleNetwork>(params, boot::OpenProtocolAttributes::GetProtocol) } {
                from_drivers.push(n.mode().current_address.0[..6].to_vec());
                from_drivers.push(n.mode().permanent_address.0[..6].to_vec());
            }
        }
        from_drivers.retain(|s: &Vec<u8>| s.iter().any(|&b| b != s[0]));
        let (mut cards, mut unknown) = (Vec::new(), 0usize);
        if let Some((ecam, first, last)) = acpi_find(b"MCFG").and_then(xhci::mcfg_segment0) {
            for config in unsafe { xhci::network_cards(ecam, first, last) } {
                match fwvars::network_address(config) {
                    Some(a) => cards.push(a),
                    None => unknown += 1,
                }
            }
        }
        // an address only a driver told belongs to one of the cards without a serial number
        let mut extra: Vec<&Vec<u8>> = from_drivers.iter().filter(|a| !cards.contains(a)).collect();
        extra.sort();
        extra.dedup();
        let unknown = unknown.saturating_sub(extra.len());
        ids.extend(cards);
        ids.extend(from_drivers);
        (ids, unknown)
    }

    // EFI_PCI_IO_PROTOCOL, only Pci.Read (the 7th function) and GetLocation (the 15th): uefi 0.42 has no wrapper for it
    #[repr(C)]
    #[uefi::proto::unsafe_protocol("4cf5b200-68b8-4ca5-9eec-b23e3f50029a")]
    struct PciIoLocation {
        before: [usize; 6],
        pci_read: unsafe extern "efiapi" fn(*mut PciIoLocation, u32, u32, usize, *mut u32) -> Status,
        between: [usize; 7],
        get_location: unsafe extern "efiapi" fn(*mut PciIoLocation, *mut usize, *mut usize, *mut usize, *mut usize) -> Status,
    }

    // the pci controller a device hangs on: the nearest handle on its path with pci io
    fn pci_address(dp: &uefi::proto::device_path::DevicePath) -> Option<(u8, u8, u8)> {
        let mut path = dp;
        pci_location(&mut *protocol::<PciIoLocation>(boot::locate_device_path::<PciIoLocation>(&mut path).ok()?)?)
    }

    fn pci_location(pio: &mut PciIoLocation) -> Option<(u8, u8, u8)> {
        let (mut seg, mut bus, mut dev, mut func) = (0usize, 0usize, 0usize, 0usize);
        let me: *mut PciIoLocation = pio;
        let st = unsafe { ((*me).get_location)(me, &mut seg, &mut bus, &mut dev, &mut func) };
        st.is_success().then_some((bus as u8, dev as u8, func as u8))
    }

    // a look at a protocol the firmware's own drivers keep using
    fn protocol<P: uefi::proto::ProtocolPointer + ?Sized>(handle: uefi::Handle) -> Option<boot::ScopedProtocol<P>> {
        let params = boot::OpenProtocolParams { handle, agent: boot::image_handle(), controller: None };
        unsafe { boot::open_protocol::<P>(params, boot::OpenProtocolAttributes::GetProtocol) }.ok()
    }

    /// EFI_EDID_ACTIVE_PROTOCOL: what the firmware read from the monitor of an output.
    #[uefi::proto::unsafe_protocol("bd8c1056-9f36-44ec-92a8-a6337f817986")]
    #[repr(C)]
    struct EdidActive {
        size: u32,
        edid: *const u8,
    }

    #[uefi::proto::unsafe_protocol("1c0c34f6-d380-41fa-a049-8ad06c1a66aa")]
    #[repr(C)]
    struct EdidDiscovered {
        size: u32,
        edid: *const u8,
    }

    /// The EDID of the screen the graphics output draws on. Firmware often keeps it on another handle than the one the
    /// console's output is on: then only if exactly one screen has one, so that it can't be another screen's.
    fn screen_edid(gop: uefi::Handle) -> Option<Vec<u8>> {
        fn of<P: uefi::proto::ProtocolPointer + ?Sized>(gop: uefi::Handle, get: fn(&P) -> (u32, *const u8)) -> Option<Vec<u8>> {
            let read = |h| {
                let (size, ptr) = get(&*protocol::<P>(h)?);
                (size >= 128 && !ptr.is_null()).then(|| unsafe { core::slice::from_raw_parts(ptr, (size as usize).min(1024)) }.to_vec())
            };
            read(gop).or_else(|| {
                let all = boot::locate_handle_buffer(boot::SearchType::ByProtocol(&P::GUID)).ok()?;
                let mut found = all.iter().filter_map(|h| read(*h));
                let first = found.next()?;
                found.next().is_none().then_some(first)
            })
        }
        of::<EdidActive>(gop, |p| (p.size, p.edid)).or_else(|| of::<EdidDiscovered>(gop, |p| (p.size, p.edid)))
    }

    // a device path's nodes as bytes, without the end node
    fn path_bytes(handle: uefi::Handle) -> Vec<u8> {
        let Some(dp) = protocol::<uefi::proto::device_path::DevicePath>(handle) else { return Vec::new() };
        dp.node_iter()
            .flat_map(|n| unsafe { core::slice::from_raw_parts(n as *const _ as *const u8, n.length() as usize) }.to_vec())
            .collect()
    }

    struct Partition(boot::ScopedProtocol<uefi::proto::media::block::BlockIO>);

    impl twin::Blocks for Partition {
        fn block_size(&self) -> u32 {
            self.0.media().block_size()
        }
        fn last_block(&self) -> u64 {
            self.0.media().last_block()
        }
        fn read(&mut self, len: usize) -> Result<Vec<u8>, String> {
            let (id, align) = (self.0.media().media_id(), self.0.media().io_align().max(1) as usize);
            let mut buf = uefi::mem::AlignedBuffer::from_size_align(len, align).map_err(|_| String::from("buffer"))?;
            let data = unsafe { core::slice::from_raw_parts_mut(buf.ptr_mut().cast::<u8>(), len) };
            data.fill(0);
            self.0.read_blocks(id, 0, data).map_err(|e| alloc::format!("{}", e.status()))?;
            Ok(data.to_vec())
        }
    }

    // the drive's own name and serial number: asked only when there is something to show, not on a normal start
    fn drive_names(drive: uefi::Handle) -> Option<twin::Names> {
        use uefi::proto::media::disk_info::{DiskInfo, DiskInfoInterface};
        use uefi::proto::nvme::{pass_thru::NvmePassThru, NvmeQueueType, NvmeRequestBuilder};
        if let Some(dp) = protocol::<uefi::proto::device_path::DevicePath>(drive) {
            let mut path: &uefi::proto::device_path::DevicePath = &dp;
            if let Some(nvme) = boot::locate_device_path::<NvmePassThru>(&mut path).ok().and_then(protocol::<NvmePassThru>) {
                // admin command 6, Identify, of the controller
                let request = NvmeRequestBuilder::new(nvme.io_align(), 6, NvmeQueueType::ADMIN)
                    .with_timeout(core::time::Duration::from_secs(2))
                    .with_cdw10(1)
                    .with_transfer_buffer(4096)
                    .ok()?
                    .build();
                let answer = nvme.controller().execute_command(request).ok()?;
                return Some(twin::nvme_names(answer.transfer_buffer()?));
            }
        }
        let info = protocol::<DiskInfo>(drive)?;
        let mut buf = [0u8; 512];
        if matches!(info.interface(), DiskInfoInterface::AHCI | DiskInfoInterface::IDE) {
            info.identify(&mut buf).ok()?;
            Some(twin::ata_names(&buf))
        } else {
            info.inquiry(&mut buf[..96]).ok()?;
            Some(twin::scsi_names(&buf))
        }
    }

    // whole drives with a medium that the firmware shows
    fn drive_count() -> usize {
        use uefi::proto::media::block::BlockIO;
        boot::find_handles::<BlockIO>()
            .unwrap_or_default()
            .into_iter()
            .filter_map(protocol::<BlockIO>)
            .filter(|io| io.media().is_media_present() && !io.media().is_logical_partition())
            .count()
    }

    // Firmware often connects only the drive it starts from (OVMF does, PCs with a fast start may too), and a copy on
    // another drive would stay unseen while macos finds it. So every controller that can have drives is connected here,
    // graphics and network are not. Also those the firmware uses already: it may have connected only one port of them.
    // This runs firmware drivers that a normal start may never have run, and one can hang: the line before each
    // controller is on the screen, the serial port and in \anathema\drives.log on the boot volume before it is
    // touched. `anxtwin=0` skips all of this.
    fn connect_drives(fs: &mut FileSystem) -> String {
        let mut log = String::new();
        let mut list = Vec::new();
        for h in boot::find_handles::<PciIoLocation>().unwrap_or_default() {
            let Some(mut pio) = protocol::<PciIoLocation>(h) else { continue };
            let me: *mut PciIoLocation = &mut *pio;
            let mut class = 0u32;
            // one dword (width 2) at offset 8: class, subclass, interface, revision
            if unsafe { ((*me).pci_read)(me, 2, 8, 1, &mut class) }.is_error() {
                continue;
            }
            if let (Some((order, name)), Some(at)) = (twin::drive_controller(class >> 8), pci_location(&mut pio)) {
                list.push((order, at, class >> 8, name, h));
            }
        }
        list.sort_by_key(|c| (c.0, c.1));
        let tsc = || unsafe { core::arch::x86_64::_rdtsc() };
        let t0 = tsc();
        boot::stall(core::time::Duration::from_millis(10));
        let per_ms = ((tsc() - t0) / 10).max(1);
        let before = drive_count();
        let start = tsc();
        // saved first: a line that can be seen is already on the drive (the write flushes)
        let mut say = |log: &mut String, line: &str| {
            log.push_str(line);
            log.push('\n');
            let _ = fs.write(cstr16!("\\anathema\\drives.log"), log.as_bytes());
            println!("{}", line);
            com1(line);
            com1("\n");
        };
        for (_, (b, d, f), class, name, h) in list {
            let who = alloc::format!("copies: {name} controller {b:02x}:{d:02x}.{f}, class {class:06x}");
            say(&mut log, &alloc::format!("{who}: connecting"));
            let t = tsc();
            let result = boot::connect_controller(h, &[], None, true);
            let ms = (tsc() - t) / per_ms;
            let how = match result {
                Ok(()) => String::from("connected"),
                // also the answer when the firmware's drivers had it already
                Err(e) if e.status() == Status::NOT_FOUND => String::from("nothing new"),
                Err(e) => alloc::format!("NOT connected, {}", e.status()),
            };
            say(&mut log, &alloc::format!("{who}: {how}, {ms} ms"));
        }
        let ms = (tsc() - start) / per_ms;
        say(&mut log, &alloc::format!("copies: {before} drives before connecting, {} after, {ms} ms", drive_count()));
        log
    }

    // drives the kernel could take for each other, see anathema_xboot::twin. Asks and waits if there are any. Returns
    // lines for the log.
    fn check_copies(fs: &mut FileSystem, choice: twin::Choice, tsc_per_us: u64, update: anathema_xboot::update::Outcome) -> String {
        use uefi::proto::device_path::DevicePath;
        use uefi::proto::media::block::BlockIO;
        let t0 = unsafe { core::arch::x86_64::_rdtsc() };
        let mut note = String::new();
        let mut handles = Vec::new();
        let mut found: Vec<(Vec<u8>, Option<twin::Container>)> = Vec::new();
        for h in boot::find_handles::<BlockIO>().unwrap_or_default() {
            let Some(io) = protocol::<BlockIO>(h) else { continue };
            if !io.media().is_media_present() {
                continue;
            }
            let path = path_bytes(h);
            let (drive, number) = twin::drive_path(&path);
            let name = alloc::format!("{}, partition {}", twin::port(drive, None), number.unwrap_or(0));
            let container = twin::identify(&name, &mut Partition(io), &mut note);
            handles.push(h);
            found.push((path, container));
        }
        let ticks = unsafe { core::arch::x86_64::_rdtsc() } - t0;
        let containers = found.iter().filter(|f| f.1.is_some()).count();
        let _ = writeln!(note, "copies: {} drives and partitions, {} APFS containers, read in {} us", found.len(), containers, ticks / tsc_per_us.max(1));
        let groups = twin::copies(&found);
        if groups.is_empty() {
            return note;
        }
        let own = protocol::<uefi::proto::loaded_image::LoadedImage>(boot::image_handle())
            .and_then(|i| i.device())
            .map(path_bytes)
            .unwrap_or_default();
        let own = twin::drive_path(&own).0;
        let places: Vec<Vec<twin::Place>> = groups
            .iter()
            .map(|g| {
                g.iter()
                    .map(|&i| {
                        let (path, partition) = twin::drive_path(&found[i].0);
                        let drive = handles[found.iter().position(|f| f.0 == path).unwrap_or(i)];
                        let pci = protocol::<DevicePath>(drive).and_then(|dp| pci_address(&dp));
                        let bytes = protocol::<BlockIO>(drive)
                            .map_or(0, |io| (io.media().last_block() + 1) * io.media().block_size() as u64);
                        let started_from = !own.is_empty() && path == own;
                        twin::Place { names: drive_names(drive).unwrap_or_default(), bytes, port: twin::port(path, pci), partition, started_from }
                    })
                    .collect()
            })
            .collect();
        for p in places.iter().flatten() {
            let _ = writeln!(note, "copies: {}{}", p.line(), if p.started_from { " (started from here)" } else { "" });
        }
        if choice == twin::Choice::GoOn {
            let _ = writeln!(note, "copies: going on, anxtwin=1 is set");
            return note;
        }
        let mut blog = fs.read(cstr16!("\\anathema\\boot.log")).unwrap_or_default();
        blog.extend_from_slice(note.as_bytes());
        blog.extend_from_slice(b"copies: stopped before macOS\n");
        let _ = fs.write(cstr16!("\\anathema\\boot.log"), &blog);
        // an update waiting to be confirmed counts this start only if it goes on
        let recount = |less: u32| {
            use anathema_xboot::update::{recount, Esp, Outcome, PENDING};
            let Outcome::Counted(n) = update else { return };
            with_volume(|v| {
                let new = v.read(PENDING).and_then(|raw| recount(&raw, n.saturating_sub(less)));
                new.is_some_and(|new| v.write(PENDING, new.as_bytes()))
            });
        };
        recount(1);
        let text = twin::screen(&places);
        if console_there() {
            let _ = uefi::system::with_stdout(|o| o.clear());
        }
        print!("\n{}", text);
        com1(&text);
        // keys pressed before this screen do not count
        let _ = uefi::system::with_stdin(|i| i.reset(false));
        loop {
            use uefi::proto::console::text::Key;
            if let Ok(Some(Key::Printable(c))) = uefi::system::with_stdin(|i| i.read_key()) {
                if matches!(char::from(c), 'c' | 'C') {
                    break;
                }
            }
            boot::stall(core::time::Duration::from_millis(50));
        }
        recount(0);
        let _ = writeln!(note, "copies: going on, C was pressed");
        note
    }

    // config space dword through ports 0xcf8/0xcfc, for machines without an MCFG (QEMU's pc machine)
    unsafe fn cf8_read32(bus: u8, dev: u8, func: u8, off: u8) -> u32 {
        let addr = 0x8000_0000u32 | (bus as u32) << 16 | (dev as u32) << 11 | (func as u32) << 8 | (off as u32 & 0xfc);
        let v: u32;
        asm!("out dx, eax", in("dx") 0xcf8u16, in("eax") addr, options(nomem, nostack));
        asm!("in eax, dx", out("eax") v, in("dx") 0xcfcu16, options(nomem, nostack));
        v
    }

    // \anathema\hwdump.txt (when \anathema\xhwdump exists): what hardware this pc has, for the driver coverage check
    // (docs/driver-coverage.md). Only reads: config space, usb controllers' capability registers, the firmware's
    // usb io handles, smbios and acpi headers. Returns a line for the log.
    fn hw_dump(fs: &mut FileSystem) -> String {
        use anathema_xboot::hwdump::{self, Dump, PciFunction, UsbController, UsbDevice, UsbInterface};
        use uefi::proto::device_path::DevicePath;
        use uefi::proto::usb::io::UsbIo;
        let mut d = Dump { source: "xboot", cpu: Some(cpu_brand()), ..Default::default() };
        match smbios_table() {
            Some(t) => d.system = hwdump::smbios_system(t),
            None => d.notes.push(String::from("no SMBIOS table")),
        }
        // pci: every function of segment 0
        let mcfg = acpi_find(b"MCFG").and_then(xhci::mcfg_segment0);
        // config space in dwords only (ECAM takes no wider access), and only the id dword where nothing answers
        let read32 = |b: u8, dv: u8, f: u8, off: u8| -> u32 {
            match mcfg {
                Some((ecam, first, last)) if b >= first && b <= last => unsafe {
                    core::ptr::read_volatile((xhci::cfg_addr(ecam, first, b, dv, f) + off as u64) as *const u32)
                },
                Some(_) => u32::MAX,
                None => unsafe { cf8_read32(b, dv, f, off) },
            }
        };
        let read_cfg = |b: u8, dv: u8, f: u8| -> Vec<u8> {
            if read32(b, dv, f, 0) & 0xffff == 0xffff {
                return alloc::vec![0xff; 0x100];
            }
            (0..64u8).flat_map(|i| read32(b, dv, f, i * 4).to_le_bytes()).collect()
        };
        let (first, last) = mcfg.map(|m| (m.1, m.2)).unwrap_or((0, 255));
        if mcfg.is_none() {
            d.notes.push(String::from("no MCFG table: config space read through ports 0xcf8/0xcfc"));
        }
        for b in first..=last {
            for dv in 0..32u8 {
                for f in 0..8u8 {
                    let cfg = read_cfg(b, dv, f);
                    let Some(p) = PciFunction::from_config(b, dv, f, &cfg) else {
                        if f == 0 {
                            break;
                        }
                        continue;
                    };
                    d.pci.push(p);
                    if f == 0 && p.header_type & 0x80 == 0 {
                        break;
                    }
                }
            }
        }
        // usb controllers: port counts from their capability registers (memory bars only, decoding on)
        for p in d.pci.iter().filter(|p| p.class >> 8 == 0x0c03) {
            let cfg = read_cfg(p.bus, p.dev, p.func);
            let r32 = |o: usize| u32::from_le_bytes(cfg[o..o + 4].try_into().unwrap());
            let kind = hwdump::usb_kind(p.class as u8);
            let (cmd, bar0) = (r32(4) as u16, r32(0x10));
            let base = if bar0 & 6 == 4 { (bar0 as u64 & !0xf) | (r32(0x14) as u64) << 32 } else { bar0 as u64 & !0xf };
            let mut c = UsbController { pci: (p.bus, p.dev, p.func), kind, ports: None, protocols: Vec::new() };
            if bar0 & 1 == 0 && base != 0 && cmd & 2 != 0 {
                let rd = |o: u32| unsafe { core::ptr::read_volatile((base + o as u64) as *const u32) };
                match kind {
                    "xhci" => {
                        c.ports = Some(rd(4) >> 24);
                        c.protocols = usbmap::xhci_protocols(rd(0x10) >> 16, &mut |o| rd(o));
                    }
                    "ehci" => c.ports = Some(rd(4) & 0xf),
                    "ohci" => c.ports = Some(rd(0x48) & 0xff),
                    _ => {}
                }
            }
            d.usb_controllers.push(c);
        }
        // usb devices the firmware enumerated: one usb io handle per interface
        let handles = boot::find_handles::<UsbIo>().unwrap_or_default();
        d.notes.push(alloc::format!(
            "usb: {} interfaces the firmware enumerated; firmware may skip devices it has no driver for, so a missing device is not proof",
            handles.len()
        ));
        for h in handles {
            let params = boot::OpenProtocolParams { handle: h, agent: boot::image_handle(), controller: None };
            let Ok(mut io) = (unsafe { boot::open_protocol::<UsbIo>(params, boot::OpenProtocolAttributes::GetProtocol) }) else {
                continue;
            };
            let Ok(dp) = (unsafe { boot::open_protocol::<DevicePath>(params, boot::OpenProtocolAttributes::GetProtocol) }) else {
                continue;
            };
            let raw: Vec<u8> = dp.node_iter().flat_map(|n| {
                let p = n as *const _ as *const u8;
                let len = n.length() as usize;
                unsafe { core::slice::from_raw_parts(p, len) }.to_vec()
            }).collect();
            let Some((ports, _)) = hwdump::usb_ports_from_device_path(&raw) else { continue };
            let Some(controller) = pci_address(&dp) else { continue };
            let (Ok(dd), Ok(id)) = (io.device_descriptor(), io.interface_descriptor()) else { continue };
            let iface = UsbInterface {
                number: id.interface_number,
                class: id.interface_class,
                subclass: id.interface_subclass,
                protocol: id.interface_protocol,
            };
            let known = d.usb.iter().any(|u| u.controller == controller && u.ports == ports);
            let mut dev = UsbDevice {
                controller,
                ports,
                vendor: dd.id_vendor,
                product: dd.id_product,
                bcd_device: dd.bcd_device,
                bcd_usb: dd.bcd_usb,
                class: dd.device_class,
                subclass: dd.device_subclass,
                protocol: dd.device_protocol,
                ..Default::default()
            };
            // names only, never str_serial_number
            if !known {
                let lang = io.supported_languages().ok().and_then(|l| l.first().copied()).unwrap_or(0x0409);
                let mut text = |i: u8| {
                    (i != 0).then(|| io.string_descriptor(lang, i).ok().map(|s| alloc::format!("{}", &*s))).flatten()
                };
                dev.manufacturer = text(dd.str_manufacturer);
                dev.product_name = text(dd.str_product);
            }
            hwdump::add_usb_interface(&mut d.usb, dev, iface);
        }
        d.usb.sort_by(|a, b| (a.controller, &a.ports).cmp(&(b.controller, &b.ports)));
        // acpi: the xsdt's tables and the dsdt behind the fadt, headers only
        let mut tables = acpi_xsdt_tables();
        if let Some(dsdt) = acpi_aml_tables().into_iter().find(|t| t.0 == "DSDT.aml") {
            tables.push(dsdt.1);
        }
        d.acpi = hwdump::acpi_headers(&tables);
        let text = hwdump::render(&d);
        match fs.write(cstr16!("\\anathema\\hwdump.txt"), text.as_bytes()) {
            Ok(()) => alloc::format!(
                "hwdump: {} pci functions, {} usb controllers, {} usb devices, {} acpi tables in \\anathema\\hwdump.txt",
                d.pci.len(),
                d.usb_controllers.len(),
                d.usb.len(),
                d.acpi.len()
            ),
            Err(e) => alloc::format!("hwdump: not saved: {}", e),
        }
    }

    // every \anathema\acpi\*.aml on the boot volume joins the firmware's tables, in name order: machine-specific
    // SSDTs (a device macos wants, a rename) without a loader change. returns what it did, for the boot log.
    fn add_file_acpi_tables(fs: &mut FileSystem) -> String {
        let (tables, mut note) = tables_to_add(&mut EspDir { fs, dir: "\\anathema\\acpi" });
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

    /// The raw device path of `handle`, with its end node (at most 1 KiB).
    fn raw_device_path(handle: uefi::Handle) -> Option<Vec<u8>> {
        use uefi::proto::device_path::DevicePath;
        let params = boot::OpenProtocolParams { handle, agent: boot::image_handle(), controller: None };
        let dp = unsafe { boot::open_protocol::<DevicePath>(params, boot::OpenProtocolAttributes::GetProtocol) }.ok()?;
        // the protocol interface is the first node; copy nodes up to the end node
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
        Some(raw)
    }

    /// Every graphics output of the firmware in its order, with its handle.
    fn firmware_screens() -> (Vec<uefi::Handle>, Vec<screens::Output>) {
        use uefi::proto::console::gop::{GraphicsOutput, PixelFormat};
        use uefi::Identify;
        let mut found = (Vec::new(), Vec::new());
        let Ok(handles) = boot::locate_handle_buffer(boot::SearchType::ByProtocol(&GraphicsOutput::GUID)) else { return found };
        for &handle in handles.iter() {
            let params = || boot::OpenProtocolParams { handle, agent: boot::image_handle(), controller: None };
            let Ok(mut gop) = (unsafe { boot::open_protocol::<GraphicsOutput>(params(), boot::OpenProtocolAttributes::GetProtocol) }) else {
                continue;
            };
            let info = gop.current_mode_info();
            let (width, height) = info.resolution();
            let (fb, fb_len) = if info.pixel_format() == PixelFormat::BltOnly {
                (0, 0)
            } else {
                let mut f = gop.frame_buffer();
                (f.as_mut_ptr() as u64, f.size() as u64)
            };
            let monitor = unsafe { boot::open_protocol::<EdidActive>(params(), boot::OpenProtocolAttributes::GetProtocol) }
                .ok()
                .map(|e| e.size >= 128 && !e.edid.is_null());
            found.0.push(handle);
            found.1.push(screens::Output {
                path: raw_device_path(handle),
                width,
                height,
                stride: info.stride(),
                format: alloc::format!("{:?}", info.pixel_format()),
                fb,
                fb_len,
                monitor,
            });
        }
        found
    }

    /// The device tree node of the drive the loader was started from, if macOS should call it built-in; else why not.
    fn builtin_drive(args: &str) -> Result<Vec<u8>, &'static str> {
        use anathema_xboot::builtin;
        use uefi::proto::media::block::BlockIO;
        if !builtin::wanted(args) {
            return Err("anxinternal=0 is set");
        }
        let own = protocol::<uefi::proto::loaded_image::LoadedImage>(boot::image_handle()).and_then(|i| i.device());
        let own = own.map(path_bytes).unwrap_or_default();
        let drive = twin::drive_path(&own).0;
        let mut parts = Vec::new();
        for h in boot::find_handles::<BlockIO>().unwrap_or_default() {
            let path = path_bytes(h);
            // only its own drive is read
            if let Some(io) = protocol::<BlockIO>(h).filter(|io| twin::drive_path(&path).0 == drive && io.media().is_media_present()) {
                let apfs = twin::identify("start drive", &mut Partition(io), &mut String::new()).is_some();
                parts.push((path, apfs));
            }
        }
        let pci = boot::find_handles::<PciIoLocation>().unwrap_or_default();
        let function = |path: &[u8]| protocol::<PciIoLocation>(*pci.iter().find(|&&h| path_bytes(h) == path)?);
        let place = builtin::choose(&own, &parts, |bridge| {
            let mut pio = function(bridge)?;
            let me: *mut PciIoLocation = &mut *pio;
            builtin::port(|offset| {
                let mut v = 0u32;
                unsafe { ((*me).pci_read)(me, 2, offset as u32, 1, &mut v) }.is_success().then_some(v)
            })
        })?;
        let (root_bus, ..) = function(&place.first).and_then(|mut f| pci_location(&mut f)).ok_or("its PCI address is unknown")?;
        Ok(anathema_xboot::dt::start_drive_node(root_bus, &place.hops))
    }

    // the machine's uuid (IOPlatformUUID): the board's, else one made once and kept in NVRAM. It used to be random at
    // every boot, which gave the user a new data-protection keychain folder and a new key bag at every login
    fn platform_uuid() -> [u8; 16] {
        use anathema_xboot::platform_uuid::{choose, smbios_system_uuid, Source};
        use uefi::runtime::{VariableAttributes, VariableVendor};
        let vendor = VariableVendor(uefi::guid!("fcd2cebc-9dce-468e-944b-2a8ea37e48d6"));
        let name = cstr16!("AnathemaPlatformUUID");
        let mut buf = [0u8; 16];
        let saved = uefi::runtime::get_variable(name, &vendor, &mut buf).ok().map(|(v, _)| &*v);
        let (sa, sb) = (random64(), random64());
        let mut fresh = [0u8; 16];
        fresh[..8].copy_from_slice(&sa.to_le_bytes());
        fresh[8..].copy_from_slice(&sb.to_le_bytes());
        let (u, src) = choose(smbios_table().and_then(smbios_system_uuid), saved, fresh);
        let how = match src {
            Source::Smbios => "smbios",
            Source::Saved => "kept in nvram",
            Source::New => match uefi::runtime::set_variable(
                name,
                &vendor,
                VariableAttributes::NON_VOLATILE | VariableAttributes::BOOTSERVICE_ACCESS,
                &u,
            ) {
                Ok(()) => "new, kept in nvram",
                Err(_) => "new, NOT kept (nvram write failed): changes at the next boot",
            },
        };
        println!("platform uuid: {}", how);
        u
    }

    fn device_tree(boot_uuid: Option<&str>, fsb_hz: u64, display_dp: Option<&[u8]>, display_extra: &[(&str, &[u8])], extra: &[Vec<u8>], identity: Option<&anathema_xboot::macid::MacId>) -> Vec<u8> {
        let seed = random_seed();
        let sysid = platform_uuid();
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
        build_device_tree_with_identity(&seed, &sysid, &cfg_tables, boot_uuid, fsb_hz, display_dp, display_extra, extra, identity)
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
            for at in xsdt_entries(xsdt) {
                let t = acpi_table(at);
                if t.starts_with(b"SSDT") {
                    aml.push(t);
                } else if t.starts_with(b"FACP") && t.len() >= 44 {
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

    unsafe fn install_kc(blob: &[u8], amfi_trace: bool) {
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
        write_amfi_standin(core::slice::from_raw_parts_mut((amfi_va - KBASE) as *mut u8, 0x1000), amfi_va);
        let mut amfi_table = amfi_va;
        // anx_amfi_trace=1: the call log goes in the plist reserve's unused tail, just below the sandbox tables, when the
        // plist leaves room for it; `amfi` then points at the log's table, which hands every call on to the stand-in
        let trace_va = SBX_VA - AMFI_TRACE_SIZE as u64;
        if amfi_trace && base_va + rd64(blob, 24) + rd64(blob, 32) <= trace_va {
            amfi_table = write_amfi_trace(
                core::slice::from_raw_parts_mut((trace_va - KBASE) as *mut u8, AMFI_TRACE_SIZE),
                trace_va,
                amfi_va,
            );
            com1("anathema-xboot: amfi trace: table at pa ");
            com1_hex(trace_va - KBASE);
            com1(", entries at pa ");
            com1_hex(trace_va - KBASE + AMFI_TRACE_ENTS_OFF as u64);
            com1("\n");
        } else if amfi_trace {
            com1("anathema-xboot: amfi trace: no room after the plist, not installed\n");
        }
        core::ptr::copy_nonoverlapping(amfi_table.to_le_bytes().as_ptr(), AMFI_GLOBAL_PA as *mut u8, 8);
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
    unsafe fn install_loadkexts(blob: &[u8], qtn_wait: i32) {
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
        // the AMFI table page follows the runtime stub's (install_kext_block)
        let amfi_page = core::slice::from_raw_parts_mut((CP_STORE_VA + 0x800).wrapping_sub(KBASE) as *mut u8, 0x1000);
        let tables = core::slice::from_raw_parts_mut(SBX_VA.wrapping_sub(KBASE) as *mut u8, 0x2000);
        write_qtn_mailbox(tables, SBX_VA, amfi_page, qtn_wait);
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

    // Optional local 128x128 grayscale boot graphic. GOP does the drawing,
    // including on displays with no directly accessible linear framebuffer.
    fn show_boot_graphic(mask: &[u8]) -> bool {
        use uefi::proto::console::gop::{BltOp, BltPixel, BltRegion, GraphicsOutput};
        const SIDE: usize = 128;
        if mask.len() != SIDE * SIDE || mask.iter().all(|&v| v == 0) {
            return false;
        }
        let Ok(handle) = boot::get_handle_for_protocol::<GraphicsOutput>() else { return false };
        let params = boot::OpenProtocolParams { handle, agent: boot::image_handle(), controller: None };
        let Ok(mut gop) = (unsafe {
            boot::open_protocol::<GraphicsOutput>(params, boot::OpenProtocolAttributes::GetProtocol)
        }) else { return false };
        let (w, h) = gop.current_mode_info().resolution();
        if w < SIDE || h < SIDE { return false; }
        let pixels: Vec<_> = mask.iter().map(|&v| BltPixel::new(v, v, v)).collect();
        gop.blt(BltOp::VideoFill {
            color: BltPixel::new(0, 0, 0), dest: (0, 0), dims: (w, h),
        }).is_ok() && gop.blt(BltOp::BufferToVideo {
            buffer: &pixels, src: BltRegion::Full,
            dest: ((w - SIDE) / 2, (h - SIDE) / 2), dims: (SIDE, SIDE),
        }).is_ok()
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

    unsafe fn install_amd_cpuid_spoof(told: (u8, u8)) {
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
            told,
        ) {
            com1(match told {
                HASWELL => "anathema-xboot: cpuid spoofed to haswell\n",
                WESTMERE => "anathema-xboot: no avx, cpuid spoofed to westmere\n",
                _ => "anathema-xboot: no avx2, cpuid spoofed to sandy bridge\n",
            });
        } else {
            com1("anathema-xboot: cpuid spoof site bytes differ, not patched\n");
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

    /// QEMU fw_cfg's selector and data ports; only used after fwcfg::qemu_signs said yes
    struct FwCfgPorts;
    impl fwcfg::Ports for FwCfgPorts {
        fn select(&mut self, key: u16) {
            unsafe { asm!("out dx, ax", in("dx") fwcfg::SELECTOR_PORT, in("ax") key, options(nomem, nostack)) };
        }
        fn read_byte(&mut self) -> u8 {
            let v: u8;
            unsafe { asm!("in al, dx", out("al") v, in("dx") fwcfg::DATA_PORT, options(nomem, nostack)) };
            v
        }
    }

    /// CPUID vendor signatures at 0x40000000 and 0x40000100 (KVM moves its own there when it also offers Hyper-V's)
    fn hv_vendors() -> [[u8; 12]; 2] {
        [0x4000_0000u32, 0x4000_0100].map(|leaf| {
            let r = core::arch::x86_64::__cpuid(leaf);
            let mut v = [0u8; 12];
            v[..4].copy_from_slice(&r.ebx.to_le_bytes());
            v[4..8].copy_from_slice(&r.ecx.to_le_bytes());
            v[8..].copy_from_slice(&r.edx.to_le_bytes());
            v
        })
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
        tsc: Vec<u8>,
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

    fn cpu_brand() -> String {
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
        String::from_utf8_lossy(&brand).trim_matches(char::from(0)).trim().into()
    }

    fn cpu_summary() -> String {
        #[allow(unused_unsafe)]
        let __cpuid = |leaf: u32| unsafe { core::arch::x86_64::__cpuid(leaf) };
        let brand = cpu_brand();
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
    fn build_report(prev: &PrevRun, cp_status: &[&str], extra_names: &[String], reset_names: &[String]) -> String {
        let mut r = String::new();
        let rd32 = |o: u64| u32::from_le_bytes(prev.hdr[o as usize..o as usize + 4].try_into().unwrap());
        let _ = writeln!(r, "# Anathema boot report");
        let _ = writeln!(r, "Written by anathema-xboot {} at the start after the run it describes.", env!("CARGO_PKG_VERSION"));
        let _ = writeln!(r, "Network hardware addresses and unique IDs are replaced, lines naming device numbers are dropped.\n");
        let _ = writeln!(r, "## Machine (observed at report time)");
        let _ = writeln!(r, "cpu: {}", cpu_summary());
        let _ = writeln!(r, "firmware: {} revision {:#x}, UEFI {}", uefi::system::firmware_vendor(), uefi::system::firmware_revision(), uefi::system::uefi_revision());
        if let Ok(mm) = boot::memory_map(MemoryType::LOADER_DATA) {
            let pages: u64 = mm.entries().filter(|e| matches!(e.ty.0, 1..=7)).map(|e| e.page_count).sum();
            let _ = writeln!(r, "memory: {} MiB usable", pages * 4096 >> 20);
        }
        let _ = writeln!(r, "\n## Previous boot settings");
        match previous_context(&prev.hdr) {
            Some(note) => { let _ = writeln!(r, "{note}\n"); }
            None => r.push_str("Unavailable in the saved log header.\n\n"),
        }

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
                tsc: bytes(LOG_AREA_PA + HDR_TSC, tsc::TABLE_LEN as u64).to_vec(),
                // shortcut: msgbuf read as not wrapped (512 KB ring, a boot writes far less), upgrade if logs get longer
                msgbuf: ring_text(bytes(LOG_AREA_PA + LOG_HDR_LEN, LOG_RING_LEN), 0),
                panic: ring_text(bytes(LOG_AREA_PA + LOG_HDR_LEN + LOG_RING_LEN, LOG_PANIC_LEN), 0),
                kprintf: ring_text(bytes(LOG_AREA_PA + LOG_HDR_LEN + LOG_RING_LEN + LOG_PANIC_LEN, LOG_SERIAL_LEN), oldest),
            })
        }
    }

    /// Ends the start: `detail` to the serial port and boot.log, `stop` to the person.
    fn fail(stop: &stops::Stop, detail: &str) -> Status {
        fail_for(stop, detail, PAGE_SECONDS)
    }

    fn fail_for(stop: &stops::Stop, detail: &str, seconds: u64) -> Status {
        com1("anathema-xboot: ");
        com1(detail);
        com1("\n");
        append_log(&alloc::format!("{}", stops::Log(stop, detail)));
        stop_page(stop, detail, seconds);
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

    // the boot volume for anathema_xboot::update. raw protocol calls, because FileSystem has no real rename.
    struct Volume(Directory);

    struct BootDisk(boot::ScopedProtocol<uefi::proto::media::block::BlockIO>);

    impl BootDisk {
        fn open() -> Option<BootDisk> {
            let device = protocol::<uefi::proto::loaded_image::LoadedImage>(boot::image_handle())?.device()?;
            let mut io = protocol::<uefi::proto::media::block::BlockIO>(device)?;
            // what the firmware wrote stays before what is written here
            (io.media().block_size() == 512 && !io.media().is_read_only() && io.flush_blocks().is_ok()).then_some(BootDisk(io))
        }
        fn buffer(&self, len: usize) -> Result<uefi::mem::AlignedBuffer, String> {
            uefi::mem::AlignedBuffer::from_size_align(len, self.0.media().io_align().max(1) as usize).map_err(|_| "no memory".into())
        }
    }

    impl anathema_fat::Disk for BootDisk {
        fn read(&mut self, at: u64, into: &mut [u8]) -> Result<(), String> {
            let mut buf = self.buffer(into.len())?;
            let data = unsafe { core::slice::from_raw_parts_mut(buf.ptr_mut().cast::<u8>(), into.len()) };
            data.fill(0);
            let id = self.0.media().media_id();
            self.0.read_blocks(id, at / 512, data).map_err(|e| alloc::format!("{}", e.status()))?;
            into.copy_from_slice(data);
            Ok(())
        }
        fn write(&mut self, at: u64, from: &[u8]) -> Result<(), String> {
            let mut buf = self.buffer(from.len())?;
            let data = unsafe { core::slice::from_raw_parts_mut(buf.ptr_mut().cast::<u8>(), from.len()) };
            data.copy_from_slice(from);
            let id = self.0.media().media_id();
            self.0.write_blocks(id, at / 512, data).and_then(|_| self.0.flush_blocks()).map_err(|e| alloc::format!("{}", e.status()))
        }
    }

    impl Volume {
        fn open(&mut self, path: &str, mode: FileMode) -> uefi::Result<FileHandle> {
            let name = uefi::CString16::try_from(path.replace('/', "\\").as_str()).map_err(|_| Status::INVALID_PARAMETER)?;
            self.0.open(&name, mode, FileAttribute::empty())
        }
    }

    impl anathema_xboot::update::Esp for Volume {
        fn read(&mut self, path: &str) -> Option<Vec<u8>> {
            let mut file = self.open(path, FileMode::Read).ok()?.into_regular_file()?;
            let size = file.get_boxed_info::<FileInfo>().ok()?.file_size() as usize;
            let mut data = Vec::new();
            data.try_reserve_exact(size).ok()?;
            data.resize(size, 0);
            let mut done = 0;
            while done < size {
                match file.read(&mut data[done..]) {
                    Ok(0) | Err(_) => return None,
                    Ok(n) => done += n,
                }
            }
            Some(data)
        }
        fn exists(&mut self, path: &str) -> Option<bool> {
            match self.open(path, FileMode::Read) {
                Ok(_) => Some(true),
                Err(e) if e.status() == Status::NOT_FOUND => Some(false),
                Err(_) => None,
            }
        }
        fn write(&mut self, path: &str, data: &[u8]) -> bool {
            // the same length goes over the old contents, so that a cut leaves the one or the other: the count of starts
            if !data.is_empty() && self.read(path).is_some_and(|old| old.len() == data.len()) {
                let Some(mut file) = self.open(path, FileMode::ReadWrite).ok().and_then(FileHandle::into_regular_file) else {
                    return false;
                };
                return file.write(data).is_ok() && file.flush().is_ok();
            }
            // there is no truncate: delete, then create
            if self.exists(path) != Some(false) && !self.remove(path) {
                return false;
            }
            let Some(mut file) = self.open(path, FileMode::CreateReadWrite).ok().and_then(FileHandle::into_regular_file) else {
                return false;
            };
            file.write(data).is_ok() && file.flush().is_ok()
        }
        fn remove(&mut self, path: &str) -> bool {
            self.open(path, FileMode::ReadWrite).is_ok_and(|f| f.delete().is_ok())
        }
        fn rename(&mut self, from: &str, to: &str) -> bool {
            let Ok(mut file) = self.open(from, FileMode::ReadWrite) else { return false };
            let Ok(old) = file.get_boxed_info::<FileInfo>() else { return false };
            let Ok(name) = uefi::CString16::try_from(to.rsplit('/').next().unwrap_or(to)) else { return false };
            let mut storage = alloc::vec![0u64; 128];
            let bytes = unsafe { core::slice::from_raw_parts_mut(storage.as_mut_ptr().cast::<u8>(), storage.len() * 8) };
            let Ok(info) = FileInfo::new(
                bytes,
                old.file_size(),
                old.physical_size(),
                *old.create_time(),
                *old.last_access_time(),
                *old.modification_time(),
                old.attribute(),
                &name,
            ) else {
                return false;
            };
            file.set_info(info).is_ok() && file.flush().is_ok()
        }
        fn disk(&mut self) -> Option<alloc::boxed::Box<dyn anathema_fat::Disk + '_>> {
            Some(alloc::boxed::Box::new(BootDisk::open()?))
        }
    }

    // which of the two loader places the firmware started, for the update helper
    fn started_from() -> Option<&'static str> {
        use uefi::proto::device_path::media::FilePath;
        let image = protocol::<uefi::proto::loaded_image::LoadedImage>(boot::image_handle())?;
        let mut path = String::new();
        for node in image.file_path()?.node_iter() {
            let Ok(file) = <&FilePath>::try_from(node) else { continue };
            let name: Vec<u16> = file.path_name().to_vec();
            path.push('/');
            path.extend(char::decode_utf16(name.into_iter().take_while(|&c| c != 0)).filter_map(Result::ok));
        }
        anathema_xboot::update::place_of(&path)
    }

    fn on_boot_volume(f: impl FnOnce(&mut Volume) -> anathema_xboot::update::Outcome) -> anathema_xboot::update::Outcome {
        let volume = boot::get_image_file_system(boot::image_handle()).and_then(|mut fs| fs.open_volume().map(|v| (fs, v)));
        let Ok((_protocol, root)) = volume else { return anathema_xboot::update::Outcome::Nothing };
        f(&mut Volume(root))
    }

    // a system update that never reached macos is undone here, before anything is read from the boot volume.
    fn check_update(note: &mut String) -> anathema_xboot::update::Outcome {
        on_boot_volume(|v| anathema_xboot::update::check(v, note))
    }

    const UPDATE_LOG: &str = "anathema/update.log";

    // the kext collection has no whole list of system programs: back to the collection from before the last update when
    // it is still here and has one, else stop and say how to get a good one. The kernel is not started either way.
    fn unusable_list(fault: trustlist::Fault, trial: bool) -> Status {
        use anathema_xboot::update::{undo_damaged, Esp, Outcome};
        if trial {
            let detail = alloc::format!("the test kext collection is not started: its list of system programs {fault}. The next start uses the installed one.");
            return fail_for(&stops::TEST_FILES, &detail, 30);
        }
        let mut note = String::new();
        let done = on_boot_volume(|v| {
            let done = undo_damaged(v, trustlist::can_replace, &mut note);
            if !note.is_empty() {
                let mut log = v.read(UPDATE_LOG).filter(|l| l.len() <= 16 * 1024).unwrap_or_default();
                log.extend_from_slice(note.as_bytes());
                v.write(UPDATE_LOG, &log);
            }
            done
        });
        print!("{}", note);
        com1(&note);
        if done == Outcome::RolledBack {
            println!("\nThe files macOS starts from were damaged, so the version from before the last\nupdate is being put back.");
            boot::stall(core::time::Duration::from_secs(5));
            // boot.log first: take_back's writes have to be the last ones, also when only some of them succeed
            let mut detail = trustlist::stop_message(fault);
            append_log(&alloc::format!("{}", stops::Log(&stops::START_FILES, &detail)));
            let mut why = String::new();
            if take_back(&mut why) {
                uefi::runtime::reset(uefi::runtime::ResetType::COLD, Status::SUCCESS, None);
            }
            com1(&why);
            com1("anathema-xboot: ");
            com1(&detail);
            com1("\n");
            detail.push('\n');
            detail.push_str(&why);
            stop_page(&stops::START_FILES, &detail, PAGE_SECONDS);
            return Status::LOAD_ERROR;
        }
        fail(&stops::START_FILES, &trustlist::stop_message(fault))
    }

    fn take_back(why: &mut String) -> bool {
        with_volume(|v| anathema_xboot::update::take_back(v, why))
    }

    // run() has the volume open and lets nobody else have it
    fn with_volume(f: impl FnOnce(&mut Volume) -> bool) -> bool {
        let device = protocol::<uefi::proto::loaded_image::LoadedImage>(boot::image_handle()).and_then(|i| i.device());
        let Some(mut fs) = device.and_then(protocol::<uefi::proto::media::fs::SimpleFileSystem>) else { return false };
        fs.open_volume().is_ok_and(|root| f(&mut Volume(root)))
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
        com1(anathema_xboot::update::TWO_PLACES);
        let prev = previous_run();
        let prev_log = prev.as_ref().map(|p| p.raw_log()).unwrap_or_default();
        println!("previous kernel log: {} bytes", prev_log.len());

        // before anything here can restart or turn off the PC: the start after this one goes through the start menu
        let next = crate::boot_next::ask_for_the_menu();
        let mut update_note = String::new();
        if with_volume(|v| anathema_xboot::update::mend(v, &mut update_note)) {
            print!("{}", update_note);
            com1(&update_note);
            uefi::runtime::reset(uefi::runtime::ResetType::COLD, Status::SUCCESS, None);
        }
        let update = check_update(&mut update_note);
        let fs_proto = match boot::get_image_file_system(boot::image_handle()) {
            Ok(p) => p,
            Err(_) => return fail(&stops::UNREADABLE, "cannot open the boot file system"),
        };
        let mut fs = FileSystem::new(fs_proto);
        // Stay on the filesystem that loaded us. The UEFI filesystem writer flushes
        // each checkpoint. Never switch to a raw disk (but for the last
        // writes before a reset, see take_back and mend) or write after ExitBootServices.
        let paths = [
            cstr16!("\\anathema\\early0.log"),
            cstr16!("\\anathema\\early1.log"),
            cstr16!("\\anathema\\early2.log"),
        ];
        let mut early = if fs.try_exists(cstr16!("\\anathema\\xbootlog")).unwrap_or(false) {
            let files = paths.map(|path| fs.read(path).unwrap_or_default());
            Some(anathema_xboot::early::Journal::new(files.each_ref().map(Vec::as_slice)))
        } else {
            None
        };
        macro_rules! checkpoint {
            ($($arg:tt)*) => {
                if let Some(journal) = &mut early {
                    if !journal.checkpoint(format_args!($($arg)*), |i, bytes| fs.write(paths[i], bytes).is_ok()) {
                        println!("early log: checkpoint write failed");
                    }
                }
            };
        }
        checkpoint!("ESP open; previous trail: {}; previous kernel log: {} bytes", prev_trail, prev_log.len());
        if fs.read(cstr16!("\\anathema\\next.txt")).ok().as_deref() != Some(next.as_bytes()) {
            let _ = fs.write(cstr16!("\\anathema\\next.txt"), next.as_bytes());
        }
        let note: &[u8] = b"no kernel log from a previous run found in RAM\n";
        let _ = fs.write(
            cstr16!("\\anathema\\kernel-prev.log"),
            if prev_log.is_empty() { note } else { &prev_log[..] },
        );
        // after kernel-prev.log, so a roll back keeps the failed boot's last log
        if !update_note.is_empty() {
            print!("{}", update_note);
            com1(&update_note);
            let mut log = fs.read(cstr16!("\\anathema\\update.log")).unwrap_or_default();
            if log.len() > 16 * 1024 {
                log.clear();
            }
            log.extend_from_slice(update_note.as_bytes());
            let _ = fs.write(cstr16!("\\anathema\\update.log"), &log);
        }
        if update == anathema_xboot::update::Outcome::RolledBack {
            let mut said = "";
            with_volume(|v| {
                said = anathema_xboot::update::on_screen(v);
                true
            });
            println!("\n{said}");
            boot::stall(core::time::Duration::from_secs(5));
            let mut why = String::new();
            if take_back(&mut why) {
                uefi::runtime::reset(uefi::runtime::ResetType::COLD, Status::SUCCESS, None);
            }
            print!("{}", why);
            com1(&why);
        }
        // switch the machine off: macos cannot (its shutdown ends in the _halt_all_cpus reset hook, no acpi s5).
        // a) \anathema\xpoweroff: deleted first, so a failed delete never turns into a power-off on every start;
        // b) the last run was a shutdown: halt_all_cpus(reboot = 0) set HDR_HALT (only its reset hook does), no panic.
        // Right after kernel-prev.log is saved and before anything else reads the ESP.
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
            boot::stall(core::time::Duration::from_micros(2_000_000));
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
        // before the kernel is read, so the dump is there even when this pc cannot boot any further
        if fs.try_exists(cstr16!("\\anathema\\xhwdump")).unwrap_or(false) {
            let line = hw_dump(&mut fs);
            println!("{}", line);
            com1(&line);
            com1("\n");
            checkpoint!("{}", line);
        }
        // after the power-off above, as early as possible: drives behind a usb hub take a moment to show up, and the
        // check comes later, see check_copies below. The arguments of a test boot count too; take_try still has them.
        let twin_args = fs.read(cstr16!("\\anathema\\xargs-try.txt")).or_else(|_| fs.read(cstr16!("\\anathema\\xargs.txt")));
        let twin_choice = twin::choice(&String::from_utf8_lossy(&twin_args.unwrap_or_default()));
        let mut copies_note = String::from("copies: not checked, anxtwin=0 is set\n");
        if twin_choice != twin::Choice::Off {
            checkpoint!("connecting the controllers that can have drives");
            let own = protocol::<uefi::proto::loaded_image::LoadedImage>(boot::image_handle()).and_then(|i| i.device());
            let own = own.map(path_bytes).unwrap_or_default();
            copies_note = connect_drives(&mut fs);
            // the firmware may have replaced the boot volume's handle: open it again, by its path if need be
            drop(fs);
            let again = boot::get_image_file_system(boot::image_handle()).ok().or_else(|| {
                let same = |h: &uefi::Handle| !own.is_empty() && path_bytes(*h) == own;
                let h = boot::find_handles::<uefi::proto::media::fs::SimpleFileSystem>().ok()?.into_iter().find(same)?;
                boot::open_protocol_exclusive(h).ok()
            });
            let Some(again) = again else { return fail(&stops::UNREADABLE, "the boot file system is gone after connecting the drives") };
            fs = FileSystem::new(again);
        }
        if let Ok(d) = fs.read(cstr16!("\\anathema\\xcpu.txt")) {
            let needed = String::from_utf8_lossy(&d);
            let ecx = core::arch::x86_64::__cpuid(1).ecx;
            let missing = anathema_xboot::missing_cpu_features(&needed, ecx);
            if !missing.is_empty() {
                let detail = alloc::format!("this system needs processor features this PC does not have. It was built for a processor with: {}. This one lacks: {}", needed.trim(), missing.join(" "));
                return fail(&stops::PROCESSOR, &detail);
            }
        }
        checkpoint!("reading kernel");
        let kernel_file: Vec<u8> = match fs.read(cstr16!("\\anathema\\xkernel")) {
            Ok(d) => d,
            Err(_) => return fail(&stops::UNREADABLE, "cannot read \\anathema\\xkernel"),
        };
        let mut try_note = String::new();
        let kc_try = take_try(&mut fs, cstr16!("\\anathema\\xkc-try.bin"), cstr16!("\\anathema\\xkc-tried.bin"), &mut try_note);
        let args_try = take_try(&mut fs, cstr16!("\\anathema\\xargs-try.txt"), cstr16!("\\anathema\\xargs-tried.txt"), &mut try_note);
        if !try_note.is_empty() {
            println!("{}", try_note.trim_end());
        }
        // drivers somebody added: a collection of their own beside xkc.bin (added.rs). A test boot's file goes before them
        let mut added = None;
        if kc_try.is_none() {
            let mut note = String::new();
            with_volume(|v| {
                added = anathema_xboot::added::choose(v, trustlist::can_replace, &mut note);
                added.is_some()
            });
            if !note.is_empty() {
                print!("{}", note);
                com1(&note);
                try_note.push_str(&note);
            }
        }
        let added_trial = added.as_ref().is_some_and(|a| a.kind == anathema_xboot::added::Kind::Trial);
        let (trial_args, trial_kc) = (args_try.is_some(), kc_try.is_some() || added_trial);
        let test_boot = trial_args || trial_kc;
        // a driver that panics at every start is left out once (panicloop.rs)
        let left_out = {
            let panic = prev.as_ref().map(|p| String::from_utf8_lossy(&p.panic));
            let usual = !test_boot && update == anathema_xboot::update::Outcome::Nothing;
            let (mut note, mut out) = (String::new(), Default::default());
            with_volume(|v| {
                out = anathema_xboot::panicloop::check(v, panic.as_deref(), usual, &mut note);
                true
            });
            print!("{}", note);
            com1(&note);
            try_note.push_str(&note);
            if out.any() {
                println!("\n{}\n", out.on_screen());
                boot::stall(core::time::Duration::from_secs(5));
            }
            out
        };
        checkpoint!("kernel read: {} bytes; trial args: {}; trial kexts: {}", kernel_file.len(), trial_args, trial_kc);
        let args: String = match args_try.map(Ok).unwrap_or_else(|| fs.read(cstr16!("\\anathema\\xargs.txt"))) {
            Ok(d) => String::from_utf8_lossy(&d).trim().into(),
            Err(_) => String::from(DEFAULT_ARGS),
        };
        // the kernel can't see the hypervisor bit (xmark's cpuid cave clears it), so it would keep its bare-metal
        // 0.5 s lock and TLB-shootdown timeouts in a VM and panic whenever the host holds up a vcpu that long
        #[allow(unused_unsafe)]
        let hypervisor = unsafe { core::arch::x86_64::__cpuid(1) }.ecx & (1 << 31) != 0;
        let (args, serial_note) = with_serial_log(&args, com1_present(), hypervisor);
        if let Some(note) = serial_note {
            println!("{}", note);
        }
        let args = with_vm_lock_timeout(&args, hypervisor);
        if hypervisor {
            println!("hypervisor: kernel lock and tlb shootdown timeouts at the kernel's own vm value (slto_us)");
        }
        // Anthem's -fw_cfg opt/anthem/scanout=1: its display can show direct-scanout blobs, tell the framebuffer kext.
        // The cpuid vendor leaves are only meaningful with the hypervisor bit, so they are read only then.
        let fwcfg_probe = if hypervisor
            && fwcfg::qemu_signs(true, &hv_vendors(), acpi_find(b"FACP").and_then(|t| t.get(10..16)))
        {
            fwcfg::probe_file(&mut FwCfgPorts, fwcfg::SCANOUT_FILE, fwcfg::SCANOUT_MAX)
        } else {
            fwcfg::Probe::NotQemu
        };
        let (args, fwcfg_note) = fwcfg::with_scanout_arg(&args, &fwcfg_probe);
        println!("{}", fwcfg_note);
        let args = anathema_xboot::update::with_started_arg(&args, started_from());
        let args = anathema_xboot::added::with_arg(&args, added.as_ref());
        let nvidia = acpi_find(b"MCFG").and_then(xhci::mcfg_segment0).is_some_and(|(ecam, first, last)| unsafe { rebar::nvidia_display(ecam, first, last) });
        let args = {
            let with = rebar::with_card_stacks(&args, nvidia);
            if with != args {
                println!("nvidia display card: kernel_stack_pages=8 added to the command line");
            }
            with
        };
        let args = left_out.with_args(&args);
        // a graphics card that the firmware put above 4 GiB and that has no room below: macOS may leave it there
        let mut pci64_note = String::from("pci64: no MCFG, not checked");
        // BARs too large for macOS: address, size
        let mut too_large_bars: Vec<(u64, u64)> = Vec::new();
        let args = match acpi_find(b"MCFG").and_then(xhci::mcfg_segment0) {
            Some((ecam, first, last)) => {
                let survey = pci64::survey(&mut EcamPci { ecam, first }, first, last);
                too_large_bars.extend(survey.too_large.iter().map(|b| (b.2, b.3)));
                let (ram_end, reserved) = memory_below_4g();
                let ecam = (ecam, ecam + ((last - first) as u64 + 1 << 20) - 1);
                let (args, note) = pci64::with_places_above_4g(&args, &survey, ram_end, &reserved, ecam);
                pci64_note = note;
                for (at, bar, base, size) in survey.too_large {
                    pci64_note += &alloc::format!("\npci64: {:02x}:{:02x}.{} BAR{} at {:#x} stays {} MiB", at.0, at.1, at.2, bar, base, size >> 20);
                }
                args
            }
            None => args,
        };
        let want_csr_internal = args.split_whitespace().any(|a| a == "anx_apple_internal=1");
        let want_f16c_patches = f16c_patches(&args);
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
        let leaf1_eax = core::arch::x86_64::__cpuid(1).eax;
        // an intel cpu the kernel's cpuid_set_cpufamily does not map (tiger lake and newer) is spoofed to haswell and
        // takes the same msr patches as the known ones
        let intel_unknown = !is_amd && intel_needs_cpuid_spoof(leaf1_eax);
        let amd_set_asked = fs.read(cstr16!("\\anathema\\xpatch-amd")).is_ok()
            || fs.read(cstr16!("\\anathema\\xpatch-spoof")).is_ok();
        let want_amd_patch = is_amd || intel_takes_msr_patches(leaf1_eax, amd_set_asked);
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
        // low-power intel processors have no register with the core count: it comes from cpuid
        let low_power = !is_amd && intel_low_power(leaf1_eax);
        let args = if low_power { anathema_xboot::irq::with_lapic_dont_panic(&args) } else { args };
        let mut dyn_patches = match topo.as_ref() {
            Some(t) => amd_topology_patches(t),
            None if !intel_unknown => Vec::new(),
            None => {
                let cpu = read_intel_cpu(leaf1_eax);
                let t = intel_topology(&cpu);
                println!("intel cpu: {} threads, {} on this core, hybrid={}, {:?} in the MADT: topology {:?}", cpu.threads, cpu.per_core, cpu.hybrid, cpu.listed, t);
                match t {
                    IntelTopology::Kernel if low_power => core_count_patches(cpu.threads / cpu.per_core.max(1), cpu.threads),
                    IntelTopology::Kernel => Vec::new(),
                    IntelTopology::Flat => amd_topology_patches(&AmdTopology::FLAT),
                }
            }
        };
        if let Some(t) = topo {
            println!(
                "amd cpu detected: {} cores, {} threads, {} threads per last level cache",
                t.cores, t.threads, t.llc_threads
            );
        }
        let want_intel_spoof = intel_unknown;
        let spoof = {
            use core::arch::x86_64::{__cpuid, __cpuid_count};
            spoof_model(__cpuid(1).ecx, if __cpuid(0).eax >= 7 { __cpuid_count(7, 0).ebx } else { 0 })
        };
        {
            let (family, model) = cpuid_family_model(leaf1_eax);
            println!(
                "cpu: family {:#x} model {:#x} (leaf1 eax {:#x}), amd={}, amd patches={}{}",
                family, model, leaf1_eax, is_amd, want_amd_patch,
                match want_intel_spoof {
                    true if spoof == WESTMERE => ", unknown to the kernel and no avx: spoofing westmere",
                    true if spoof == HASWELL => ", unknown to the kernel: spoofing haswell",
                    true => ", unknown to the kernel and no avx2: spoofing sandy bridge",
                    false => "",
                }
            );
        }
        // tsc speed in units of the 100 MHz bus, measured against the firmware timer: the kernel's tsc_init
        // reads it from MSR_PLATFORM_INFO, which qemu leaves at zero and amd cpus don't have
        let cpuid = |leaf| {
            let there = leaf <= core::arch::x86_64::__cpuid(0).eax;
            there.then(|| core::arch::x86_64::__cpuid_count(leaf, 0)).map_or((0, 0, 0), |l| (l.eax, l.ebx, l.ecx))
        };
        let hypervisor = core::arch::x86_64::__cpuid(1).ecx >> 31 == 1;
        let speed = clock::measure(
            &mut PcTimers(acpi_find(b"FACP").and_then(clock::pm_timer_port)),
            clock::stated(hypervisor, cpuid(0x15), cpuid(0x16).0),
        );
        // COM1 as well: the only line that shows a wrong measurement after the fact
        let line = alloc::format!(
            "tsc: {} kHz by {}, {} of {} looks agree, {} kHz by the firmware's wait",
            speed.ticks / 100,
            match speed.by {
                clock::By::PmTimer => "the pm timer",
                clock::By::Cpuid => "cpuid",
                clock::By::Stall => "the firmware's wait alone",
            },
            speed.agreed, speed.windows, speed.stall / 100
        );
        println!("{}", line);
        com1(&alloc::format!("anathema-xboot: {}\n", line));
        let tsc_100ms = speed.ticks;
        let hv_leaf = |leaf| core::arch::x86_64::__cpuid(leaf).eax;
        let tsc_100ms = match tsc_hz_by_hypervisor(core::arch::x86_64::__cpuid(1).ecx, hv_leaf(0x4000_0000), hv_leaf(0x4000_0010)) {
            Some(hz) => {
                // COM1 as well: the only line that shows a wrong measurement after the fact
                com1(&alloc::format!("anathema-xboot: tsc {} kHz by the hypervisor, {} kHz measured\n", hz / 1000, tsc_100ms / 100));
                hz / 10
            }
            None => tsc_100ms,
        };
        if !is_amd {
            let max = core::arch::x86_64::__cpuid(0).eax;
            let l15 = core::arch::x86_64::__cpuid_count(0x15, 0);
            if let Some(p) = tsc_leaf15_patch(leaf1_eax, max, l15.eax, l15.ebx, tsc_100ms * 10) {
                println!("tsc: cpuid leaf 0x15 is empty (highest leaf {:#x}), the kernel gets the measured speed", max);
                dyn_patches.push(p);
            }
        }
        let tsc_ratio: u32 = if want_tsc_patch || want_amd_patch || true {
            let r = tsc_ratio_from_delta(tsc_100ms);
            println!("tsc: about {} MHz, ratio {}", tsc_100ms / 100_000, r);
            r
        } else {
            0
        };
        // the kernel converts every apic timer deadline with FSBFrequency; amd krackan's apic timer runs at about
        // 24 MHz, so with 100 MHz each timer fired about four times late
        let (fsb_hz, tsc_ratio) = match unsafe { lapic_timer_hz(tsc_100ms * 10) } {
            Some(hz) if tsc_ratio != 0 => {
                let (bus, r) = bus_for_lapic(tsc_100ms * 10, hz);
                println!("apic timer: {} kHz, passed as FSBFrequency {} Hz with tsc ratio {}", hz / 1000, bus, r);
                (bus, r)
            }
            _ => (100_000_000, tsc_ratio),
        };
        // the kext collection's file: \anathema\xkc.bin, or XBOOT_KC_FILE at build time (a gpu test build loads its own)
        let kc_name = uefi::CString16::try_from(option_env!("XBOOT_KC_FILE").unwrap_or("\\anathema\\xkc.bin"))
            .unwrap_or_else(|_| uefi::CString16::try_from("\\anathema\\xkc.bin").unwrap());
        let kc_path: &uefi::CStr16 = &kc_name;
        let added_used = added.is_some();
        let mut kext_blob: Vec<u8> = kc_try.or(added.map(|a| a.data)).or_else(|| fs.read(kc_path).ok()).unwrap_or_default();
        // an install's own list of system programs, whole: without it macOS would hang at the login window
        let without_list = args.split_whitespace().any(|a| a == trustlist::NO_LIST_ARG);
        let mut trust_list = trustlist::check(&kext_blob, without_list);
        if trust_list.is_err() && !trial_kc && !added_used {
            // one more read, should only the first have gone wrong
            if let Ok(again) = fs.read(kc_path) {
                let second = trustlist::check(&again, without_list);
                if second.is_ok() {
                    println!("trust list: damaged in the first read of the kext collection, whole in the second");
                    trust_list = second;
                    kext_blob = again;
                }
            }
        }
        match trust_list {
            Ok(trustlist::List::Good(n)) => println!("trust list: {} programs, checksum ok", n),
            Ok(trustlist::List::LeftOut) => {
                println!("trust list: empty, started anyway ({}): no program counts as part of the system", trustlist::NO_LIST_ARG);
                com1("anathema-xboot: trust list: empty, started anyway (anx_no_trust_list=1): no program counts as part of the system\n");
            }
            Ok(trustlist::List::NotRead) => {}
            Err(fault) => {
                drop(fs);
                return unusable_list(fault, trial_kc);
            }
        }
        let mut kext_note = String::new();
        if want_amd_patch {
            // iopcifamily probeBusGated: never turn on pcie 10-bit tags, amd_vanilla needs this on b550/x570
            let hits = patch_pci_10bit_tags(&mut kext_blob);
            if hits == 1 {
                kext_note.push_str("amd: pci 10-bit tags disabled\n");
            } else {
                let _ = writeln!(kext_note, "amd: pci 10-bit tag site found {} times, not patched", hits);
            }
        }
        let hits = patch_analytics_hub(&mut kext_blob);
        if hits != 1 {
            println!("analytics hub site found {} times, not patched: it will fill the kernel log", hits);
        }
        // xhcis with a single interrupt vector only signal interrupter 0, where apple's driver expects transfer
        // events on interrupters 1-7: make the driver use the INTx pin, which ORs all interrupters
        let mut vectors = Vec::new();
        if let Some((ecam, first, last)) = acpi_find(b"MCFG").and_then(xhci::mcfg_segment0) {
            for (b, d, f, cfg) in unsafe { xhci::functions(ecam, first, last) } {
                let n = xhci::msi_vectors(cfg);
                let _ = writeln!(kext_note, "xhci {:02x}:{:02x}.{}: {} msi vector(s)", b, d, f, n);
                vectors.push(n);
            }
        }
        if vectors.contains(&1) && !xhci::intx_wanted(&vectors) {
            kext_note.push_str("xhci: another xhci has more msi vectors, AppleUSBXHCIPCI keeps msi\n");
        }
        if xhci::intx_wanted(&vectors) {
            let hits = patch_xhci_intx(&mut kext_blob);
            if hits == 1 {
                kext_note.push_str("xhci: single msi vector, AppleUSBXHCIPCI takes intx\n");
            } else {
                let _ = writeln!(kext_note, "xhci: single msi vector, but the AppleUSBXHCIPCI sites matched {} times, not patched: usb will take seconds per transfer", hits);
            }
        }
        print!("{}", kext_note);
        let xkc = parse_xkc_header(&kext_blob);
        // misaligned sse accesses of programs (ssealign.rs): only if the collection has the kext that carries them out
        let sse_cave = anathema_xboot::ssealign::find_handler(&kext_blob).and_then(anathema_xboot::ssealign::cave);
        checkpoint!("kext collection: {} bytes; header recognized: {}", kext_blob.len(), xkc.is_some());
        let have_kext = xkc.is_some();
        let cp_blob: Vec<u8> = fs.read(cstr16!("\\anathema\\xcp.bin")).unwrap_or_default();
        let cp2_blob: Vec<u8> = fs.read(cstr16!("\\anathema\\xcp2.bin")).unwrap_or_default();
        let cp3_blob: Vec<u8> = fs.read(cstr16!("\\anathema\\xcp3.bin")).unwrap_or_default();
        let mark_blob: Vec<u8> = fs.read(cstr16!("\\anathema\\xmark.bin")).unwrap_or_default();
        // the AMFI interface: the loader's table refuses everything; AnathemaAMFI installs its own (the rules) when it
        // starts, before anything asks
        let amfi_why = match amfi_pairing(&kext_blob, have_kext) {
            Ok(why) => why,
            Err(why) => return fail(&stops::MISMATCH, why),
        };
        println!("amfi interface: {}", amfi_why);
        com1("anathema-xboot: amfi interface: ");
        com1(amfi_why);
        com1("\n");
        let qtn_wait = qtn_wait_ms(&kext_blob, &args);
        println!("launchd waits up to {} ms for AnathemaAMFI's policies", qtn_wait);
        match sandbox_pairing(&kext_blob, have_kext, &cp3_blob) {
            Ok(why) => {
                println!("sandbox policy: {}", why);
                com1("anathema-xboot: sandbox policy: ");
                com1(why);
                com1("\n");
            }
            Err(why) => return fail(&stops::MISMATCH, why),
        }
        // diagnostic: log every call the kernel makes through the AMFI interface (tools/amfi_trace.c); no answer changes
        let amfi_trace = args.split_whitespace().any(|a| a == "anx_amfi_trace=1");
        let kern = match parse_kernel(&kernel_file) {
            Ok(k) => k,
            Err(e) => return fail(&stops::DAMAGED, e),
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
        checkpoint!("kernel parsed: {} segments; patches left out: {}", kern.segs.len(), skip_n);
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
                if HDR_TRAMPS + (tramps.len() + t.len()) as u64 > HDR_TSC {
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
                Some(t) if idx < MAX_CHECKPOINTS && HDR_TRAMPS + (tramps.len() + t.len()) as u64 <= HDR_TSC => {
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
        let mut tsc_sites: Vec<(u64, Vec<u8>, Vec<u8>)> = Vec::new();
        for (j, &(pa, _)) in stops.iter().filter(|s| s.1 == b'R').enumerate() {
            let tramp_pa = LOG_AREA_PA + HDR_TRAMPS + tramps.len() as u64;
            // halt_all_cpus(boolean_t reboot): note a shutdown (reboot = 0) before the reset, the next start powers off
            let mut t = if report_hook_names.get(j) == Some(&"_halt_all_cpus") {
                anathema_xboot::report::halt_flag(tramp_pa, LOG_AREA_PA)
            } else {
                Vec::new()
            };
            t.extend(reset_tramp(tramp_pa + t.len() as u64, (j + 1) as u8, LOG_AREA_PA));
            if HDR_TRAMPS + (tramps.len() + t.len()) as u64 > HDR_TSC {
                println!("stop: no room for reset hook {}", j + 1);
                continue;
            }
            tramps.extend(t);
            r_sites.push((pa, checkpoint_site(pa, 5, tramp_pa)));
        }
        // processors whose time stamp counters differ: hooks in the kernel's own start of each (tsc.rs). anxtsc=0 leaves
        // them out.
        let mut tsc_note = prev.as_ref().map(|p| tsc::describe(&p.tsc)).unwrap_or_default();
        if args.split_whitespace().any(|a| a == "anxtsc=0") {
            tsc_note.push_str("tsc: no hooks (anxtsc=0)\n");
        } else {
            let len = tramps.len().next_multiple_of(64);
            let pa = LOG_AREA_PA + HDR_TRAMPS + len as u64;
            let at: Vec<Option<(u64, &[u8])>> = find_symbols(&kernel_file, &tsc::SITES)
                .into_iter()
                .map(|va| va.and_then(|v| v.checked_sub(KBASE)).and_then(|pa| Some((pa, file_bytes(pa, 16)?))))
                .collect();
            let boot_apic = core::arch::x86_64::__cpuid(1).ebx >> 24;
            let made = match at[..] {
                [Some(a), Some(b)] => tsc::build(pa, [a, b], tsc_100ms * 20, boot_apic, KBASE + LOG_AREA_PA + HDR_TSC),
                _ => None,
            };
            match made {
                Some((code, sites)) if HDR_TRAMPS + (len + code.len()) as u64 <= HDR_TSC => {
                    tramps.resize(len, 0xcc);
                    tramps.extend(code);
                    for ((pa, first), site) in at.iter().flatten().zip(sites) {
                        tsc_sites.push((*pa, first[..site.len()].to_vec(), site));
                    }
                }
                _ => tsc_note.push_str("tsc: no hooks (symbol, first instructions or room)\n"),
            }
        }
        // the shared page stays writable while its address becomes public (commpage.rs). anxcommpage=0 leaves the hook out.
        let mut commpage_site: Option<(u64, Vec<u8>, Vec<u8>)> = None;
        let mut commpage_note = "commpage: no hook (symbol, first instructions or room)\n";
        if args.split_whitespace().any(|a| a == "anxcommpage=0") {
            commpage_note = "commpage: no hook (anxcommpage=0)\n";
        } else {
            let tramp_pa = LOG_AREA_PA + HDR_TRAMPS + tramps.len() as u64;
            let at: Option<Vec<u64>> =
                find_symbols(&kernel_file, &commpage::SYMBOLS).into_iter().map(|va| va.and_then(|v| v.checked_sub(KBASE))).collect();
            if let Some(pa) = at.and_then(|v| <[u64; 6]>::try_from(v).ok()) {
                let made = file_bytes(pa[0], 16).and_then(|first| Some((first, commpage::build(tramp_pa, first, pa)?)));
                if let Some((first, (code, site))) = made {
                    if HDR_TRAMPS + (tramps.len() + code.len()) as u64 <= HDR_TSC {
                        tramps.extend(code);
                        commpage_site = Some((pa[0], first[..site.len()].to_vec(), site));
                        commpage_note = "commpage: stays writable while its address becomes public\n";
                    }
                }
            }
        }
        let probe = |stage: u8| {
            if stage == stop_stage {
                loop {
                    core::hint::spin_loop();
                }
            }
        };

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
        checkpoint!("checking USB controllers; report checkpoints prepared: {}", cp_sites.len());
        let mut usb_maps: Vec<(u32, Vec<usbmap::MapPort>)> = Vec::new();
        let fw_aml = acpi_aml_tables();
        // on real hardware keep a copy of the firmware's AML for later analysis. never in \anathema\acpi: what is there
        // is added to the firmware's tables, and the stick may start another PC next
        if core::arch::x86_64::__cpuid(1).ecx >> 31 & 1 == 0 {
            for l in save_firmware_tables(&mut EspDir { fs: &mut fs, dir: "\\anathema\\firmware-acpi" }, &fw_aml) {
                println!("acpi dump: {}", l);
                usb_log.push(alloc::format!("acpi dump: {}", l));
            }
        }
        // the firmware's own variables, only if asked for: what is in them and what is left out, see fwvars.rs
        if fs.read(cstr16!("\\anathema\\xfwvars")).is_ok() {
            let l = save_firmware_variables(&mut EspDir { fs: &mut fs, dir: "\\anathema\\firmware-acpi" }, &fw_aml);
            println!("{}", l);
            usb_log.push(l);
        }
        if fs.read(cstr16!("\\anathema\\no-usb-map")).is_ok() {
            println!("usb map: skipped, \\anathema\\no-usb-map exists");
            usb_log.push(String::from("usb map: skipped by marker"));
        } else if let Some((ecam, first, last)) = acpi_find(b"MCFG").and_then(xhci::mcfg_segment0) {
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
                if bar0 & 1 != 0 || base == 0 || cmd & 2 == 0 {
                    say(&alloc::format!("no usable bar0 (bar {:#x}, command {:#06x}), skipped", bar0, cmd));
                    continue;
                }
                let rd = |o: u64| unsafe { core::ptr::read_volatile((base + o) as *const u32) };
                let max_ports = rd(4) >> 24;
                let xecp = rd(0x10) >> 16;
                let protos = usbmap::xhci_protocols(xecp, &mut |o| rd(o as u64));
                let ranges: Vec<String> =
                    protos.iter().map(|r| alloc::format!("usb{} {}+{}", r.major, r.first, r.count)).collect();
                say(&alloc::format!("MaxPorts {}, protocols [{}]", max_ports, ranges.join(", ")));
                // PORTSC of port n is at the operational registers + 0x400 + 0x10 * (n - 1); bit 0: something is connected
                let op = (rd(0) & 0xff) as u64;
                let in_use: Vec<u8> =
                    (1..=max_ports.min(255)).filter(|&n| rd(op + 0x400 + 0x10 * (n as u64 - 1)) & 1 != 0).map(|n| n as u8).collect();
                say(&alloc::format!("ports in use: {}", if in_use.is_empty() { String::from("none") } else { usbmap::fmt_ports(&in_use) }));
                let (vendor, device) = (u16::from_le_bytes([cfg[0], cfg[1]]), u16::from_le_bytes([cfg[2], cfg[3]]));
                // the handoff routes these ports to xhci only later: what is on a port the firmware still gives to ehci
                // is not seen as in use here
                if xhci::is_intel_pch_xhci(vendor, device) {
                    let r = |o: usize| u32::from_le_bytes(cfg[o..o + 4].try_into().unwrap());
                    say(&alloc::format!(
                        "{:04x}:{:04x} routing now: XUSB2PR {:#x} of {:#x}, USB3_PSSEN {:#x} of {:#x}",
                        vendor, device, r(0xd0), r(0xd4), r(0xd8), r(0xdc)
                    ));
                }
                let acpi = if b == first { usbmap::acpi_ports(&tables, (d as u32) << 16 | f as u32) } else { Vec::new() };
                say(&alloc::format!("{} ACPI port node(s)", acpi.len()));
                let keep = keep_text.as_deref().and_then(|t| usbmap::parse_keep_list(t, b, d, f, vendor, device));
                if let Some(k) = keep.as_ref() {
                    let nums: Vec<u8> = k.iter().map(|p| p.port).collect();
                    let typed: Vec<String> =
                        k.iter().filter_map(|p| p.connector.map(|c| alloc::format!("{}={}", p.port, c))).collect();
                    say(&alloc::format!("override from usbmap.txt: {} {}", usbmap::fmt_ports(&nums), typed.join(",")));
                }
                match usbmap::select_ports(&protos, &acpi, keep.as_deref(), &in_use, &mut say) {
                    Some(ports) => usb_maps.push(((b as u32) << 16 | (d as u32) << 8 | f as u32, ports)),
                    None => say("no change"),
                }
            }
        } else {
            println!("usb map: no MCFG, skipped");
            usb_log.push(String::from("usb map: no MCFG, skipped"));
        }
        let usb_extra: Vec<Vec<u8>> = if usb_maps.is_empty() { Vec::new() } else { alloc::vec![usb_map_node(&usb_maps)] };
        let acpi_note = add_file_acpi_tables(&mut fs);
        // one choice for both the picture and the card that is called the boot display
        let (screen_handles, screen_list) = firmware_screens();
        let screen = screens::choose(&screen_list);
        let screens_note = screens::describe(&screen_list, screen);
        print!("{}", screens_note);
        let display_dp = screens::display_path(&screen_list, screen);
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
        // \anathema\xmacid: the generated hardware identity the installer makes only when asked to (off by default,
        // behind a warning); without it macOS sees the honest values. A file that does not parse is ignored whole.
        let identity = fs.read(cstr16!("\\anathema\\xmacid")).ok().and_then(|d| {
            let id = core::str::from_utf8(&d).ok().and_then(anathema_xboot::macid::MacId::parse);
            println!("identity: {}", match &id {
                Some(i) => alloc::format!("generated, model {}", i.model.id),
                None => String::from("\\anathema\\xmacid is malformed, ignored"),
            });
            id
        });
        let dt = device_tree(boot_uuid_arg(&args), fsb_hz, display_dp.as_deref(), &display_extra, &usb_extra, identity.as_ref());
        // \anathema\xnosleep: the tree gets /defaults/sleep-disabled and the kernel refuses to sleep. Without an _S3
        // (Modern Standby laptops have S0ix only) that is not needed: AnathemaACPIPlatform tells macOS so, which then
        // goes no further than its dark state, display off and everything else on. After the loader's own ACPI tables are in.
        let force_nosleep = fs.read(cstr16!("\\anathema\\xnosleep")).is_ok();
        let s3 = aml_tables().map(|t| anathema_xboot::acpi::aml_names_s3(&t));
        let sleep_note = alloc::format!("sleep: {}\n", match (force_nosleep, s3) {
            (true, _) => "\\anathema\\xnosleep: /defaults/sleep-disabled = 1",
            (false, Some(false)) => "no _S3 in the DSDT/SSDTs, macOS only turns the display off",
            (false, Some(true)) => "firmware has _S3, sleep left to macOS",
            (false, None) => "no DSDT found, sleep left to macOS",
        });
        println!("{}", sleep_note.trim_end());
        let mut dt = dt;
        let drive_note = match builtin_drive(&args) {
            Ok(node) => {
                anathema_xboot::dt::add_child(&mut dt, node);
                String::from("start drive: built-in for macOS\n")
            }
            Err(why) => alloc::format!("start drive: left as macOS sees it, {why}\n"),
        };
        print!("{}", drive_note);
        com1(&drive_note);
        if force_nosleep {
            anathema_xboot::dt::add_sleep_disabled(&mut dt);
        }
        // filled in once the load area is known, which depends on the size of this tree (see s3.rs)
        let want_s3 = !force_nosleep && s3 != Some(false);
        let s3_node_at = dt.len();
        if want_s3 {
            anathema_xboot::dt::add_child(&mut dt, anathema_xboot::s3::s3_node(0, &[]));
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
            return fail(&stops::NO_ROOM, "the kernel file buffer overlaps the load area");
        }
        if have_kext {
            let k_lo = kext_blob.as_ptr() as u64;
            let k_hi = k_lo + kext_blob.len() as u64;
            if k_lo < ksize_end && k_hi > kaddr {
                return fail(&stops::NO_ROOM, "the kext buffer overlaps the load area");
            }
        }

        // what the firmware owns under the load area, kept for S3 (s3.rs): found here, copied after ExitBootServices
        // below. Nothing in this may stop the boot: whatever is wrong, the kernel is told not to sleep instead.
        let mut s3_regions: Vec<anathema_xboot::s3::Region> = Vec::new();
        let mut s3_note = String::from("s3: not offered\n");
        if want_s3 {
            use anathema_xboot::s3;
            let cr3: u64;
            unsafe { asm!("mov {}, cr3", out(reg) cr3, options(nomem, nostack)) };
            let found = boot::memory_map(MemoryType::LOADER_DATA).ok().map(|mm| {
                s3::firmware_ranges(mm.entries().map(|e| (e.ty.0, e.phys_start, e.page_count)), kaddr, ksize_end)
            });
            let block = s3::usable(found, |pa| unsafe { fw_page_writable(cr3, pa).is_some() }).and_then(|ranges| {
                let pages = s3::block_pages(&ranges) as usize;
                match boot::allocate_pages(AllocateType::MaxAddress(0xffff_ffff), MemoryType::RESERVED, pages) {
                    Ok(p) if p.as_ptr() as u64 >= ksize_end => Ok((p.as_ptr(), pages, ranges)),
                    _ => Err("no free memory for the copies"),
                }
            });
            match block {
                Ok((p, pages, ranges)) => {
                    let block = p as u64;
                    unsafe {
                        core::ptr::write_bytes(p, 0, pages * 4096);
                        write_identity_tables_and_gdt(core::slice::from_raw_parts_mut(p, 7 * 4096), block);
                    }
                    s3_regions = s3::layout(block, &ranges);
                    dt.truncate(s3_node_at);
                    dt.extend(s3::s3_node(block, &s3_regions));
                    s3_note = alloc::format!("s3: block {:#x}, {} pages; firmware memory under the kernel:", block, pages);
                    for r in &s3_regions {
                        let _ = write!(s3_note, " {:#x}+{:#x}", r.pa, r.len);
                    }
                    s3_note.push_str(if s3_regions.is_empty() { " none\n" } else { "\n" });
                }
                Err(why) => {
                    // the property is smaller than the node that goes, so nothing behind the tree moves
                    anathema_xboot::dt::drop_last_child(&mut dt, s3_node_at);
                    anathema_xboot::dt::add_sleep_disabled(&mut dt);
                    s3_note = alloc::format!("s3: {}: /defaults/sleep-disabled = 1\n", why);
                }
            }
            print!("{}", s3_note);
        }

        // identity map of the first 4 GB with 2 MB pages, plus a small GDT, both below 4 GB
        let table_ptr = match boot::allocate_pages(
            AllocateType::MaxAddress(0xffff_ffff),
            MemoryType::LOADER_DATA,
            7,
        ) {
            Ok(p) => p.as_ptr(),
            Err(_) => return fail(&stops::NO_ROOM, "cannot allocate page tables"),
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
                Err(_) => return fail(&stops::NO_ROOM, "no low page for the handoff code"),
            }
            println!("image code at {:#x}, handoff code at {:#x}", start, TRAMP as usize);
        }
        if tables < ksize_end {
            return fail(&stops::NO_ROOM, "page tables landed inside the load area");
        }
        unsafe {
            write_identity_tables_and_gdt(core::slice::from_raw_parts_mut(table_ptr, 7 * 4096), tables);
        }
        let pml4_pa = tables;
        let gdtr_pa = tables + 6 * 4096 + 0x40;

        // boot_args staged in memory, patched with the memory map after boot services end
        let mut ba = init_boot_args(
            &args,
            dt_pa,
            dt.len() as u32,
            kaddr,
            (ksize_end - kaddr) as u32,
            KBASE + kc_pa,
            est_pa,
        );

        let mut fb_note = String::from("framebuffer: no graphics output protocol found");
        // the boot framebuffer (address, bytes): the BAR1 shrink below must not cut it off
        let mut gop_fb: Option<(u64, u64)> = None;
        checkpoint!("memory layout ready; querying graphics");
        let mut gop_note = String::new();
        // uefi framebuffer -> boot_args.Video so the kernel's console draws on the real screen
        if let Some(h) = screen.map(|i| screen_handles[i]) {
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
                // \anathema\xgop (e.g. 1440x900) switches the mode first; without that file the screen's own size is
                // taken (boot_data::choose_gop_mode). The kernel then gets the new mode's size, stride and framebuffer,
                // read below. Only a mode in the current pixel format; none found: unchanged.
                crate::size_menu::ask(&mut gop, &mut fs);
                let cur = gop.current_mode_info();
                let mut list = String::new();
                let mut pick = None;
                let mut old = None;
                let mut usable = Vec::new();
                let want = fs.read(cstr16!("\\anathema\\xgop")).ok().map(|b| anathema_xboot::boot_data::parse_gop_mode(&String::from_utf8_lossy(&b)));
                for m in gop.modes() {
                    let (mw, mh) = m.info().resolution();
                    let _ = write!(list, " {}x{}/{:?}", mw, mh, m.info().pixel_format());
                    if old.is_none() && (mw, mh) == cur.resolution() && m.info().stride() == cur.stride() && m.info().pixel_format() == cur.pixel_format() {
                        old = Some(m);
                        usable.push(((mw, mh), None));
                    } else if m.info().pixel_format() == cur.pixel_format() && cur.pixel_format() != uefi::proto::console::gop::PixelFormat::BltOnly {
                        usable.push(((mw, mh), Some(m)));
                    }
                }
                if let Some(Some(size)) = want {
                    if size != cur.resolution() {
                        pick = usable.iter().position(|u| u.0 == size && u.1.is_some()).and_then(|i| usable.swap_remove(i).1);
                    }
                }
                gop_note = alloc::format!("gop: modes{}\n", list);
                let mut chosen = None;
                if want.is_none() && cur.pixel_format() != uefi::proto::console::gop::PixelFormat::BltOnly {
                    let edid = screen_edid(h);
                    let sizes: Vec<(usize, usize)> = usable.iter().map(|u| u.0).collect();
                    let native = edid.as_deref().and_then(anathema_xboot::boot_data::edid_native);
                    let (cw, ch) = cur.resolution();
                    let _ = writeln!(gop_note, "gop: screen's own size {:?}, firmware's mode {}x{}", native, cw, ch);
                    if let Some(i) = anathema_xboot::boot_data::choose_gop_mode(&sizes, (cw, ch), edid.as_deref()) {
                        chosen = usable.swap_remove(i).1.map(|m| (sizes[i], m));
                    }
                }
                if let Some(((ww, wh), m)) = chosen {
                    let r = gop.set_mode(&m);
                    let _ = writeln!(gop_note, "gop: switched to {}x{}: set_mode {:?}", ww, wh, r.as_ref().map_err(|e| e.status()));
                    if let (Err(_), Some(o)) = (r, old.as_ref()) {
                        let _ = gop.set_mode(o);
                    }
                }
                match (want, pick) {
                    (None, _) => {}
                    (Some(None), _) => gop_note.push_str("gop: \\anathema\\xgop is not WIDTHxHEIGHT, mode unchanged\n"),
                    (Some(Some((ww, wh))), None) if (ww, wh) == cur.resolution() => {
                        let _ = writeln!(gop_note, "gop: \\anathema\\xgop {}x{}: already the mode", ww, wh);
                    }
                    (Some(Some((ww, wh))), None) => {
                        let _ = writeln!(gop_note, "gop: \\anathema\\xgop {}x{}: no such mode, unchanged", ww, wh);
                    }
                    (Some(Some((ww, wh))), Some(m)) => {
                        let r = gop.set_mode(&m);
                        let _ = writeln!(gop_note, "gop: \\anathema\\xgop {}x{}: set_mode {:?}", ww, wh, r.as_ref().map_err(|e| e.status()));
                        if let (Err(_), Some(o)) = (r, old.as_ref()) {
                            let _ = gop.set_mode(o);
                        }
                    }
                }
                print!("{}", gop_note);
                let info = gop.current_mode_info();
                let (w, hgt) = info.resolution();
                let stride = info.stride();
                let blt_only = info.pixel_format() == uefi::proto::console::gop::PixelFormat::BltOnly;
                let fb = gop_framebuffer_base(blt_only, || gop.frame_buffer().as_mut_ptr() as u64);
                if !blt_only {
                    gop_fb = Some((fb, stride as u64 * hgt as u64 * 4));
                }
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
                } else if blt_only {
                    fb_note = alloc::format!("framebuffer: {}x{} BltOnly, no direct framebuffer for kernel", w, hgt);
                    println!("{}", fb_note);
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
        let mut hw = String::new();
        for l in &usb_log {
            hw.push_str(l);
            hw.push('\n');
        }
        hw.push_str(&log_area_note);
        hw.push_str(&try_note);
        hw.push_str(&watchdog_note);
        unsafe {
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
        hw.push_str(&kext_note);
        hw.push_str(&sleep_note);
        hw.push_str(&drive_note);
        hw.push_str(&s3_note);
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
        hw.push_str(poweroff_note);
        let context = boot_context(&ba, trial_args, trial_kc);
        checkpoint!("{}; before USB handoff", fb_note);
        if let Some(p) = prev.as_ref() {
            let report = build_report(p, &cp_status, &extra_names, &reset_names);
            match fs.write(cstr16!("\\anathema\\report.txt"), report.as_bytes()) {
                Ok(()) => println!("report about the previous run: \\anathema\\report.txt ({} bytes)", report.len()),
                Err(e) => println!("could not save \\anathema\\report.txt: {:?}", e),
            }
        }
        // the last moment with the firmware's usb drivers: they lose the controllers in the handoff below
        if twin_choice != twin::Choice::Off {
            checkpoint!("looking for copies of the drive");
            let checked = check_copies(&mut fs, twin_choice, tsc_100ms / 100_000, update);
            print!("{}", checked);
            com1(&checked);
            copies_note.push_str(&checked);
        }
        hw.push_str(&copies_note);
        // take the usb controllers from the firmware's smm legacy support, like OpenCore's ReleaseUsbOwnership
        let mut xhcis = xhci::Xhcis::default();
        if fs.read(cstr16!("\\anathema\\no-usb-handoff")).is_ok() {
            println!("usb handoff: skipped, \\anathema\\no-usb-handoff exists");
            hw.push_str("usb handoff: skipped by marker\n");
        } else if let Some((ecam, first, last)) = acpi_find(b"MCFG").and_then(xhci::mcfg_segment0) {
            let t0 = unsafe { core::arch::x86_64::_rdtsc() };
            let mut note = |s: &str| {
                println!("{}", s);
                com1("usb handoff: ");
                com1(s);
                com1("\n");
                hw.push_str("usb handoff: ");
                hw.push_str(s);
                hw.push('\n');
            };
            let reset = xhci::reset_request(&args);
            xhcis = unsafe {
                xhci::usb_handoff(ecam, first, last, reset, &|us| boot::stall(core::time::Duration::from_micros(us as u64)), &mut note)
            };
            note(match reset {
                xhci::Reset::All => "reset after boot services: on (anxusbreset=1)",
                xhci::Reset::One(_) if xhcis.bases().is_empty() => "reset after boot services: no matching xHCI, skipped",
                xhci::Reset::One(_) => "reset after boot services: selected xHCI only",
                xhci::Reset::Off => "reset after boot services: off",
            });
            let t1 = unsafe { core::arch::x86_64::_rdtsc() };
            let line = alloc::format!("done in about {} ms", (t1 - t0) / (tsc_100ms / 100));
            note(&line);
        } else {
            println!("usb handoff: no MCFG, skipped");
            hw.push_str("usb handoff: no MCFG, skipped\n");
        }
        // display cards with a BAR over 256 MiB (resizable BAR on): macOS's PCI configurator takes none over 1 GiB and
        // places all below 4 GiB, so it is shrunk to 256 MiB at the same address (rebar.rs). Last thing before the
        // hand-over: the firmware's boot screen is up and stays where it is. anxrebar=0 leaves the BARs as they are.
        {
            let mut note = |s: &str| {
                println!("{}", s);
                com1(s);
                com1("\n");
                hw.push_str(s);
                hw.push('\n');
            };
            note(&pci64_note);
            if args.split_whitespace().any(|a| a == "anxrebar=0") {
                note("rebar: off (anxrebar=0), display cards left as the firmware set them");
            } else if let Some((ecam, first, last)) = acpi_find(b"MCFG").and_then(xhci::mcfg_segment0) {
                let cards = unsafe { rebar::displays(ecam, first, last) };
                if cards.is_empty() {
                    note("rebar: no display card");
                }
                for (b, d, f, at) in cards {
                    let mut c = unsafe { rebar::Ecam::new(at) };
                    let id = c.read32(0);
                    let name = alloc::format!("rebar {:02x}:{:02x}.{} {:04x}:{:04x}", b, d, f, id & 0xffff, id >> 16);
                    let Some(entries) = rebar::entries(&mut c) else {
                        note(&alloc::format!("{}: no resizable BAR capability, left alone", name));
                        continue;
                    };
                    for e in entries {
                        // no timer callback may touch the card (the console draws through this BAR) while its decode
                        // is off; nothing in shrink allocates or calls the firmware
                        let outcome = {
                            let _tpl = unsafe { boot::raise_tpl(boot::Tpl::HIGH_LEVEL) };
                            rebar::shrink(&mut c, e, gop_fb)
                        };
                        note(&alloc::format!("{}: {}", name, rebar::describe(e.bar, &outcome)));
                        if let Some(size) = outcome.stays().filter(|_| outcome.too_large()) {
                            too_large_bars.push((rebar::bar_base(&mut c, e.bar), size));
                        }
                    }
                }
            } else {
                note("rebar: no MCFG, display cards not checked");
            }
        }
        // nothing to be done here, so at least say it while the screen still works
        let too_large_card = rebar::hold_picture(&too_large_bars, gop_fb);
        if too_large_card {
            println!("\nThe graphics card has a memory window (BAR) over 1 GiB, which macOS cannot use.");
            println!("The picture will probably stand still in a moment. Turn Resize BAR (Smart Access Memory) off");
            println!("in the PC's firmware setup, then start again.\n");
            com1("rebar: a card's bar stays over 1 GiB, macOS will lose the picture\n");
        } else if !too_large_bars.is_empty() {
            com1("rebar: a card's bar stays over 1 GiB, but the picture is not in it\n");
        }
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
        if !tsc_sites.is_empty() {
            tsc_note.push_str(if log_area {
                "tsc: each processor compares its counter as the kernel starts it; the next start logs what they found\n"
            } else {
                "tsc: no hooks (no log area)\n"
            });
        }
        if commpage_site.is_some() && !log_area {
            commpage_note = "commpage: no hook (no log area)\n";
        }
        tsc_note.push_str(commpage_note);
        print!("{}", tsc_note);
        com1(&tsc_note);
        hw.push_str(&tsc_note);
        hw.push_str(&acpi_note);
        hw.push_str(&fwcfg_note);
        hw.push('\n');
        hw.push_str(&nosmt_note);
        hw.push_str(&screens_note);
        hw.push_str(&gop_note);
        if want_pat_wc {
            let _ = writeln!(hw, "pat: \\anathema\\xpat-wc: {}", if want_amd_patch {
                "the amd fix PAT patches write PAT 0x0001010600070106 (PA6 write-combining)"
            } else {
                "no amd patches, xnu's own pat_init makes PA6 write-combining anyway"
            });
        }
        // the first two decide whether a pc without a serial port starts at all, so they are not only reported on that
        // port; without the third one macOS starts and then computes wrong numbers in silence
        for p in patches_out_of_place(&[EARLY_NMI_PATCHES, KPRINTF_PATCHES, want_f16c_patches], file_bytes) {
            println!("this kernel is not the one the loader knows, left out: {}", p.why);
            let _ = writeln!(hw, "patch does not fit this kernel: {}", p.why);
        }
        // read here, masked after exit_boot_services (no MADT: no I/O APIC to touch)
        let ioapics = acpi_find(b"APIC").map(anathema_xboot::irq::madt_ioapics).unwrap_or_default();
        let irq_note = intc::state(&ioapics, acpi_find(b"FACP"));
        hw.push_str(&irq_note);     // not on the screen: more than 100 lines on some boards
        let blog = alloc::format!(
            "anathema-xboot boot log\nprevious boot trail: {}\nprevious kernel log: {} bytes\ncommand line: {}\n{}\n{}\npatches left out: {}\nkernel entry {:#x}\nstops (pa, J/R/P/A): {:x?} stage L{}\n{}leaving boot services next\n",
            prev_trail, prev_log.len(), args, fb_note, alloc::format!("{}\nkext collection: {}\n{}", dp_note, kc_name, igpu_note), skip_text.trim(), kern.entry_pa, stops, stop_stage, hw
        );
        let _ = fs.write(cstr16!("\\anathema\\boot.log"), blog.as_bytes());
        // the next (stable) boot overwrites boot.log; this copy keeps what the test boot did
        if test_boot {
            let _ = fs.write(cstr16!("\\anathema\\boot-try.log"), blog.as_bytes());
        }
        checkpoint!("USB handoff stage complete; leaving boot services next");
        drop(early);
        let pause = if too_large_card { 20 } else { 4 };
        println!("leaving boot services (pausing {} s)", pause);
        if !args.split_whitespace().any(|arg| arg == "-v") {
            if let Ok(mask) = fs.read(cstr16!("\\anathema\\xlogo.raw")) {
                if show_boot_graphic(&mask) {
                    // Suppress only drawing markers. Keep the kernel's Video
                    // description and serial diagnostics intact.
                    unsafe { FB_BASE = 0; }
                    com1("anathema-xboot: custom boot graphic displayed\n");
                }
            }
        }
        boot::stall(core::time::Duration::from_secs(pause));
        com1("anathema-xboot: exiting boot services\n");

        // nothing may allocate after exit_boot_services
        let kputc_cave = build_kputc_cave(
            KPUTC_CAVE_PA,
            LOG_AREA_PA + 8,
            LOG_AREA_PA + LOG_HDR_LEN + LOG_RING_LEN + LOG_PANIC_LEN,
            LOG_SERIAL_LEN,
            PE_KPUTC_PA,
        );
        // Apple T2 firmware can fail the boot-services handoff unless the target OS is
        // advertised first. This is a no-op where the protocol does not exist.
        crate::apple_set_os::set_os();
        let mmap = unsafe { boot::exit_boot_services(Some(MemoryType::LOADER_DATA)) };
        probe(1);
        // before the kernel gets the memory the firmware's usb drivers used (xhci.rs, stop_and_reset)
        for &base in xhcis.bases() {
            // not from tsc_ratio: that counts in steps of the apic timer's speed, 1 GHz in QEMU
            let ticks_per_us = tsc_100ms / 100_000;
            let state = unsafe {
                xhcis.reset_at(base, &|us| {
                    let t0 = core::arch::x86_64::_rdtsc();
                    while core::arch::x86_64::_rdtsc().wrapping_sub(t0) < us as u64 * ticks_per_us {
                        core::hint::spin_loop();
                    }
                }, &|name, value| {
                    com1("anathema-xboot: xhci after EBS ");
                    com1(name);
                    com1("=");
                    com1_hex(value as u64);
                    com1("\n");
                })
            };
            com1("anathema-xboot: xhci at ");
            com1_hex(base);
            com1(match state {
                xhci::Stopped::Reset => " stopped and reset\n",
                xhci::Stopped::Running => " does not halt, left alone\n",
                xhci::Stopped::ResetPending => " halted, its reset did not finish\n",
                xhci::Stopped::Gone => " does not answer\n",
            });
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
            let (cr0, cr4): (u64, u64);
            asm!("mov {}, cr0", out(reg) cr0, options(nomem, nostack));
            asm!("mov {}, cr4", out(reg) cr4, options(nomem, nostack));
            // with control-flow enforcement on (firmware may use it since 11th gen intel and zen 3) the processor
            // faults when cr0.wp is cleared, so that goes first. macOS sets up its own cr4
            if let Some(cr4) = cr4_without_cet(cr4) {
                asm!("mov cr4, {}", in(reg) cr4, options(nostack));
            }
            asm!("mov cr0, {}", in(reg) cr0 & !(1u64 << 16), options(nostack));
        }
        // progress bands under the magenta handoff band, for hardware without a serial port: a photo of
        // a hang shows which step after exit_boot_services did not finish
        unsafe {
            paint_band(16, 0x0000_00ff); // blue: boot services left, cr0.wp off
        }

        for r in s3_regions.iter() {
            unsafe { core::ptr::copy_nonoverlapping(r.pa as *const u8, r.firmware as *mut u8, r.len as usize) };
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
                install_kc(&kext_blob, amfi_trace);
            }
            paint_band(40, 0x00ff_ff00); // yellow: kext block installed
            if (want_amd_patch && is_amd) || want_intel_spoof {
                install_amd_cpuid_spoof(spoof);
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
            *(PLATFORM_UUID_DONE_PA as *mut u8) = 1;
            if cp_blob.len() >= 0x100 {
                install_commpage(&cp_blob);
            }
            if !cp2_blob.is_empty() {
                install_commpage_enter(&cp2_blob);
            }
            if !cp3_blob.is_empty() {
                install_loadkexts(&cp3_blob, qtn_wait);
            }
            if !mark_blob.is_empty() {
                install_markers(&mark_blob);
            }
            match &sse_cave {
                Some(cave) => {
                    use anathema_xboot::ssealign::{install, SSE_CAVE_PA, USER_TRAP_BYTES, USER_TRAP_PA};
                    let site = core::slice::from_raw_parts_mut(USER_TRAP_PA as *mut u8, USER_TRAP_BYTES.len());
                    let room = core::slice::from_raw_parts_mut(SSE_CAVE_PA as *mut u8, cave.len());
                    com1(if install(site, room, cave) {
                        "anathema-xboot: user_trap hooked for misaligned sse accesses of programs (anssealign=0 refuses them)\n"
                    } else {
                        "anathema-xboot: user_trap hook skipped (bytes differ)\n"
                    });
                }
                None => com1("anathema-xboot: no misaligned sse handler in the kext collection, user_trap not hooked\n"),
            }
            for d in anathema_xboot::zerodiv::GUARDED_DIVS {
                if skip_vas[..skip_n].contains(&d.site_va()) {
                    com1("anathema-xboot: patch left out (xskip): ");
                } else {
                    let site = core::slice::from_raw_parts_mut(d.site as *mut u8, d.expect.len());
                    let room = core::slice::from_raw_parts_mut(d.cave as *mut u8, d.code.len());
                    com1(if d.install(site, room) {
                        "anathema-xboot: patched "
                    } else {
                        "anathema-xboot: patch skipped (bytes differ): "
                    });
                }
                com1(d.why);
                com1("\n");
            }
            for pt in &dyn_patches {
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
            // the amd list stays last: the loop below finds it with lists.last()
            let lists: [&[Patch]; 12] = [
                EARLY_VM_PATCHES,
                EARLY_NMI_PATCHES,
                AMFI_STANDIN_PATCHES,
                if want_csr_internal { CSR_INTERNAL_PATCHES } else { empty },
                KEXTD_BUSY_PATCHES,
                WORK_INTERVAL_PATCHES,
                KPRINTF_PATCHES,
                want_f16c_patches,
                vm_patches(hypervisor),
                if have_kext { empty } else { NOKEXT_PATCHES },
                if low_power { LOW_POWER_PATCHES } else { empty },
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
                core::ptr::copy_nonoverlapping(context.as_ptr(), (LOG_AREA_PA as *mut u8).add(HDR_CONTEXT), context.len());
                core::ptr::copy_nonoverlapping(LOG_AREA_MAGIC.as_ptr(), LOG_AREA_PA as *mut u8, 8);
                // never (u64::MAX) unless armed: the trampoline only compares
                let deadline = match watchdog_secs {
                    Some(secs) => core::arch::x86_64::_rdtsc() + secs * tsc_100ms * 10,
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
                // both or neither: a processor that asks needs one that answers
                let same = |(pa, orig, _): &(u64, Vec<u8>, Vec<u8>)| core::slice::from_raw_parts(*pa as *const u8, orig.len()) == &orig[..];
                if tsc_sites.iter().all(same) {
                    for (pa, _, site) in tsc_sites.iter() {
                        core::ptr::copy_nonoverlapping(site.as_ptr(), *pa as *mut u8, site.len());
                    }
                    if !tsc_sites.is_empty() {
                        core::ptr::copy_nonoverlapping(tsc::MAGIC.as_ptr(), (LOG_AREA_PA + HDR_TSC) as *mut u8, tsc::MAGIC.len());
                    }
                } else {
                    com1("anathema-xboot: tsc hooks skipped (bytes differ)\n");
                }
                if let Some(s) = &commpage_site {
                    if same(s) {
                        core::ptr::copy_nonoverlapping(s.2.as_ptr(), s.0 as *mut u8, s.2.len());
                    } else {
                        com1("anathema-xboot: commpage hook skipped (bytes differ)\n");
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
        unsafe { intc::quiet(&ioapics) };
        com1("anathema-xboot: interrupt sources masked\n");
        com1("anathema-xboot: kernel copied, jumping\n");
        unsafe { paint_band(4, 0x00ff_00ff); }
        unsafe { handoff(pml4_pa, gdtr_pa, kern.entry_pa as u32, boot_args_pa as u32) }
    }
}
