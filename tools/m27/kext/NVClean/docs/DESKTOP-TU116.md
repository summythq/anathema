# A desktop drawn by the card on TU116 (GTX 1650), macOS 26C5056a

Written 23 December 2026. **It runs on the GTX 1650 since that evening** (build `bdb574dc781c`, four boots): "Tested" below says what ran and where. Metal for single programs did pass on the card ([METAL-TU116.md](METAL-TU116.md)).

    WindowServer -> Metal -> AnathemaMetal.bundle -> libanametal -> NVK -> AnathemaGPU (NVClean) -> card
    the finished frame -> AnathemaAccel's display pipe (IOPresentment) -> NVCleanFB -> scanpipe.cpp -> the lit surface

## What it takes

| What | Where |
|---|---|
| NVClean of this branch, the current AnathemaAccel and AnathemaMetalNub | in the kernel collection, one for both desktops: "One collection" below |
| boot line | the normal one plus `nvc_pipe=1 anametal=1 anaiop=1 kernel_stack_pages=8` |
| the Metal layer and NVK | `metal/i`, as in METAL-TU116.md |
| two places in the shared cache changed, one preference file moved away | `desktop/i`, below |
| `\anathema\xpat-wc` on the boot stick, an empty file | wanted, not needed: see "Writing to video memory" |

The card copies the finished frame into a second surface, and the display switches to it at the vertical blank. `nvc_pipecopy=0` and `nvc_pipeflip=0` turn that off, one by one. When a copy fails, the processor
does it from then on; without memory for two surfaces, or after a flip that fails, there is one. Up to build `bdb574dc781c` both had to be asked for (`=1`), which still works.

## One collection

The boot line decides who draws the desktop:

| Boot line | What happens |
|---|---|
| no `anametal`, no `nvc_pipe` | the plain desktop, drawn by the processor. AnathemaAccel takes an NVIDIA card only when it has the property `AnathemaHeads`, and NVClean sets that only with `nvc_pipe=1` and `anametal=1` |
| `anametal=1` | the same, and AnathemaMetalNub offers Metal to single programs |
| `nvc_pipe=1 anametal=1 anaiop=1 kernel_stack_pages=8` | the card draws the desktop. AnathemaMetalNub stays away, so WindowServer cannot find it before AnathemaAccel |

Until `bdb574dc781c` there were two: the plain one had an older AnathemaAccel and the nub, the other the current AnathemaAccel and no nub. Nothing but history was behind that.

## The changes on the disk

The installer of macOS under Anathema changed the shared cache of 26C5056a in two ways that keep CoreDisplay off the display pipe ("fix39", "fix40"). Both have to go, and one check of CoreDisplay for the
framebuffer's maker has to let ours pass. In `/System/Library/dyld/dyld_shared_cache_x86_64` (920,780,800 bytes, UUID `51107703-62ba-38cd-88a0-69b985b64f5a`):

| File offset | Before | After | What |
|---|---|---|---|
| 127250272 | `31 c0 c3` | `80 3d 16` | `UseIOPresentment()` gets its own first bytes back: fix40 had made it answer "no" |
| 128108660 | `01` | `02` | CoreDisplay's class for a framebuffer of an unknown maker: as for a built-in GPU |
| two entries of the code directory | | | SHA-256 of the two 4 KiB pages above |

68 bytes in all. SHA-256 of the file before `591498963a495da8cced87dc1304d954f084492909ebe607006679a54e73dcbc`, after `6e5950aee485b3f47bbd58d04fb7757f20689f3e1499bb8a57c2440707c00c94`. And
`/Library/Preferences/com.apple.CoreDisplay.plist` (`useIOP` and `useIOP_onIG` set to no, fix39) is moved away.

`tools/desktop/cachefix.c` makes the change. It checks the UUID, the form of the signature, 8 to 13 bytes on both sides of each place and the checksum of every page first, writes a new file, reads that back
from the disk and checks all of it again. Everything it does not know is refused. The installer refuses more: only the file with exactly the first SHA-256 is taken, and only the second may come out.

