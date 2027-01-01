use anathema_xboot::boot_data::{
    align_up, build_fake_system_table, crc32, efi_memory_map_len, finalize_boot_args_mmap, init_boot_args, pages,
    prepare_efi_memory_map, ring_text, set_boot_args_video, tsc_ratio_from_delta, tsc_100ms_by_pm_timer, bus_for_lapic, bus_for_tsc, tsc_hz_by_leaf15, write_amfi_standin,
    write_identity_tables_and_gdt, write_runtime_stub, kc_takes_over_amfi, amfi_pairing, sandbox_pairing, AMFI_TAKE_OVER_TEXT, SANDBOX_POLICY_TEXT, QUARANTINE_POLICY_TEXT,
};
use anathema_xboot::macho::{rd32, rd64, KBASE};

#[test]
fn the_kernel_gets_the_true_tsc_speed() {
    // Core Ultra 7 165H: 38.4 MHz crystal, 160/2
    let hz = tsc_hz_by_leaf15(2, 160, 38_400_000).unwrap();
    assert_eq!(hz, 3_072_000_000);
    let ratio = tsc_ratio_from_delta(hz / 10);
    let bus = bus_for_tsc(hz, ratio);
    assert_eq!((ratio, bus), (31, 99_096_774));
    assert!((bus * ratio as u64).abs_diff(hz) < 100);
    // no crystal speed, no ratio: nothing to go by
    assert_eq!(tsc_hz_by_leaf15(2, 160, 0), None);
    assert_eq!(tsc_hz_by_leaf15(0, 0, 0), None);
    // a measurement that is a little off a whole ratio changes nothing
    assert_eq!(bus_for_tsc(3_400_400_000, 34), 100_000_000);
    assert_eq!(bus_for_tsc(2_494_140_000, 25), 99_765_600);
    assert_eq!(bus_for_tsc(3_072_000_000, 0), 100_000_000);
}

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

    // a stall of 100.2 ms, over the end of a 24 bit timer; no timer, a dead one, one that disagrees
    assert_eq!(tsc_100ms_by_pm_timer(200_400_000, Some(0xff_ff00), Some(358_671 - 0x100)), Some(199_999_949));
    assert_eq!(tsc_100ms_by_pm_timer(200_400_000, None, None), None);
    assert_eq!(tsc_100ms_by_pm_timer(200_400_000, Some(u32::MAX), Some(u32::MAX)), None);
    assert_eq!(tsc_100ms_by_pm_timer(200_400_000, Some(0), Some(1_000_000)), None);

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
    write_amfi_standin(&mut amfi_page, amfi_va);
    let moved: Vec<(usize, u64)> =
        (0..256).filter(|&i| rd64(&amfi_page, i * 8) != amfi_va + 0x800).map(|i| (i * 8, rd64(&amfi_page, i * 8) - amfi_va)).collect();
    assert_eq!(moved, [(0x1a8, 0x840), (0x1c8, 0x810), (0x1d8, 0x810), (0x1e8, 0x820)]);
    assert_eq!(&amfi_page[0x800..0x803], &[0x31, 0xc0, 0xc3]);
    assert!(amfi_page[0x858..].iter().all(|&b| b == 0));
    // the kext collection says whether its AnathemaAMFI installs the rules
    let mut kc = vec![0u8; 4096];
    assert!(!kc_takes_over_amfi(&kc));
    // a collection without the takeover (main-era, or M27_AMFI_POLICY=0) is refused, with the way out named
    let why = amfi_pairing(&kc, true).unwrap_err();
    assert!(why.contains("does not take over") && why.contains("xkc.bin") && why.contains("BOOTX64.EFI"), "{why}");
    // the way back: the previous loader, then help, and only then the install stick, which erases
    let last = why.lines().last().unwrap();
    let lines: Vec<&str> = why.lines().collect();
    assert!(lines.len() == 4 && lines[1].contains("previous BOOTX64.EFI back") && lines[2].contains("anathema.summyt.net/help"), "{why}");
    assert!(last.contains("install stick") && last.contains("erases the drive you choose, with your files on it"), "{why}");
    assert!(amfi_pairing(&kc, false).is_ok());
    kc[1000..1000 + AMFI_TAKE_OVER_TEXT.len()].copy_from_slice(AMFI_TAKE_OVER_TEXT);
    assert!(kc_takes_over_amfi(&kc));
    assert!(amfi_pairing(&kc, true).is_ok());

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
    assert_eq!(without_serial_arg(DEFAULT_ARGS), "-v debug=0x14e kt_fixed_zones=200 kt_var_heaps=6");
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

