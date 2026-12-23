# The pointer on the card's cursor plane

Written 23 December 2026. **It passed on a GTX 1650 the same day** (one boot), see "Tested".

## Why the pointer was choppy

Without a hardware cursor IOFramebuffer draws the pointer into the picture itself (Apple's open source IOGraphics, `StdFBDisplayCursor`, `StdFBRemoveCursor`). For every move it maps the framebuffer afresh, reads what
is under the pointer back from video memory, and writes the pointer there. Reads from video memory over PCIe are not cached and not combined, and the drawing takes turns with WindowServer's.

Now the picture of the pointer lies in a small surface of its own, and the head puts it over the finished frame. A move is two register writes.

## How it works

| Step | Where | Source |
|---|---|---|
| The plane: class `NVC57A` (`CURSOR_IMM_CHANNEL_PIO`), pictures of 32, 64, 128 or 256 pixels square, A8R8G8B8, pitch layout, premultiplied alpha | `src/nvos/kms.c`, `cursor_start` | `src/nvidia-modeset/src/nvkms-cursor3.c`, `nvkms-cursor.c`, `nvkms-evo3.c`; `class/clc57a.h` |
| A new picture: a flip request that changes nothing but the cursor's surface, through the interface `nvidia-drm` uses | `nvc_cursor_show` | `kapi/interface/nvkms-kapi.h`, `kapi/src/nvkms-kapi.c`; `kernel-open/nvidia-drm/nvidia-drm-crtc.c`, `cursor_plane_req_config_update` |
| A move: wait for room (`Free`), `SetCursorHotSpotPointOut`, room again, `Update` | `src/kext/cursor.cpp`, `place` | `MoveCursorC5` in `nvkms-cursor3.c` |
| The channel's registers | `src/rm/kapi_mem.c`, `nvc_kapi_cursor` | `nvkms-types.h` (`cursorPio`, one for each hardware head) |
| IOFramebuffer's side: `kIOHardwareCursorAttribute`, `setCursorImage`, `setCursorState`, `convertCursorImage` | `src/kext/fb.cpp` | MacKernelSDK `IOFramebuffer.h`; IOGraphics' open source for what is called when |

- **IOFramebuffer calls with a spin lock held.** So a move never sleeps, allocates, logs or waits: if the channel has no room, the position is kept and a timer writes it a millisecond later. NVIDIA's own code waits
  up to 0.1 s there. The channel has nothing to do with flips or frames.
- **A new picture** is converted in system memory in IOFramebuffer's call. A timer thread copies it to video memory and asks the modesetting core to show it. There are four slots, and a slot is not written again until
  two frames after the head left it.
- **Hot spot**: the plane's own is always 0, so the position is the picture's top left corner, which is what IOFramebuffer gives. A new picture can have another hot spot: the new position waits up to 50 ms for the new
  picture, so that both change in the same frame.
- **Hiding** moves the plane outside the screen, after 25 ms: IOFramebuffer hides and shows the pointer around every change of picture, and that must not flicker.
- **Too large** (more than 256 pixels): IOFramebuffer refuses the picture before we see it, hides ours, and WindowServer draws the pointer into the desktop, as it does for the largest "shake" pointer.
- **Alpha**: `convertCursorImage` gives straight alpha, the plane wants it premultiplied; the timer thread converts.

## When there is no hardware cursor

macOS draws the pointer as before. That happens when

- `nvc_cursor=0` is in the boot line,
- the boot before ended inside the driver's start (then it is not tried, in case it was the reason),
- the card refuses anything of it at the start: class, size, memory, test writes, the first picture, no room in the channel. The display stays lit. The record says why,
- later on, the card refuses a picture five times in a row, or takes no position for a second. Then the plane is emptied and IOFramebuffer sets itself up again to draw the pointer. Until then the last picture stays.
  In QEMU the pointer then came back with the next move of the mouse, not before: nothing asks IOFramebuffer to draw it until then.

Newer cards than Turing have other class numbers and the same code in NVIDIA's driver. They are not used unless `nvc_cursor=2`, because nobody has tried them.

Seen from macOS: `ioreg -r -c NVCleanFB -d 1 | grep NVCleanCursor` counts moves, pictures, refusals and the longest call. The line "display: hardware cursor: class 0xc57a ..." is in the record.

## Tested, 23 December 2026

**Real card, one boot** (GTX 1650 TU116, 1920x1080 at 144 Hz, build `60f97b309ce9`, the normal boot line; seen and reported by m1guelkx): the pointer is smooth, also while a window is dragged.
`NVCleanCursor`: moves 5704, late 0, pictures 433, same 2, refused 0, hidden 6, longest call 18 us. Not tried there: the fallback, `nvc_cursor=0`, long sessions.

**Host** (`tools/cursorcheck`, part of every build): the code of `cursor.cpp` against a model of the plane that reads its picture line by line at 144 Hz: 264 checks. Pictures that the head still reads are never written,
moves never wait, one pointer at any time, edges, hiding, hot spots, sizes, refusals, a full channel, and 30 rounds with real threads. Of ten faults put in on purpose nine are found; the tenth is caught by a second path.

**QEMU, macOS 26C5056a, a faked GTX 1650 whose cursor plane is memory** (pictures were put together from the screen and that memory; the plane was read before and after each, and only steady ones count):

| Case | Seen |
|---|---|
| normal | on; about 200 pictures during a login, none refused; arrow, I-beam, 16, 64, 200 and 256 pixels on the plane, 300 and 640 drawn by WindowServer with the plane away; edges; hide; longest call 39 to 100 µs |
| WindowServer killed | login window with one pointer on the plane |
| each picture takes 30 ms | the same, none refused |
| `nvc_cursor=0`; refused at the start; no cursor channel | macOS draws the pointer, one |
| pictures refused later; channel full later | plane emptied, macOS draws the pointer, one |

The large pointer of "shake" never came up in the VM, so its sizes were tried with a program's own pointers. The VM shows neither colours nor alpha as the card blends them, nor how smooth it is.
