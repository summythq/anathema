use alloc::vec;
use alloc::vec::Vec;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AmlCpuScan {
    pub has_processor: bool,
    pub pltf_cpus: usize,
}

/// Computes the byte-sum negation checksum required by ACPI tables.
pub fn acpi_sum(b: &[u8]) -> u8 {
    0u8.wrapping_sub(b.iter().fold(0u8, |a, &x| a.wrapping_add(x)))
}

/// Low bits of a local APIC ID that number the threads of one core, from CPUID registers [eax, ebx, ecx, edx]:
/// leaf 0xB subleaf 0 when it describes the SMT level (ECX[15:8] = 1; EAX[4:0] = shift to the core ID), else AMD leaf
/// 0x8000001E (EBX[15:8] = threads per core - 1). 0: one thread per core. None: neither leaf says.
pub fn smt_id_bits(leaf_b0: Option<[u32; 4]>, leaf_8000001e: Option<[u32; 4]>) -> Option<u32> {
    if let Some([eax, ebx, ecx, _]) = leaf_b0 {
        if (ecx >> 8) & 0xff == 1 && ebx & 0xffff != 0 {
            return Some(eax & 0x1f);
        }
    }
    let threads = ((leaf_8000001e?[1] >> 8) & 0xff) + 1;
    Some(32 - (threads - 1).leading_zeros())
}

/// A copy of the MADT in which every local APIC (type 0) and x2APIC (type 9) entry whose ID has one of the low
/// `smt_bits` set (a core's second and further threads) is neither enabled nor online capable, checksum redone.
/// Also returns the IDs still enabled and the IDs turned off. None if the table is malformed.
pub fn madt_without_smt(madt: &[u8], smt_bits: u32) -> Option<(Vec<u8>, Vec<u32>, Vec<u32>)> {
    let rd = |t: &[u8], o: usize| u32::from_le_bytes(t[o..o + 4].try_into().unwrap());
    if madt.len() < 44 || &madt[..4] != b"APIC" || rd(madt, 4) as usize != madt.len() {
        return None;
    }
    let mask = 1u32.checked_shl(smt_bits).map_or(u32::MAX, |b| b - 1);
    let mut t = madt.to_vec();
    let (mut kept, mut off) = (Vec::new(), Vec::new());
    let mut i = 44;
    while i < t.len() {
        let len = *t.get(i + 1)? as usize;
        if len < 2 || i + len > t.len() {
            return None;
        }
        let entry = match (t[i], len) {
            (0, 8) => Some((t[i + 3] as u32, i + 4)),
            (9, 16) => Some((rd(&t, i + 4), i + 8)),
            _ => None,
        };
        if let Some((id, f)) = entry {
            let flags = rd(&t, f);
            if flags & 3 != 0 && id & mask != 0 {
                t[f..f + 4].copy_from_slice(&(flags & !3).to_le_bytes());
                off.push(id);
            } else if flags & 1 != 0 {
                kept.push(id);
            }
        }
        i += len;
    }
    t[9] = 0;
    t[9] = acpi_sum(&t);
    Some((t, kept, off))
}

/// Points the XSDT entry that holds `old` at `new` and redoes the checksum; false if no entry holds `old`.
pub fn xsdt_repoint(xsdt: &mut [u8], old: u64, new: u64) -> bool {
    let Some(e) = xsdt.get_mut(36..).and_then(|b| b.chunks_exact_mut(8).find(|e| u64::from_le_bytes((&**e).try_into().unwrap()) == old)) else {
        return false;
    };
    e.copy_from_slice(&new.to_le_bytes());
    xsdt[9] = 0;
    xsdt[9] = acpi_sum(xsdt);
    true
}

/// Scans an AML table (DSDT or SSDT) for legacy `Processor` opcodes and `\_SB.PLTF.C0xx` ACPI0007 CPUs.
pub fn scan_aml_for_cpus(aml: &[u8]) -> AmlCpuScan {
    if aml.len() <= 36 {
        return AmlCpuScan {
            has_processor: false,
            pltf_cpus: 0,
        };
    }
    let body = &aml[36..];
    let has_processor = body.windows(2).any(|w| w == [0x5b, 0x83]);
    let found = body.windows(8).filter(|w| *w == b"ACPI0007").count();
    let pltf_cpus = if found > 0
        && body.windows(4).any(|w| w == b"PLTF")
        && body.windows(4).any(|w| w == b"C000")
    {
        found.min(32)
    } else {
        0
    };
    AmlCpuScan {
        has_processor,
        pltf_cpus,
    }
}

/// True if one of these AML tables (DSDT, SSDTs) names `_S3_`. A conditional `Name (_S3, …)` counts too, so only
/// firmware with no S3 package anywhere (Modern Standby laptops: S0ix only) comes out false.
pub fn aml_names_s3(tables: &[&[u8]]) -> bool {
    tables.iter().any(|t| t.get(36..).is_some_and(|b| b.windows(4).any(|w| w == b"_S3_")))
}