**What this relaxes.** The shared cache is the code of nearly all of Apple's libraries. On an Anathema disk it is already signed again without a certificate, so nobody vouches for it but its checksums. This change
keeps it that way and turns no check off: no boot argument, no SIP setting, and the kernel still checks every page against the file's own checksums. The guard is one more program that runs as root at each start.

## Installing, and the way back

    sudo sh /Volumes/SMOKE/card/i          install: the Metal layer (in place of an older one), then this (needs 6 GB free, keeps 0.9 GB).
                                           Installed by an older package: only our files that differ are replaced, the shared cache is not touched
    sudo sh /Volumes/SMOKE/card/i undo     take it back; also: sudo sh /private/var/db/anathema-desktop/i undo
    sudo sh /Volumes/SMOKE/card/i check    is it installed, and right?
    sudo sh /Volumes/SMOKE/card/desktop/t  the test, five minutes; it also tells the guard that the desktop is there
    sudo sh /Volumes/SMOKE/card/b          the vertical blank and the interrupt, one minute, on any boot line; changes nothing
    sudo sh /Volumes/SMOKE/card/m          a newer WindowManager, so that dragged windows stay visible ([WINDOW-DRAG.md](WINDOW-DRAG.md)): show, set, undo
    sudo sh /Volumes/SMOKE/card/w          WindowServer's QuartzCore switches ([WINDOW-DRAG.md](WINDOW-DRAG.md)): show, set, undo

In order: the checks above, free space, a full copy of the old file compared by SHA-256, the new file under another name, the kernel's own test of it (`cachefix try`: signature taken, every page read as code), the
guard, then the preference file, and last the new file over the old one in one rename. A cut before that leaves the old one in use, a cut after it the new one, never half of one.

**The guard** (`g`, a LaunchDaemon) runs at every start while this is installed. It needs no screen and no keyboard. It takes everything back and starts macOS again when

- the start before ended in the middle (panic, freeze, power),
- after 150 s there is no login window,
- after 150 s there is no picture in the memory the display shows (the driver looks at 64 of its pixels once a second) and WindowServer is not working on one. While it uses 3 s of processor time in 30 s it gets longer, 10 minutes at most: the first start of a
  fresh system makes every shader and has much else to do. A screen that stays black is taken back in any case,
- WindowServer ended three times in that time,
- with `nvc_pipe=1`, nobody said within ten minutes that the desktop can be seen (`card/i ok`). Once is enough. From then on the guard looks for no picture in that start, and `card/i ok` says so only when the guard has noted it,
- on any boot line, the accelerator has a display pipe on a display that NVClean did not light, 150 s after the start. Without a pipe (other drivers without NVClean, a line without `anaiop`) the desktop is there and nothing is taken back; an older guard did that too (QEMU, 24 December 2026).

It also finishes an installation or an undo that was cut off. Its log is `/private/var/db/anathema-desktop.log`, and a copy goes to the stick if that is there.

**With the changed cache, the normal collection and boot line still reach the normal desktop**, also with `nvc=0`: without a display pipe CoreDisplay draws as before. **The exception, found in the review, with AnathemaAccel up to
23 December:** if AnathemaGA attaches to a display that NVClean did not light, macOS runs but shows nothing; only the boot text stays. That happens on QEMU's own graphics card, which AnathemaGA matches, so this disk was dark in a plain VM. On a
PC with the GTX 1650 AnathemaGA comes only with `nvc_pipe=1`. The guard takes the change back in that case, 150 s after the start, and restarts. `main` has changed AnathemaGA since (223da51e): it offers such a display no pipe any more.
The guard still looks for that case, because older collections can start on the same disk.

**What the guard cannot help with:** if the kernel did not take the changed cache, no program would start, whatever the boot line, and the guard is a program. Against that stand the exact checksum (the file is the one that
ran in QEMU, byte for byte), the kernel's test before it is put in place, and the single rename. The old file is then still on the disk, in `/private/var/db/anathema-desktop/old/cache`, and can be put back from another
system that can write to the volume.

