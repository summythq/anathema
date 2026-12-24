//! Hooks the kernel's `user_trap` so that AnathemaACPIPlatform can carry out misaligned SSE accesses of programs.
//!
//! macOS 27 runs Apple's x86_64 frameworks under Rosetta only, which doesn't enforce the 16-byte alignment of legacy SSE
//! operands. A real processor does: general-protection fault, `EXC_BAD_ACCESS`, and the program is dead (every map).
//! `user_trap(x86_saved_state_t *)` gets every trap from user mode. Its first instructions move into a cave in front of
//! which, for trap 13 only, the kext's `anathema_sse_trap` is asked: 1 means the instruction has been carried out and
//! the trap is over, 0 means go on as always. The kext side, with the whole story: tools/m27/kext/AnathemaACPIPlatform/ssealign.

use crate::macho::{parse_xkc_header, rd64, KBASE};
use alloc::vec::Vec;

/// `_user_trap` of the 27.3 kernel (KDK 26C60) and its first whole instructions: push rbp; mov rbp, rsp; push r15.
pub const USER_TRAP_PA: u64 = 0x40_0880;
pub const USER_TRAP_BYTES: [u8; 6] = [0x55, 0x48, 0x89, 0xe5, 0x41, 0x57];
/// Zero padding at the end of __TEXT, below the kprintf cave at 0xc4d200.
pub const SSE_CAVE_PA: u64 = 0xc4_d100;
pub const SSE_CAVE_LEN: usize = 33;

/// `anathema_sse_hook` in the kext: this name, then the handler's address (filled in when the collection is linked).
const HOOK_MAGIC: &[u8; 16] = b"AnathemaSSETrap\0";
const XKC_HEADER_LEN: u64 = 64;

/// The handler's address from a kext collection file. None if no kext, or more than one, offers it, or if the address isn't
/// a function's start in the collection.
pub fn find_handler(xkc: &[u8]) -> Option<u64> {
    let h = parse_xkc_header(xkc)?;
    let mut hits = xkc.windows(HOOK_MAGIC.len()).enumerate().filter(|(_, w)| w == HOOK_MAGIC).map(|(i, _)| i);
    let at = hits.next()?;
    if hits.next().is_some() || at + 24 > xkc.len() {
        return None;
    }
    let va = rd64(xkc, at + 16);
    let off = usize::try_from(va.checked_sub(h.base_va)?.checked_add(XKC_HEADER_LEN)?).ok()?;
    (xkc.get(off..off.checked_add(4)?)? == [0x55, 0x48, 0x89, 0xe5]).then_some(va)
}

fn rel32(from_next: u64, to: u64) -> Option<[u8; 4]> {
    i32::try_from(to.wrapping_sub(from_next) as i64).ok().map(i32::to_le_bytes)
}

/// The code at `SSE_CAVE_PA`. None if the handler is out of a call's reach.
pub fn cave(handler_va: u64) -> Option<Vec<u8>> {
    let va = KBASE + SSE_CAVE_PA;
    let mut c = Vec::from([0x66, 0x83, 0xbf, 0xa0, 0, 0, 0, 13]); // cmp word [rdi + 0xa0], 13: the state's trapno
    c.extend([0x75, 11]); // jne to the moved instructions
    c.extend([0x57, 0xe8]); // push rdi (also aligns the stack for the call); call handler
    c.extend(rel32(va + 16, handler_va)?);
    c.extend([0x5f, 0x85, 0xc0, 0x75, 11]); // pop rdi; test eax, eax; jnz to the ret
    c.extend(USER_TRAP_BYTES);
    c.push(0xe9); // jmp behind them
    c.extend(rel32(va + 32, KBASE + USER_TRAP_PA + USER_TRAP_BYTES.len() as u64)?);
    c.push(0xc3);
    debug_assert_eq!(c.len(), SSE_CAVE_LEN);
    Some(c)
}

/// What `user_trap` starts with instead: jmp to the cave, and an int3 nothing reaches.
pub fn site() -> [u8; 6] {
    let r = rel32(USER_TRAP_PA + 5, SSE_CAVE_PA).unwrap_or_default();
    [0xe9, r[0], r[1], r[2], r[3], 0xcc]
}

/// Writes both, if the function and the cave hold what they should. No allocation: runs after exit_boot_services.
pub fn install(site_mem: &mut [u8], cave_mem: &mut [u8], cave: &[u8]) -> bool {
    if site_mem != USER_TRAP_BYTES || cave_mem.len() != cave.len() || cave_mem.iter().any(|&b| b != 0) {
        return false;
    }
    cave_mem.copy_from_slice(cave);
    site_mem.copy_from_slice(&site());
    true
}