/// Builds an ACPI SSDT declaring `Processor` aliases (`PR00`..`PRnn`) under `\_SB_` for `\_SB.PLTF.C0xx`.
pub fn build_amd_cpu_ssdt(threads: usize) -> Vec<u8> {
    let threads = threads.min(32);
    let hex = b"0123456789ABCDEF";
    let mut scope: Vec<u8> = b"\\_SB_".to_vec();
    for i in 0..threads {
        scope.extend_from_slice(&[
            0x5b,
            0x83,
            27,
            b'P',
            b'R',
            b'0' + (i / 10) as u8,
            b'0' + (i % 10) as u8,
            i as u8,
            0x10,
            0x08,
            0,
            0,
            6,
        ]);
        scope.extend_from_slice(&[0xa4, b'\\', 0x2f, 3]);
        scope.extend_from_slice(b"_SB_PLTFC0");
        scope.extend_from_slice(&[hex[i >> 4], hex[i & 15]]);
    }
    let plen = scope.len() + 2;
    let mut ssdt = vec![0u8; 36];
    ssdt[..4].copy_from_slice(b"SSDT");
    ssdt[8] = 2;
    ssdt[10..16].copy_from_slice(b"ANTHMA");
    ssdt[16..20].copy_from_slice(b"CPUR");
    ssdt[24] = 1;
    ssdt[28..32].copy_from_slice(b"ANTH");
    ssdt[32] = 1;
    ssdt.extend_from_slice(&[0x10, 0x40 | (plen & 15) as u8, (plen >> 4) as u8]);
    ssdt.extend_from_slice(&scope);
    let l = ssdt.len() as u32;
    ssdt[4..8].copy_from_slice(&l.to_le_bytes());
    ssdt[9] = acpi_sum(&ssdt);
    ssdt
}

/// Returns a copy of `xsdt` with `table_addr` appended and its length and checksum updated.
pub fn append_table_to_xsdt(xsdt: &[u8], table_addr: u64) -> Option<Vec<u8>> {
    if xsdt.len() < 36 || &xsdt[..4] != b"XSDT" {
        return None;
    }
    let mut nx = xsdt.to_vec();
    nx.extend_from_slice(&table_addr.to_le_bytes());
    let l = nx.len() as u32;
    nx[4..8].copy_from_slice(&l.to_le_bytes());
    nx[9] = 0;
    nx[9] = acpi_sum(&nx);
    Some(nx)
}

/// Updates an ACPI 2.0 RSDP's XSDT address and extended checksum in place.
pub fn update_rsdp_xsdt(rsdp: &mut [u8], new_xsdt_addr: u64) -> bool {
    if rsdp.len() < 36 || rsdp[15] < 2 {
        return false;
    }
    rsdp[24..32].copy_from_slice(&new_xsdt_addr.to_le_bytes());
    rsdp[32] = 0;
    rsdp[32] = acpi_sum(&rsdp[..36]);
    true
}

/// Largest table taken from a file on the boot volume.
pub const FILE_TABLE_MAX: usize = 0x1_0000;

/// Checks a table read from a file: a whole header whose length is the file's size, a printable signature,
/// a zero byte sum.
pub fn check_file_table(t: &[u8]) -> Result<(), &'static str> {
    if t.len() < 36 {
        return Err("shorter than a table header");
    }
    if t.len() > FILE_TABLE_MAX {
        return Err("larger than 64 KiB");
    }
    if u32::from_le_bytes(t[4..8].try_into().unwrap()) as usize != t.len() {
        return Err("length field is not the file size");
    }
    if !t[..4].iter().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit()) {
        return Err("signature is not a table name");
    }
    if acpi_sum(t) != 0 {
        return Err("bad checksum");
    }
    Ok(())
}

fn align64(n: usize) -> usize {
    (n + 63) & !63
}

/// Size of the block `xsdt_with_tables` builds.
pub fn xsdt_block_len(xsdt_len: usize, tables: &[&[u8]]) -> usize {
    tables.iter().fold(align64(xsdt_len + 8 * tables.len()), |n, t| n + align64(t.len()))
}

/// One block meant for memory at `base`: a copy of `xsdt` with an entry for each table, then the tables.
pub fn xsdt_with_tables(xsdt: &[u8], tables: &[&[u8]], base: u64) -> Option<Vec<u8>> {
    let mut nx = xsdt.to_vec();
    let mut body = Vec::new();
    let first = align64(xsdt.len() + 8 * tables.len());
    for t in tables {
        nx = append_table_to_xsdt(&nx, base + (first + body.len()) as u64)?;
        body.extend_from_slice(t);
        body.resize(align64(body.len()), 0);
    }
    nx.resize(first, 0);
    nx.extend_from_slice(&body);
    Some(nx)
}
