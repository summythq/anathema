use anathema_xboot::macho::find_symbols;
use anathema_xboot::report::{checkpoint_site, checkpoint_tramp, reset_tramp, prologue_len, sanitize, tail_lines, HDR_COUNTS, HDR_RING, HDR_SEQ};

fn rel(b: &[u8], at: usize, base: u64) -> u64 {
    (base + at as u64 + 4).wrapping_add(i32::from_le_bytes(b[at..at + 4].try_into().unwrap()) as i64 as u64)
}

#[test]
fn prologues_that_can_move_and_those_that_cannot() {
    // push rbp; mov rbp,rsp; push r15
    assert_eq!(prologue_len(&[0x55, 0x48, 0x89, 0xe5, 0x41, 0x57, 0x41, 0x56]), Some(6));
    // push rbp; mov rbp,rsp; sub rsp,0x10
    assert_eq!(prologue_len(&[0x55, 0x48, 0x89, 0xe5, 0x48, 0x83, 0xec, 0x10]), Some(8));
    // push rbp; mov rbp,rsp; call rel32
    assert_eq!(prologue_len(&[0x55, 0x48, 0x89, 0xe5, 0xe8, 1, 2, 3, 4]), Some(9));
    // push rbp; mov rbp,rsp; cmp byte [rip+x],0 (rip-relative: refused)
    assert_eq!(prologue_len(&[0x55, 0x48, 0x89, 0xe5, 0x80, 0x3d, 0, 0, 0, 0, 0]), None);
    // mov rax,[rip+x] first
    assert_eq!(prologue_len(&[0x48, 0x8b, 0x05, 0, 0, 0, 0]), None);
    // too short to read
    assert_eq!(prologue_len(&[0x55, 0x48, 0x89]), None);
}

#[test]
fn checkpoint_trampoline_targets() {
    let (area, tramp, f) = (0x300_0000u64, 0x300_0200u64, 0x40_6250u64);
    // prologue with a call: push rbp; mov rbp,rsp; call f+0x100 (rel from f+9)
    let pro = [0x55, 0x48, 0x89, 0xe5, 0xe8, 0xf7, 0x00, 0x00, 0x00];
    let t = checkpoint_tramp(tramp, f, &pro, 3, area);
    assert_eq!(rel(&t, 4, tramp), area + HDR_SEQ);
    assert_eq!(rel(&t, 10, tramp), area + HDR_SEQ);
    assert_eq!(rel(&t, 20, tramp), area + HDR_RING);
    assert_eq!(&t[24..28], &[0xc6, 0x04, 0x01, 3]);
    assert_eq!(rel(&t, 32, tramp), area + HDR_COUNTS + 8);
    assert_eq!(&t[36..40], &[0x55, 0x48, 0x89, 0xe5]);
    assert_eq!(t[40], 0xe8);
    assert_eq!(rel(&t, 41, tramp), f + 0x100); // call still reaches its target
    assert_eq!(t[45], 0xe9);
    assert_eq!(rel(&t, 46, tramp), f + 9); // back behind the moved bytes
    let s = checkpoint_site(f, 9, tramp);
    assert_eq!((s[0], s.len(), s[8]), (0xe9, 9, 0xcc));
    assert_eq!(rel(&s, 1, f), tramp);
}

#[test]
fn sanitizes_identifiers() {
    let s = sanitize("en0: mac 0a:1b:2c:3d:4e:5f up\nboot 12345678-9abc-def0-1234-56789abcdef0 x\nSerial mode specified: 3\nSystem serial number: C02XYZ\nplain line\n");
    assert_eq!(s, "en0: mac <mac> up\nboot <uuid> x\nSerial mode specified: 3\n[line removed: serial number or uuid]\nplain line\n");
    // uuid without the word uuid in the line
    assert_eq!(sanitize("id 12345678-9ABC-DEF0-1234-56789ABCDEF0.\n"), "id <uuid>.\n");
    assert_eq!(tail_lines("a\nb\nc\n", 2), "b\nc\n");
    assert_eq!(tail_lines("a\nb\n", 5), "a\nb\n");
}