## Turing in the display path, checked against NVIDIA's open source (620.70.06)

`scanpipe.cpp`, `cardcopy.cpp`, `scantwin.h` and the flip in `kms.c` had run only on Blackwell.

| What | TU116 | Source |
|---|---|---|
| Copy class | `TURING_DMA_COPY_A` 0xC5B5, the only copy class the chip has; picked from the list RM gives | `g_gpu_class_list.c` |
| LAUNCH_DMA 0x300 | not pipelined (1:0 = 2), flush (2), pitch in and out (7, 8), many lines (9), virtual addresses (12, 13 = 0): the same bits | `class/clc5b5.h` |
| Addresses, pitches, length, lines: 0x400 to 0x41C | the same offsets; the upper half of an address has 17 bits | `class/clc5b5.h` |
| Method headers, semaphores, work token | already in use by the user client on this card | `class/clc46f.h` |
| Page kinds: 0 for a pitch surface, 6 for blocks | the same | `tu102/dev_mmu.h` |
| Display classes C570, C573, C57A, C57B, C57D, C57E | in the chip's list; the modesetting core picks them | `g_gpu_class_list.c` |
| The flip | NVIDIA's own code (KAPI) for all families; nothing of ours knows the generation. Its event has not been seen on Turing | `nvidia-modeset/kapi` |
| Registers | `scanpipe.cpp` and `cardcopy.cpp` touch none | |

**No class, method or page kind had to change.** What did:

- **Rows below a frame that is shorter than the screen** were cleared in the first surface, also when the second one was being drawn (`nvc_pipeflip=1`).
- **A flip whose end is never reported** froze the picture: later frames went to the surface that was believed hidden. Now every frame goes to both.
- **New counts on the framebuffer** for the guard and the test: `NVCleanPipeFrames`, `NVCleanPipePicture`, `NVCleanPipeBlack`.
- **New line in the log:** how fast the processor writes to the lit surface.

`tools/clientcheck` now runs all of it, as Turing and as GB20x, against the model of RM and the card: frames by the processor and by the card; a copy that fails, a card that hangs, a method the card refuses; flips, a
refused one, one that is never reported; twins and a stale one; sizes and formats that do not fit; and each of the 41 RM calls refused once. Five faults put into the code on purpose were all found.

## 144 Hz

A frame has 6.9 ms. Expect uneven ones in this first version:

- The vertical blank is the card's own since `cc6a23a24767`, with a timer in reserve ([VBLANK.md](VBLANK.md)). `nvc_vbl=0` brings back the accelerator's timer, which drifts against the screen: the boot to compare with.
- After a flip `scanpipe.cpp` waits in steps of a millisecond, for up to 100 ms.
- With `nvc_pipecopy=0` the processor copies each frame, 8.3 MB, over PCIe. With `xpat-wc` that should take a few milliseconds (15 in QEMU), without it about 200: five frames a second.
- One copy by the card that takes longer than 200 ms pauses the card's copying until that copy is done; the processor copies meanwhile, and the last picture is shown once more afterwards. An error of the card still ends it until the next start.

`nvc_60hz=1` in the boot line lights the same picture at 60 Hz: the comparison to make if 144 Hz looks uneven. It works for every line here.

## 26C5056a or 26C62?

The package knows both, each with its own places and checksums, and refuses every other build: [26C62.md](26C62.md). On the card only 26C5056a has run.

## Writing to video memory: `\anathema\xpat-wc`

macOS asks for write-combining when it maps the screen. On AMD processors the boot loader's patch set for them changes that memory type to uncached, so every pixel goes over PCIe on its own. **On the GTX 1650's PC that
is so today:** three boots show about 0.2 s for clearing 8.3 MB, 42 MB/s. An empty file `anathema\xpat-wc` on the boot stick makes the loader keep the type. Anathema's loader has had this for longer; it is not new here.
In QEMU the copy of one frame takes 830 ms without it and 15 ms with it. It concerns every such mapping, also NVIDIA's code, which is what that code expects (Linux does the same). It works for the normal desktop, too.

