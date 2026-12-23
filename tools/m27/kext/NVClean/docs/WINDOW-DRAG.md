# A window that disappears while it is dragged

Seen on the GTX 1650 since the first boots, on the normal line: while a window is dragged it is gone, and it comes back when the button is released, or not at all. The pointer is not affected.

**Cause: the WindowManager on such a disk was translated by an old `m27aot`.** `SLSTransactionSetWindowTransform`, `...SetSpaceTransform`, `...SetWindowTransform3D` and `...SetWindowLockedBoundsAtPlace` take their matrix or rectangle by value, and the old translator passed it
wrongly. `9d77d5b3` (in `main` since #211) fixed that. While the window moves, macOS's own public window list then gives its place as **(inf, inf), 0x0**. destinal found the connection and saw the cure in a VM. It is **not** NVClean, not the pointer, not the speed of screen
memory and not the QuartzCore switches: with the old file the window vanishes with Apple's own framebuffer (`nvc=0`), too, and on the desktop drawn by the card.

**Cure: the same WindowManager, translated by today's `m27aot`.** Only the app: `WindowManager.framework` comes from Apple's own x86_64 cache and is not translated.

## QEMU, 26C5056a, 23 December 2026

"Moving": pictures of the screen about twenty times a second while the pointer drags the window. "Held": the button still down, the pointer at rest.

| WindowManager | Line | moving | held | quick drags (a third of a second) | "inf" in the window list |
|---|---|---|---|---|---|
| old (`11b4757d9944`) | normal, also with `nvc=0`, with and without write-combining, with one or five switches | **gone** after the first pictures | there or gone | not counted; twice the window was gone for good after the second slow drag | yes |
| old | card line | **gone** in 36 of 38 pictures | there | | |
| of 17 December (`12e2d6e7cf61`) | normal | there | there | 5, none lost | never |
| new (`c659e35a847c`) | normal | there, in every picture of 4 drags | there | 5, none lost | never |
| new | card line | there, in every picture of 3 drags | there | 5, none lost | never |

**GTX 1650, 23 December: cured.** The disk had the faulty `11b4757d9944`. After `card/m set` and a restart the windows stay visible while they are dragged.

## The installer

`card/m` on the stick (`tools/desktop/wmfix.sh`), with the translated file in `card/wm`. That file is made from macOS, so it is **not in this repository** and must not be shared.

    sudo sh /Volumes/SMOKE/card/m          which one is installed? changes nothing
    sudo sh /Volumes/SMOKE/card/m set      keep a copy of the old one, put the new one in its place; counts from the next start on
    sudo sh /Volumes/SMOKE/card/m undo     put the old one back; also: sudo sh /private/var/db/anathema-wm/m undo

It works only on 26C5056a, only over one of the two old files it knows, and not while another change (`card/i`, `card/w`) waits to be confirmed. A guard looks at the next start: no desktop after 150 s, a WindowManager that ends three times or does not stay within 180 s of the
Dock, or a start that is cut off, and the old file comes back by itself and macOS starts again.

| Case, in QEMU | Seen |
|---|---|
| a WindowManager it does not know | refused, nothing changed |
| `set`, a second `set` | installed; refused |
| the next start | content after 63 s; the guard goes, the copy stays |
| `undo` | the old file is back, normal desktop |
| the first start cut off | the old file back at the next start, 50 s after it began; macOS starts again, normal desktop |
| a WindowManager that cannot run | "no steady WindowManager 180 s after the Dock", the old file back 226 s after the start; then the normal desktop |
| set, then the desktop on the card | both guards content |

To make the file again: `m27aot` from `main`, runtime with `--build-rt DIR --sdkfree`, then `M27AOT_X86_FMA=0 m27aot INPUT -o WindowManager --work DIR --portable --rt-objs DIR --entitlements FILE` as in `tools/m27/r273/pipeline/40-aot-portable.sh`; two and a half minutes. A disk
that is installed with today's pipeline has it already.

## The four extra QuartzCore switches: another matter

`CA_DISABLE_DIRTY_REGIONS`, `CA_DISABLE_BACKDROP_CACHE`, `CA_DISABLE_WINDOW_FLATTENING` and `CA_ALWAYS_RENDER` were set on systems installed before #384 (21 December). Taking them out does not bring the window back while it moves, but it saves work: #384 measured 27.8 % of the processor
when idle with them and 1.4 % without. On the card line in the VM a window moved by a program ran at 8.8 and 10.0 frames a second with all five and at 22.2 and 19.2 with only the needed one (new and old Metal layer). So this belongs before the desktop boot. `CA_DISABLE_OCCLUSION_CULLING`
has to stay: without it WindowServer ends in a loop on the normal line, and on the card line the picture stands still during a drag and leaves copies behind.

    sudo sh /Volumes/SMOKE/card/w          show the switches; changes nothing
    sudo sh /Volumes/SMOKE/card/w set      keep a copy of the file, take the four out; counts from the next start on
    sudo sh /Volumes/SMOKE/card/w undo     put the copy back; also: sudo sh /private/var/db/anathema-switches/w undo

**GTX 1650, 23 December:** `card/w set` went through, windows still stay visible, and the pointer is smooth now even with build `01723934c806`, which has no hardware cursor.

It changes only WindowServer's launchd plist, and in it only those four, with a guard like the one above (`tools/desktop/switches.sh`).

| Case, in QEMU | Seen |
|---|---|
| `set` on a disk with all five; a second `set` | only the four are gone from the file; refused |
| the next start | content after 60 s; the guard goes, the copy stays |
| `undo` | byte for byte the old file |
| no desktop (login window and Dock ended) | put back after 150 s, macOS starts again by itself, normal desktop |
| the first start cut off | put back at the next start, 35 s after it began; then the normal desktop |
| WindowServer in a loop (the needed switch taken out as well) | "WindowServer ended 3 times", put back after 31 s, normal desktop |

**`\anathema\xpat-wc`** changes how fast the processor writes to the screen: from 42 MB/s, about 200 ms for a whole picture, to a few milliseconds (830 to 15 ms in QEMU). It has nothing to do with the vanishing window. Three changes, three boots, so that each can be judged.
