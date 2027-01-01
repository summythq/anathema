use crate::macho::rd32;
use alloc::vec;
use alloc::string::String;
use alloc::vec::Vec;

pub const DEFAULT_ARGS: &str =
    "-v serial=3 debug=0x14e kt_fixed_zones=200 kt_var_heaps=6";
pub const AMFI_GLOBAL_PA: u64 = 0x118_0828;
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

/// TSC ticks in 100 ms, from the ticks and the ACPI PM timer's readings around a stall of about that long. None
/// when there is no such timer or it does not agree with the stall within 10 %. Some have 24 bits, so only those count.
pub fn tsc_100ms_by_pm_timer(delta_ticks: u64, pm0: Option<u32>, pm1: Option<u32>) -> Option<u64> {
    const PM_100MS: u64 = 357_955; // of 3.579545 MHz
    let pm = (pm1?.wrapping_sub(pm0?) & 0xff_ffff) as u64;
    (PM_100MS * 9 / 10..=PM_100MS * 11 / 10).contains(&pm).then(|| delta_ticks * PM_100MS / pm)
}

/// Bus frequency and TSC ratio for the kernel when the local APIC timer does not run at 100 MHz (AMD Krackan:
/// about 24 MHz). XNU converts every timer deadline to APIC timer counts with the FSBFrequency it is given and
/// takes the TSC speed as FSBFrequency times the ratio, so the bus becomes the APIC timer speed, rounded so that
/// bus times ratio is the TSC speed again.
pub fn bus_for_lapic(tsc_hz: u64, lapic_hz: u64) -> (u64, u32) {
    let ratio = ((tsc_hz + lapic_hz / 2) / lapic_hz.max(1)).max(1);
    (tsc_hz / ratio, ratio as u32)
}

/// TSC speed from cpuid leaf 0x15 (EAX, EBX, ECX): the crystal's own speed times the ratio. None where the processor
/// leaves one of them out, as many do with the crystal's speed.
pub fn tsc_hz_by_leaf15(eax: u32, ebx: u32, ecx: u32) -> Option<u64> {
    (eax != 0 && ebx != 0 && ecx != 0).then(|| ecx as u64 * ebx as u64 / eax as u64)
}

