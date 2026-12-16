use anathema_xboot::boot_data::{
    align_up, build_fake_system_table, crc32, efi_memory_map_len, finalize_boot_args_mmap, init_boot_args, pages,
    prepare_efi_memory_map, ring_text, set_boot_args_video, tsc_ratio_from_delta, bus_for_lapic, write_amfi_standin, AmfiSyms,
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
        assert_eq!(rd64(&amfi_page, i * 8), amfi_va + 0x800);
    }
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

/// Runs the entitlement queries (tools/amfi_entitlement.c) against a made-up kernel: the addresses the loader fills in
/// are the functions below.
#[cfg(all(target_arch = "x86_64", target_os = "linux"))]
mod entitlements {
    use super::*;
    use std::ffi::{c_char, c_void, CStr, CString};
    use std::sync::atomic::{AtomicI64, AtomicUsize, Ordering::SeqCst};

    static ALLOCATED: AtomicI64 = AtomicI64::new(0);
    static RETAINED: AtomicI64 = AtomicI64::new(0);
    static PARSED: AtomicUsize = AtomicUsize::new(0);
    static METACLASS: u8 = 0;

    extern "sysv64" fn kalloc(size: u64, _flags: u32) -> *mut u8 {
        ALLOCATED.fetch_add(size as i64, SeqCst);
        Box::leak(vec![0xaau8; size as usize].into_boxed_slice()).as_mut_ptr()
    }
    extern "sysv64" fn kfree(p: *mut u8, size: u64) {
        ALLOCATED.fetch_sub(size as i64, SeqCst);
        drop(unsafe { Box::from_raw(std::ptr::slice_from_raw_parts_mut(p, size as usize)) });
    }
    /// the test's "vnode" is the cs_blob; asks for any slice at the process's offset
    extern "sysv64" fn cs_blob_get(vnode: *mut c_void, cpu: i32, sub: i32, off: i64) -> *mut c_void {
        assert_eq!((cpu, sub, off), (-1, -1, 0x4000));
        vnode
    }
    #[repr(C)]
    struct Object(*const [extern "sysv64" fn(*const c_void); 6]);
    unsafe impl Sync for Object {}
    extern "sysv64" fn retain(_: *const c_void) {
        RETAINED.fetch_add(1, SeqCst);
    }
    extern "sysv64" fn release(_: *const c_void) {
        RETAINED.fetch_sub(1, SeqCst);
    }
    extern "sysv64" fn other(_: *const c_void) {
        panic!("only retain and release are called");
    }
    static VTABLE: [extern "sysv64" fn(*const c_void); 6] = [other, other, other, other, retain, release];
    static DICT: Object = Object(&VTABLE);
    static VALUE: Object = Object(&VTABLE);
    extern "sysv64" fn unserialize(xml: *const c_char, size: u64, err: *mut *mut c_void) -> *const Object {
        assert!(err.is_null());
        let s = unsafe { CStr::from_ptr(xml) };
        assert_eq!(s.to_bytes_with_nul().len() as u64, size);
        assert!(s.to_str().unwrap().ends_with("</plist>"));
        PARSED.fetch_add(1, SeqCst);
        RETAINED.fetch_add(1, SeqCst);
        &DICT
    }
    extern "sysv64" fn cast(o: *const c_void, m: *const c_void) -> *const c_void {
        assert_eq!(m, &METACLASS as *const u8 as *const c_void);
        o
    }
    extern "sysv64" fn get_object(_: *const c_void, _key: *const c_char) -> *const Object {
        &VALUE
    }

    const XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
	<!-- <key>commented</key><true/> -->
	<key>yes</key>
	<true/>
	<key>no</key><false/>
	<key>text</key><string>one</string>
	<key>list</key><array><string>one</string><string>two</string></array>
	<key>empty</key><dict/>
	<key>nested</key><dict><key>inner</key><true/></dict>
	<key>number</key><integer>1</integer>
	<key>last</key><true/>
</dict></plist>"#;

    #[repr(align(16))]
    struct Proc([u8; 0x600]);
    /// a process whose file has these entitlements: (proc, what it points to)
    fn process(xml: Option<&str>) -> (Box<Proc>, Vec<Vec<u8>>) {
        let mut keep = vec![];
        let mut csb = vec![0u8; 0x100];
        if let Some(x) = xml {
            let mut b = 0xfade_7171u32.to_be_bytes().to_vec();
            b.extend(((x.len() + 8) as u32).to_be_bytes());
            b.extend(x.as_bytes());
            csb[0xc0..0xc8].copy_from_slice(&(b.as_ptr() as u64).to_le_bytes());
            keep.push(b);
        }
        let mut p = Box::new(Proc([0; 0x600]));
        p.0[0x5d8..0x5e0].copy_from_slice(&(csb.as_ptr() as u64).to_le_bytes());
        p.0[0x5e0..0x5e8].copy_from_slice(&0x4000u64.to_le_bytes());
        keep.push(csb);
        (p, keep)
    }

