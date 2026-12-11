# Platform support: laptops and AMD (macOS 27.3 x86_64, 26C5056a)

Audit of 2026-12-10. Ranked by how many machines each item unblocks. Our own code or 27.3 KDK kexts only: no
third-party kexts, no new Tahoe binaries.

## State before this work

- AMD desktops: `AMD_PATCHES` got a Ryzen to launchd / Language Chooser, but told the kernel every package had
  1 core and 1 thread, and the stick's `xargs.txt` still says `cpus=1`.
- Laptops: none tried. No driver for the built-in keyboard or touchpad, no battery, nothing for the lid or
  backlight. The Apple-SMC personalities that hang on a PC embedded controller were already removed.

## Ranked work

| # | Item | Machines | Status |
|---|---|---|---|
| 1 | AMD core, thread and cache counts | every Ryzen desktop and laptop | built, patches checked against the kernel file |
| 2 | PS/2 keyboard and touchpad (`AnathemaPS2`) | nearly every laptop's keyboard, many touchpads, old desktops | built |
| 3 | Embedded controller, battery, AC, lid (`AnathemaPlatform`) | every laptop | built |
| 4 | I2C HID touchpad and keyboard (`AnathemaI2CHID`) | most laptop touchpads since about 2017 | built, host-tested only |
| 5 | Backlight | every laptop | partial: firmware `_BCM` only, no slider |
| 6 | Sleep and wake | every laptop | not done |

"Built" means it compiles and links into the kernel collection. What has booted is under "Testing".

## AMD

### What the loader patches (`crates/anathema-xboot/src/patches.rs`)

