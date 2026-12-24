# AnathemaGen9: the render engine of Intel's Gen9 graphics

For Skylake, Kaby, Coffee, Whiskey and Comet Lake (6th to 10th generation Core). Step 1 of the plan in `docs/intel-drivers.md`.

**Status (2026-12-24): a portable core that has run on a simulated chip only, never on a real one.** There is no kext yet and
nothing links it, so no installation can load it.

- `g9.h`, `g9.cpp`: chip table, wake-up, GGTT, 4 levels of page tables per client, contexts, submission through execlists, hang
  detection, reset of the render engine alone
- `g9_regs.h`, `g9_state.h`: registers and commands; the 3D state from which every context starts (i915's numbers)
- `tests/g9_sim.h`: the simulated chip; `tests/g9_test.cpp`: the tests; `tests/run.sh` runs them side by side in a few seconds

## How programs are kept apart
Each client has a context with page tables, a scratch page and a ring of its own. The chip loads them itself; nothing is swapped
by hand as on Haswell. A client's commands run without privilege from its own address space: the chip drops writes to the global
table and to all registers but a short list. Before anything of the next client runs, a batch of the driver's clears shared local
memory and what the last one left in the execution units (CVE-2019-14615). Every context starts from an image that the chip saved
after a harmless first job, never from what is in the registers. The copy engine isn't offered (CVE-2019-0155).
Pages that were unmapped are given back only after the chip's TLB was dropped (CVE-2022-0330).

## A job that doesn't end
After 3 s the render engine is stopped and reset, its client is out, the others go on. A client that closes gets 0.2 s. If the chip
doesn't answer the reset, nothing runs on it any more and no memory that it might still use is given back.

## What the tests can and can't show
The simulated chip was written from i915's source by an agent that did not see the driver, so that one misreading isn't made
twice in the same way. It is strict: a layout, an order or a wake-up that i915 keeps and the driver doesn't is a violation. Both
come from the same source all the same: what i915 doesn't say, neither knows. The guesses are marked `GUESS` in `g9_sim.h`.

To see whether the tests notice faults, 16 were put into the driver one at a time. 13 were noticed. The other three make no
difference on the model: a status entry read from the wrong start (that entry is ignored), and each of the two ways the TLB is
dropped, as the other is enough there. Both stay, because i915 needs both on real chips.

## Not there yet
- interrupts (the caller looks), system sleep, more than one client on the chip at a time, interrupting a client for a more urgent one
- shares of the engine: whoever had it longest ago is next, up to four of its jobs at once. A program can take 3 s at a time
- the engine's clock: it stays where the firmware left it, probably the lowest step, and the engine is kept awake while the driver runs
- limits for what one user's programs may take; they belong to the shared user client
