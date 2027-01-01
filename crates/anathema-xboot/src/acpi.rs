use alloc::format;
use alloc::string::String;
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

/// The tables an XSDT lists. Some firmware leaves entries at 0; Linux and ACPICA skip those too.
pub fn xsdt_entries(xsdt: &[u8]) -> impl Iterator<Item = u64> + '_ {
    xsdt.get(36..).unwrap_or(&[]).chunks_exact(8).map(|e| u64::from_le_bytes(e.try_into().unwrap())).filter(|&a| a != 0)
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

/// How many processors the MADT lists as enabled: the kernel registers one for each.
pub fn madt_enabled_cpus(madt: &[u8]) -> Option<u32> {
    madt_without_smt(madt, 0).map(|(_, kept, _)| kept.len() as u32)
}

/// A copy of an x2APIC-only MADT in which every x2APIC entry (type 9) that fits a local APIC entry (type 0: ID below 255, UID in
/// one byte) is one, checksum redone, and how many of those are enabled. The kernel counts only type 0
/// (`acpi_count_enabled_logical_processors`); firmware that starts in x2APIC mode may list no processor that way, and
/// then the kernel panics with "max_cpus_from_firmware not yet initialized". None if nothing is to be changed or the
/// table is malformed.
pub fn madt_with_local_apics(madt: &[u8]) -> Option<(Vec<u8>, usize)> {
    let rd = |o: usize| u32::from_le_bytes(madt[o..o + 4].try_into().unwrap());
    if madt.len() < 44 || &madt[..4] != b"APIC" || rd(4) as usize != madt.len() {
        return None;
    }
    let mut t = madt[..44].to_vec();
    let mut enabled = 0;
    let mut ids = [false; 256];
    let mut uids = [false; 256];
    let mut i = 44;
    while i < madt.len() {
        let len = *madt.get(i + 1)? as usize;
        if len < 2 || i + len > madt.len() {
            return None;
        }
        // Mixed tables can describe the same CPU twice, in either order. Preserve the
        // firmware's choice even for disabled local APICs and disjoint CPU sets.
        if madt[i] == 0 || (madt[i] == 9 && len != 16) {
            return None;
        }
        if madt[i] == 9 && rd(i + 4) < 255 && rd(i + 12) < 256 {
            let id = rd(i + 4) as usize;
            let uid = rd(i + 12) as usize;
            if ids[id] || uids[uid] {
                return None;
            }
            ids[id] = true;
            uids[uid] = true;
            t.extend_from_slice(&[0, 8, madt[i + 12], madt[i + 4]]);
            t.extend_from_slice(&madt[i + 8..i + 12]);
            enabled += (rd(i + 8) & 1) as usize;
        } else {
            t.extend_from_slice(&madt[i..i + len]);
        }
        i += len;
    }
    if enabled == 0 {
        return None;
    }
    let len = t.len() as u32;
    t[4..8].copy_from_slice(&len.to_le_bytes());
    t[9] = 0;
    t[9] = acpi_sum(&t);
    Some((t, enabled))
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

/// File name the loader saves firmware AML table number `index` under (the DSDT apart, SSDTs count from 0).
pub fn saved_table_name(t: &[u8], index: usize) -> String {
    if t.starts_with(b"DSDT") {
        return String::from("DSDT.aml");
    }
    let id: String = t
        .get(16..24)
        .unwrap_or(&[])
        .iter()
        .filter(|c| c.is_ascii_alphanumeric() || **c == b'_' || **c == b'-')
        .map(|&c| c as char)
        .collect();
    format!("SSDT-{}-{}.aml", index, id)
}

/// True if `name` in \anathema\acpi is a copy of a firmware table that loaders before \anathema\firmware-acpi saved
/// there. Those must not be loaded: they repeat this PC's tables, or come from another PC or an older BIOS. Only
/// the exact name the loader gave that very table counts, so tables people add themselves (SSDT-EC.aml) still load.
pub fn is_saved_table(name: &str, t: &[u8]) -> bool {
    let Some(stem) = name.len().checked_sub(4).and_then(|n| name.get(..n)) else { return false };
    if stem.eq_ignore_ascii_case("DSDT") {
        return t.starts_with(b"DSDT");
    }
    let index = stem.split('-').nth(1).and_then(|i| i.parse().ok());
    t.starts_with(b"SSDT") && index.is_some_and(|i| saved_table_name(t, i).eq_ignore_ascii_case(name))
}

/// The files of one folder on the boot volume: UEFI's in the loader, a map in the tests.
pub trait TableDir {
    fn path(&self) -> &str;
    /// The names of the plain files, none if there is no such folder.
    fn names(&mut self) -> Vec<String>;
    fn read(&mut self, name: &str) -> Option<Vec<u8>>;
    /// Creates the folder if need be.
    fn write(&mut self, name: &str, data: &[u8]) -> Result<(), String>;
    fn remove(&mut self, name: &str) -> Result<(), String>;
}

/// Makes `dir` hold exactly this PC's tables: writes those that are missing or differ (another PC, a BIOS update),
/// removes other saved tables. Returns lines for the boot log, none if nothing changed.
pub fn save_firmware_tables(dir: &mut dyn TableDir, tables: &[(String, &[u8])]) -> Vec<String> {
    let mut log = Vec::new();
    for n in dir.names() {
        let ours = tables.iter().any(|t| t.0.eq_ignore_ascii_case(&n));
        if !ours && dir.read(&n).is_some_and(|d| is_saved_table(&n, &d)) {
            let done = dir.remove(&n).map_or_else(|e| e, |_| String::from("removed, not a table of this firmware"));
            log.push(format!("{}\\{} {}", dir.path(), n, done));
        }
    }
    for (n, t) in tables {
        if dir.read(n).is_some_and(|d| d == *t) {
            continue;
        }
        let done = dir.write(n, t).map_or_else(|e| e, |_| format!("({} bytes)", t.len()));
        log.push(format!("{}\\{} {}", dir.path(), n, done));
    }
    log
}

/// Most tables taken from files.
pub const FILE_TABLES_MAX: usize = 16;

/// The tables to add to the firmware's: every good *.aml in `dir`, in name order, without the copies of firmware tables
/// that older loaders saved there. Also a line per file for the boot log.
pub fn tables_to_add(dir: &mut dyn TableDir) -> (Vec<Vec<u8>>, String) {
    let mut names = dir.names();
    names.retain(|n| n.to_ascii_lowercase().ends_with(".aml"));
    names.sort();
    let (mut tables, mut note) = (Vec::new(), String::new());
    for n in names {
        let path = format!("{}\\{}", dir.path(), n);
        let file = dir.read(&n);
        if file.as_deref().is_some_and(|d| is_saved_table(&n, d)) {
            note.push_str(&format!("acpi: {} skipped: a firmware table an older loader saved\n", path));
            continue;
        }
        let full = tables.len() == FILE_TABLES_MAX;
        let data = file
            .ok_or("cannot read")
            .and_then(|d| if full { Err("more than 16 tables") } else { check_file_table(&d).map(|_| d) });
        match data {
            Ok(d) => {
                note.push_str(&format!(
                    "acpi: table {} from {}, {} bytes, oem {} {}\n",
                    String::from_utf8_lossy(&d[..4]),
                    path,
                    d.len(),
                    String::from_utf8_lossy(&d[10..16]),
                    String::from_utf8_lossy(&d[16..24]).trim_end_matches('\0')
                ));
                tables.push(d);
            }
            Err(why) => note.push_str(&format!("acpi: {} left out: {}\n", path, why)),
        }
    }
    (tables, note)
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

#[cfg(test)]
mod xsdt_tests {
    use super::*;

    #[test]
    fn zero_entries_of_an_xsdt_are_skipped() {
        let mut x = vec![0u8; 36];
        for a in [0x1000u64, 0, 0x2000, 0] {
            x.extend(a.to_le_bytes());
        }
        assert_eq!(xsdt_entries(&x).collect::<Vec<_>>(), [0x1000, 0x2000]);
        x.truncate(36 + 8 + 3);
        assert_eq!(xsdt_entries(&x).collect::<Vec<_>>(), [0x1000]);
        assert_eq!(xsdt_entries(&x[..36]).count() + xsdt_entries(&x[..20]).count() + xsdt_entries(&[]).count(), 0);
    }
}
