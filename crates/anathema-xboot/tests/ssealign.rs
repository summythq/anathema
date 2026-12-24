//! The hook on `user_trap` for misaligned SSE accesses: finding the kext's handler, the cave, and when it stays off.

use anathema_xboot::macho::{KBASE, XKC_MAGIC};
use anathema_xboot::ssealign::{cave, find_handler, install, site, SSE_CAVE_LEN, SSE_CAVE_PA, USER_TRAP_BYTES, USER_TRAP_PA};

const BASE: u64 = KBASE + 0x200_0000;

/// a collection of 4 KB: a function at 0x100, the hook record(s) at `at`, pointing to `handler`
fn collection(at: &[usize], handler: u64) -> Vec<u8> {
    let mut b = vec![0u8; 64 + 0x1000];
    for (i, v) in [XKC_MAGIC, BASE, 0x1000, 0, 0, 0, 0, 0x1000].iter().enumerate() {
        b[8 * i..8 * i + 8].copy_from_slice(&v.to_le_bytes());
    }
    b[64 + 0x100..64 + 0x104].copy_from_slice(&[0x55, 0x48, 0x89, 0xe5]);
    for &a in at {
        b[64 + a..64 + a + 16].copy_from_slice(b"AnathemaSSETrap\0");
        b[64 + a + 16..64 + a + 24].copy_from_slice(&handler.to_le_bytes());
    }
    b
}

#[test]
fn finds_the_one_handler() {
    assert_eq!(find_handler(&collection(&[0x801], BASE + 0x100)), Some(BASE + 0x100));
}

#[test]
fn no_hook_without_exactly_one_good_handler() {
    assert_eq!(find_handler(&[]), None);
    assert_eq!(find_handler(&collection(&[], 0)), None);
    assert_eq!(find_handler(&collection(&[0x800, 0x900], BASE + 0x100)), None, "two kexts offer it");
    // not a function's start, outside the collection, not filled in, at the very end
    for va in [BASE + 0x101, BASE + 0xfff, BASE + 0x1000, BASE - 1, 0, u64::MAX] {
        assert_eq!(find_handler(&collection(&[0x800], va)), None, "{va:#x}");
    }
    let whole = collection(&[0x1000 - 24], BASE + 0x100);
    assert_eq!(find_handler(&whole), Some(BASE + 0x100));
    // a file cut off inside the record
    let mut b = collection(&[0x800], BASE + 0x100);
    b[56..64].copy_from_slice(&0u64.to_le_bytes());
    b.truncate(64 + 0x800 + 20);
    assert_eq!(find_handler(&b), None);
}

#[test]
fn the_cave_asks_the_handler_for_trap_13_only_and_goes_on() {
    let handler = BASE + 0x100;
    let c = cave(handler).unwrap();
    let va = KBASE + SSE_CAVE_PA;
    let target = |at: usize| (va + at as u64 + 4).wrapping_add(i32::from_le_bytes(c[at..at + 4].try_into().unwrap()) as i64 as u64);
    assert_eq!(c.len(), SSE_CAVE_LEN);
    assert_eq!(c[..8], [0x66, 0x83, 0xbf, 0xa0, 0, 0, 0, 13]);
    assert_eq!((c[8], 10 + c[9] as usize), (0x75, 21), "other traps skip to the moved instructions");
    assert_eq!((c[11], target(12)), (0xe8, handler));
    assert_eq!((c[19], 21 + c[20] as usize), (0x75, 32), "carried out: to the ret");
    assert_eq!(c[21..27], USER_TRAP_BYTES);
    assert_eq!((c[27], target(28)), (0xe9, KBASE + USER_TRAP_PA + 6));
    assert_eq!(c[32], 0xc3);
    assert_eq!(cave(KBASE + (4 << 30)), None, "out of a call's reach");
}

#[test]
fn installs_only_over_the_expected_bytes() {
    let c = cave(BASE + 0x100).unwrap();
    let (mut s, mut room) = (USER_TRAP_BYTES, vec![0u8; c.len()]);
    assert!(install(&mut s, &mut room, &c));
    assert_eq!((s, &room), (site(), &c));
    let to = USER_TRAP_PA + 5 + i32::from_le_bytes(s[1..5].try_into().unwrap()) as u64;
    assert_eq!((s[0], to), (0xe9, SSE_CAVE_PA));

    let mut other = [0x55, 0x48, 0x89, 0xe5, 0x41, 0x56];
    let mut room = vec![0u8; c.len()];
    assert!(!install(&mut other, &mut room, &c));
    assert_eq!((other, room), ([0x55, 0x48, 0x89, 0xe5, 0x41, 0x56], vec![0u8; c.len()]), "nothing written");
    let (mut s, mut full) = (USER_TRAP_BYTES, vec![0u8; c.len()]);
    full[7] = 1;
    assert!(!install(&mut s, &mut full, &c));
    assert_eq!(s, USER_TRAP_BYTES, "a used cave: nothing written");
}
