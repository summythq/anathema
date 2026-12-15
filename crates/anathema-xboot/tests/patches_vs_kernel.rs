//! Checks the loader's patch tables, hook sites and caves against a real kernel, the way the loader meets them at boot.
//!
//! Set `ANATHEMA_KERNEL` to the kernel Mach-O the stick carries as `xkernel` (the KDK
//! `System/Library/Kernels/kernel` is byte-identical). Without it every test prints a note and passes, so a plain
//! `cargo test` stays offline. Set `ANATHEMA_XMARK` too to check an early-marker blob (`tools/m27/debian/xmark-273.bin`).
//! The tables in this tree are for macOS 27.3 (26C5056a); a bump to another kernel starts by running these.
//!
//!   ANATHEMA_KERNEL=.../k_26C5056a/kdk_files/System/Library/Kernels/kernel \
//!   ANATHEMA_XMARK=tools/m27/debian/xmark-273.bin cargo test -p anathema-xboot --test patches_vs_kernel

use anathema_xboot::macho::{parse_kernel, rd32, rd64, KBASE};
use anathema_xboot::patches::{
    amd_topology, amd_topology_patches, apply_dyn_patch_in_buf, apply_patch_in_buf, patch_tsc_ratio_site, Patch, PatchOutcome, AMD_CAVE_PA, AMD_PATCHES, AMFI_STANDIN_PATCHES,
    CP2_PA, CP_INIT_PA, CP_PA, CP_TEXT_INIT_PA, CSR_INTERNAL_PATCHES, DEBUG_BUF_BASE_PA, DEBUG_BUF_INIT_VA,
    EARLY_VM_PATCHES, FIXED_LOCATOR_PA, KEXTD_BUSY_PATCHES, KPUTC_CAVE_PA, KPUTC_SITE_BYTES, KPUTC_SITE_PA,
    LOAD_INIT_PA, MARKER_MAGIC, MSGBUF_PA, MSG_MAGIC, NOKEXT_PATCHES, PE_KPUTC_PA, TSC_RATIO_SITE_PA, VM_MAP_EXEC_PA,
    WORK_INTERVAL_PATCHES,
};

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
    // kernel with a kext collection (the normal case): NOKEXT_PATCHES not wanted, csr internal wanted (anxcsrint=1)
    let bad = apply_lists(
        &mut img,
        &[
            EARLY_VM_PATCHES,
            AMFI_STANDIN_PATCHES,
            CSR_INTERNAL_PATCHES,
            KEXTD_BUSY_PATCHES,
            WORK_INTERVAL_PATCHES,
            AMD_PATCHES,
        ],
    );
    // "force PENRYN" shares its site with the AMD cpuid spoof cave, which the loader writes first: it logs a skip
    let bad: Vec<_> = bad.into_iter().filter(|b| !b.contains("force PENRYN")).collect();
    assert!(bad.is_empty(), "patches that do not apply:\n{}", bad.join("\n"));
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
    disjoint(&[
        ("kprintf cave", KPUTC_CAVE_PA, KPUTC_CAVE_PA + 51),
        ("early vm stubs", 0xc4_d700, 0xc4_d800 + 197),
        ("commpage stub", CP_PA, CP_PA + cp.len() as u64),
        ("commpage enter stub", CP2_PA, CP2_PA + cp2.len() as u64),
        ("amd cpuid spoof cave", AMD_CAVE_PA, AMD_CAVE_PA + 26),
    ]);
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
    let loader = [(KPUTC_CAVE_PA, KPUTC_CAVE_PA + 51), (0xc4_d700u64, 0xc4_d800 + 197), (CP_PA, CP_PA + cp.len() as u64), (CP2_PA, CP2_PA + cp2.len() as u64), (AMD_CAVE_PA, AMD_CAVE_PA + 26)];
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
fn amfi_stub_symbols_are_functions_of_this_kernel() {
    use anathema_xboot::boot_data::AMFI_SYMS as s;
    let Some(img) = kernel_image() else { return };
    // every function the slot-0x1e8 stub calls starts with the frame prologue (push rbp; mov rbp, rsp)
    for (name, va) in [
        ("kalloc_data", s.kalloc_data),
        ("kfree_data", s.kfree_data),
        ("ubc_cs_blob_get", s.ubc_cs_blob_get),
        ("OSUnserializeXML", s.os_unserialize_xml),
        ("safeMetaCast", s.safe_meta_cast),
        ("OSDictionary::getObject", s.osdict_get_object),
    ] {
        let pa = (va - KBASE) as usize;
        assert_eq!(&img[pa..pa + 4], &[0x55, 0x48, 0x89, 0xe5], "{name} at {va:#x}");
    }
    // OSDictionary::gMetaClass is built by a static constructor at boot (zeros in the image): only check it lies in
    // the kernel, the address itself is from the KDK symbol table
    assert!(((s.osdict_metaclass - KBASE) as usize) < img.len());
    // kOSBooleanTrue is a reference: it holds the address of a variable in the kernel
    let var = u64::from_le_bytes(img[(s.os_boolean_true - KBASE) as usize..][..8].try_into().unwrap());
    assert!(var > KBASE && ((var - KBASE) as usize) < img.len(), "{var:#x}");
}
