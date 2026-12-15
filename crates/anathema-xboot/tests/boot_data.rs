use anathema_xboot::boot_data::{
    align_up, build_fake_system_table, crc32, efi_memory_map_len, finalize_boot_args_mmap, init_boot_args, pages,
    prepare_efi_memory_map, ring_text, set_boot_args_video, tsc_ratio_from_delta, bus_for_lapic, write_amfi_standin, AmfiSyms, AMFI_SYMS,
    write_identity_tables_and_gdt, write_runtime_stub,
};
use anathema_xboot::macho::{rd32, rd64, KBASE};

#[test]
fn aligns_pages_computes_crc32_and_clamps_tsc_ratio() {
    assert_eq!(align_up(0, 4096), 0);
    assert_eq!(align_up(1, 4096), 4096);
    assert_eq!(align_up(4096, 4096), 4096);
    assert_eq!(align_up(4097, 4096), 8192);
    assert_eq!(pages(0), 0);
    assert_eq!(pages(1), 1);
    assert_eq!(pages(4096), 1);
    assert_eq!(pages(4097), 2);

    // IEEE 802.3 CRC-32 test vector
    assert_eq!(crc32(b"123456789"), 0xcbf4_3926);

    assert_eq!(tsc_ratio_from_delta(0), 8);
    assert_eq!(tsc_ratio_from_delta(240_000_000), 24);
    assert_eq!(tsc_ratio_from_delta(246_000_000), 25);
    assert_eq!(tsc_ratio_from_delta(10_000_000_000), 80);

    // krackan: 1996 MHz tsc, 24 MHz apic timer
    assert_eq!(bus_for_lapic(1_996_251_000, 24_000_000), (24_051_216, 83));
    // qemu/kvm: apic timer at 1 GHz, faster than half the tsc
    assert_eq!(bus_for_lapic(1_996_251_000, 1_000_000_000), (998_125_500, 2));
    assert_eq!(bus_for_lapic(500_000_000, 1_000_000_000), (500_000_000, 1));
}

