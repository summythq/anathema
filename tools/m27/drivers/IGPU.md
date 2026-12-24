# Intel integrated graphics for macOS 27.3

First target: Dell OptiPlex 9020, HD 4600 (`8086:0412`, Haswell). Written 2026-12-10.

## Audit: what 27.3 ships

**No Intel (or AMD) graphics driver exists in macOS 27.** In the x86_64 slices of the KDKs:

| Component | 27.3 (26C5056a) | Tahoe 26.7.3 (25G342), for comparison |
| --- | --- | --- |
| `AppleIntel*GraphicsFramebuffer`, `AppleIntel*Graphics` | none | KBL, CFL, ICL |
| AMD controllers / `AMDRadeonX*` | none | present |
| `IOGraphicsFamily` (600) | x86_64 | 600 |
| `IONDRVSupport` (600) | x86_64 | present |
| `IOAcceleratorFamily2` (492) | x86_64 only | present |
| `IOGPUFamily` (163.1.4) | has an x86_64 slice | present |
| `AppleGraphicsControl` (with `AppleGraphicsDeviceControl`, `AppleGPUWrangler`), `AppleGraphicsPowerManagement`, `AppleVirtualGraphics` | x86_64 | present |
| `AppleParavirtGPUIOGPUFamily` | **arm64e only** | present |

27.1 (26B131) has the same gaps. The other `AppleIntel*` kexts in 27 are LPSS serial-bus drivers, not graphics.

The 27.3 Rosetta x86 cache has `Metal`, `OpenGL`, `MTLCompiler`, `GPUCompiler`, `IOGPU`, `IOAccelerator`,
`IOPresentment` and `CoreDisplay`. Its GPU driver bundles are Apple's own (`AGXMetal*`), paravirt
(`AppleParavirtGPUMetalIOGPUFamily`) and `AppleMetalOpenGLRenderer`. There is none for Intel.

**So no Intel generation is supported by 27.3.** Haswell, Kaby Lake, Coffee Lake and Ice Lake are all equally
unsupported, and the project rule (no Tahoe binaries) rules out the old kexts. Anything beyond a dumb framebuffer
is our code.

## How the root composites today

- On real PCs the display is `IONDRVFramebuffer` over the firmware's GOP framebuffer: one mode, no cursor plane,
  no acceleration.
- WindowServer composites in software. The pipeline supports that with `useIOP=NO` for CoreDisplay (fix39) and the
  `CA_DISABLE_OCCLUSION_CULLING` environment switch on WindowServer (fix65), plus the WindowServer launcher stand-in (fix21/61).
- `AnathemaAccel` (`../kext/`) only matches QEMU's VGA device, so it does nothing on a real PC.
- Earlier notes ([`../kc-timing-id.md`](../kc-timing-id.md)) say 27's WindowServer presents only through
  IOPresentment, which wants an `IOAccelerator` and an AGDC service. The OptiPlex reaches the desktop without
  either, so the current stand-ins cover it. As stand-ins are replaced with 27's own binaries, that requirement may
  come back for every unaccelerated PC, with or without our framebuffer driver.

## Can a third party still ship an `IOFramebuffer`?

Yes, as far as the kernel side goes. 27.3's `IOGraphicsFamily` still exports the whole `IOFramebuffer` class for
x86_64, `AnathemaFB` links into the 27.3 kext collection with no new unresolved symbols, and NullMoth's NVRMFB (a
third-party `IOFramebuffer`) has carried 27.2 to the Language Chooser on real hardware. DriverKit has no
replacement for it, so it is the only way to publish a display from our code.

## Phase 2: AnathemaFB (`../kext/AnathemaFB/`)

Our own `IOFramebuffer`. Off by default; boot-arg `anfb` turns it on, and then it outbids IONDRV (probe score
60000) on the display's PCI device. If anything in the probe looks wrong it returns the device to IONDRV.
QEMU's virtio-gpu (1af4:1050) is the exception: AnathemaFB takes it without `anfb`, and `anfb=0` leaves it to IONDRV.

