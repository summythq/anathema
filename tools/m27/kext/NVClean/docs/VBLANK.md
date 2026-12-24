# The vertical blank, and the guard against a stuck interrupt

**On the GTX 1650 since 23 December 2026, normal line: the signal comes from the card.** The desktop drawn by the card, where macOS uses it, has not run on a card. What was tested where is at the end.

## What macOS gets

Until 23 December NVCleanFB had no vertical blank. On the normal line macOS got no beat from the display at all; on the card line (`nvc_pipe=1`) AnathemaGA ran a timer at the mode's rate, which drifts against the screen.

| Boot line | Vertical blank |
|---|---|
| nothing, or `nvc_vbl=1` | the card's own, and a timer whenever the card gives none |
| `nvc_vbl=2` | the timer alone |
| `nvc_vbl=0` | none, exactly as before: AnathemaGA's timer on the card line, nothing on the normal line |

Two can listen: IOFramebuffer registers on every line, and on the card line AnathemaGA's display pipe does, which switches its own on only while something moves. **On the normal line macOS registered in QEMU but never switched it on**, not even with a Metal window turning. There the card's signal is only checked once when the display lights, and it can change nothing that macOS does. The comparison that counts is the card line with and without `nvc_vbl=0`.

**Where the card's comes from.** NVKMS's interface for the kernel offers a vertical blank callback, but through semaphores of the core channel that Turing's display does not have (`SetupVBlankRgSemaphoreInterrupt` is empty there).
RM has an older one for every display, class `NV9010_VBLANK_CALLBACK`, which NVKMS itself uses (`nvRmAddVBlankCallback`). `src/rm/kapi_mem.c` takes that. It runs inside RM's interrupt handling, so it only notes the time and wakes a thread
(`src/kext/vblank.cpp`), which calls the listeners.

**The fallback** (`src/kext/vblpace.h`): the timer goes first. The card takes over after ten blanks in a row that are a frame apart, give or take a quarter. If one signal is missing, the timer gives that blank after a frame and a half and
the card keeps its place ("filled in" in the property; new after `bdb574dc781c`, where the gap was 25 ms, seen once in 70 s on the GTX 1650). If the card is silent for three frames, or 25 ms if that is longer, the timer goes on at once and
the card has to prove itself again; after five such losses it stays with the timer. A signal less than half a frame after the last one is not passed on. So whoever waits for a blank gets one, whatever the card does.

To see it: `ioreg -r -c NVCleanFB -d 1 | grep NVCleanBlank`. The rate there is over the time in which somebody listened.

## The guard against a stuck interrupt

An interrupt line that never goes quiet would keep the processor busy for ever, so the driver switches it off when RM keeps saying "not mine". The old rule was: more than 2000 such calls in one second, and it stayed off until the next start.

**destinal saw that go wrong on an RTX 3050 Ti in a VM: many short submissions looked like a storm. It can happen on TU116 in the same way.** From the source, not from a measurement: RM answers "nothing to do" when the pass before has already served
the event (the card raises its message while the handler still runs), and when the GPU's lock is taken. Neither depends on the chip. So a program with more than about 2000 short submissions a second could reach the limit. With the interrupt off RM
went on by polling, which is why completions still came.

**The new rule** (`src/kext/irqguard.h`): it is a storm only if there were more than 2000 empty calls in a second **and** more than eight times as many as calls with work. Then the interrupt is off for one second, the driver polls every
2 ms, and tries again; if it happens again, 2, 4, 8 … up to 64 seconds. destinal's own fix is not published; this one is independent of it.

**The vertical blank and the guard do not touch each other.** RM claims the blank's interrupt, so it counts as a call with work: 144 a second, which neither reaches the limit nor hides a real storm (a stuck line makes far more than eight times that). While the
interrupt is off no blank comes from the card, and the timer does it.

To see it: `ioreg -r -c NVCleanGPU -d 1 | grep NVCleanInterrupt`. "over the old limit N times" says in how many seconds the old rule would have switched it off; "storms" how often the new one did. The test command of the desktop package
(`card/desktop/t`) prints it after six seconds of short jobs through Metal, as many as the card takes.

## Tested, 23 December 2026

**Host** (`tools/blankcheck.cpp`, part of every build): 22 checks of both rules against a model of the card and a clock of its own: no signal, one that stops, comes back, comes and goes, comes twice, late or at another rate; 15000 short submissions a second, each with an empty
call; a stuck line with and without a vertical blank, for a moment and for good.

**QEMU, macOS 26C5056a, faked GTX 1650 at 60 Hz.** The blank and the interrupts are made by a thread; RM's own delivery is **not** tested by this. "Card line": the desktop goes through the display pipe, with the processor in place of the card, and a window is moved.

| Case | Seen |
|---|---|
| the card gives a steady signal, card line | accepted after 11 to 21 signals; the accelerator follows it and runs no timer of its own; 57 to 59 a second while it listens |
| it stops and comes back every 15 s | the timer takes over each time, then the card again; the window keeps moving |
| it stops for good | the timer takes over; the window keeps moving, 12.6 frames a second |
| it never comes | the timer from the start; the window moves |
| the driver refuses it | the timer from the start |
| `nvc_vbl=2` | the timer only, 16.6 ms apart |
| `nvc_vbl=0` | nothing from NVCleanFB; the accelerator's own timer, as before; 12.0 frames a second |
| normal line | the card's signal is accepted, but macOS never listens. The turning window ran at 12.8 frames a second with it and 8.9 with `nvc_vbl=0`, one run each: that says little, the PC was doing other things |
| 15000 calls with work and 15000 without, a second, for 5 s | no storm: the interrupt stays on |
| 60000 calls without work and 100 with, a second, for 5 s | three storms, each found after about 2000 calls; tried again after 1 and 2 s and on at the end |

The case at half the rate gave no answer in the VM (the PC was busy); it is covered by the host check only.

**GTX 1650, one boot, 23 December, build `cc6a23a24767`, normal line** (`card/b`):

| What | Seen |
|---|---|
| the card's vertical blank | comes: 11 signals, none lost, and the driver chose it over the timer. macOS did not listen, as in QEMU |
| short jobs through Metal | 70095 in 6 s, 11672 a second, 0 failed, 0 bytes wrong |
| interrupt calls | 86464 with work, 0 without; 0 storms, no Xid. So these jobs would not have set off the old rule on this card either |
| the turning window | 12.2 frames a second at 1280x800, 22.7 at 160x100, 30.4 without display sync |

Not measured on the card: the rate of the blank over a longer time, and anything that listens to it.
