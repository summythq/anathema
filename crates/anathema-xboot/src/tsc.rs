//! Time stamp counters that differ between processors, put right by the kernel's own start of each processor.
//!
//! xnu takes the counter of whichever processor it is on as the time. When it starts a processor it compares the two
//! counters, but only prints "Unsynchronized TSC" and goes on. A Lenovo Legion Pro 7 16AFR10H (AMD, 2025) leaves its
//! firmware with the boot processor 12,194,839,593 ticks (about 5 s) behind all the others; the first thread that changes
//! processor then panics with "Non-monotonic time". INIT, which the kernel starts the others with, does not change the
//! counter (AMD APM volume 2, table 14-1; the same in Intel's SDM).
//!
//! xnu starts the other processors one at a time, at boot and again after sleep (S3), where the counters restart from
//! what the firmware leaves; it never sets a counter itself. Two hooks:
//! - `cpu_syscall_init`, the first thing a new processor calls once it runs in the kernel's address space: measure how
//!   far the starting processor's counter is from the own one (the quickest of 64 exchanges) and move the own one if it
//!   is further off than LIMIT. The boot processor goes past: the kernel's time is based on its counter.
//! - `delay_for_interval`: the starting processor waits for the new one in steps of 100 us (`mp_wait_for_cpu_up`),
//!   all others stand still meanwhile. If a new processor has asked, answer it until it is satisfied, then wait on.
//! If nobody answers within `limit` ticks, the new processor leaves its counter as it is, and so do all later ones.
//! Counters that agree are never written.
//!
//! What each processor found is kept in the log area (`Record`), and the next start writes it to boot.log. The kernel's
//! own "TSC sync for cpu N" line shows what is left, measured once.

use alloc::string::String;
use alloc::vec::Vec;
use core::fmt::Write;

/// Counters this close are left alone. xnu reports a difference only from 0xfff ticks on (TSC_sync_margin,
/// osfmk/i386/mp.c), but it panicked in QEMU with one of 4,600 ticks: a thread needs less than a microsecond from one
/// processor to the next. Processors in step differ by far less than this, and the measuring error comes on top.
pub const LIMIT: i64 = 500;

/// The records' place in the log area: MAGIC, how many were written since the start (u32), 4 bytes, then a ring.
pub const MAGIC: &[u8; 8] = b"ANXTSC01";
pub const RECORDS: usize = 128;
pub const TABLE_LEN: usize = 16 + RECORDS * 24;

/// One processor's start. In memory: apic u32, writes u32, before i64, after i64.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Record {
    pub apic: u32,
    /// How often the counter was written; None if nobody answered.
    pub writes: Option<u32>,
    /// This counter minus the starting processor's, before and after.
    pub before: i64,
    pub after: i64,
}

/// The records of the previous start, oldest first, and how many there were in all. None without a table.
pub fn records(table: &[u8]) -> Option<(Vec<Record>, usize)> {
    let table = table.get(..TABLE_LEN).filter(|t| t.starts_with(MAGIC))?;
    let total = u32::from_le_bytes(table[8..12].try_into().unwrap()) as usize;
    let first = total.saturating_sub(RECORDS);
    let one = |n: usize| {
        let r = &table[16 + n % RECORDS * 24..][..24];
        let (num, off) = (|i: usize| u32::from_le_bytes(r[i..i + 4].try_into().unwrap()), |i: usize| {
            i64::from_le_bytes(r[i..i + 8].try_into().unwrap())
        });
        Record { apic: num(0), writes: Some(num(4)).filter(|w| *w != u32::MAX), before: off(8), after: off(16) }
    };
    Some(((first..total).map(one).collect(), total))
}

/// Lines for boot.log about the previous start.
pub fn describe(table: &[u8]) -> String {
    let mut s = String::new();
    let Some((all, total)) = records(table) else { return s };
    let range = |f: fn(&Record) -> i64| {
        let v = || all.iter().filter(|r| r.writes.is_some()).map(f);
        (v().min().unwrap_or(0), v().max().unwrap_or(0))
    };
    let (before, after) = (range(|r| r.before), range(|r| r.after));
    let _ = write!(s, "tsc, previous start: {} processor starts, counters {:+} to {:+} ticks from the starting processor's", total, before.0, before.1);
    let moved = all.iter().filter(|r| r.writes.is_some_and(|w| w > 0)).count();
    let _ = if moved == 0 { writeln!(s, ", none written") } else { writeln!(s, ", {} moved, {:+} to {:+} after that", moved, after.0, after.1) };
    for r in all.iter().filter(|r| r.writes != Some(0)) {
        let _ = match r.writes {
            Some(w) => writeln!(s, "tsc:   apic id {:#x}: {:+}, after {} writes {:+}", r.apic, r.before, w, r.after),
            None => writeln!(s, "tsc:   apic id {:#x}: nobody answered, not compared", r.apic),
        };
    }
    s
}

#[cfg(target_arch = "x86_64")]
pub use hooks::{build, SITES};