#[test]
fn builds_runtime_stub_amfi_standin_and_fake_system_table() {
    let rt_va = KBASE + 0x208_0000;
    let mut rt_page = vec![0xffu8; 0x1000];
    write_runtime_stub(&mut rt_page, rt_va);
    assert_eq!(rd64(&rt_page, 0), 0x5652_4553_544e_5552); // "RUNTSERV"
    assert_eq!(rd32(&rt_page, 8), 0x0002_0000);
    let table_len = rd32(&rt_page, 12) as usize;
    assert_eq!(table_len, 24 + 14 * 8);
    let stored_crc = rd32(&rt_page, 16);
    let mut check_copy = rt_page[..table_len].to_vec();
    check_copy[16..20].fill(0);
    assert_eq!(crc32(&check_copy), stored_crc);
    for i in 0..14 {
        assert_eq!(rd64(&rt_page, 24 + i * 8), rt_va + 0x100);
    }
    assert_eq!(
        &rt_page[0x100..0x10b],
        &[0x48, 0xb8, 0x0e, 0, 0, 0, 0, 0, 0, 0x80, 0xc3]
    );

    let amfi_va = KBASE + 0x208_1000;
    let mut amfi_page = vec![0xffu8; 0x1000];
    write_amfi_standin(&mut amfi_page, amfi_va, None);
    for i in 0..256 {
        // every slot answers 0 but the boolean entitlement query (0x1c8), which has a deny list
        assert_eq!(rd64(&amfi_page, i * 8), amfi_va + if i == 0x1c8 / 8 { 0x9c0 } else { 0x800 });
    }
    // the query stub, its two pointers (0 without kernel addresses), then one hash per asked key, a zero, one hash
    // per denied key and a zero: the page must hold them all
    use anathema_xboot::boot_data::{amfi_key_hash, AMFI_ASKED_ENTITLEMENTS, AMFI_DENIED_ENTITLEMENTS};
    assert_eq!(&amfi_page[0x9c0..0x9c5], &[0x31, 0xc0, 0x48, 0x85, 0xf6]);
    let table = 0x9c0 + 184;
    assert_eq!((rd64(&amfi_page, table - 16), rd64(&amfi_page, table - 8)), (0, 0));
    let (asked, denied) = (AMFI_ASKED_ENTITLEMENTS.len(), AMFI_DENIED_ENTITLEMENTS.len());
    assert!(table + (asked + denied + 2) * 8 <= 0x1000);
    let hashes = |at: usize, n: usize| (0..n).map(|i| rd64(&amfi_page, at + i * 8)).collect::<Vec<u64>>();
    let first = hashes(table, asked);
    assert_eq!(rd64(&amfi_page, table + asked * 8), 0);
    let second = hashes(table + (asked + 1) * 8, denied);
    assert_eq!(rd64(&amfi_page, table + (asked + denied + 1) * 8), 0);
    // FNV-1a 64 of the key, as tools/amfi_deny.s computes it (value from an independent implementation)
    assert_eq!(amfi_key_hash(""), 0xcbf2_9ce4_8422_2325);
    assert_eq!(amfi_key_hash("a"), 0xaf63_dc4c_8601_ec8c);
    assert!(first.contains(&amfi_key_hash("com.apple.private.vfs.support-long-paths")));
    assert!(second.contains(&amfi_key_hash("com.apple.security.cs.single-jit")));
    let mut uniq = [first, second].concat();
    assert!(!uniq.contains(&amfi_key_hash("com.apple.private.vfs.fsevents-watcher")));
    uniq.sort_unstable();
    uniq.dedup();
    assert_eq!(uniq.len(), asked + denied, "two keys share a hash");
    assert_eq!(&amfi_page[0x800..0x803], &[0x31, 0xc0, 0xc3]);

    // Fake EFI system table
    let mut src_st = vec![0u8; 120];
    src_st[0..8].copy_from_slice(&0x5453_5953_2049_4249u64.to_le_bytes()); // "IBI SYST"
    src_st[12..16].copy_from_slice(&120u32.to_le_bytes());
    let mut cfg = vec![0u8; 48];
    cfg[0] = 0xaa;
    cfg[24] = 0xbb;
    let fake_st = build_fake_system_table(&src_st, &cfg, 0x150_0000, rt_va);
    assert_eq!(fake_st.len(), 0x2000);
    assert_eq!(rd64(&fake_st, 88), rt_va);
    assert_eq!(rd64(&fake_st, 104), 2);
    assert_eq!(rd64(&fake_st, 112), 0x150_0800);
    assert_eq!(fake_st[0x800], 0xaa);
    assert_eq!(fake_st[0x818], 0xbb);
    let st_crc = rd32(&fake_st, 16);
    let mut st_hdr = fake_st[..120].to_vec();
    st_hdr[16..20].fill(0);
    assert_eq!(crc32(&st_hdr), st_crc);
}

