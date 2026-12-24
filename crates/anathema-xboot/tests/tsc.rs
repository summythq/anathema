//! Time stamp counters that differ between processors (src/tsc.rs). That the hooks do their work shows only in a VM:
//! tools/m27/test/tsc-shift moves the counters apart before the loader starts.
use anathema_xboot::tsc::{describe, records, Record, MAGIC, RECORDS, TABLE_LEN};

fn table(rows: &[(u32, u32, i64, i64)]) -> Vec<u8> {
    let mut t = vec![0u8; TABLE_LEN];
    t[..8].copy_from_slice(MAGIC);
    t[8..12].copy_from_slice(&(rows.len() as u32).to_le_bytes());
    for (n, (apic, writes, before, after)) in rows.iter().enumerate() {
        let r = &mut t[16 + n % RECORDS * 24..][..24];
        r[..4].copy_from_slice(&apic.to_le_bytes());
        r[4..8].copy_from_slice(&writes.to_le_bytes());
        r[8..16].copy_from_slice(&before.to_le_bytes());
        r[16..].copy_from_slice(&after.to_le_bytes());
    }
    t
}

#[test]
fn counters_that_agree_take_one_line() {
    let s = describe(&table(&[(2, 0, 30, 30), (4, 0, -12, -12)]));
    assert_eq!(s, "tsc, previous start: 2 processor starts, counters -12 to +30 ticks from the starting processor's, none written\n");
}

#[test]
fn moved_and_unanswered_processors_are_named() {
    let s = describe(&table(&[(2, 1, 12_194_839_593, 25), (3, 0, 40, 40), (4, u32::MAX, 0, 0)]));
    assert!(s.starts_with("tsc, previous start: 3 processor starts, counters +40 to +12194839593 ticks"), "{s}");
    assert!(s.contains("1 moved, +25 to +40 after that\n"), "{s}");
    assert!(s.contains("apic id 0x2: +12194839593, after 1 writes +25\n"), "{s}");
    assert!(s.contains("apic id 0x4: nobody answered"), "{s}");
    assert!(!s.contains("apic id 0x3"), "{s}");
}

#[test]
fn no_table_no_line_and_a_full_ring_keeps_the_newest() {
    assert_eq!(describe(&[]), "");
    assert_eq!(describe(&vec![0; TABLE_LEN]), "");
    let rows: Vec<_> = (0..RECORDS as u32 + 3).map(|n| (n, 0, n as i64, n as i64)).collect();
    let (all, total) = records(&table(&rows)).unwrap();
    assert_eq!((all.len(), total), (RECORDS, RECORDS + 3));
    assert_eq!(all[0], Record { apic: 3, writes: Some(0), before: 3, after: 3 });
    assert_eq!(all[RECORDS - 1].apic, RECORDS as u32 + 2);
    // a count that memory garbage made huge
    let mut t = table(&rows);
    t[8..12].copy_from_slice(&u32::MAX.to_le_bytes());
    assert_eq!(records(&t).unwrap().0.len(), RECORDS);
}

#[cfg(target_arch = "x86_64")]
#[test]
fn the_hooks_resume_both_functions() {
    use anathema_xboot::tsc::build;
    // push rbp; mov rbp, rsp; push rbx; push rax ...
    let start = [0x55u8, 0x48, 0x89, 0xe5, 0x53, 0x50, 0x89, 0xfb, 0, 0, 0, 0, 0, 0, 0, 0];
    let (wait, new) = (0x26_c920, 0x3e_5ac0);
    let (code, sites) = build(0x600_1000, [(wait, &start), (new, &start)], 1000, 0, 0x1234_5678_9abc).unwrap();
    let target = |from: u64, b: &[u8]| (from as i64 + 5 + i32::from_le_bytes(b[1..5].try_into().unwrap()) as i64) as u64;
    assert_eq!((sites[0][0], target(wait, &sites[0])), (0xe9, 0x600_1000));
    let entry = target(new, &sites[1]) - 0x600_1000;
    assert!(entry > 0 && (entry as usize) < code.len());
    // both moved starts are the original five bytes and a jump back behind them
    let (a, b) = (code.len() - 20, code.len() - 10);
    for (at, back) in [(a, wait + 5), (b, new + 5)] {
        assert_eq!(code[at..at + 5], start[..5]);
        assert_eq!((code[at + 5], target(0x600_1000 + at as u64 + 5, &code[at + 5..])), (0xe9, back));
        // and the code jumps there
        assert!((0..a - 5).any(|i| code[i] == 0xe9 && target(0x600_1000 + i as u64, &code[i..]) == 0x600_1000 + at as u64));
    }
    assert!(code.windows(8).any(|w| w == 0x1234_5678_9abcu64.to_le_bytes()));
    // a start that cannot be moved: no hooks
    assert!(build(0x600_1000, [(wait, &[0x0f; 16]), (new, &start)], 1000, 0, 0).is_none());
}