## Tested, 23 December 2026

**On the GTX 1650, 23 December 2026, build `bdb574dc781c`: the card draws the desktop, Liquid Glass included.** 26C5056a, 1920x1080 at 144 Hz, `xpat-wc` on the boot stick, one boot for each line, `RESULT PASS` in every test, no Xid,
no interrupt storm, no failed job. The two numbers of the copy line are two runs in the same boot.

| Frames a second | processor copies | card copies (`nvc_pipecopy=1`) | and flips (`nvc_pipeflip=1`) |
|---|---|---|---|
| a window moved by a program | 47.1 | 48.6 / 54.9 | 54.5 |
| scrolling text | 46.1 | 57.5 / 51.5 | 62.2 |
| a Metal window, 1280x800 | 48.4 | 68.6 / 52.7 | 69.0 |
| the same, 160x100 | 72.5 | 140.7 / 140.3 | 141.9 |
| the same, not waiting for the display | 119.6 | 181.5 / 170.9 | 175.0 |
| short jobs a second, none wrong | 11878 | 12686 / 10899 | 11836 |
| one frame's copy under steady work | 9.7 ms | 0.48 ms | 0.44 ms |
| seen on the screen | | tearing | no tearing; a window dragged fast sometimes jumps |

Vertical blanks on the flip line: 1 lost, 4 given by the timer. On the normal line the same evening a dragged window, a scroll and a Metal window had 32.4, 141.7 and 64.7 frames a second (`card/b` with `xpat-wc`).
**Not tried:** `nvc_vbl=0` and 60 Hz on the card's desktop, sleep, long use. macOS refuses screenshots there.

**Host:** `tools/clientcheck` (as above), `tools/cursorcheck` 264 checks, `tools/desktop/cachecheck.py` 25 of 25: the change and its way back give the exact files, and a wrong UUID, a wrong byte at or around each place, a damaged
page, a cut file and an unknown signature are refused with nothing written.

**QEMU, macOS 26C5056a, on copies of a disk.** The GTX 1650 is faked: it lights a surface in the VM's memory, takes RM's calls and has the cursor plane. It cannot draw, so a Vulkan driver on the processor (lavapipe) stands in for it.
"Taken back" means: the shared cache has its old SHA-256, the preference file its old size, and nothing of ours is left.

| Case | Seen |
|---|---|
| install over an older Metal layer | 98 s, `check` right |
| card line | Dock after 34 s; WindowServer has `libanametal` loaded; the test command passes, except that macOS gives no screenshot; the guard is content after 150 s |
| WindowServer killed | a new one on the Metal layer, picture again |
| normal line, changed cache | the normal desktop |
| undo, then the card line on the old cache | taken back; the normal desktop, drawn by the processor |
| **black screen** (NVK on the faked card, which draws nothing) | no Dock in the picture; taken back and started again 217 s after the start, by itself |
| **plug pulled** during the first start with the card | the next start takes it back and starts again, after 58 s |
| **WindowServer killed three times** | taken back, started again after 104 s |
| **nobody confirms** | taken back, started again after 665 s |

After each of the last four the next start, still on the card line, reached the normal desktop.

With the last change of the guard (the accelerator on a display that NVClean did not light) install, card line, `nvc=0` and that dark display were run again: the first three stay, the last is taken back after 200 s.

**20 minutes without touching it, card line:** the same WindowServer, the guard content. After 10 minutes macOS puts the display to sleep; the picture stands still, since the head is not turned off. After waking (`caffeinate -u`) new
frames come and the pointer is back on its plane. **A mouse move did not wake it, on the normal line either, and one tap on Shift did not on the card line.** Why is open; for tests, `pmset -a displaysleep 0`.

The pointer is on the plane on the card line as well.