#[cfg(all(target_arch = "x86_64", target_os = "linux"))]
mod amfi_trace {
    use anathema_xboot::boot_data::{write_amfi_standin, write_amfi_trace, AMFI_TRACE_ENTS, AMFI_TRACE_ENTS_OFF, AMFI_TRACE_HDR_OFF, AMFI_TRACE_SIZE, CS_VALIDATION_CATEGORY_NONE};
    use anathema_xboot::macho::{rd32, rd64};
    use std::ffi::c_void;

    extern "C" {
        fn mmap(a: *mut c_void, l: usize, p: i32, f: i32, fd: i32, o: i64) -> *mut c_void;
    }

    // eight arguments: six in registers, two on the stack, and rax as a varargs caller leaves it
    extern "sysv64" fn eight(a: u64, b: u64, c: u64, d: u64, e: u64, f: u64, g: u64, h: u64) -> u64 {
        a ^ b.rotate_left(8) ^ c.rotate_left(16) ^ d.rotate_left(24) ^ e.rotate_left(32) ^ f.rotate_left(40) ^ g.rotate_left(48) ^ h.rotate_left(56)
    }

    #[inline(never)]
    fn call8(f: u64, x: u64) -> u64 {
        let f: extern "sysv64" fn(u64, u64, u64, u64, u64, u64, u64, u64) -> u64 = unsafe { std::mem::transmute(f) };
        f(x, x + 1, x + 2, x + 3, x + 4, x + 5, x + 6, x + 7)
    }

    /// The call log hands every call on unchanged (all argument registers and stack arguments, the stand-in's answer),
    /// and counts each (slot, caller) before and after AnathemaAMFI marks itself started. Without the thunks' argument
    /// saving the eight-argument answer differs; without `started` every call counts as "before".
    #[test]
    fn the_call_log_changes_no_answer_and_counts_before_and_after_the_kext() {
        let (page, region) = unsafe {
            let m = mmap(std::ptr::null_mut(), 0x1000 + AMFI_TRACE_SIZE, 7, 0x22, -1, 0); // rwx, private, anonymous
            assert!(m as isize != -1);
            let all = std::slice::from_raw_parts_mut(m as *mut u8, 0x1000 + AMFI_TRACE_SIZE);
            all.split_at_mut(0x1000)
        };
        let va = page.as_ptr() as u64;
        write_amfi_standin(page, va);
        page[0x40..0x48].copy_from_slice(&(eight as *const () as u64).to_le_bytes());
        let rva = region.as_ptr() as u64;
        let table = write_amfi_trace(region, rva, va);
        assert_eq!(table, rva);
        let (s8, s39) = (rd64(region, 8 * 8), rd64(region, 0x1c8));
        let slot = |i: usize| if i == 8 { s8 } else { assert_eq!(i, 0x39); s39 };

        let x = 0x1122_3344_5566_7788u64;
        assert_eq!(call8(slot(8), x), eight(x, x + 1, x + 2, x + 3, x + 4, x + 5, x + 6, x + 7));
        assert_eq!(call8(slot(8), 5), eight(5, 6, 7, 8, 9, 10, 11, 12));
        // the stand-in's own answer for slot 0x1c8 (refused) comes back through the log too
        let no: extern "sysv64" fn(u64) -> u64 = unsafe { std::mem::transmute(slot(0x1c8 / 8)) };
        assert_eq!(no(7) as u32, 1);

        // the kext's start: started = 1
        let h = AMFI_TRACE_HDR_OFF;
        region[h + 36] = 1;
        assert_eq!(call8(slot(8), 9), eight(9, 10, 11, 12, 13, 14, 15, 16));

        let ents: Vec<(u64, u32, u32, u64)> = (0..AMFI_TRACE_ENTS)
            .map(|i| AMFI_TRACE_ENTS_OFF + i * 32)
            .filter(|&o| rd64(region, o) != 0)
            .map(|o| (rd64(region, o), rd32(region, o + 8), rd32(region, o + 12), rd64(region, o + 16)))
            .collect();
        let slots: Vec<(u64, u32, u32)> = ents.iter().map(|&(k, b, a, _)| ((k >> 48) & 0x7fff, b, a)).collect();
        assert_eq!(ents.len(), 2, "{ents:x?}");
        assert!(slots.contains(&(8, 2, 1)) && slots.contains(&(0x39, 1, 0)), "{slots:?}");
        // every caller's return address is inside call8 or this test, the first sequence numbers 0 and 2
        let mut seqs: Vec<u64> = ents.iter().map(|e| e.3).collect();
        seqs.sort();
        assert_eq!(seqs, [0, 2]);
        assert_eq!(rd64(region, h + 40), 4);
    }