#[test]
fn warm_reset_keeps_the_trial_display_and_only_diagnostic_args() {
    use anathema_xboot::boot_data::{init_boot_args, set_boot_args_video};
    use anathema_xboot::report::{boot_context, previous_context, HDR_CONTEXT, HDR_TRAMPS};

    let args = "-v cpus=1 anfb=5 boot-uuid=12345678-9abc-def0-1234-56789abcdef0 private=secret";
    let mut ba = init_boot_args(args, 0, 0, 0, 0, 0, 0);
    assert!(set_boot_args_video(&mut ba, 0x1_2345_0000, 2048, 1920, 1080, true));
    let mut header = vec![0; HDR_TRAMPS as usize];
    let saved = boot_context(&ba, true, false);
    header[HDR_CONTEXT..HDR_CONTEXT + saved.len()].copy_from_slice(&saved);

    let note = previous_context(&header).unwrap();
    assert!(note.contains("1920x1080 stride 2048 at 0x123450000"), "{note}");
    assert!(note.contains("xargs-try: yes") && note.contains("xkc-try: no"), "{note}");
    assert!(note.contains("cpus=1") && note.contains("anfb=5"), "{note}");
    assert!(!note.contains("secret") && !note.contains("12345678"));
    assert!(previous_context(&header[..HDR_CONTEXT + saved.len() - 1]).is_none());
    assert!(previous_context(&vec![0; HDR_TRAMPS as usize]).is_none());
}

#[test]
fn trial_kc_without_a_framebuffer_reports_only_effective_options() {
    use anathema_xboot::boot_data::init_boot_args;
    use anathema_xboot::report::{boot_context, previous_context, HDR_CONTEXT, HDR_TRAMPS};

    let ba = init_boot_args("anfb=0 serial=3 cpus=bad\0 cpus=8", 0, 0, 0, 0, 0, 0);
    let mut header = vec![0; HDR_TRAMPS as usize];
    let saved = boot_context(&ba, false, true);
    header[HDR_CONTEXT..HDR_CONTEXT + saved.len()].copy_from_slice(&saved);
    let note = previous_context(&header).unwrap();
    assert!(note.contains("xargs-try: no") && note.contains("xkc-try: yes"), "{note}");
    assert!(note.contains("none passed to kernel"), "{note}");
    assert!(note.contains("anfb=0 serial=3") && !note.contains("cpus="), "{note}");
    header[HDR_CONTEXT] ^= 1;
    assert!(previous_context(&header).is_none());
}

#[test]
fn finds_symbols_in_a_symtab() {
    // mach-o header (ncmds=1) + LC_SYMTAB + 2 nlist_64 + strings
    let mut k = vec![0u8; 32 + 24];
    k[0..4].copy_from_slice(&0xfeed_facfu32.to_le_bytes());
    k[16..20].copy_from_slice(&1u32.to_le_bytes());
    let (symoff, stroff) = (56u32, 56u32 + 32);
    let strs = b"\0_a\0_bb\0";
    for (o, v) in [(32, 2u32), (36, 24), (40, symoff), (44, 2), (48, stroff), (52, strs.len() as u32)] {
        k[o..o + 4].copy_from_slice(&v.to_le_bytes());
    }
    for (strx, va) in [(1u32, 0x1000u64), (4, 0x2000)] {
        let mut e = [0u8; 16];
        e[0..4].copy_from_slice(&strx.to_le_bytes());
        e[4] = 0x0f; // N_SECT | N_EXT
        e[8..16].copy_from_slice(&va.to_le_bytes());
        k.extend(e);
    }
    k.extend(strs);
    assert_eq!(find_symbols(&k, &["_bb", "_a", "_c"]), vec![Some(0x2000), Some(0x1000), None]);
    assert_eq!(find_symbols(&k[..40], &["_a"]), vec![None]);
}

#[test]
fn reset_trampoline_marks_then_resets() {
    let t = reset_tramp(0x300_0400, 4, 0x300_0000);
    assert_eq!(&t[..2], &[0xc6, 0x05]);
    assert_eq!(rel(&t, 2, 0x300_0400) + 1, 0x300_0010); // rip-relative from the end of the whole instruction (imm8 too)
    assert_eq!(&t[7..10], &[0x0f, 0xae, 0x3d]); // clflush of the marker, or it can be left in another core's cache
    assert_eq!(rel(&t, 10, 0x300_0400), 0x300_0010);
    assert_eq!(&t[14..17], &[0xfa, 0x0f, 0x09]); // cli; wbinvd before the reset, or cached logs are lost
    assert_eq!((t[6], t[22]), (4, 4)); // marker byte and CMOS byte
    assert_eq!(&t[t.len() - 2..], &[0xeb, 0xfe]);
}

