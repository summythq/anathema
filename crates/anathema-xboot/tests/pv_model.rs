//! Execute the loader's actual x86-64 repair against a small model of pmap memory.
//! Only three addresses change. No KDK, firmware or kernel privileges are needed.
#![cfg(all(target_arch = "x86_64", any(target_os = "linux", target_os = "macos")))]

use anathema_xboot::patches::EARLY_VM_PATCHES;

const START: u64 = 0x10000;
const PAGE: u64 = 4096;
static MAP: [u64; 7] = [PAGE, 2 * PAGE, 0, 3 * PAGE, 4 * PAGE, 5 * PAGE, 6 * PAGE];

extern "C" fn extract(pmap: u64, va: u64) -> u64 {
    if pmap != MAP.as_ptr() as u64 || va % PAGE != 0 {
        return 0;
    }
    MAP.get((va.wrapping_sub(START) / PAGE) as usize)
        .copied()
        .unwrap_or(0)
}

// The wrapper must tail-call pmap_remove_options with all of the original arguments.
extern "C" fn remove(pmap: u64, start: u64, end: u64, options: u64) -> u64 {
    u64::from(
        pmap == MAP.as_ptr() as u64
            && start == START + 8
            && end == START + 7 * PAGE
            && options == 23,
    )
}

#[test]
fn repair_keeps_managed_pages_cached_and_installs_reverse_mappings() {
    let patch = EARLY_VM_PATCHES
        .iter()
        .find(|p| p.why == "early pv repair code")
        .unwrap();
    let mut code = patch.replace.to_vec();
    // Highest tracked page, attributes and head-table pointer, at their KDK-relative offsets.
    const LAST: usize = 0x120c80 / 8;
    let mut globals = vec![0u64; LAST + 2];
    let mut attrs = [1u8, 5, 3, 4, 9, 7, 1];
    let mut heads = [[0u64; 4]; 7];
    heads[4] = [11, 12, 13, 14];
    globals[0] = heads.as_mut_ptr() as u64;
    globals[LAST] = 5;
    globals[LAST + 1] = attrs.as_mut_ptr() as u64;
    for (off, old, new) in [
        (0x21, 0xffffff80003e0ae0u64, remove as *const () as u64),
        (
            0x5c,
            0xffffff8000ff9008,
            globals.as_mut_ptr().wrapping_add(LAST) as u64,
        ),
        (0x66, 0xffffff80003dce30, extract as *const () as u64),
    ] {
        assert_eq!(code[off..off + 8], old.to_le_bytes());
        code[off..off + 8].copy_from_slice(&new.to_le_bytes());
    }

    let pmap = MAP.as_ptr() as u64;
    // SAFETY: use a private mapping for this fixed loader function only. It is writable
    // during the copy and executable only afterwards. All backing tables outlive the call.
    unsafe {
        let len = code.len();
        let p = libc::mmap(
            std::ptr::null_mut(),
            len,
            libc::PROT_READ | libc::PROT_WRITE,
            libc::MAP_ANON | libc::MAP_PRIVATE,
            -1,
            0,
        );
        assert_ne!(p, libc::MAP_FAILED);
        std::ptr::copy_nonoverlapping(code.as_ptr(), p.cast(), len);
        assert_eq!(libc::mprotect(p, len, libc::PROT_READ | libc::PROT_EXEC), 0);
        let repair: extern "C" fn(u64, u64, u64, u64) -> u64 = std::mem::transmute(p);
        assert_eq!(repair(pmap, START + 8, START + PAGE * 7, 23), 1);
        assert_eq!(libc::munmap(p, len), 0);
    }

    // Keep cache attributes, except for the existing-entry fallback. Missing physical
    // pages, the unmanaged page and the page above the inclusive limit stay untouched.
    assert_eq!(attrs, [1, 5, 3, 4, 8, 7, 1]);
    for (page, offset) in [(1, 0), (2, 1), (5, 5)] {
        let addr = heads[page].as_ptr() as u64;
        assert_eq!(heads[page], [addr, addr, START + offset * PAGE, pmap]);
    }
    assert_eq!(heads[4], [11, 12, 13, 14]);
    for page in [0, 3, 6] {
        assert_eq!(heads[page], [0; 4]);
    }
}
