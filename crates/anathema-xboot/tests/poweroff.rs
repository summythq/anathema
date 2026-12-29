//! Power-off: the one-shot `\anathema\xpoweroff` switch and the `_halt_all_cpus` shutdown flag.
//!
//! With `ANATHEMA_KERNEL` set (see patches_vs_kernel.rs) the last test also checks that the kernel's `halt_all_cpus`
//! still takes its reboot flag in edi, which is what the flag code tests.

mod common;
use anathema_xboot::consume_once;
use anathema_xboot::macho::{find_symbols, parse_kernel, KBASE};
use anathema_xboot::report::{halt_flag, reset_tramp, HDR_HALT, HDR_SEQ};
use std::fs;
use std::path::PathBuf;

fn check(dir: &mut PathBuf) -> bool {
    consume_once(dir, |d| d.join("xpoweroff").try_exists().ok(), |d| {
        let _ = fs::remove_file(d.join("xpoweroff"));
    })
}

#[test]
fn powers_off_once_and_only_when_the_file_is_gone() {
    let mut dir = std::env::temp_dir().join(format!("xpoweroff-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    // no file: normal boot
    assert!(!check(&mut dir));
    // file there and deletable: power off, file gone, next start boots normally
    fs::write(dir.join("xpoweroff"), b"").unwrap();
    assert!(check(&mut dir));
    assert!(!dir.join("xpoweroff").exists());
    assert!(!check(&mut dir));
    // file there but the directory is read-only: no power-off (else every start would switch off again).
    // unix only: windows has no read-only directories in this sense
    #[cfg(unix)]
    {
    use std::os::unix::fs::PermissionsExt;
    fs::write(dir.join("xpoweroff"), b"").unwrap();
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o555)).unwrap();
    let ro = fs::remove_file(dir.join("xpoweroff")).is_err(); // root ignores the mode, then this case can't be built
    if ro {
        assert!(!check(&mut dir));
        assert!(dir.join("xpoweroff").exists());
    }
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
    if !ro {
        eprintln!("running as root: read-only case skipped");
    }
    }
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn cannot_tell_means_no_power_off() {
    let mut calls = 0u32;
    // present, delete "works", but the check afterwards fails (None): stay on
    assert!(!consume_once(&mut calls, |c| {
        *c += 1;
        if *c == 1 { Some(true) } else { None }
    }, |_| {}));
    // existence unknown from the start: never delete, never power off
    let mut removed = false;
    assert!(!consume_once(&mut removed, |_| None, |r| *r = true));
    assert!(!removed);
}

#[test]
fn halt_flag_is_set_only_for_a_halt() {
    let rel = |b: &[u8], at: usize, base: u64| {
        (base + at as u64 + 4).wrapping_add(i32::from_le_bytes(b[at..at + 4].try_into().unwrap()) as i64 as u64)
    };
    let t = halt_flag(0x300_0800, 0x300_0000);
    assert_eq!(&t[..4], &[0x85, 0xff, 0x75, 0x07]); // test edi,edi; jnz over the store (edi != 0: a restart)
    assert_eq!(t.len(), 4 + 7); // the jump skips exactly the store, into the reset routine behind it
    assert_eq!(&t[4..6], &[0xc6, 0x05]);
    assert_eq!(rel(&t, 6, 0x300_0800) + 1, 0x300_0000 + HDR_HALT); // rip-relative, imm8 follows the disp32
    assert_eq!(t[10], 1);
    // a byte of its own: past the reset hook id (16), before the next header field
    assert!(HDR_HALT > 16 && HDR_HALT < HDR_SEQ);
    // the reset routine behind it starts by storing the hook id, never at HDR_HALT
    let r = reset_tramp(0x300_0800 + t.len() as u64, 3, 0x300_0000);
    assert_eq!(rel(&r, 2, 0x300_0800 + t.len() as u64) + 1, 0x300_0000 + 16);
}

#[test]
fn halt_all_cpus_takes_its_reboot_flag_in_edi() {
    let Some(path) = common::needs("ANATHEMA_KERNEL", "the 26C60 kernel") else { return };
    let k = fs::read(&path).unwrap();
    let info = parse_kernel(&k).expect("kernel parses");
    let va = find_symbols(&k, &["_halt_all_cpus"])[0].expect("_halt_all_cpus");
    let pa = va - KBASE;
    let s = info.segs.iter().find(|s| s.pa <= pa && pa < s.pa + s.fsize).expect("in a segment");
    let code = &k[(s.off + pa - s.pa) as usize..][..32];
    // 27.2 (26B131) and 27.3 (26C60): push rbp; mov rbp,rsp; push rbx; push rax; xor ebx,ebx; test edi,edi; setne bl
    let at = code.windows(5).position(|w| w == [0x85, 0xff, 0x0f, 0x95, 0xc3]).expect("test edi,edi; setne bl");
    // in the prologue, before anything could change edi (the hook's jmp replaces the first 5 bytes)
    assert!(at <= 8, "test edi at +{at}: {:02x?}", &code[..at]);
}

#[test]
fn the_start_menu_looks_for_the_shutdown_mark_where_it_is_left() {
    use anathema_xboot::patches::{LOG_AREA_MAGIC, LOG_AREA_PA};
    assert_eq!((anathema_startcfg::LOG_AREA_PA, anathema_startcfg::LOG_AREA_MAGIC, anathema_startcfg::HDR_HALT), (LOG_AREA_PA, LOG_AREA_MAGIC, HDR_HALT));
}