    /// What the loader's table answers before AnathemaAMFI installs its own (nothing asks then, the call log shows, but
    /// should anything): no entitlement held, the object query's out cleared, validation category NONE (not PLATFORM),
    /// every other slot 0 as before. With the old `xor eax, eax; ret` in the four slots every query would be held.
    #[test]
    fn the_loaders_table_refuses_until_the_kext_takes_over() {
        let page = unsafe {
            let m = mmap(std::ptr::null_mut(), 0x1000, 7, 0x22, -1, 0);
            assert!(m as isize != -1);
            std::slice::from_raw_parts_mut(m as *mut u8, 0x1000)
        };
        let va = page.as_ptr() as u64;
        write_amfi_standin(page, va);
        let held: extern "sysv64" fn(u64, u64) -> i32 = unsafe { std::mem::transmute(rd64(page, 0x1c8)) };
        let string: extern "sysv64" fn(u64, u64, u64) -> i32 = unsafe { std::mem::transmute(rd64(page, 0x1d8)) };
        let object: extern "sysv64" fn(u64, u64, *mut u64) -> i32 = unsafe { std::mem::transmute(rd64(page, 0x1e8)) };
        let adjust: extern "sysv64" fn(u64, *mut u8) -> i32 = unsafe { std::mem::transmute(rd64(page, 0x1a8)) };
        let other: extern "sysv64" fn() -> i32 = unsafe { std::mem::transmute(rd64(page, 0x1f0)) };
        assert_eq!((held(1, 2), string(1, 2, 3)), (1, 1));
        let mut out = 0x5555u64;
        assert_eq!((object(1, 2, &mut out), out), (1, 0));
        assert_eq!(object(1, 2, std::ptr::null_mut()), 1);
        let mut blob = [0u8; 0x100];
        assert_eq!((adjust(0, blob.as_mut_ptr()), rd32(&blob, 0xe0)), (0, CS_VALIDATION_CATEGORY_NONE));
        assert_eq!(blob.iter().enumerate().filter(|&(i, &b)| b != 0 && !(0xe0..0xe4).contains(&i)).count(), 0);
        assert_eq!(adjust(0, std::ptr::null_mut()), 0);
        assert_eq!(other(), 0);
    }
}

/// Exactly one of the two brings the "Sandbox" policy: AnathemaSandbox in the kext collection, or the stand-in of an older
/// xcp3.bin. With neither the kernel is not started, and the screen says what to copy.
#[test]
fn the_collection_and_xcp3_go_together() {
    let new3 = include_bytes!("../../anathema-setup/assets/xcp3.bin");
    let mut old3 = new3.to_vec();
    old3.extend_from_slice(&anathema_xboot::patches::LOADKEXTS_PLACEHOLDER.to_le_bytes());
    let old = vec![0u8; 4096];
    let half = [&old[..], SANDBOX_POLICY_TEXT, b" %s (%d)", b"\0Anathema Quarantine policy\0"].concat();
    let new = [&half[..], QUARANTINE_POLICY_TEXT].concat();
    assert!(sandbox_pairing(&new, true, new3).unwrap().starts_with("AnathemaSandbox"));
    assert!(sandbox_pairing(&old, true, &old3).unwrap().contains("stand-in"));
    assert!(sandbox_pairing(&new, true, &old3).unwrap().contains("xcp3.bin is older"));
    assert!(sandbox_pairing(&[], false, new3).is_ok());
    // without Apple's Quarantine nobody answers whose request it is: no start, whichever xcp3.bin is there
    for cp3 in [&new3[..], &old3[..]] {
        let why = sandbox_pairing(&half, true, cp3).unwrap_err();
        assert!(why.contains("Quarantine.kext") && why.lines().last().unwrap().contains("previous xkc.bin back"), "{why}");
    }
    let why = sandbox_pairing(&old, true, new3).unwrap_err();
    assert!(why.contains("xkc.bin") && why.lines().count() == 2 && why.lines().last().unwrap().contains("previous xcp3.bin back"), "{why}");
}

