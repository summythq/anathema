# Onboard audio (AnathemaHDA) handoff, 2026-12-10

Branch `claude/drv-audio-ea01eb`, local only. Driver docs: `tools/m27/kext/AnathemaHDA/README.md`.

## Done and verified

- No AppleHDA in the 25G342, 26B131 or 26C5056a KDKs. `IOAudioFamily` x86_64 is in the 27.3 KDK.
- `AnathemaHDA` builds, and `M27_HDA=1 ./70-stick.sh` links it with the 27.3 `IOAudioFamily` (the only 3
  unresolved symbols are the AMFI ones the normal build also has).
- QEMU run 1 (`intel-hda` + `hda-duplex`, commit a3d06a3): controller 8086:2668 and codec 1af40022 probed,
  pin 03 -> DAC 02, engine registered, `coreaudiod` runs, and `system_profiler` lists "Built-in Output"
  (Anathema, 48 kHz, 2 ch) as the default output.

## Not working

**No sound.** `afplay /System/Library/Sounds/Submarine.aiff` hung until the probe's 30 s alarm killed it, and the
QEMU wav was a bare 44-byte header (it was gone by the end of the session: `run.sh` restarts delete it).
Not yet known whether `performAudioEngineStart` is called at all. The probe's `log show` never finished.

Evidence, on debian in `/mnt/MediaLibrary/m27pipe/audio/`: `audio-boot.run1.log` (grep `AnathemaHDA|hda:`),
`shots/`.

## Built but untested

- Driver logging added after run 1: `start, SDCTL .. SDSTS ..` and `stop at LPIB .. after N wraps`.
- New probe (`tools/m27/r273/hda/probe.sh`): leaves `afplay` running, dumps the engine's ioreg state, samples
  `afplay` and `coreaudiod`.
- The logging `xkc.bin` is already in debian's `audio.stick.img`, and `audio.inst.img` holds the new probe, but
  that run was queued only and then killed: `audio.target.qcow2` still has the old probe.

## Next steps

1. When no other VM runs, on debian: `cd /mnt/MediaLibrary/m27pipe/audio && ./run.sh` (installs the probe, boots
   900 s). `audio.target.qcow2` is an overlay on `../fix273.target.qcow2`: recreate it if that file changed
   (`qemu-img create -f qcow2 -b ../fix273.target.qcow2 -F qcow2 audio.target.qcow2`).
2. Read the `AnathemaHDA: start` line and the samples.
   - No `start`: the HAL never starts the engine. Follow the `coreaudiod`/`afplay` samples.
   - `start` but 0 wraps / LPIB 0: DMA or interrupt problem (check SDCTL, stream tag, MSI index).
3. Then: jack detection, input, more sample rates, sleep/wake. HDMI audio (8086:0c0c) needs a graphics driver
   and is out of scope.

## Real-hardware test (OptiPlex 9020)

Build with the same flags as the stick in use plus `M27_HDA=1`, and replace only `\anathema\xkc.bin` on its ESP
(keep the old file as a backup). Nothing else to install. After the boot, read `AnathemaHDA:` lines in
`\anathema\report.txt` / `kernel-prev.log`: they give the Realtek codec ID and pin defaults, still unknown.
Worth doing before sound works in QEMU, but don't expect audio yet. The driver has never run on real hardware.

## Drivers session, 2026-12-11 (zero-Tahoe KC, `anathema-drv` run)

- "Built-in Output" is the default device; `coreaudiod` loads on demand. The engine never starts (no
  `AnathemaHDA: start` line, `IOAudioEngineState` 0, no engine user client). `afplay` once failed with
  `AudioQueueStart` 0xe00002c1 and once hung for 25 s.
- Cause of 0xe00002c1: AMFI is codeless in our collection, so `copyClientEntitlement` answers NULL, and
  `IOAudioEngineUserClient::externalMethod` requires `com.apple.private.audio.driver-host`. `coreaudiod` itself
  is fine (real x86_64 slice, entitlement present). Fix: `IOAudioFamily` is now in `gen_kext_overrides.py`, so
  its five lookups are answered "true" like the other shimmed families. That also lets any process open the
  audio engine without the entitlement. Verified after the fix: `coreaudiod` now has an
  `IOAudioEngineUserClient` on the engine. (Playback then hung; see below.)

**Sound works in QEMU (2026-12-11).** `afplay Ping.aiff` exited 0, the QEMU wav has the sound (peak 9698 vs 9716
in the source; waveform correlation only about 0.7, so listen for glitches). The one play took 117 s for a 1.5 s
sound: the long delay before the engine starts is unexplained. Do not `sample` a hung `afplay` in a test.
Never run on real hardware.