#[test]
fn stages_boot_args_video_and_memory_map() {
    let long_args = "a".repeat(1500);
    let mut ba = init_boot_args(
        &long_args,
        0x140_0000,
        0x900,
        0x10_0000,
        0x200_0000,
        KBASE + 0x142_0000,
        0x142_1000,
    );
    assert_eq!(ba.len(), 4096);
    assert_eq!(u16::from_le_bytes([ba[0], ba[1]]), 1);
    assert_eq!(u16::from_le_bytes([ba[2], ba[3]]), 2);
    assert_eq!(ba[4], 64);
    assert_eq!(u16::from_le_bytes([ba[6], ba[7]]), 0x40);
    assert!(ba[8..8 + 1023].iter().all(|&b| b == b'a'));
    assert_eq!(ba[8 + 1023], 0);
    assert_eq!(rd32(&ba, 1072), 0x140_0000);
    assert_eq!(rd32(&ba, 1076), 0x900);
    assert_eq!(rd32(&ba, 1080), 0x10_0000);
    assert_eq!(rd32(&ba, 1084), 0x200_0000);
    assert_eq!(rd32(&ba, 1104), 0x142_1000);
    assert_eq!(rd64(&ba, 1152), 100_000_000);
    assert_eq!(rd64(&ba, 1256), KBASE + 0x142_0000);

    // zero framebuffer rejected
    assert!(!set_boot_args_video(&mut ba, 0, 1024, 1024, 768, true));
    // above 4G: only the 64-bit Video, VideoV1 stays empty
    let mut hi = ba.clone();
    assert!(set_boot_args_video(&mut hi, 0xc_7000_0000, 1024, 1024, 768, true));
    assert_eq!(rd32(&hi, 1048), 0);
    assert_eq!(rd32(&hi, 1192), 2);
    assert_eq!(rd32(&hi, 1196), 1024 * 4);
    assert_eq!(rd32(&hi, 1200), 1024);
    assert_eq!(rd32(&hi, 1204), 768);
    assert_eq!(rd32(&hi, 1208), 32);
    assert_eq!(rd64(&hi, 1240), 0xc_7000_0000);
    assert_eq!(rd64(&hi, 1256), KBASE + 0x142_0000);
    assert!(set_boot_args_video(
        &mut ba,
        0xe000_0000,
        1920,
        1920,
        1080,
        true
    ));
    assert_eq!(rd32(&ba, 1048), 0xe000_0000);
    assert_eq!(rd32(&ba, 1052), 2);
    assert_eq!(rd32(&ba, 1056), 1920 * 4);
    assert_eq!(rd32(&ba, 1060), 1920);
    assert_eq!(rd32(&ba, 1064), 1080);
    assert_eq!(rd32(&ba, 1068), 32);
    assert_eq!(rd64(&ba, 1240), 0xe000_0000);

    // UEFI memory map sorting and EFI_MEMORY_RUNTIME stripping
    let desc_size = 48usize;
    let mut mmap = vec![0u8; 3 * desc_size];
    let entries = [
        (0x30_0000u64, (1u64 << 63) | 0x0f),
        (0x10_0000u64, 0x0f),
        (0x20_0000u64, (1u64 << 63) | 0x08),
    ];
    for (idx, (phys, attr)) in entries.iter().enumerate() {
        let base = idx * desc_size;
        mmap[base..base + 4].copy_from_slice(&7u32.to_le_bytes());
        mmap[base + 8..base + 16].copy_from_slice(&phys.to_le_bytes());
        mmap[base + 32..base + 40].copy_from_slice(&attr.to_le_bytes());
    }
    prepare_efi_memory_map(&mut mmap, desc_size);
    assert_eq!(rd64(&mmap, 8), 0x10_0000);
    assert_eq!(rd64(&mmap, desc_size + 8), 0x20_0000);
    assert_eq!(rd64(&mmap, 2 * desc_size + 8), 0x30_0000);
    assert_eq!(rd64(&mmap, 32), 0x0f);
    assert_eq!(rd64(&mmap, desc_size + 32), 0x08);
    assert_eq!(rd64(&mmap, 2 * desc_size + 32), 0x0f);

    finalize_boot_args_mmap(&mut ba, 0x141_0000, mmap.len() as u32, desc_size as u32, 1, 0x8000_0000);
    assert_eq!(rd32(&ba, 1032), 0x141_0000);
    assert_eq!(rd32(&ba, 1036), mmap.len() as u32);
    assert_eq!(rd32(&ba, 1040), desc_size as u32);
    assert_eq!(rd32(&ba, 1044), 1);
    assert_eq!(rd64(&ba, 1144), 0x8000_0000);
}

#[test]
fn builds_4gb_identity_page_tables_and_gdt() {
    let tables_pa = 0x500_0000u64;
    let mut buf = vec![0xffu8; 7 * 4096];
    write_identity_tables_and_gdt(&mut buf, tables_pa);

    assert_eq!(rd64(&buf, 0), (tables_pa + 4096) | 3);
    assert_eq!(rd64(&buf, 8), 0);
    for g in 0..4u64 {
        assert_eq!(
            rd64(&buf, 4096 + g as usize * 8),
            (tables_pa + 8192 + g * 4096) | 3
        );
    }
    // First and last 2 MiB identity page entries
    assert_eq!(rd64(&buf, 8192), 0x83);
    assert_eq!(
        rd64(&buf, 8192 + 3 * 4096 + 511 * 8),
        (3 * 0x4000_0000 + 511 * 0x20_0000) | 0x83
    );

    let gdt_off = 6 * 4096;
    assert_eq!(rd64(&buf, gdt_off), 0);
    assert_eq!(rd64(&buf, gdt_off + 8), 0x00cf_9a00_0000_ffff);
    assert_eq!(rd64(&buf, gdt_off + 16), 0x00cf_9200_0000_ffff);
    let gdtr_off = gdt_off + 0x40;
    assert_eq!(u16::from_le_bytes([buf[gdtr_off], buf[gdtr_off + 1]]), 23);
    assert_eq!(rd64(&buf, gdtr_off + 2), tables_pa + gdt_off as u64);
}