/// Runs the script's own lines that look for Quarantine, AppleMatch and the disk image drivers, on made-up collections: a
/// kext that only stands among another one's libraries is not there.
#[cfg(unix)]
fn kext_checks_of_a_stick_script(name: &str, script: &str) {
    let from = script.find("grep -aqF 'Quarantine policy'").unwrap_or_else(|| panic!("{name}: no check for Quarantine"));
    let lines = &script[from..from + script[from..].find("\ndone\n").unwrap() + 6];
    let d = std::env::temp_dir().join(format!("anx-stick-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    let passes = |kexts: &[&str]| {
        let mut kc = String::from("<key>OSBundleLibraries</key><dict>");
        for k in ["com.apple.kext.AppleMatch", "com.apple.driver.AppleDiskImages2", "com.apple.driver.DiskImages"] {
            kc += &format!("<key>{k}</key><string>1.0.0d1</string>");
        }
        for k in kexts {
            kc += &if *k == "Quarantine" { "\0Quarantine policy\0".to_string() } else { format!("<key>CFBundleIdentifier</key><string>{k}</string>") };
        }
        std::fs::write(d.join("xkc.bin"), kc).unwrap();
        std::process::Command::new("bash").arg("-c").arg(format!("die() {{ exit 1; }}\n{lines}")).env("S", &d).status().unwrap().success()
    };
    let all = ["Quarantine", "com.apple.kext.AppleMatch", "com.apple.driver.AppleDiskImages2", "com.apple.driver.DiskImages"];
    assert!(passes(&all), "{name}");
    for k in all {
        assert!(!passes(&all.into_iter().filter(|x| *x != k).collect::<Vec<_>>()), "{name}: passes without {k}");
    }
    std::fs::remove_dir_all(&d).unwrap();
}

/// The stick scripts make no stick this loader refuses: both build AnathemaAMFI into the collection (or stop), and both
/// check the finished collection for the same takeover text the loader looks for.
#[test]
fn stick_scripts_check_the_amfi_takeover() {
    let text = std::str::from_utf8(AMFI_TAKE_OVER_TEXT).unwrap();
    let guard = format!("grep -aqF \"{text}\" \"$S/xkc.bin\" ||");
    for (name, script) in [
        ("70-stick.sh", include_str!("../../../tools/m27/r273/pipeline/70-stick.sh")),
        ("70-stick-portable.sh", include_str!("../../../tools/m27/r273/pipeline/70-stick-portable.sh")),
    ] {
        let at = script.find(&guard).unwrap_or_else(|| panic!("{name}: no takeover check on xkc.bin"));
        // the check comes after the collection is written and before anything is put on the stick
        assert!(script[..at].contains("\"$S/xkc.bin\" <<'PY'") && script[at..].contains("# ---- 5. UEFI loader"), "{name}");
        assert!(script.contains("M27_AMFI_POLICY=0: without AnathemaAMFI"), "{name}: M27_AMFI_POLICY=0 not refused");
        assert!(script.contains("net.summyt.anathema.amfi"), "{name}: AnathemaAMFI is no root of the collection");
    }
    // both also build the sandbox policy and link Apple's Quarantine against it, before the collection is made, and check
    // the finished one for it: xcp3.bin and AnathemaAMFI have no stand-ins for either any more
    let text = std::str::from_utf8(SANDBOX_POLICY_TEXT).unwrap();
    let guard = format!("grep -aqF '{text}' \"$S/xkc.bin\" ||");
    for (name, script) in [
        ("70-stick.sh", include_str!("../../../tools/m27/r273/pipeline/70-stick.sh")),
        ("70-stick-portable.sh", include_str!("../../../tools/m27/r273/pipeline/70-stick-portable.sh")),
    ] {
        let kcbuild = script.find("python3 \"$REPO/tools/kcbuild.py\"").unwrap_or_else(|| panic!("{name}: no kcbuild call"));
        let link = &script[kcbuild..kcbuild + script[kcbuild..].find("die \"kcbuild failed").unwrap()];
        assert!(link.contains(" $SBX_ROOTS "), "{name}: the two are no roots of the collection");
        assert!(script[..kcbuild].contains("SBX_ROOTS=\"com.apple.security.sandbox com.apple.security.quarantine\""), "{name}");
        assert!(script[..kcbuild].contains("AnathemaSandbox.kext\" \"$S/ext_ana/") || script[..kcbuild].contains("kext_build AnathemaSandbox"), "{name}: AnathemaSandbox is not built");
        assert!(script[..kcbuild].contains("cp -R \"$M27T/kext/shared\" \"$S/shared\""), "{name}: AnathemaSandbox includes ../shared/plist.h");
        #[cfg(unix)]
        kext_checks_of_a_stick_script(name, script);
        let at = script.find(&guard).unwrap_or_else(|| panic!("{name}: no sandbox check on xkc.bin"));
        assert!(at > kcbuild && script[at..].contains("# ---- 5. UEFI loader"), "{name}");
    }
    // read when the test runs: without the submodule the other tests of this file still build
    let sandbox = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tools/m27/kext/AnathemaSandbox/sandbox.c");
    let sandbox = std::fs::read_to_string(sandbox).expect("The drivers are missing (tools/m27/kext is empty). Run: git submodule update --init");
    assert!(sandbox.contains(&text.replace('"', "\\\"")));
    let portable = include_str!("../../../tools/m27/r273/pipeline/70-stick-portable.sh");
    assert!(!portable.contains("no AnathemaAMFI ($KEXT_HOW)"), "70-stick-portable.sh goes on without a kext compiler");
}

/// The loader refuses a collection without the volume's list, so the stick scripts make none by accident: they ask
/// config.sh before they build anything, and a stick without a list on purpose carries the loader's argument for it.
#[test]
#[cfg(target_os = "linux")]
fn stick_scripts_need_the_trust_list() {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tools/m27/r273/pipeline");
    for name in ["70-stick.sh", "70-stick-portable.sh"] {
        let s = std::fs::read_to_string(format!("{dir}/{name}")).unwrap();
        let (ask, args) = (s.find("LIST_ARGS=$(stick_list_args").unwrap(), s.rfind("${LIST_ARGS}\" >\"$S/xargs.txt\"").unwrap());
        assert!(ask < s.find("# ---- 1").unwrap() && ask < args, "{name}");
    }
    let work = std::env::temp_dir().join(format!("anx-list-{}", std::process::id()));
    std::fs::create_dir_all(&work).unwrap();
    let ask = |list: bool, env: &str, later: &str| {
        let _ = std::fs::remove_file(work.join("trustcache.bin"));
        if list {
            std::fs::write(work.join("trustcache.bin"), "x").unwrap();
        }
        let sh = format!(
            "set -euo pipefail; log() {{ echo \"$*\" >&2; }}; die() {{ log \"ERROR: $*\"; exit 1; }}\n\
             eval \"$(sed -n '/^stick_list_args()/,/^}}/p' '{dir}/config.sh')\"\nWORK='{}' {env}\nA=$(stick_list_args {later}); echo \"[$A]\"",
            work.display()
        );
        let o = std::process::Command::new("bash").args(["-c", &sh]).output().unwrap();
        (o.status.success(), String::from_utf8(o.stdout).unwrap(), String::from_utf8(o.stderr).unwrap())
    };
    let arg = format!("[ {}]\n", anathema_xboot::trustlist::NO_LIST_ARG);
    for later in ["", "later"] {
        assert_eq!(ask(false, "M27_TRUST_CACHE=0 INSTALL=host DEB=local", later).1, arg);
        assert_eq!(ask(true, "M27_TRUST_CACHE=1 INSTALL=host DEB=local", later).1, "[]\n");
        for env in ["M27_TRUST_CACHE=1 INSTALL=host DEB=local", "M27_TRUST_CACHE=1 INSTALL=guest DEB=box"] {
            let (ok, _, err) = ask(false, env, later);
            assert!(!ok && err.contains("the loader would refuse to start it"), "{env}: {err}");
        }
    }
    assert!(ask(false, "M27_TRUST_CACHE=1 INSTALL=guest DEB=local", "later").0);
    assert!(!ask(false, "M27_TRUST_CACHE=1 INSTALL=guest DEB=local", "").0);
    std::fs::remove_dir_all(&work).unwrap();
}