A dead display (the card line on a VM without any NVIDIA card) and programs that never answer the guard (`ioreg`, `dmesg` replaced by ones that hang) were taken back, too: 210 s and 494 s after the start.

**Power cut during the install**, after 3, 10, 20, 35, 50, 75 and 85 seconds: every time the next starts reached the normal desktop, with either the old files (up to 75 s) or the complete new ones (85 s), never a mixture. After a cut in
the copying a folder of ours is left; `card/i check` says so and `undo` removes it.

**Power cut during the undo**, after 1, 3, 6, 10 and 15 seconds: the guard finished the undo in the next start, and the start after that removed the last of our files.

**The installer, again and again:** the Metal part 25 times and all of it 3 times in one start, no failure. In one of the runs before, one file could not be copied from the stick; the installer said so and took everything back. The cause
was not found and it never came again. It now tries each file three times.

### Build `96e1b1663713`: one collection, update

**Real card, 24 December, two boots with the same file, both passed.** Card line: `RESULT PASS`, 76.2 frames a second for a moving window (54.5 before), 62.4 scrolling, a Metal window 71.5, a small one 142.9, without sync 199.9; 65,958 short jobs, none
wrong; no Xid, no interrupt storm, no frame given up, no shader WindowServer had to wait 100 ms for. Plain line: the normal desktop, 0 errors, 67,904 short jobs, none wrong, the blank from the card. Where the time goes: [FRAME-TIMES.md](FRAME-TIMES.md).

QEMU, 26C5056a, 24 December. Same disk as the user's: installed by the package of `bdb574dc781c` and confirmed. One collection for all of it.

| Case | Seen |
|---|---|
| card line; `card/i` of the new package; the test command | updated, the shared cache untouched, `RESULT PASS`, the guard content |
| plain line on the changed cache, with and without `anametal=1` | the normal desktop; AnathemaAccel leaves the card alone, the nub is there with `anametal=1` |
| undo there | shared cache and preference file as before |
| `nvc_pipecopy=0`, `nvc_pipeflip=0`, `nvc_pipehold=0`, `nvc_pipequeue=1 nvc_boost=2` | each reaches the desktop, a moved window is shown |
| fresh install, then the first start on the card ends in a hard reset, or in a pulled plug | taken back in the next start, normal desktop. A real panic could not be caused in this VM |
| black screen; nobody confirms | taken back after 221 s and 737 s, normal desktop |
| the real file (no faked card) in a VM without an NVIDIA card, on the three lines | the normal desktop; also with the changed cache, which was dark there before |
| the update of a package with other files, plug pulled ten times: 0.5 to 5 s after its start and just after files were replaced | everything right after each restart; the update run again finishes, or both undos give the old disk |
| that update cut off with one of two files replaced (made by hand as the update leaves it, then the plug) | `card/i` finishes it, and both undos give the old disk |
| `agpu-smoke` on the faked card | 31 passed, 7 skipped, 1 failed, as with `bdb574dc781c`: "EXEC value" needs a card that runs its commands |
| Metal tests on the plain line, lavapipe | 144 passed, 0 failed |

### Build `cc6a23a24767`: vertical blank, new interrupt guard, newer Metal layer and NVK

QEMU, 26C5056a, faked card, with the files that are staged. "Taken back" as above.

| Case | Seen |
|---|---|
| install over an older Metal layer | all of it right, in about a minute |
| card line, the test command | PASS: a window moved by a program 13.1 frames a second (all five switches set), 168 vertical blanks from the card and 0 from the timer, 7862 short jobs a second, none wrong |
| undo, then the normal line | taken back, the normal desktop, shared cache and preference file as before |
| plug pulled in the first start on the card | taken back in the next start after 61 s, normal desktop |
| a display that stays black | taken back 224 s after the start, normal desktop |
| nobody says that the desktop is there | taken back 730 s after the start, normal desktop |
| the two staged collections on a VM without an NVIDIA card, with and without `nvc_vbl=0` | the normal desktop, four starts |
| `card/b` on the normal line, with and without the blank | result file complete; macOS did not listen to the blank |