Build into a stick with `M27_FB=1 ./70-stick.sh` (`M27_ANFB=` sets the value, default 3).

| `anfb` bit | meaning |
| --- | --- |
| 1 | take over the display |
| 2 | also offer scaled resolutions |
| 4 | no hardware cursor |

v1 **adopts the firmware's setup**: it never touches a PLL, the DDI buffers or the transcoder timing.

| Feature | Haswell | Gen9 (SKL, KBL, CFL, CML) |
| --- | --- | --- |
| find the running pipe / transcoder / port, read the timing | yes | yes |
| EDID: GMBUS (HDMI, DVI, VGA), DP AUX (DP, eDP) | yes | yes |
| lower resolutions, scaled to native | panel fitter | pipe scaler 1 |
| hardware cursor (64x64, bound through the GGTT) | yes | no: needs data buffer (DDB) allocation first |
| backlight, hotplug, sleep/wake, multiple heads | no | no |

A second backend drives QEMU's stdvga (Bochs DISPI), so the `IOFramebuffer` side, EDID, mode list and mode
switching can be tested in a VM.

**Status: none of the Intel register code has run on hardware.** It is written from the PRMs and compiles; the
OptiPlex boot is its first test.

### Test results

QEMU: pending.

### First native boot (OptiPlex)

1. Boot with `anfb=5` first (take over, no scaling, no cursor). Expected: same picture as IONDRV, and in the log
   `AnathemaFB: intel: haswell 0412, pipe ... timing ...` plus an `EDID` line.
2. Then `anfb=1` (cursor), then `anfb=3` (scaling).
3. A black screen: remove `anfb` from `xargs.txt` on the stick and IONDRV is back.

Check on that boot: which output the monitor uses (VGA goes through FDI and the PCH), that the firmware plane is
linear 32 bpp, and that the firmware's pipe watermarks survive enabling the cursor and the fitter.

### Next, in order

1. Resolutions above the firmware's: needs PLL (WRPLL / DPLL) programming and a bigger scanout surface.
2. Gen9 cursor (DDB and watermarks).
3. Vblank interrupts (`registerForInterruptType`), gamma tables.
4. Backlight on laptops: PWM registers, plus whatever publishes the brightness parameter in 27 (to be found).
5. Hotplug and sleep/wake. Full link training, so a port the firmware did not light can be used.

## Phase 3: acceleration (scope only)

Three pieces, all ours:

| Piece | Work |
| --- | --- |
| Kernel driver on `IOAcceleratorFamily2` / `IOGPUFamily` | GGTT and per-process GTT, execlist submission, fences and events, resource and residency management, hang recovery, power (forcewake, RC6, clocks) |
| `MTLDriver` bundle | the private device, queue, command buffer, encoder, resource and pipeline classes Metal and `IOGPU.framework` expect |
| Shader compiler | AIR (LLVM bitcode) to Gen ISA |

Size: very roughly 1 to 2 person-years to the point where WindowServer composites on the GPU, and more for general
Metal apps. Treat that as an order of magnitude, not a plan.

Blockers and risks:

- The Metal driver interface is private and undocumented, and changes between releases. The best references are
  the AGX and paravirt bundles in the x86 cache, and NullMoth's work on a third-party Metal bundle.
- No Intel shader backend ships in 27. Writing one is the largest single item. Mesa's Intel compiler and drivers
  are MIT licensed, so reusing them with attribution is possible if "our own code" allows it. That is a project
  decision.
- Haswell is Gen7.5: old binding model, and it may not meet the Metal feature level 27's compositor assumes. If it
  does not, Gen9 is the better acceleration target and Haswell stays on AnathemaFB.
- `IOAcceleratorFamily2` and the other graphics kexts need the entitlement shim the pipeline already applies.
