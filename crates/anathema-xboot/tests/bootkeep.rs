//! `\anathema\xbootkeep`: when the loader arms BootNext on every start.

use anathema_xboot::report::{deliberate_end, keep_arms, HDR_HALT, HDR_RESET_ID, RESET_HOOKS};

fn hdr(id: u8, halt: u8) -> Vec<u8> {
    let mut h = vec![0u8; 0x800];
    h[HDR_RESET_ID] = id;
    h[HDR_HALT as usize] = halt;
    h
}
fn hook(name: &str) -> u8 {
    RESET_HOOKS.iter().position(|h| *h == name).unwrap() as u8 + 1
}

#[test]
fn no_previous_log_does_not_arm() {
    // a power-on, but also a firmware that clears RAM on reset, or no report mode: none of them may arm
    assert!(!keep_arms(None));
}

#[test]
fn a_shutdown_or_restart_arms() {
    assert!(keep_arms(Some((&hdr(0, 1), b""))));
    assert!(keep_arms(Some((&hdr(hook("_halt_all_cpus"), 0), b""))));
    assert!(keep_arms(Some((&hdr(hook("_PEHaltRestart"), 0), b""))));
}

#[test]
fn a_panic_or_an_unexplained_reset_does_not_arm() {
    // no hook, no mark: the machine reset itself
    assert!(!keep_arms(Some((&hdr(0, 0), b""))));
    // a panic hook, and a panic text even where the restart hook ran afterwards
    assert!(!keep_arms(Some((&hdr(hook("_panic_spin_forever"), 0), b"panic(cpu 0): x"))));
    assert!(!deliberate_end(&hdr(hook("_halt_all_cpus"), 0), b"panic(cpu 0): x"));
    assert!(!deliberate_end(&hdr(1, 0), b""));
}

#[test]
fn a_reset_loop_is_returned_to_once() {
    // start 1 follows a restart and arms, the kernel resets with no hook; start 2 sees that and does not arm
    assert!(keep_arms(Some((&hdr(0, 1), b""))));
    assert!(!keep_arms(Some((&hdr(0, 0), b""))));
    // and if the firmware cleared the RAM on that reset, start 2 has no log and does not arm either
    assert!(!keep_arms(None));
}