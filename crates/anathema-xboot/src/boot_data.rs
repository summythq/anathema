use crate::macho::rd32;
use alloc::vec;
use alloc::vec::Vec;

pub const DEFAULT_ARGS: &str =
    "-v serial=3 debug=0x14e cpus=1 kt_fixed_zones=200 kt_var_heaps=6";
pub const AMFI_GLOBAL_PA: u64 = 0x117_d1d8;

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

/// Writes the AMFI interface stand-in (table of 256 pointers to `xor eax, eax; ret`) into a 4 KiB page.
pub fn write_amfi_standin(buf: &mut [u8], va: u64) {
    assert!(buf.len() >= 0x1000);
    buf[..0x1000].fill(0);
    let stub_va = va + 0x800;
    let code: [u8; 3] = [0x31, 0xc0, 0xc3];
    buf[0x800..0x800 + code.len()].copy_from_slice(&code);
    for i in 0..(0x800 / 8) {
        buf[i * 8..i * 8 + 8].copy_from_slice(&stub_va.to_le_bytes());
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

/// Writes UEFI GOP framebuffer parameters into `boot_args`.
///
/// Below 4 GiB the legacy `VideoV1` struct (32-bit base) is filled, as before. At or above 4 GiB (a board with
/// Resizable BAR on can put the GOP framebuffer at e.g. 0x7c_0000_0000) the newer `Video` struct is filled
/// instead: it has a 64-bit `v_baseAddr`, and xnu's `PE_init_platform` uses it whenever that field is nonzero.
/// `force_video64` (boot arg `-anxfb64`) takes that path for a low framebuffer too, to test it in a VM.
pub fn set_boot_args_video(
    ba: &mut [u8],
    fb: u64,
    stride_pixels: u32,
    width: u32,
    height: u32,
    verbose: bool,
    force_video64: bool,
) -> bool {
    if fb == 0 {
        return false;
    }
    let disp: u32 = if verbose { 2 } else { 1 };
    if fb < 0x1_0000_0000 && !force_video64 {
        if ba.len() < 1072 {
            return false;
        }
        ba[1048..1052].copy_from_slice(&(fb as u32).to_le_bytes());
        ba[1052..1056].copy_from_slice(&disp.to_le_bytes());
        ba[1056..1060].copy_from_slice(&(stride_pixels * 4).to_le_bytes());
        ba[1060..1064].copy_from_slice(&width.to_le_bytes());
        ba[1064..1068].copy_from_slice(&height.to_le_bytes());
        ba[1068..1072].copy_from_slice(&32u32.to_le_bytes());
        return true;
    }
    // Boot_Video at 1192: v_display, v_rowBytes, v_width, v_height, v_depth (u32 each), v_rotate + 3 reserved
    // bytes, 6 reserved u32, then the u64 v_baseAddr at 1240. VideoV1 stays zero.
    if ba.len() < 1248 {
        return false;
    }
    ba[1192..1240].fill(0);
    ba[1192..1196].copy_from_slice(&disp.to_le_bytes());
    ba[1196..1200].copy_from_slice(&(stride_pixels * 4).to_le_bytes());
    ba[1200..1204].copy_from_slice(&width.to_le_bytes());
    ba[1204..1208].copy_from_slice(&height.to_le_bytes());
    ba[1208..1212].copy_from_slice(&32u32.to_le_bytes());
    ba[1240..1248].copy_from_slice(&fb.to_le_bytes());
    true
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
