# Handoff: Intel iGPU (branch `claude/drv-igpu-2b99ed`, 2026-12-10)

Details: `tools/m27/drivers/IGPU.md`. Code: `tools/m27/kext/AnathemaFB/` (commit `2ecc42e`). Not pushed.

## Done and verified

- Audit: the 27.3 KDK has no Intel or AMD graphics kexts, so everything past a plain framebuffer is our own code.
- `AnathemaFB.kext` compiles for x86_64 and links into the 27.3 collection through `M27_FB=1 70-stick.sh`
  (79 kexts, only the 3 expected AMFI unresolved symbols).

## Built but untested

- All of `AnathemaFB` at run time: it has never been loaded, in QEMU or on hardware.
- Intel code (`hw_intel.cpp`): firmware pipe adoption, GMBUS / DP AUX EDID, scaled modes (HSW panel fitter, Gen9
  scaler), Haswell cursor through the GGTT. Written from the PRMs.
- QEMU stdvga backend (`hw_bochs.cpp`).

## Next steps

1. QEMU boot. The stick and overlay are staged on debian (`/mnt/MediaLibrary/m27pipe/igpu.stick.img`,
   `igpu.target.qcow2`, backed by `fix273.target.qcow2`). The queued boot was cancelled and never ran. When no VM
   is running: `cd /mnt/MediaLibrary/m27pipe; export TMPDIR=$PWD/tmp M27_TMPDIR=$PWD/tmp; ./vm.sh boot igpu 420`.
2. Check `igpu-boot.log` for `AnathemaFB:` lines and `shots/igpu-boot/` for the desktop, then fill in
   "Test results" in `IGPU.md`.
3. OptiPlex test (below).
4. Then the "Next, in order" list in `IGPU.md`: PLL programming, Gen9 cursor, vblank, backlight, hotplug / sleep.

The local scratchpad build is temporary. Rebuild with `WORK=<dir>` containing `target_uuid`,
`KDK_DIR=~/aiyansclaude-work/kdk`, `M27_FB=1`. The QEMU stick's boot-uuid is `117AD55B-698C-4DC9-BD99-2B66D567A99E`.

## Open bugs

None observed, because nothing has run. Risks to watch on the first real boot: VGA output (FDI), a tiled firmware
plane (the driver then leaves the device to IONDRV), and watermarks when the cursor or fitter is enabled.

## Real-hardware test (OptiPlex 9020, HD 4600)

Install: a stick built with `M27_FB=1 M27_ANFB=5` and the target's own `target_uuid`. Nothing extra goes on the
installed system, since the kext is in the stick's `xkc.bin`.

1. `anfb=5`: same picture as before; log has `AnathemaFB: intel: haswell 0412, pipe ...` and an `EDID` line.
2. Then `anfb=1` (cursor), then `anfb=3` (scaled modes).
3. Black screen: delete `anfb=...` from `anathema/xargs.txt` on the stick to get IONDRV back.

The hub status "intel igpu framebuffer for 27.3" was left set; it expires on its own.