#[test]
fn drops_only_the_serial_boot_arg() {
    use anathema_xboot::boot_data::{without_serial_arg, DEFAULT_ARGS};
    assert_eq!(without_serial_arg(DEFAULT_ARGS), "-v debug=0x14e cpus=1 kt_fixed_zones=200 kt_var_heaps=6");
    assert_eq!(without_serial_arg("serial=3"), "");
    assert_eq!(without_serial_arg("-v  rd=md0"), "-v rd=md0");
}

#[test]
fn gives_the_kernel_its_vm_lock_timeout_only_under_a_hypervisor() {
    use anathema_xboot::boot_data::{with_vm_lock_timeout, VM_LOCK_TIMEOUT_US};
    // 0.5 s << 6, what ml_init_lock_timeout gives itself when it sees the hypervisor bit
    assert_eq!(VM_LOCK_TIMEOUT_US, 32_000_000);
    assert_eq!(with_vm_lock_timeout("-v serial=3", true), "-v serial=3 slto_us=32000000");
    assert_eq!(with_vm_lock_timeout("", true), "slto_us=32000000");
    // real hardware: unchanged
    assert_eq!(with_vm_lock_timeout("-v serial=3", false), "-v serial=3");
    // a timeout already on the command line wins
    assert_eq!(with_vm_lock_timeout("-v slto_us=1000", true), "-v slto_us=1000");
    assert_eq!(with_vm_lock_timeout("-v tlbto_us=50000", true), "-v tlbto_us=50000 slto_us=32000000");
}

#[test]
fn reads_the_kernel_log_ring_in_write_order() {
    // not wrapped: text then zeros
    assert_eq!(ring_text(b"abc\0\0\0", 3), b"abc");
    // wrapped: oldest part starts at bufx
    assert_eq!(ring_text(b"lo wor\0hel", 7), b"hello wor");
    // bufx past the end is clamped
    assert_eq!(ring_text(b"ab", 9), b"ab");
}

#[test]
fn hands_the_kernel_only_the_filled_part_of_the_memory_map_buffer() {
    let desc_size = 48usize;
    // exit_boot_services returns map_size bytes of descriptors plus room for 8 more that nothing initialised
    assert_eq!(efi_memory_map_len(60 * desc_size, 52 * desc_size, 0x10000), 52 * desc_size);
    // a buffer with no slack, and a map_size that claims more than the buffer holds
    assert_eq!(efi_memory_map_len(52 * desc_size, 52 * desc_size, 0x10000), 52 * desc_size);
    assert_eq!(efi_memory_map_len(10 * desc_size, 52 * desc_size, 0x10000), 10 * desc_size);
    // the loader's 64 KB copy area is a hard cap
    assert_eq!(efi_memory_map_len(0x20000, 0x18000, 0x10000), 0x10000);

    // stale tail bytes must not survive: the length stops before them, so sorting and the kernel never see them
    let mut buf = vec![0xa5u8; 3 * desc_size];
    for (i, phys) in [0x20_0000u64, 0x10_0000].iter().enumerate() {
        let o = i * desc_size;
        buf[o..o + desc_size].fill(0);
        buf[o..o + 4].copy_from_slice(&7u32.to_le_bytes());
        buf[o + 8..o + 16].copy_from_slice(&phys.to_le_bytes());
        buf[o + 24..o + 32].copy_from_slice(&1u64.to_le_bytes());
    }
    let len = efi_memory_map_len(buf.len(), 2 * desc_size, 0x10000);
    prepare_efi_memory_map(&mut buf[..len], desc_size);
    assert_eq!(rd64(&buf, 8), 0x10_0000);
    assert_eq!(rd64(&buf, desc_size + 8), 0x20_0000);
    assert!(buf[2 * desc_size..].iter().all(|&b| b == 0xa5));
}