#[test]
fn a_normal_restart_is_not_reported_as_a_panic() {
    use anathema_xboot::report::reset_hook_note;
    assert!(reset_hook_note(3, "_halt_all_cpus", b"").contains("normal restart or shutdown"));
    assert!(reset_hook_note(3, "_halt_all_cpus", b"x panic(cpu 0 caller 0x0): y").contains("panicked"));
    assert!(reset_hook_note(4, "_PEHaltRestart", b"").contains("panicked"));
    assert!(reset_hook_note(6, "xstop R token", b"").contains("xstop"));
}

#[test]
fn checkpoint_list_fits_one_byte_ids_and_has_no_duplicates() {
    use anathema_xboot::report::{CHECKPOINTS, MAX_CHECKPOINTS, RESET_HOOKS};
    assert!(CHECKPOINTS.len() <= MAX_CHECKPOINTS);
    let mut names: Vec<&str> = CHECKPOINTS.iter().chain(RESET_HOOKS).copied().collect();
    names.sort();
    let before = names.len();
    names.dedup();
    assert_eq!(before, names.len(), "a name is listed twice (or as both checkpoint and reset hook)");
}

#[test]
fn after_call_trampoline_calls_records_and_returns() {
    use anathema_xboot::report::after_call_tramp;
    let (tramp, site) = (0x300_0900u64, 0x40_c64bu64);
    // call 0x3f2190 from 0x40c64b
    let disp = (0x3f_2190i64 - (site as i64 + 5)) as i32;
    let mut call = [0xe8, 0, 0, 0, 0];
    call[1..].copy_from_slice(&disp.to_le_bytes());
    let t = after_call_tramp(tramp, site, &call, 120, 0x300_0000).unwrap();
    assert_eq!(t[0], 0xe8);
    assert_eq!(rel(&t, 1, tramp), 0x3f_2190); // same callee
    assert_eq!(&t[5..7], &[0x50, 0x51]); // then the record block
    assert_eq!(t[t.len() - 5], 0xe9);
    assert_eq!(rel(&t, t.len() - 4, tramp), site + 5); // back behind the call
    assert!(after_call_tramp(tramp, site, &[0x90; 5], 1, 0x300_0000).is_none());
}

#[test]
fn watchdog_compares_and_panics_once() {
    use anathema_xboot::report::watchdog;
    let code = 0x300_1000u64;
    let c = watchdog(code, 0x30e_c800, 0x30e_c810, 0xaf_4410);
    let disp = |at: usize| i32::from_le_bytes(c[at..at + 4].try_into().unwrap()) as i64;
    // cmp rax, [rip+deadline] ends at 18
    assert_eq!(&c[11..14], &[0x48, 0x3b, 0x05]);
    assert_eq!(code as i64 + 18 + disp(14), 0x30e_c800);
    assert_eq!(&c[18..22], &[0x5a, 0x58, 0x72, 29]);
    // the jb skips exactly the rest
    assert_eq!(c.len(), 22 + 29);
    // mov qword [rip+deadline], -1 ends at 33
    assert_eq!(code as i64 + 33 + disp(25), 0x30e_c800);
    // lea rdi ends at 40; sub rsp, 8 keeps panic's stack aligned; call ends at 51
    assert_eq!(code as i64 + 40 + disp(36), 0x30e_c810);
    assert_eq!(&c[40..47], &[0x48, 0x83, 0xec, 0x08, 0x31, 0xc0, 0xe8]);
    assert_eq!(code as i64 + 51 + disp(47), 0xaf_4410);
}

#[test]
fn watchdog_fields_fit_between_the_counters_and_the_ring() {
    use anathema_xboot::report::{HDR_WATCHDOG_DEADLINE, HDR_WATCHDOG_MSG, WATCHDOG_MSG};
    assert!(HDR_WATCHDOG_DEADLINE >= HDR_SEQ + 4);
    assert_eq!(HDR_WATCHDOG_MSG, HDR_WATCHDOG_DEADLINE + 8);
    assert!(HDR_WATCHDOG_MSG + WATCHDOG_MSG.len() as u64 <= HDR_RING);
    assert_eq!(WATCHDOG_MSG.last(), Some(&0));
    // panic() takes it as a format string
    assert!(!WATCHDOG_MSG.contains(&b'%'));
}