`AMD_PATCHES` covers: the vendor check, a CPUID spoof to Haswell, the cache line size and cache leaf
(`0x8000001d`), Intel-only MSRs in `tsc_init`, `cpu_syscall_init`, `commpage_populate`, `i386_init`,
`i386_vm_init` and `cpuid_set_generic_info`, the PAT, the LAPIC version panic, and `xcpm_bootstrap`/`xcpm_init`.
Separately: the TSC ratio is measured against the firmware timer, the APIC timer speed is passed as
`FSBFrequency` (the fix for Krackan's slow timers), PCIe 10-bit tags are turned off, and B550-style firmware gets
`Processor` objects through an added SSDT.

### What was missing, now done

`amd_topology_patches` writes the counts from CPUID `80000008`, `8000001E` and `8000001D` into the kernel:
cores and threads (in place of MSR 0x35), cores per package (leaf `8000001d` has no such field), logical
processors per package and the threads sharing the last level cache. `x86_validate_topology` returns at once,
as in AMD_Vanilla: APIC ids have gaps on parts with several core complexes and the check takes that for extra
processors. `\anathema\xamdflat` brings back the old 1-core 1-thread report.

Zen 2, 3 and 4 use the same leaves, so one path serves all three. A sharing count that does not divide the
thread count (possible on mobile parts that mix Zen 4/4c or 5/5c) falls back to one cache for the package.

### Findings from rift's team

The `os_delay_us` hang on the B550 went away with the loader that passes the APIC timer as `FSBFrequency`, and
rift's later post says that on Zen 3 that change is likely a no-op, so the cause is not settled. Both loaders are
past it. Nothing else is needed from `m27-rift-native-boot`: its newest commits are the translator and native-boot
work, not x86 AMD fixes.

### Power management

27.3 has no `AppleIntelCPUPowerManagement`, and XCPM is patched out on AMD, so there is no frequency or
idle-state control: the processor runs at the firmware's settings and boost. Fine on desktops. On an AMD laptop
expect high idle power and heat. A proper fix is our own P-state / CPPC driver, not started.

### Open

- Remove `cpus=1` from the stick's `xargs.txt` only after one real Ryzen boot with the new counts.
- The SSDT builder stops at 32 threads (Threadripper and 7950X3D-class parts with more are cut off).
- Not checked: the kernel's non-monotonic-time panic (AMD_Vanilla patches it out) on boards whose TSCs disagree,
  and Zen 4 behaviour of apps that need AMD_Vanilla's mmap patches.

## Laptops

### Keyboard and pointer

- `AnathemaPS2`: polls the i8042 every 8 ms and publishes a HID keyboard (with LEDs and the three volume keys)
  and a HID mouse (wheel when the device has one). A touchpad works in its mouse emulation: no gestures.
- `AnathemaI2CHID`: our own DesignWare I2C driver for Intel LPSS (PCI ids in `Info.plist`, Skylake to Meteor
  Lake) and AMD `AMDI0010`, then HID-over-I2C for each `PNP0C50` child in the ACPI tree. Polled, because there is
  no GPIO interrupt driver. Precision touchpads stay in mouse mode.
- The 27.3 KDK does carry `AppleIntelLpssI2C` and `AppleIntelLpssI2CController` for x86_64. They are not used:
  Apple ships no HID-over-I2C driver for x86 (`AppleHIDTransport` is arm64e only) and their class interface is
  private, while the registers are public and the same core is in AMD's chipsets.

Gaps: Haswell and Broadwell laptops expose LPSS I2C through ACPI (`INT33C2`, `INT3432`), not matched yet.
Synaptics and ELAN SMBus modes are not supported. Trackpoints behind PS/2 arrive as part of the mouse stream.

### Battery, AC, lid

`AnathemaPlatform` holds all of it, because the 27.3 KDK has no x86 `AppleACPIPlatform` and Apple's
`AppleACPIEC` and `AppleACPIButtons` exist only as Tahoe binaries, which this work does not add.

- `AnathemaEC` serves the embedded controller address space to the firmware's AML, so each vendor's own
  `_BST`/`_BIX` code reads the battery. No per-model offsets.
- `AnathemaBattery` publishes a power source of class `AppleSmartBattery`.
- `AnathemaLid` sets `AppleClamshellState` on itself and logs changes. It does not tell the power manager: the
  machine cannot wake yet, so closing the lid must not sleep it.
- Embedded controller query events (`_Qxx`) are not handled: no brightness hot keys, and changes show at the
  next poll (10 s for the battery).
- Firmware that takes the ACPI global lock around EC access (`_GLK`) is not handled.

The `AppleSmartBatteryManager` and `AppleSMC` route was not taken: it needs an emulated SMC with the battery keys.

### Backlight

`AnathemaBacklight` calls the firmware's `_BCL`/`_BCM` and takes `AnathemaBrightness` (percent) through
`IORegistryEntrySetCFProperty`. There is no menu-bar slider: that needs the framebuffer to offer
`IODisplayParameters`, which belongs in `AnathemaFB` (the Intel graphics work), where the panel's PWM registers
are too. Many newer laptops have no working `_BCM` without a native driver.

### Sleep

Not attempted. S3 needs every driver here and the graphics, USB, storage and network drivers to save and restore
state, and most laptops since 2020 offer only S0 low-power idle, which needs processor power management that does
not exist on these machines. Keep the machine awake (`pmset -a sleep 0`).

## Building

`M27_LAPTOP=1 tools/m27/r273/pipeline/70-stick.sh` adds the three kexts. Off by default.

Host tests:

    cd tools/m27/kext/AnathemaPS2      && clang++ -std=gnu++17 -o /tmp/t test.cpp && /tmp/t
    cd tools/m27/kext/AnathemaPlatform && clang++ -std=gnu++17 -o /tmp/t test.cpp && /tmp/t
    cd tools/m27/kext/AnathemaI2CHID   && clang++ -std=gnu++17 -o /tmp/t test.cpp && /tmp/t
    ANATHEMA_KERNEL=<KDK>/System/Library/Kernels/kernel cargo test -p anathema-xboot

For QEMU, `AnathemaPlatform/fake_ssdt.py` writes an SSDT with a battery, AC adapter, lid and embedded controller
(`-acpitable file=...`). q35 has a real i8042 for PS/2. QEMU has no x86 DesignWare I2C controller.

## Testing

Host tests and the kernel-file patch tests pass, and the three kexts link into the collection. **Nothing has been
booted**, in QEMU or on hardware. See `HANDOFF.md` for the pending boot tests.

## First real machines to try

1. rift's ThinkPad T480s (Intel 8th gen): PS/2 keyboard and trackpoint, battery behind a ThinkPad EC, I219
   Ethernet. Best first laptop. Whether its touchpad is PS/2 or I2C is not known here; read the ACPI tables.
2. rift's B550 + Ryzen desktop and m1guelkx's A520 + Ryzen 5 5500: the new core counts, with `cpus=1` removed.
3. A Dell or HP business laptop of 8th gen or later for I2C HID.
4. An AMD laptop (Zen 2 or later) after the above: expect heat and no sleep.
