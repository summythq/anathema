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
between other programs' drawing. The chip has copy engines with a queue of their own. *Now:* `nvc_pipequeue=1` uses the first of those. Off: on the card it ran once, for 8 seconds, 77.3 frames a second against 75.7. When there is none or it is refused, all stays as before.

**3. The card's clocks stay low between short frames.** *A guess that fits the copy times.* A desktop gives the card a few milliseconds of work and then a pause. *Now:* `nvc_boost=1` or `2` asks RM for higher clocks while pictures come
(`NV2080_CTRL_CMD_PERF_BOOST`, three seconds, asked again each second). Off: it gave nothing on the card (75.8 and 73.1 against 75.7) and costs power and noise. The test counts the performance levels it sees either way.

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

**Real card (GTX 1650, 1920x1080 at 143.981 Hz, 26C5056a, build `96e1b1663713`, 24 December):** one boot on the card line, the test command passed, no Xid, no frame given up. A window moved by a program had 76.2 frames a second (54.5 with
`bdb574dc781c`), a scrolling text 62.4, and m1guelkx saw no jumps. The same window six times in that one start:

| Way | Frames a second | A gap, µs: before drawing + drawing until handed over + waiting for the drawing + for the flip + copying | Refreshes apart: 1 / 2 / 3 / more |
|---|---|---|---|
| as before (`hold off`) | 70.0 | 4717 + 7920 + 6 + 0 + 702 | 102 / 516 / 42 / 3 |
| **`hold on`, the default** | **75.7** | 5322 + 4516 + 1464 + 461 + 679 | 162 / 525 / 17 / 2 |
| and the copy engine's own queue | 77.3 | 5384 + 4565 + 1416 + 329 + 549 | |
| and the highest clocks | 75.8 | 6598 + 4777 + 561 + 36 + 363 | |
| highest clocks, without the queue | 73.1 | 6882 + 4792 + 550 + 344 + 311 | |
| as before, once more | 68.7 | 4723 + 8713 + 6 + 0 + 757 | |

So `hold` stays the default. The queue and the clocks change less than two runs of the same way differ by, and `nvc_pipequeue` and `nvc_boost` stay off. In every way "before drawing" and "drawing until handed over" are the most of a gap.
Both are WindowServer's own work on the processor, one after the other: about 10 ms for a frame, and a refresh is 6.9 ms. That is why most frames are two refreshes apart, and neither the copy nor the card's clock can change it.

**The single long gaps were the test's own.** 57, 43, 112 and 172 ms, "before drawing", all at 1.83 to 1.90 s: `deskmove` shows its window, holds it still for 1.5 s and then starts to move it, and the pause ended there. The other one, 32 to 46 ms at
about 0.4 s, is the window appearing. While the window moved, the longest gap with `hold on` was 21.7 ms, three refreshes. In the run with the highest clocks there were two real ones, 53 and 79 ms at 5.1 s, with 26 ms of copying in each: one more
reason to leave `nvc_boost` alone. The test now starts to measure when the window moves.

The drag by hand in that boot says nothing: the mouse had to be plugged in during the ten seconds. There are 20 seconds for it now.

**Host:** `tools/clientcheck` (frames held, given up, shown again; marks from others than WindowServer; the copy engine of its own, also refused), `pipecheck` (marks and switches while pipes come and go, drawings over a second), `tools/blankcheck.cpp`,
with the address and undefined-behaviour sanitizers.

**QEMU, 26C5056a, build `96e1b1663713`, faked GTX 1650, the processor draws in its place (lavapipe):** the test command passes with all six ways and prints the stages. With "before 1.4" the time is in "drawing until handed over", with the marks in
"waiting for the drawing", as meant. Each switch on the boot line reaches the desktop. With shaders being compiled 64 drawings took more than a second and their
frames were given up; all 64 ended afterwards, so no mark was lost. `pipectl` without root is refused (0xe00002c1) and changes nothing. **Its frame rates say nothing about a card:** the processor that draws is the one
that WindowServer needs, so there is nothing to overlap.