/// Bus frequency for the kernel when the APIC timer gives none. XNU takes the TSC speed as this times the ratio, and
/// the ratio is whole: with a bus of 100 MHz a Core Ultra 7 165H (3072 MHz) counted as 3100, and its clock ran 0.9 %
/// slow. 100 MHz stays where it is right to 0.05 %, less than a measurement can be trusted to.
pub fn bus_for_tsc(tsc_hz: u64, ratio: u32) -> u64 {
    const BUS: u64 = 100_000_000;
    if ratio == 0 {
        return BUS;
    }
    let bus = tsc_hz / ratio as u64;
    if bus.abs_diff(BUS) <= BUS / 2000 { BUS } else { bus }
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

/// The interface slots the kernel calls (the loader's call log, anx_amfi_trace=1: no others, and none before
/// AnathemaAMFI starts): the validation category / team id hook `_ubc_cs_blob_add` calls (adjustContextWithoutMonitor),
/// and the entitlement queries (libkern/amfi/amfi.h, `OSEntitlementsInterface`): `IOTaskHasEntitlement`,
/// `IOTaskHasStringEntitlement`, `copyClientEntitlement` / `IOTaskGetEntitlement`.
pub const AMFI_SLOT_ADJUST_CONTEXT: usize = 0x1a8;
pub const AMFI_SLOT_ENT_BOOL: usize = 0x1c8;
pub const AMFI_SLOT_ENT_STRING: usize = 0x1d8;
pub const AMFI_SLOT_ENT_OBJECT: usize = 0x1e8;

/// xnu `CS_VALIDATION_CATEGORY_NONE` (osfmk/kern/cs_blobs.h): "matches no other category".
pub const CS_VALIDATION_CATEGORY_NONE: u32 = 10;

// the answers until AnathemaAMFI installs its table: no entitlement is held (1; the object query also clears *out),
// and a signature gets category NONE, never PLATFORM
const AMFI_EARLY_NO: [u8; 6] = [0xb8, 0x01, 0x00, 0x00, 0x00, 0xc3]; // mov eax, 1; ret
const AMFI_EARLY_NO_OBJECT: [u8; 18] = [
    0x48, 0x85, 0xd2, // test rdx, rdx
    0x74, 0x07, // je +7
    0x48, 0xc7, 0x02, 0x00, 0x00, 0x00, 0x00, // mov qword [rdx], 0
    0xb8, 0x01, 0x00, 0x00, 0x00, // mov eax, 1
    0xc3, // ret
];
const AMFI_EARLY_CATEGORY: [u8; 18] = [
    0x48, 0x85, 0xf6, // test rsi, rsi
    0x74, 0x0a, // je +10
    0xc7, 0x86, 0xe0, 0x00, 0x00, 0x00, 0x0a, 0x00, 0x00, 0x00, // mov dword [rsi+0xe0], 10 (csb_validation_category)
    0x31, 0xc0, // xor eax, eax
    0xc3, // ret
];
const AMFI_EARLY_NO_OFF: usize = 0x810;
const AMFI_EARLY_NO_OBJECT_OFF: usize = 0x820;
const AMFI_EARLY_CATEGORY_OFF: usize = 0x840;

/// AnathemaAMFI's log line when it installs its table (tools/m27/kext/AnathemaAMFI/amfi_iface.c). A kext collection
/// without it has an AnathemaAMFI too old to answer, and then the table below answers every query "no" for good.
pub const AMFI_TAKE_OVER_TEXT: &[u8] = b"AnathemaAMFI: takes over the AMFI interface";

/// Whether the kext collection's AnathemaAMFI installs its own AMFI interface table.
pub fn kc_takes_over_amfi(kc: &[u8]) -> bool {
    kc.windows(AMFI_TAKE_OVER_TEXT.len()).any(|w| w == AMFI_TAKE_OVER_TEXT)
}

/// What this loader says about the kext collection's AMFI side: `Ok` = the log line, `Err` = why it will not start the
/// kernel with this collection.
///
/// A collection without the takeover (built before the rules moved into AnathemaAMFI, or without AnathemaAMFI:
/// M27_AMFI_POLICY=0, a loader copied over an older install) relied on the old loader answering entitlement queries
/// from each program's own unverified signature, PLATFORM for every signature. This loader no longer carries those
/// answers, so every query would be refused for good: no desktop, and no clear reason why. Refusing here says so
/// before anything starts. Falling back to the old answers instead would silently bring back the holes the takeover
/// closes (self-signed programs claiming private entitlements, every signature PLATFORM) on a machine whose owner
/// believes it updated. No KC at all (`have_kc` false) is left alone: nothing in userspace starts then anyway.
pub fn amfi_pairing(kc: &[u8], have_kc: bool) -> Result<&'static str, &'static str> {
    if kc_takes_over_amfi(kc) {
        Ok("every query refused until AnathemaAMFI installs its table")
    } else if !have_kc {
        Ok("no kext collection: every entitlement query is refused")
    } else {
        // a loader copied by hand has no rollback: the last line says how to get back
        Err("this kext collection's AnathemaAMFI does not take over the AMFI interface (older than this loader, or \
             left out): this loader would refuse every entitlement query and macOS would not start. Install the kext \
             collection that came with this loader (\\anathema\\xkc.bin).\n\
             To start macOS again: put the previous BOOTX64.EFI back (\\EFI\\BOOT\\BOOTX64.EFI on this disk's EFI \
             partition).\n\
             Get help first: anathema.summyt.net/help\n\
             Only if nothing else helps, start from the install stick and install again. That erases the drive you choose, \
             with your files on it.")
    }
}

/// AnathemaSandbox's log line when it registers its policy (tools/m27/kext/AnathemaSandbox/sandbox.c).
pub const SANDBOX_POLICY_TEXT: &[u8] = b"AnathemaSandbox: policy \"Sandbox\"";

/// The name of the policy in Apple's Quarantine.kext, whole. (AnathemaAMFI's stand-in had another one.)
pub const QUARANTINE_POLICY_TEXT: &[u8] = b"\0Quarantine policy\0";

/// Whether the kext collection and `xcp3.bin` (`cp3`) together give macOS one "Sandbox" policy: `Ok` = the log line,
/// `Err` = why the kernel is not started. Until AnathemaSandbox the policy was a stand-in in `xcp3.bin`, which is told by
/// its placeholder ([`crate::patches::LOADKEXTS_PLACEHOLDER`]); now it is a kext. A new `xcp3.bin` beside an older
/// collection has neither: nothing answers the Sandbox calls, preferences do not start, and nothing says why.
/// AnathemaSandbox has to come with Apple's Quarantine.kext: a collection with that one missing has nobody who says which
/// program is responsible for a request, and macOS refuses every permission question without asking.
pub fn sandbox_pairing(kc: &[u8], have_kc: bool, cp3: &[u8]) -> Result<&'static str, &'static str> {
    let kext = kc.windows(SANDBOX_POLICY_TEXT.len()).any(|w| w == SANDBOX_POLICY_TEXT);
    let stand_in = cp3.windows(8).any(|w| w == crate::patches::LOADKEXTS_PLACEHOLDER.to_le_bytes());
    if kext && !kc.windows(QUARANTINE_POLICY_TEXT.len()).any(|w| w == QUARANTINE_POLICY_TEXT) {
        return Err("this kext collection has AnathemaSandbox but not Apple's Quarantine.kext: macOS would refuse every permission \
             question and could not check downloads. Install a whole kext collection (\\anathema\\xkc.bin).\n\
             To start macOS again: put the previous xkc.bin back (\\anathema\\xkc.bin on this disk's EFI partition), or \
             start from the install stick.");
    }
    match (kext, stand_in) {
        (true, false) => Ok("AnathemaSandbox in the kext collection"),
        // the kernel refuses a second policy of that name; the kext's is there first
        (true, true) => Ok("AnathemaSandbox in the kext collection (xcp3.bin is older and still brings its stand-in, copy the one that came with the collection)"),
        (false, true) => Ok("the stand-in in xcp3.bin (a kext collection from before AnathemaSandbox)"),
        (false, false) if !have_kc => Ok("no kext collection: no sandbox policy"),
        (false, false) => Err("this kext collection has no AnathemaSandbox, and this xcp3.bin no longer brings the older sandbox \
             policy: macOS would have none and would not start. Install the kext collection that came with this xcp3.bin \
             (\\anathema\\xkc.bin).\n\
             To start macOS again: put the previous xcp3.bin back (\\anathema\\xcp3.bin on this disk's EFI partition), or \
             start from the install stick."),
    }
}

/// Writes the AMFI interface table the kernel's `amfi` global points at from the start (4 KiB at `va`): 256 slots of
/// `xor eax, eax; ret`, except the four the kernel calls, which say no: no entitlement held, validation category NONE.
///
/// The kernel calls through `amfi` without checking it, so a NULL one would crash. Nothing calls it before AnathemaAMFI
/// starts (the call log), and AnathemaAMFI then installs its own table (amfi_iface.c), where the rules live
/// (amfi_rules.c: entitlements from the program's signature, the platform-only families, the category and team id
/// rules). This table only has to be safe should anything ever ask before that: it refuses.
pub fn write_amfi_standin(buf: &mut [u8], va: u64) {
    assert!(buf.len() >= 0x1000);
    buf[..0x1000].fill(0);
    let stub_va = va + 0x800;
    let code: [u8; 3] = [0x31, 0xc0, 0xc3];
    buf[0x800..0x800 + code.len()].copy_from_slice(&code);
    for i in 0..(0x800 / 8) {
        buf[i * 8..i * 8 + 8].copy_from_slice(&stub_va.to_le_bytes());
    }
    buf[AMFI_EARLY_NO_OFF..AMFI_EARLY_NO_OFF + AMFI_EARLY_NO.len()].copy_from_slice(&AMFI_EARLY_NO);
    buf[AMFI_EARLY_NO_OBJECT_OFF..AMFI_EARLY_NO_OBJECT_OFF + AMFI_EARLY_NO_OBJECT.len()].copy_from_slice(&AMFI_EARLY_NO_OBJECT);
    buf[AMFI_EARLY_CATEGORY_OFF..AMFI_EARLY_CATEGORY_OFF + AMFI_EARLY_CATEGORY.len()].copy_from_slice(&AMFI_EARLY_CATEGORY);
    for (slot, off) in [
        (AMFI_SLOT_ADJUST_CONTEXT, AMFI_EARLY_CATEGORY_OFF),
        (AMFI_SLOT_ENT_BOOL, AMFI_EARLY_NO_OFF),
        (AMFI_SLOT_ENT_STRING, AMFI_EARLY_NO_OFF),
        (AMFI_SLOT_ENT_OBJECT, AMFI_EARLY_NO_OBJECT_OFF),
    ] {
        buf[slot..slot + 8].copy_from_slice(&(va + off as u64).to_le_bytes());
    }
}

/// The AMFI interface call log (`tools/amfi_trace.c`): header at 0, thunk entry at 0x80.
const AMFI_TRACE_BLOB: &[u8] = include_bytes!("amfi_trace.bin");
/// Size of the call log region `write_amfi_trace` fills: the table `amfi` points at (0), the log's code and header
/// (0x800), one 16-byte thunk per slot (0x1000), the entries (0x2000).
pub const AMFI_TRACE_SIZE: usize = 0x4000;
pub const AMFI_TRACE_HDR_OFF: usize = 0x800;
pub const AMFI_TRACE_ENTS_OFF: usize = 0x2000;
pub const AMFI_TRACE_ENTS: usize = 256;
pub const AMFI_TRACE_MAGIC: &[u8; 16] = b"ANXAMFITRACE1\0\0\0";

/// Writes the AMFI interface call log into `buf` (`AMFI_TRACE_SIZE` bytes, kernel-executable and writable at `va`) and
/// returns the address of its table: point the kernel's `amfi` global there instead of at `table_va` (the stand-in
/// page). Every one of the 256 slots then records (slot, return address, before or after AnathemaAMFI started) and
/// jumps on to what `table_va` holds for that slot, so every answer stays the stand-in's. Diagnostic only (boot arg
/// anx_amfi_trace=1); it changes no answer.
pub fn write_amfi_trace(buf: &mut [u8], va: u64, table_va: u64) -> u64 {
    assert!(buf.len() >= AMFI_TRACE_SIZE && AMFI_TRACE_BLOB.len() <= 0x800);
    buf[..AMFI_TRACE_SIZE].fill(0);
    let h = AMFI_TRACE_HDR_OFF;
    buf[h..h + AMFI_TRACE_BLOB.len()].copy_from_slice(AMFI_TRACE_BLOB);
    assert_eq!(&buf[h..h + 16], AMFI_TRACE_MAGIC);
    buf[h + 16..h + 24].copy_from_slice(&table_va.to_le_bytes());
    buf[h + 24..h + 32].copy_from_slice(&(va + AMFI_TRACE_ENTS_OFF as u64).to_le_bytes());
    buf[h + 32..h + 36].copy_from_slice(&(AMFI_TRACE_ENTS as u32).to_le_bytes());
    let entry = va + h as u64 + 0x80;
    for i in 0..256usize {
        let t = 0x1000 + i * 16;
        let rel = (entry as i64 - (va + t as u64 + 15) as i64) as i32;
        // sub rsp, 8; push rax; mov eax, slot; jmp entry
        buf[t..t + 6].copy_from_slice(&[0x48, 0x83, 0xec, 0x08, 0x50, 0xb8]);
        buf[t + 6..t + 10].copy_from_slice(&(i as u32).to_le_bytes());
        buf[t + 10] = 0xe9;
        buf[t + 11..t + 15].copy_from_slice(&rel.to_le_bytes());
        buf[t + 15] = 0xcc;
        buf[i * 8..i * 8 + 8].copy_from_slice(&(va + t as u64).to_le_bytes());
    }
    va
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
