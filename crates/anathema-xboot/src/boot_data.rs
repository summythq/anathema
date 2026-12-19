use crate::macho::rd32;
use alloc::vec;
use alloc::string::String;
use alloc::vec::Vec;

pub const DEFAULT_ARGS: &str =
    "-v serial=3 debug=0x14e cpus=1 kt_fixed_zones=200 kt_var_heaps=6";
pub const AMFI_GLOBAL_PA: u64 = 0x118_0828;
/// macOS 27.3 (26C62, KDK 26C60) addresses for the AMFI stand-in's entitlement stub, from the KDK symbol table
pub const AMFI_SYMS: AmfiSyms = AmfiSyms {
    kalloc_data: 0xffffff80002848e0,
    kfree_data: 0xffffff80002850f0,
    ubc_cs_blob_get: 0xffffff8000851900,
    os_unserialize_xml: 0xffffff80009a0430,
    safe_meta_cast: 0xffffff800096c060,
    osdict_metaclass: 0xffffff8001051f08,
    osdict_get_object: 0xffffff80009731a0,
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

/// Kernel addresses the entitlement queries call (`tools/amfi_entitlement.c`), one set per kernel build.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AmfiSyms {
    /// `_kalloc_data_external`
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
}

/// The entitlement queries of the AMFI interface, `tools/amfi_entitlement.c` built by `tools/mkamfi.sh`: every answer
/// comes from the entitlements the program declares in its own (unverified) signature. The blob starts with four
/// offsets: the boolean, string and object queries, and the table of kernel addresses the loader fills in.
const AMFI_ENTITLEMENT_BLOB: &[u8] = include_bytes!("amfi_entitlement.bin");
const AMFI_ENTITLEMENT_OFF: usize = 0x830;
/// The interface slots they answer, in the order of the offsets (libkern/amfi/amfi.h, `OSEntitlementsInterface`):
/// `IOTaskHasEntitlement`, `IOCurrentTaskHasStringEntitlement`, `copyClientEntitlement` / `IOTaskGet*Entitlement`.
const AMFI_ENTITLEMENT_SLOTS: [usize; 3] = [0x1c8, 0x1d8, 0x1e8];

/// AMFI vtable slot `0x1a8` (called from `_ubc_cs_blob_add` with `rsi = &local_blob`).
/// Sets `csb_validation_category` (`+0xe0`) to `CS_VALIDATION_CATEGORY_PLATFORM` (1) and returns 0.
const AMFI_VALIDATION_CAT_SLOT: usize = 0x1a8;
const AMFI_VALIDATION_CAT_OFF: usize = 0x810;
const AMFI_VALIDATION_CAT_CODE: [u8; 18] = [
    0x48, 0x85, 0xf6, // test rsi, rsi
    0x74, 0x0a, // je +10
    0xc7, 0x86, 0xe0, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, // mov dword [rsi+0xe0], 1
    0x31, 0xc0, // xor eax, eax
    0xc3, // ret
];

/// Writes the AMFI interface stand-in (table of 256 pointers to `xor eax, eax; ret`, plus the entitlement queries and
/// the validation-category setter) into a 4 KiB page.
///
/// `ext` = the kernel addresses the queries call (`AMFI_SYMS` for 27.3); `None` gives the plain table (every slot
/// `xor eax, eax; ret`). Never hand one kernel's addresses to another: the queries then call into the void.
pub fn write_amfi_standin(buf: &mut [u8], va: u64, ext: Option<&AmfiSyms>) {
    assert!(buf.len() >= 0x1000);
    buf[..0x1000].fill(0);
    let stub_va = va + 0x800;
    let code: [u8; 3] = [0x31, 0xc0, 0xc3];
    buf[0x800..0x800 + code.len()].copy_from_slice(&code);
    for i in 0..(0x800 / 8) {
        buf[i * 8..i * 8 + 8].copy_from_slice(&stub_va.to_le_bytes());
    }
    let Some(syms) = ext else {
        return;
    };
    buf[AMFI_VALIDATION_CAT_OFF..AMFI_VALIDATION_CAT_OFF + AMFI_VALIDATION_CAT_CODE.len()]
        .copy_from_slice(&AMFI_VALIDATION_CAT_CODE);
    let cat_va = va + AMFI_VALIDATION_CAT_OFF as u64;
    buf[AMFI_VALIDATION_CAT_SLOT..AMFI_VALIDATION_CAT_SLOT + 8].copy_from_slice(&cat_va.to_le_bytes());

    let blob = &mut buf[AMFI_ENTITLEMENT_OFF..0x1000];
    blob[..AMFI_ENTITLEMENT_BLOB.len()].copy_from_slice(AMFI_ENTITLEMENT_BLOB);
    let at = rd32(blob, 12) as usize;
    let addrs = [
        syms.kalloc_data,
        syms.kfree_data,
        syms.ubc_cs_blob_get,
        syms.os_unserialize_xml,
        syms.safe_meta_cast,
        syms.osdict_metaclass,
        syms.osdict_get_object,
    ];
    for (i, a) in addrs.iter().enumerate() {
        blob[at + i * 8..at + i * 8 + 8].copy_from_slice(&a.to_le_bytes());
    }
    for (i, slot) in AMFI_ENTITLEMENT_SLOTS.into_iter().enumerate() {
        let f = va + AMFI_ENTITLEMENT_OFF as u64 + rd32(AMFI_ENTITLEMENT_BLOB, i * 4) as u64;
        buf[slot..slot + 8].copy_from_slice(&f.to_le_bytes());
    }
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

/// The loader still uses the firmware's 64-bit mapping up to handoff. Only
/// its own progress bands may use this address, never the 32-bit kernel hooks.
pub fn loader_band_base(base: u64, bytes: usize, stride: usize, height: usize, verbose: bool) -> Option<u64> {
    // Last band starts at row 52 and occupies six lines.
    let needed = stride.checked_mul(4 * 58)?;
    if base == 0 || base & 3 != 0 || stride == 0 || height < 58 || needed > bytes
        || base.checked_add(needed as u64)? > 1 << 47
        || (base >= 1 << 32 && !verbose)
    {
        return None;
    }
    Some(base)
}
