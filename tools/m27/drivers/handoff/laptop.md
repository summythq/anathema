# Handoff: laptops and AMD (branch `claude/laptop-amd-f66ce6`, local, not pushed)

Audit and design notes: `tools/m27/drivers/PLATFORM.md`.

## Verified (no boot involved)

- `cargo test -p anathema-xboot` with `ANATHEMA_KERNEL` set to the 26C5056a KDK kernel passes, including the new AMD
  topology patches applying to that kernel. The loader builds for `x86_64-unknown-uefi`.
- Host tests pass: `test.cpp` in `AnathemaPS2`, `AnathemaPlatform` and `AnathemaI2CHID` under `tools/m27/kext/`.
- `M27_LAPTOP=1 tools/m27/r273/pipeline/70-stick.sh` builds a stick; the kexts link with only the 3 usual AMFI
  unresolved symbols.

## Built but untested (never booted)

- AMD: real core, thread and cache counts, `x86_validate_topology` skipped (`\anathema\xamdflat` = old behaviour).
- `AnathemaPS2` (keyboard, mouse/touchpad), `AnathemaPlatform` (EC, battery, AC, lid, `_BCM` backlight),
  `AnathemaI2CHID` (no QEMU model exists for it).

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
3. Add the three kexts to `anathema-setup` and the portable stick script (only `70-stick.sh` has them).
4. Merging: the Ethernet, audio and graphics branches also edit `70-stick.sh`.

## Open bugs and risks

No bugs observed, because nothing has run. Unproven assumptions most likely to break:

- `registerAddressSpaceHandler` is called directly on the ACPI nub; read from Apple's ACPI kext disassembly only.
- The I2C driver polls input without the GPIO interrupt; some touchpads may repeat or stall reports.
- ACPI-matched drivers assume `AppleACPIPlatform` publishes nubs for these devices (including I2C children).
- AMD Zen 4c/5c mobile parts fall back to one cache per package.
- Not done: sleep, brightness slider, EC hot-key events, AMD power management, Haswell/Broadwell ACPI I2C.

## For a real-hardware test

Build with `M27_LAPTOP=1 M27_NET=1` (Ethernet needs the Ethernet branch merged for our own driver). Put on the
stick's ESP everything the script writes: `EFI/BOOT/BOOTX64.EFI` and the `anathema/` folder, with `boot-uuid` in
`xargs.txt` matching the installed disk. On a laptop keep a USB keyboard and mouse at hand. First machines:
rift's ThinkPad T480s, then rift's B550 and m1guelkx's A520 for the AMD counts.
