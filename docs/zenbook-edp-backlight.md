# Panel brightness on the UM5606WA: plan

Goal: the slider and the brightness keys move the OLED panel (SDC41AF). State on branch `agent/zenbook-power`:
keys and slider are delivered (AnathemaBacklight sets `AnathemaBrightnessSlider`, 0..1024, and presses the brightness
key); `_BCM` runs but only notifies the GPU driver (ATIF AFN7), so the panel does not move. Nothing below has touched the hardware.

## Which way

| way | verdict |
|---|---|
| eDP AUX DPCD (0x720-0x723) | **the plan.** An OLED has no PWM pin; the DPCD brightness registers are what drm_edp_backlight and amdgpu use for AUX-set panels. Needs only the AUX engine, which the firmware's GOP left running. Whether DPCD 0x702 says "AUX set" is the one thing to read first |
| PWM through the display controller | no: an OLED panel takes none, and on DCN 3.5 the PWM block is owned by DMUB firmware, which is not loaded |
| ATIF AFN7 (what `_BCM` does) | not an actuator: it only asks the GPU driver to do one of the other two |
| source-specific AUX (AMD's DPCD 0x320.., "luminance" 0x7F0) | the fallback if 0x702 says no; the probe below prints those registers so a second boot is not needed to find out |

## What is written (host-tested, `edp_aux.h`, `test_edp_aux.cpp`)
- `aux_transfer`: one native AUX transaction through the DCN 3.5.0 DP_AUX0..4 registers (offsets from `dcn_3_5_0_offset.h`,
  all BASE_IDX 2, stride 0x1c), same sequence as the kernel's `dce_aux.c`: arbitrate for the registers (DMCU may own them: then
  it backs off), clear done, set length, load the request through SW_DATA, GO, wait for done, read the reply.
- `edp_find_panel`: asks each of the five channels for DPCD 0x000 and 0x700; the first that answers like an eDP sink is the panel
  (no VBIOS parsing). Reads caps (0x701, 0x702) and the state the firmware left (0x720-0x723).
- `edp_set_level`: slider position to a DPCD value along the curve in `edp_backlight.h`; the first time mode, level, enable, after that only
  the level; 0 switches the backlight off.
- Against a model of the AUX engine and the panel's DPCD: finding the channel, the exact bytes and order written, one-byte and
  two-byte panels, PWM-pin panels refused, a channel the DMCU holds left alone, transfers over 16 bytes split, NACK reported.
  The model follows my reading of the register semantics (an SW_DATA write with bit 31 loads the index, every access moves it
  on); the hardware may differ, which is what the first boot is for.

## Where it runs: in the Radeon kext, not a second kext
AnathemaRadeon already maps BAR5, runs IP discovery (the DCN base is in its table; its display guard reads DCN registers through it)
and owns MM_INDEX/MM_DATA, which the P0 probe and amdgpu already must not share in one boot. A second kext would have to repeat the discovery
and would fight over the same register window. The AUX engine needs none of the later stages (no gmc, psp, smu, gfx): it can
run right after `radeon=discovery` and before anything blanks the screen.

What the GPU thread's kext has to supply (`AuxIo`): `read/write(dword)` = its register accessor at `adev->reg_offset[DCE_HWIP][0][2] + reg`
(dword offset; the AUX registers are all DCN segment 2), `delay_us`, and nothing else. Glue, in the kext, outline:

    struct AuxIo io = { adev, rreg, wreg, udelay_us, adev->reg_offset[DCE_HWIP][0][2] };
    boot-arg radeonbl=probe     /* find the panel, log DPCD 0x000-0x00f, 0x700-0x72f, 0x320-0x32f; write nothing */
    boot-arg radeonbl=<0..1024> /* the same, then edp_set_level(position) */
    boot-arg radeonbl=follow    /* then keep following the platform's AnathemaBrightnessSlider property */

Opt-in: nothing runs unless `radeonbl=` is given. `probe` only reads the sink (AUX transactions are the one hardware write: the arbitration bit).

## What only a boot can prove (each needs a stick write and the owner's typed go)
1. `radeonbl=probe`: does any channel answer as eDP, which one, DPCD rev, 0x702 (AUX set? 1 or 2 byte?), what the firmware left in 0x720-0x723 (is it on? mode?).
   If no channel answers, the base (segment 2 of DCE_HWIP) or the AUX registers differ from my reading: the log prints the raw SW_STATUS.
2. `radeonbl=512`: does the panel dim? If `probe` says AUX is not the way, DPCD 0x320.. from the same log decides the fallback.
3. `radeonbl=follow`: do the keys and slider move it, and does the level survive a screen sleep/wake.
Unknown until then: whether DMUB or the DMCU also drives the AUX channel at that moment (the arbitration read says), and whether the panel needs
its power sequence kept (the GOP left it on).