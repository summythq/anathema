# Where a frame's time goes

Written 23 December 2026, for a desktop drawn by the card ([DESKTOP-TU116.md](DESKTOP-TU116.md)). **What is measured on the GTX 1650 and what is only read from the code is marked.** The fixes here have run on the build machine and in QEMU, not on a card.

## The question

On the GTX 1650 at 144 Hz a moving window stays near 55 frames a second, and one dragged fast sometimes jumps. A frame has 6.9 ms.

**Measured there** (build `bdb574dc781c`, `nvc_pipecopy=1 nvc_pipeflip=1`):

- Our part is short: 0.9 to 1.2 ms for a copy, 0.0 to 0.2 ms of waiting for a flip, no frame dropped or replaced. From the end of one frame to the arrival of the next: 14.5 ms.
- WindowServer is not held to 60: with a small window, or a program that does not wait for the display, the same path carried 140 to 175 frames a second.
- It does not follow the vertical blank while a window moves: in 10 s it listened to 23 to 197 blanks and showed 486 to 549 frames.
- Single copies took far longer than the average says: 59.4 ms and 17.2 ms.
- The same copy took 0.44 ms under steady work, 0.9 to 1.2 ms while a window moved, 2.9 ms on a quiet desktop.

## What was found

**1. WindowServer and the card worked one after the other.** *From the code; the effect on the card is not measured.* A command buffer that draws a display surface was reported "scheduled" only when the card had finished it, because this driver could not
hold a frame back: its interface was 1.3, and the Metal layer asks for 1.4 (`metal/runtime/twin.mm`). WindowServer waits for "scheduled" before it hands a frame over and begins the next. So each frame's drawing was added to the
frame time and could not overlap with anything. *Now:* interface 1.4. The layer marks a surface while the card draws into it (`AGPU_TWIN_BUSY` / `IDLE`, `kext/AnathemaFB/AnaBusyMarks.h`, the same rules as for virtio-gpu), and `scanpipe.cpp` holds the
frame until the marks set before it are gone, woken by the last of them, 100 ms at most. After 100 ms the frame is shown as it is, and once more when its drawing is done, unless a newer one came. `nvc_pipehold=0`: as before.

**2. The frame's copy waited in the graphics engine's queue.** *From the code; it fits the single copies of 17 and 59 ms.* The copy engine used is the one that shares its queue (runlist) with the graphics, so a copy starts only when the card gets to it
between other programs' drawing. The chip has copy engines with a queue of their own. *Now:* `nvc_pipequeue=1` uses the first of those. Off, because it has not run on a card. When there is none or it is refused, all stays as before.

**3. The card's clocks stay low between short frames.** *A guess that fits the copy times.* A desktop gives the card a few milliseconds of work and then a pause. *Now:* `nvc_boost=1` or `2` asks RM for higher clocks while pictures come
(`NV2080_CTRL_CMD_PERF_BOOST`, three seconds, asked again each second). Off, because it has not run on a card and costs power and noise. The test counts the performance levels it sees either way.

**4. One missing signal of the vertical blank left a hole of 25 ms.** *Measured on the card once in 70 s, and reproduced in `tools/blankcheck.cpp`.* The timer now fills in a single missing blank after a frame and a half, and the card keeps its
place. If it stays silent for 25 ms the timer takes over, as before.

**5. New shaders.** *Seen in QEMU only, with a driver that draws on the processor: up to 16 s for one.* WindowServer stands still while a pipeline is compiled. The result is kept across starts, so it can only happen the first time an effect is
used, and after a new Metal layer. The test lists every wait of 100 ms or more. Nothing was changed.

Not a cause, by the numbers above: the copy's own time, the flips, dropped frames. Not looked into: programs translated by `m27aot`, and WindowServer's own work on the processor. The stage "before drawing" below holds both.

## How it is measured

Averages hide a late picture, so `src/kext/scantimes.h` keeps the longest gaps between two pictures, each with its stages. They add up to the gap; what overlaps with the picture before is not counted twice.

| Stage | From | To |
|---|---|---|
| before drawing | the picture before is done | WindowServer gives the first drawing for this one to the card |
| drawing until handed over | | the frame is handed over |
| waiting for the drawing | | the card has drawn it |
| waiting for the flip | | the flip before has happened |
| copying | | copied, and the flip asked for |

Beside them: how long the card drew, how long after a blank WindowServer began, and how many gaps were 0, 1, 2 ... 7 or more refreshes long. More than half a second is counted as a pause. "Given up" are frames shown before
their drawing was done; "over a second" are drawings that took that long, with how many of such ended after all: the rest lost their end, which would be a fault of ours. The driver's log has the three longest gaps
of every ten seconds. The first stage needs a Metal layer that marks surfaces, otherwise it goes up to the hand-over.

**In one start**, without another build or boot line, as root (`tools/desktop/pipectl.c`):

    pipectl hold on|off   queue on|off   boost 0|1|2   measure on|off

`measure off` prints what was measured since `on`. The next start of macOS forgets all of it. `card/desktop/t` goes through the ways with the same moving window, once more the first one at the end, then asks for a window dragged by hand in
two of them. It also writes down the performance levels, WindowServer's processor time, the Metal layer's messages and a sample of WindowServer (`windowserver-….txt`).

**Reading it:** compare with the last run ("as before, again"), not only with the first: in QEMU the first had 9 frames a second and the last 22, in the same start. If "drawing" shrinks with `hold on` and the frame rate goes up, it was 1. If the longest gaps are "copying" and go away with `queue on`, it was 2. If all of it gets shorter with `boost 2`, 3. If "before drawing" is
most of the time in every way, it is WindowServer's own work on the processor: then the sample and its processor time say more.

## Tested

**Real card: nothing of this.** The numbers under "The question" are from build `bdb574dc781c`, before any of the changes.

**Host:** `tools/clientcheck` (frames held, given up, shown again; marks from others than WindowServer; the copy engine of its own, also refused), `pipecheck` (marks and switches while pipes come and go, drawings over a second), `tools/blankcheck.cpp`,
with the address and undefined-behaviour sanitizers.

**QEMU, 26C5056a, build `96e1b1663713`, faked GTX 1650, the processor draws in its place (lavapipe):** the test command passes with all six ways and prints the stages. With "before 1.4" the time is in "drawing until handed over", with the marks in
"waiting for the drawing", as meant. Each switch on the boot line reaches the desktop. With shaders being compiled 64 drawings took more than a second and their
frames were given up; all 64 ended afterwards, so no mark was lost. `pipectl` without root is refused (0xe00002c1) and changes nothing. **Its frame rates say nothing about a card:** the processor that draws is the one
that WindowServer needs, so there is nothing to overlap.
