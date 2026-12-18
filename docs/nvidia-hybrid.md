# NVIDIA on a hybrid laptop (NullMoth add-on)

Notes from bringing up an accelerated desktop with the NullMoth NVIDIA driver on a laptop whose panel hangs off
the AMD iGPU. NullMoth is a separate add-on under its own noncommercial license (PolyForm Noncommercial 1.0.0).
Anathema ships none of its code; the driver changes this needed live in a separate fork of the driver. What is
here is the Anathema side and what IOPresentment wants, which applies to any accelerator (`AnathemaAccel` too).

## State

- Machine: Lenovo 83JN, Ryzen AI 7 350 (Radeon 860M, `1002:1114`) + RTX 5050 Laptop (GB207). Muxless: the
  internal panel is wired to the AMD GPU only.
- It ran on the 27 kernel with the 25G342 (Tahoe) graphics families in the collection, with driver 3.2 and its
  Anathema changes. WindowServer at ~1 % CPU, About This Mac and GPU History show the RTX 5050.
- Not booted on the 27.3 KDK families yet. Under the project's no-Tahoe rule (AGENTS.md section 2), running
  against the 27.3 KDK families is the next step: static checks show identical parent vtable layouts in
  IOGraphicsFamily, IONDRVSupport, IOAcceleratorFamily2, IOSurface and AppleGraphicsDeviceControl and no missing
  symbols, but runtime verification on a 27-only build is still open.
- Frames reach the panel by a CPU copy into the AMD firmware framebuffer (about 20 MB per frame at 2880x1800).
  Sleep, display hotplug and starting without manual steps are open.

## What IOPresentment needs for a display pipe

Read from IOPresentment and CoreDisplay (27 and 26.7 behave the same) and confirmed on the hardware logs:

1. **Framebuffer, accelerator and AGDC must sit under the same PCI display device.** IOPresentment pairs them by
   the registry ID of the nearest PCI ancestor with class `0x0300xx`/`0x0302xx` and opens the AGDC of each GPU.
   A framebuffer on the AMD function with the accelerator on the NVIDIA function gets no pipe (`Unable to find
   display pipe for IOFB service`), and a GPU without AGDC fails the whole map (`Unable to get AGDC information.
   Return code: 0x10000003`). The fix was a proxy framebuffer on the NVIDIA function that stands in for the AMD
   panel and copies finished frames into it.
2. **AGDC has to answer 0x921 (link config) and 0x711 type 0x10 (plane scaler) for the head.** Otherwise
   `IOPresentmentCreateCapabilities` returns a dictionary without devices, CoreDisplay logs `capabilities with no
   devices`, and every transaction fails with `Attempting to get capabilities when none exist`. A proxy head has
   no real mode, so it publishes a CVT reduced-blanking 60 Hz timing for the console size for AGDC to answer from.
   `AnathemaAccel` stops at the same message (tools/m27/kext/README.md).
3. **The pipe has to go active.** IOAcceleratorFamily2 sets the pipe active only after `initFramebufferResource`
   returns memory that prepares; `transactionEnd` refuses an inactive pipe (`0xe00002d8`). A CPU-only scanout
   needs a placeholder memory object (no VRAM, no BAR1, no page-table entry) rather than NULL.
4. The mode must carry `kDisplayModeAcceleratorBackedFlag`, or CoreDisplay never asks for a pipe.

Harmless on this path: `Failed to initialize scanout surface buffer at 0` (the base class always returns false),
`Setting offline display 0x00000000 ... CGXConstructVirtualFramebuffer`.

## Anathema pieces used

- `\anathema\xpat-wc`: PAT entry 6 write-combining. It was on for these runs, against the uncached framebuffer
  mapping that was the main suspect for slow frame copies (not measured on its own).
- Kexts built on Linux need a kext linker that applies the `SIGNED_1`/`SIGNED_2`/`SIGNED_4` relocation bias for
  external symbols: without it, `cmpl $0, _g(%rip)` reads N bytes below the variable and silently turns boot-arg
  switches off.
- `tools/m27/kext/accel_no_amfi_wait.py` on the override copy of IOAcceleratorFamily2: with AMFI codeless,
  `IOAccelShared2::copyEntitlements` otherwise waits 10 s per call for an AMFI service that never appears.
- Kexts built from source against older public headers leave some inherited vtable slots pointing at the wrong
  parent entry (`tools/m27/kext/vtcheck_parent.py` lists them). `anathema-kc` fills the slots that name a `_RESERVED`
  padding method from the parent class. For these runs the linker also filled every other inherited slot from the
  parent, the way kxld patches vtables at load time. That step is not in this tree, so run `vtcheck_parent.py` on a
  self-built kext and check what is left before linking it.

## Bring-up on this laptop

Boot-args for the driver: `nvaccel=1 nvfb=1 nvfbigpu=1 -nvrmnogo` (proxy head, driver started by hand). After
login, with the driver's tools: start the GPU (pass 2), then `debug.nvaccelfb=1` and `=4`, `debug.nvrmfb_agdc=1`,
`debug.nvaccel_iop=1`, and restart WindowServer, which reads the plugin name and pipe capabilities only at start.
The driver's own documentation describes these switches.

What to check when it does not come up:

- `log show --last boot --predicate 'eventMessage CONTAINS "IOPresentment"'`: pipe and AGDC messages above.
- AGDC answers: the driver logs which commands it left unanswered and why.
- Do not boot with `kextlog=0xfff`: it floods the kernel log and took WindowServer down.