### Build `bdb574dc781c`: `main` with the fix for the buffer map hang, textures that wait for nobody

**This is the one to boot; no older desktop collection has `6b929466`.** QEMU, 26C5056a, faked card, on a disk like the test PC's: new WindowManager, only the one needed QuartzCore switch.

| Case | Seen |
|---|---|
| `card/i` on the normal line, over an older Metal layer | `INSTALLED`, `check` right; four minutes with both checks |
| the restart after it, normal line, with and without `anametal=1` | the normal desktop on the changed shared cache, hardware cursor on, the FAT32 stick mounted |
| card line, the test command | PASS: a window moved by a program 21.2 frames a second, a scrolling text 21.8, a Metal window 22.0; 250 vertical blanks from the card, 0 from the timer; 6889 short jobs a second, none wrong; the guard content after 150 s |
| the normal line again, `undo`, the next start | taken back, the normal desktop, shared cache and preference file as before |
| a kernel panic in the restart after `card/i` | it came 5.6 s after the start, before the guard was running, so nothing was taken back: the next start reached the normal desktop with the installation in place, the guard content after 150 s |
| plug pulled in that restart | taken back in the next start after 70 s, normal desktop |
| plug pulled in the first start on the card | taken back in the next start after 61 s, normal desktop |
| a display that stays black | taken back 221 s after the start, normal desktop |
| nobody says that the desktop is there | taken back 731 s after the start, normal desktop |
| the two staged collections on a VM without an NVIDIA card, with and without `anametal=1` | the normal desktop in four starts, the FAT32 stick mounted |
| Metal by itself (`card/metal/m`), on lavapipe | compute 40, `rttest` 43, `r2test` 56 with `newtex` and `newtex reuse`, window, ending: all passed |
| `newtex` and `newtex reuse` with the Metal layer from before `a3732b58` | both fail: a texture took 0.5 s to make, as long as the card was held up. With it: 0.1 ms, at most 4.3 ms beside large buffers |
| `agpu-smoke`, "map while one waits" on the faked card | 10 us; with the driver before `6b929466` 2.95 s, the whole wait |
| `card/b` on the normal line, with and without `nvc_vbl=0` | result files complete, the same speed (16.6 and 17.7 frames a second); macOS did not listen to the blank |

The first try of the restart after `card/i` ended in a kernel panic. It was in the private test variant only: a probe of ours there read 80 bytes past a text buffer. The real driver has no such code; the probe is gone and every run was repeated.

On the changed shared cache only twins of the staged collections ran, from the same sources and with the faked card: without an NVIDIA card the staged files have nothing to light. They themselves ran on the original cache.

### The window at 15.6 frames a second

On the card the triangle's window ran at 15.6 frames a second and waited 63.7 ms for each. Measured in the VM, frames a second:

| Window | normal line, write-combining | normal line, without | card line |
|---|---|---|---|
| 1280x800 | 8.9 | 13.9 | 16.9 |
| 640x400 | 17.0 | 14.7 | 14.6 |
| 160x100 | 13.9 | 12.4 | 16.0 |
| 1280x800, not waiting for the display | 21.5 | 25.1 | 29.4 |
| 160x100, not waiting for the display | 20.3 | 20.5 | 35.6 |

So it is **not** the number of pixels, nor how fast they are copied, nor who draws the desktop. The window waits for the pace at which WindowServer takes its frames, and with display sync it seems to get every second turn.
**A desktop drawn by the card is therefore not sure to cure it.** One suspect was ours: until `cc6a23a24767` NVCleanFB had no vertical blank interrupt. On the card line the accelerator now follows the card's. On the normal line macOS did not listen to it in QEMU, so nothing should change there. Not proven: the VM shares its processor with everything else, and WindowServer used all of one core there. The test command now measures a small window and one without sync on the card; `card/b` measures
the same on any boot line. To compare: the card line with and without `nvc_vbl=0`.