#[cfg(target_arch = "x86_64")]
mod hooks {
    use crate::report::{moved_prologue, prologue_len};
    use alloc::vec::Vec;

    core::arch::global_asm!(
        ".globl anx_tscsync_start, anx_tscsync_end, anx_tscsync_new, anx_tscsync_limit, anx_tscsync_boot, anx_tscsync_table, anx_tscsync_j1, anx_tscsync_j2",
        ".balign 64",
        "anx_tscsync_start:",
        // whoever waits
        "mov rax, qword ptr [rip + 82f]",
        "cmp rax, qword ptr [rip + 83f]",
        "je 24f",
        "rdtsc",
        "shl rdx, 32",
        "or rax, rdx",
        "mov r8, rax",
        "20: mov rcx, qword ptr [rip + 82f]",
        "cmp rcx, qword ptr [rip + 83f]",
        "je 21f",
        "lfence",
        "rdtsc",
        "shl rdx, 32",
        "or rax, rdx",
        "mov qword ptr [rip + 84f], rax",
        "mov qword ptr [rip + 83f], rcx",
        "jmp 20b",
        "21: cmp dword ptr [rip + 80f], 0",
        "jne 24f",
        "pause",
        "rdtsc",
        "shl rdx, 32",
        "or rax, rdx",
        "sub rax, r8",
        "cmp rax, qword ptr [rip + anx_tscsync_limit]",
        "jb 20b",
        "24: .byte 0xe9", // on to the moved start of delay_for_interval, its arguments still in edi and esi
        "anx_tscsync_j1: .long 0",
        // on the new processor
        "anx_tscsync_new:",
        "push rbx",
        "mov eax, 1",
        "cpuid",
        "shr ebx, 24",
        "cmp ebx, dword ptr [rip + anx_tscsync_boot]",
        "je 39f",
        "cmp dword ptr [rip + 85f], 0", // nobody answered an earlier one
        "jne 39f",
        "push rbp",
        "push r12",
        "push r13",
        "push r14",
        "push r15",
        "sub rsp, 16",
        "mov dword ptr [rsp], ebx", // the record's apic id; its first offset goes to rsp + 8
        "mov qword ptr [rsp + 8], 0",
        "mov dword ptr [rip + 80f], 0",
        "mov r12, qword ptr [rip + 82f]", // exchanges so far, of all processors
        "xor r14d, r14d", // ticks a write loses
        "xor r15d, r15d", // writes so far
        "30: mov r9, 0x7fffffffffffffff", // half of the quickest exchange
        "xor r13d, r13d",                  // its offset: the starter's counter minus this one
        "mov ebp, 65536",
        "31: inc r12",
        "lfence",
        "rdtsc",
        "shl rdx, 32",
        "or rax, rdx",
        "mov r10, rax",
        "mov qword ptr [rip + 82f], r12",
        "32: cmp qword ptr [rip + 83f], r12",
        "je 33f",
        "rdtsc",
        "shl rdx, 32",
        "or rax, rdx",
        "sub rax, r10",
        "cmp rax, qword ptr [rip + anx_tscsync_limit]",
        "jb 32b",
        "mov r15d, -1",
        "mov dword ptr [rip + 85f], 1", // nobody answers: leave the counter as it is, and don't make the others wait
        "jmp 38f",
        "33: mov r11, qword ptr [rip + 84f]",
        "lfence",
        "rdtsc",
        "shl rdx, 32",
        "or rax, rdx",
        "sub rax, r10",
        "shr rax, 1",
        "cmp rax, r9",
        "jae 34f",
        "mov r9, rax",
        "add rax, r10",
        "sub r11, rax",
        "mov r13, r11",
        "34: dec ebp",
        "jz 40f",
        "cmp ebp, 65472", // 64 done: enough, unless even the quickest was slow (a VM whose host stopped one of the two)
        "ja 31b",
        "cmp r9, 1000",
        "ja 31b",
        // close enough? the first time LIMIT and the measuring error, after a write only the error
        "40: mov rcx, r9",
        "test r15d, r15d",
        "jnz 35f",
        "mov qword ptr [rsp + 8], r13",
        "add rcx, {limit}",
        "35: mov rax, r13",
        "neg rax",
        "cmovs rax, r13",
        "cmp rax, rcx",
        "jbe 38f",
        "cmp r15d, 200",
        "jae 38f",
        // what is missing after a write is what the write lost; later ones count half, they vary in a VM
        "test r15d, r15d",
        "jz 37f",
        "mov rax, r13",
        "cmp r15d, 1",
        "je 36f",
        "sar rax, 1",
        "36: add r14, rax",
        "37: inc r15d",
        "add r13, r14",
        "xor eax, eax",
        "cpuid",
        "cmp eax, 7",
        "jb 41f",
        "mov eax, 7",
        "xor ecx, ecx",
        "cpuid",
        "test ebx, 2",
        "jz 41f",
        "mov ecx, 0x3b", // TSC_ADJUST adds
        "rdmsr",
        "jmp 42f",
        "41: mov ecx, 0x10",
        "lfence",
        "rdtsc",
        "42: shl rdx, 32",
        "or rax, rdx",
        "add rax, r13",
        "mov rdx, rax",
        "shr rdx, 32",
        "wrmsr",
        "jmp 30b",
        "38: mov dword ptr [rip + 80f], 1",
        // the record, for the next start; r13 is the starter's counter minus this one, the record has it the other way round
        "mov rbx, qword ptr [rip + anx_tscsync_table]",
        "mov eax, dword ptr [rbx + 8]",
        "inc dword ptr [rbx + 8]",
        "and eax, {ring}",
        "imul eax, eax, 24",
        "lea rbx, [rbx + rax + 16]",
        "mov eax, dword ptr [rsp]",
        "mov dword ptr [rbx], eax",
        "mov dword ptr [rbx + 4], r15d",
        "mov rax, qword ptr [rsp + 8]",
        "neg rax",
        "mov qword ptr [rbx + 8], rax",
        "neg r13",
        "mov qword ptr [rbx + 16], r13",
        "add rsp, 16",
        "pop r15",
        "pop r14",
        "pop r13",
        "pop r12",
        "pop rbp",
        "39: pop rbx",
        ".byte 0xe9", // on to the moved start of cpu_syscall_init; its argument is still in rdi
        "anx_tscsync_j2: .long 0",
        ".balign 64",
        "85: .long 0", // 1: a processor asked in vain
        "80: .long 1", // 1: the new processor is satisfied
        "anx_tscsync_boot: .long 0", // the boot processor's APIC id as CPUID leaf 1 gives it
        ".balign 64",
        "82: .quad 0", // number of the exchange asked for
        ".balign 64",
        "83: .quad 0", // number of the exchange answered
        "84: .quad 0", // the starter's counter then
        "anx_tscsync_limit: .quad 0",
        "anx_tscsync_table: .quad 0", // address of the records
        "anx_tscsync_end:",
        limit = const super::LIMIT,
        ring = const super::RECORDS - 1,
    );