/// the address a `lea disp32(base)` / `add imm32` at `at` in the slot-0x1e8 stub resolves to
fn stub_addr(page: &[u8], base: u64, at: usize) -> u64 {
    base.wrapping_add(i32::from_le_bytes(page[0x810 + at..0x810 + at + 4].try_into().unwrap()) as i64 as u64)
}

#[test]
fn amfi_entitlement_stub_is_reencoded_for_the_kernel() {
    // the addresses the code constant was compiled with (tools/amfi_entitlement.c, macOS 27.2 26B131)
    const BUILT_WITH: AmfiSyms = AmfiSyms {
        kalloc_data: 0xffffff8000284860,
        kfree_data: 0xffffff8000285070,
        ubc_cs_blob_get: 0xffffff800084a490,
        os_unserialize_xml: 0xffffff8000998540,
        safe_meta_cast: 0xffffff8000964170,
        osdict_metaclass: 0xffffff8001050ef8,
        osdict_get_object: 0xffffff800096b2b0,
        os_boolean_true: AMFI_SYMS.os_boolean_true, // not in this stub
    };
    let amfi_va = KBASE + 0x208_1000;
    let mut built = vec![0u8; 0x1000];
    let mut p273 = vec![0u8; 0x1000];
    write_amfi_standin(&mut built, amfi_va, Some(&BUILT_WITH));
    write_amfi_standin(&mut p273, amfi_va, Some(&AMFI_SYMS));
    // with the build addresses the constant comes out unchanged
    assert_eq!(&built[0x810 + 0x49..0x810 + 0x53], &[0x49, 0xbd, 0x60, 0x48, 0x28, 0x00, 0x80, 0xff, 0xff, 0xff]);
    assert_eq!(&built[0x810 + 0x5a..0x810 + 0x61], &[0x4d, 0x8d, 0x85, 0x30, 0x5c, 0x5c, 0x00]);
    assert_eq!(&built[0x810 + 0x13c..0x810 + 0x143], &[0x48, 0x81, 0xc5, 0x50, 0x6a, 0x6e, 0x00]);
    for (s, page) in [(BUILT_WITH, &built), (AMFI_SYMS, &p273)] {
        assert_eq!(rd64(page, 0x810 + 0x4b), s.kalloc_data);
        assert_eq!(rd64(page, 0x810 + 0xe8), s.kalloc_data);
        for (at, want) in [
            (0x5d, s.ubc_cs_blob_get),
            (0xf3, s.os_unserialize_xml),
            (0x108, s.kfree_data),
            (0x11f, s.safe_meta_cast),
            (0x126, s.osdict_metaclass),
            (0x13f, s.osdict_get_object),
        ] {
            assert_eq!(stub_addr(page, s.kalloc_data, at), want, "+{at:#x}");
        }
        assert_eq!(rd64(page, 0x1a8), amfi_va + 0x9a0);
        assert_eq!(rd64(page, 0x1e8), amfi_va + 0x810);
        assert_eq!(rd64(page, 0x1f0), amfi_va + 0x800);
        assert_eq!(&page[0x9a0..0x9a5], &[0x48, 0x85, 0xf6, 0x74, 0x0a]);
        // the boolean query's pointers: this stub and kOSBooleanTrue
        assert_eq!(rd64(page, 0x9c0 + 168), amfi_va + 0x810);
        assert_eq!(rd64(page, 0x9c0 + 176), s.os_boolean_true);
    }
    // only the address bytes differ
    let diff: Vec<usize> = (0..0x1000).filter(|&i| built[i] != p273[i]).collect();
    let addr_bytes = |i: usize| {
        let o = i.wrapping_sub(0x810);
        [0x4b, 0xe8].iter().any(|&a| (a..a + 8).contains(&o))
            || [0x5d, 0xf3, 0x108, 0x11f, 0x126, 0x13f].iter().any(|&a| (a..a + 4).contains(&o))
    };
    assert!(!diff.is_empty() && diff.iter().all(|&i| addr_bytes(i)), "{diff:x?}");
}