    #[test]
    fn answers_come_from_what_the_program_declares() {
        extern "C" {
            fn mmap(a: *mut c_void, l: usize, p: i32, f: i32, fd: i32, o: i64) -> *mut c_void;
        }
        let syms = AmfiSyms {
            kalloc_data: kalloc as *const () as u64,
            kfree_data: kfree as *const () as u64,
            ubc_cs_blob_get: cs_blob_get as *const () as u64,
            os_unserialize_xml: unserialize as *const () as u64,
            safe_meta_cast: cast as *const () as u64,
            osdict_metaclass: &METACLASS as *const u8 as u64,
            osdict_get_object: get_object as *const () as u64,
        };
        let page = unsafe {
            let m = mmap(std::ptr::null_mut(), 0x1000, 7, 0x22, -1, 0); // rwx, private, anonymous
            assert!(m as isize != -1);
            std::slice::from_raw_parts_mut(m as *mut u8, 0x1000)
        };
        let va = page.as_ptr() as u64;
        write_amfi_standin(page, va, Some(&syms));
        let slot = |o: usize| rd64(page, o);
        let held: extern "sysv64" fn(*const Proc, *const c_char) -> i32 = unsafe { std::mem::transmute(slot(0x1c8)) };
        let string: extern "sysv64" fn(*const Proc, *const c_char, *const c_char) -> i32 = unsafe { std::mem::transmute(slot(0x1d8)) };
        let object: extern "sysv64" fn(*const Proc, *const c_char, *mut *const Object) -> i32 = unsafe { std::mem::transmute(slot(0x1e8)) };
        let c = |s: &str| CString::new(s).unwrap();

        let (p, _keep) = process(Some(XML));
        let ask = |k: &str| held(&*p, c(k).as_ptr()) == 0;
        assert!(ask("yes") && ask("last"));
        for k in ["no", "text", "list", "nested", "inner", "commented", "number", "empty", "ye", "yess", "", "absent"] {
            assert!(!ask(k), "{k}");
        }
        assert_eq!(held(&*p, std::ptr::null()), 1);

        let has = |k: &str, v: &str| string(&*p, c(k).as_ptr(), c(v).as_ptr()) == 0;
        assert!(has("text", "one") && has("list", "one") && has("list", "two"));
        assert!(!has("text", "on") && !has("text", "ones") && !has("list", "three") && !has("yes", "true") && !has("absent", "one"));

        let mut out = std::ptr::null();
        for (k, rc) in [("text", 0), ("number", 0), ("no", 0), ("absent", 1), ("inner", 1)] {
            assert_eq!(object(&*p, c(k).as_ptr(), &mut out), rc, "{k}");
            assert_eq!(out, if rc == 0 { &VALUE as *const Object } else { std::ptr::null() });
        }
        // one reference per returned value for the caller, the dictionaries and buffers are gone, and keys the
        // program lacks never reach the parser
        assert_eq!((RETAINED.load(SeqCst), ALLOCATED.load(SeqCst), PARSED.load(SeqCst)), (3, 0, 3));

        // no entitlements in the signature; no signature; no file (the kernel)
        let (plain, _keep2) = process(None);
        assert_eq!(held(&*plain, c("yes").as_ptr()), 1);
        assert_eq!(object(&*plain, c("yes").as_ptr(), &mut out), 1);
        let none = Box::new(Proc([0; 0x600]));
        assert_eq!(held(&*none, c("yes").as_ptr()), 1);
        assert_eq!(held(std::ptr::null(), c("yes").as_ptr()), 1);
        // cut off in the middle of a tag, as a damaged blob may be
        for n in 1..XML.len() {
            let (cut, _k) = process(Some(&XML[..n]));
            held(&*cut, c("absent").as_ptr());
            string(&*cut, c("list").as_ptr(), c("three").as_ptr());
        }

        // the validation category setter
        let set: extern "sysv64" fn(u64, *mut u8) -> i32 = unsafe { std::mem::transmute(slot(0x1a8)) };
        let mut blob = [0u8; 0x100];
        assert_eq!((set(0, blob.as_mut_ptr()), rd32(&blob, 0xe0)), (0, 1));
        assert_eq!(slot(0x1f0), va + 0x800);
    }
}