    extern "C" {
        static anx_tscsync_start: u8;
        static anx_tscsync_end: u8;
        static anx_tscsync_new: u8;
        static anx_tscsync_limit: u8;
        static anx_tscsync_boot: u8;
        static anx_tscsync_table: u8;
        static anx_tscsync_j1: u8;
        static anx_tscsync_j2: u8;
    }

    /// The functions hooked, by symbol.
    pub const SITES: [&str; 2] = ["_delay_for_interval", "_cpu_syscall_init"];

    /// The code for the log area at `pa` (64-byte aligned) and the two jumps to it. `starts`: address and first 16 bytes of
    /// each of SITES; None if one cannot be moved. `limit`: ticks after which either side gives up. `boot_apic`:
    /// CPUID leaf 1 EBX >> 24 of the boot processor. `table_va`: where the kernel finds the records.
    pub fn build(pa: u64, starts: [(u64, &[u8]); 2], limit: u64, boot_apic: u32, table_va: u64) -> Option<(Vec<u8>, [Vec<u8>; 2])> {
        let at = |p: *const u8| p as usize - core::ptr::addr_of!(anx_tscsync_start) as usize;
        let (len, entry, limit_at, j) = (
            at(core::ptr::addr_of!(anx_tscsync_end)),
            at(core::ptr::addr_of!(anx_tscsync_new)),
            at(core::ptr::addr_of!(anx_tscsync_limit)),
            [at(core::ptr::addr_of!(anx_tscsync_j1)), at(core::ptr::addr_of!(anx_tscsync_j2))],
        );
        let mut code = unsafe { core::slice::from_raw_parts(core::ptr::addr_of!(anx_tscsync_start), len) }.to_vec();
        code[limit_at..limit_at + 8].copy_from_slice(&limit.to_le_bytes());
        let at_boot = at(core::ptr::addr_of!(anx_tscsync_boot));
        code[at_boot..at_boot + 4].copy_from_slice(&boot_apic.to_le_bytes());
        let at_table = at(core::ptr::addr_of!(anx_tscsync_table));
        code[at_table..at_table + 8].copy_from_slice(&table_va.to_le_bytes());
        let mut sites = [Vec::new(), Vec::new()];
        for (i, (fn_pa, first)) in starts.into_iter().enumerate() {
            let n = prologue_len(first)?;
            let moved_pa = pa + code.len() as u64;
            let rel = (moved_pa as i64 - (pa as i64 + j[i] as i64 + 4)) as i32;
            code[j[i]..j[i] + 4].copy_from_slice(&rel.to_le_bytes());
            code.extend(moved_prologue(moved_pa, fn_pa, &first[..n]));
            sites[i] = crate::report::checkpoint_site(fn_pa, n, pa + if i == 0 { 0 } else { entry as u64 });
        }
        Some((code, sites))
    }
}