/// Runs the boolean query's bytes against a made-up slot-0x1e8 lookup: asked keys follow the process's own
/// entitlements, denied ones are held by nobody, the rest by everybody, and every value is released once.
#[cfg(all(target_arch = "x86_64", target_os = "linux"))]
#[test]
fn amfi_boolean_query_asks_the_program_for_the_vfs_keys() {
    use std::ffi::{c_char, c_void, CStr, CString};
    use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
    extern "C" {
        fn mmap(a: *mut c_void, l: usize, p: i32, f: i32, fd: i32, o: i64) -> *mut c_void;
    }
    static RELEASED: AtomicUsize = AtomicUsize::new(0);
    extern "sysv64" fn release(_: *const c_void) {
        RELEASED.fetch_add(1, SeqCst);
    }
    #[repr(C)]
    struct Object(*const [extern "sysv64" fn(*const c_void); 6]);
    unsafe impl Sync for Object {}
    static VTABLE: [extern "sysv64" fn(*const c_void); 6] = [release; 6];
    static TRUE: Object = Object(&VTABLE);
    static FALSE: Object = Object(&VTABLE);
    // proc 1 holds long paths, proc 2 has the key with <false/>, proc 3 does not have it
    extern "sysv64" fn lookup(proc_: usize, key: *const c_char, out: *mut *const Object) -> i32 {
        assert_eq!(unsafe { CStr::from_ptr(key) }.to_str().unwrap(), "com.apple.private.vfs.support-long-paths");
        let sp: usize;
        unsafe { std::arch::asm!("mov {}, rsp", out(reg) sp) };
        assert_eq!(sp % 16, 0);
        let v = match proc_ {
            1 => &TRUE,
            2 => &FALSE,
            _ => return 1,
        };
        unsafe { *out = v };
        0
    }
    let mut page = vec![0u8; 0x1000];
    let query = |page: &[u8], proc_: usize, key: &str| {
        let key = CString::new(key).unwrap();
        unsafe {
            let m = mmap(std::ptr::null_mut(), 0x1000, 7, 0x22, -1, 0) as *mut u8; // rwx, private, anonymous
            assert!(m as isize != -1);
            m.copy_from(page.as_ptr(), 0x1000);
            let f: extern "sysv64" fn(usize, *const c_char) -> i32 = std::mem::transmute(m.add(0x9c0));
            f(proc_, key.as_ptr())
        }
    };
    let paths = "com.apple.private.vfs.support-long-paths";
    // without kernel addresses nobody holds it
    write_amfi_standin(&mut page, 0x1000, None);
    assert_eq!(query(&page, 1, paths), 1);
    // kOSBooleanTrue is a reference to the variable that holds the object
    let true_var: &'static *const Object = Box::leak(Box::new(&TRUE as *const Object));
    let true_ref: &'static *const *const Object = Box::leak(Box::new(true_var as *const _));
    write_amfi_standin(&mut page, 0x1000, Some(&AMFI_SYMS));
    page[0x9c0 + 168..0x9c0 + 176].copy_from_slice(&(lookup as *const () as u64).to_le_bytes());
    page[0x9c0 + 176..0x9c0 + 184].copy_from_slice(&(true_ref as *const _ as u64).to_le_bytes());
    assert_eq!((query(&page, 1, paths), RELEASED.load(SeqCst)), (0, 1));
    assert_eq!((query(&page, 2, paths), RELEASED.load(SeqCst)), (1, 2));
    assert_eq!((query(&page, 3, paths), RELEASED.load(SeqCst)), (1, 2));
    for p in 1..4 {
        assert_eq!(query(&page, p, "com.apple.security.cs.single-jit"), 1);
        assert_eq!(query(&page, p, "com.apple.private.vfs.fsevents-watcher"), 0);
    }
    assert_eq!(RELEASED.load(SeqCst), 2);
}
