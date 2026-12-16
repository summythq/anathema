# Handoff: laptops and AMD (branch `claude/laptop-amd-f66ce6`, local, not pushed)

Audit and design notes: `tools/m27/drivers/PLATFORM.md`.

## Verified (no boot involved)

- `cargo test -p anathema-xboot` with `ANATHEMA_KERNEL` set to the 26C5056a KDK kernel passes, including the new AMD
  topology patches applying to that kernel. The loader builds for `x86_64-unknown-uefi`.
- Host tests pass: `test.cpp` in `AnathemaPS2`, `AnathemaPlatform` and `AnathemaI2CHID` under `tools/m27/kext/`.
- `M27_LAPTOP=1 tools/m27/r273/pipeline/70-stick.sh` builds a stick; the kexts link with only the 3 usual AMFI
  unresolved symbols.

## Booted (2026-12-15, QEMU only)

Battery, AC, lid, panel backlight, PS/2 and the I2C touchpad work on QEMU models, on the platform driver every stick uses
now (`AnathemaACPIPlatform`). What was seen, what does not work and the boot-args are in `PLATFORM.md` under "ACPI
events", "Backlight" and "Testing".

## Built but untested (never booted)

- AMD: real core, thread and cache counts, `x86_validate_topology` skipped (`\anathema\xamdflat` = old behaviour).
- `AnathemaEC` (embedded controller) in `AnathemaPlatform`.

## Next steps

1. QEMU, one VM at a time. Staged in `debian-lan:/mnt/MediaLibrary/m27pipe/lap/`: `ps2.stick.img` (current build),
   `lapvm.sh`, `fake.aml`, `fake-ec.aml`. It boots a snapshot of `../fix273.target.qcow2`.
   - Battery and PS/2: `./lapvm.sh ps2 host 1 600 -acpitable file=fake.aml`. Expect `AnathemaBattery: 75%` in
     `ps2.log` and a battery in the menu bar. Type through the monitor (`sendkey`): there is no USB keyboard.
   - EC: same with `fake-ec.aml`. Expect `AnathemaEC: read ... timed out` and no battery.
   - AMD: copy the stick to `amd.stick.img`, remove `cpus=1` from `anathema/xargs.txt` (mcopy), then
     `./lapvm.sh amd EPYC-Genoa 8,sockets=1,cores=4,threads=2 600`. Expect `4 cores, 8 threads` on screen and a
     desktop; check `sysctl hw.physicalcpu hw.logicalcpu` if a shell is reachable.
2. One real Ryzen boot, then drop `cpus=1` from the pipeline's `xargs.txt`.
3. Add the three kexts to `anathema-setup` (both stick scripts have them, `M27_LAPTOP=1`).
4. Merging: the Ethernet, audio and graphics branches also edit `70-stick.sh`.

## Open bugs and risks

Unproven assumptions most likely to break:

- A touchpad with a GPIO interrupt is polled; some may repeat or stall reports.
- AMD Zen 4c/5c mobile parts fall back to one cache per package.
- Not done: sleep, brightness slider, EC hot-key events, AMD power management, Haswell/Broadwell ACPI I2C.

## For a real-hardware test

Build with `M27_LAPTOP=1 M27_NET=1` (Ethernet needs the Ethernet branch merged for our own driver). Put on the
stick's ESP everything the script writes: `EFI/BOOT/BOOTX64.EFI` and the `anathema/` folder, with `boot-uuid` in
`xargs.txt` matching the installed disk. On a laptop keep a USB keyboard and mouse at hand. First machines:
rift's ThinkPad T480s, then rift's B550 and m1guelkx's A520 for the AMD counts.
