# Native wait timeout on 27.3 (#430)

This is a diagnostic for [the single reported panic](https://github.com/summythq/anathema/issues/430).
The photo identifies CPU 6 as the waiter. The other CPU, its instruction pointer
and the cause are unknown. There is no new evidence implicating NVClean.

## Using the diagnostic

No new loader or kext collection is required for the **26C5056a** layout below.
The boot argument alone cannot instrument a stock kernel. Work on a private
copy of the matching `xkernel`. From this directory, on the host, run

```sh
python -m pip install keystone-engine==0.9.2
python panic_cpus.py patch xkernel xkernel.diag
```

The tool accepts only the pinned 26C5056a kernel or the portable stick variant
of that build. It verifies the whole SHA-256, all three original relative calls
and zero padding before writing a new file. It refuses current main's 26C60
kernel. Keep both images private. No command here installs anything to boot media.

For a future diagnostic boot, the matched set needs the diagnostic copy as
`xkernel` and the separate space-delimited token `-anxcpus` in its effective
`xargs.txt` (or trial arguments), within the first 1023 bytes. Leave the
timeout alone. Without that token the hooks just forward calls without
recording. Restore the original image to remove the hooks entirely.

If the panic returns, photograph it first if possible. **Warm restart directly
into the same loader**, with no power-off or intervening OS. Save a private
copy of `anathema/kernel-prev.log` before another loader start. Then run

```sh
python panic_cpus.py read kernel-prev.log
```

Keep the log, report and decoded output private. They can contain boot identifiers,
kernel addresses and saved return addresses. The decoder needs only Python 3.
A bad wait header is fatal. A damaged CPU row is omitted and reported with
a nonzero exit. A completely lost row is indistinguishable from an unwritten one.

## What can survive on a PC

Based on [the older loader](https://github.com/summythq/anathema/blob/5539338a/crates/anathema-xboot/src/main.rs)
and its [layout](https://github.com/summythq/anathema/blob/5539338a/crates/anathema-xboot/src/patches.rs).
The exact USB loader and reset behavior of this board have not been tested.

* Files already written to the ESP survive power loss. `boot.log` covers the
  loader up to handoff and can be replaced on the next start. `boot-try.log`
  preserves a trial's loader log. Neither streams the running kernel's panic.
* The loader zeroes and reserves RAM at 96 MiB if the collection leaves room.
  It relocates msgbuf (512 KiB), the panic/debug buffer (16 KiB reserved) and
  mirrors kprintf (256 KiB), subject to its byte checks. This code path does
  not require `anxlog=1`. Only the **next** loader reads the magic and saves
  the nonzero bytes to `kernel-prev.log` on a writable ESP. Missing magic can
  replace the file with a no-log message. A later stage builds `report.txt`
  from surviving data. `xreport` adds checkpoints and panic exit hooks that
  write back caches and reset. It changes boot behavior and is optional here.
* Firmware memory training, clearing, reuse, a cold boot, a failed ESP write
  or a hang before reset can defeat recovery. Serial output requires an
  external recorder. A screen image requires a photo.
* In this kernel `nvram_paniclog` defaults to 1 (0x405790).
  `_paniclog_flush_internal` can pack text and call the platform expert.
  IODTPlatformExpert needs a provider and IODTNVRAM::savePanicInfo at
  0xa459e0 returns zero. This PC configuration lacks the Apple NVRAM driver.
  The loader using UEFI variables before handoff gives no persistent kernel
  panic store. There is no dependable panic variable to recover here.
* [XNU debug bits](https://github.com/apple-oss-distributions/xnu/blob/main/osfmk/kern/debug.h)
  for `debug=0x14e` are panic serial printing (2), debugger NMI handling
  (4), kernel printing (8), [KDP ARP](https://github.com/apple-oss-distributions/xnu/blob/main/osfmk/kdp/kdp_udp.c)
  (0x40) and the obsolete screen bit (0x100). Actual output depends on the
  console/debugger. These bits neither force a per-CPU dump nor request
  panic core transfer (0x400) or panic log transfer (0x2000).

## Evidence and interpretation

Offsets below are relative to `0xffffff8000000000`, from disassembly of
27.3 xnu-13432.61.2~18 RELEASE_X86_64 on the 26C5056a stick build.

* **W**. The send path (0x2d91af, 0x2d927d) checks the running processor and
  its active thread, sets the word at thread + 0x76 to 1 and calls 0x40e330.
  The second pass takes a thread reference, then 0x2a6557 waits on thread
  + 0x74. The panic call at 0x28fef0 still has the address in RSI and the
  observed value in ECX. Three checked return PCs identify this specific
  wait. Recover the thread by subtraction, its TID at +0x728 and last CPU
  via +0x4c0 then +0x48 (also see `_thread_tid` and
  `_dtrace_get_thread_last_cpu_id`). Compare the panic word with the later
  sample. A late acknowledgement or migration can change the answer.
* **C**. Before entering panic, sample the first 16 `_cpu_data_ptr` entries
  up to `_real_ncpus`. Compare +0x10 (active thread) against the waited-on
  thread. A unique MATCH agreeing with last_cpu while 0x10000 is still set
  is the strongest evidence. Missing or conflicting evidence is inconclusive.
  The interrupt entry at 0x203a7b increments preemption and interrupt depth.
  Nonzero IRQ depth suggests interrupt context. Preemption depth alone cannot
  establish whether interrupts were enabled.
* CPU signals +0x48 bit 3 is set before the LAPIC send. The signal handler
  copies signals to +0x4c, clears bit 3 at 0x40b0b6, then enters 0x2afbc0,
  which takes the thread lock before clearing the acknowledgement at 0x2afd19.
  Pending, prior and cleared bits are clues. A shared/coalesced bit has no
  request ID and cannot prove hardware delivery or completion. A debugger
  reply is a separate event.
* **R**. XNU's own `_mp_kdp_enter` sends debugger signals and can escalate
  to NMI. Sample the responder's own saved state at the debugger IPI
  (0x40afb9) or early NMI call (0x40ab58), before a possible halt.
  Both keep the frame in RBX. Record vector, active thread and, for kernel
  mode, RIP, RFLAGS (IF is bit 9), RSP, RBP and up to two return candidates
  on the same mapped page. Compare the later active thread again. Zero
  return slots indicate no usable frame. These are later samples. A CPU that
  never enters either hook cannot supply fresh registers or a stack. Never
  follow a remote interrupt-state pointer or infer SMM from a missing row.

## Limits and host checks

Three five-byte calls redirect through padding at 0xc4d240, after xboot's
kprintf stub and before 0xc4d700. Rows use only the last page of the loader's
panic reservation (0x608b000). Require the relocated base, 0x3000 debug
size and ANXLOG01 magic. An extended debug buffer disables capture.
One 256-byte header slot, 16 × 96-byte CPU slots and 16 × 144-byte reply
slots fit exactly. ASCII survives the loader's NUL removal. Each row has
an FNV-1a checksum and final marker. One compare-and-exchange claims the
first record without retry. No lock acquisition, allocation, external
calls, polling, new IPIs or storage I/O. XNU's original debugger waits
are unchanged. Flush completed rows and the loader magic when CPUID
advertises 64-byte CLFLUSH. This cannot guarantee RAM retention.

```sh
python -m pip install unicorn==2.1.4 keystone-engine==0.9.2
python -m unittest -v
```

Set `ANATHEMA_KERNEL` to the matching private input for the optional test.
It instruments in memory, executes the real wait chain with a synthetic
clock and runs the two handler entries up to their original callees.
Unicorn instruction tests do not validate hardware interrupts, firmware
reset, cache persistence, actual boot or recovery.
