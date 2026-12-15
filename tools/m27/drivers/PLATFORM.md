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
| 2 | PS/2 keyboard and touchpad (`AnathemaPS2`) | nearly every laptop's keyboard, many touchpads, old desktops | works in QEMU |
| 3 | Embedded controller, battery, AC, lid (`AnathemaPlatform`) | every laptop | battery, AC, lid work in QEMU; embedded controller only built |
| 4 | I2C HID touchpad and keyboard (`AnathemaI2CHID`) | most laptop touchpads since about 2017 | works in QEMU, mouse mode |
| 5 | Backlight | every laptop | partial: `_BCM`, keys and display sleep work in QEMU; the slider does not reach the panel |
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

### ACPI events

With boot-arg `anacpi_events=1`, `AnathemaACPIPlatform` takes the SCI (`events.cpp`), runs the firmware's `_Lxx`/`_Exx`
methods and passes each `Notify()` on: the device's nub sends `kIOACPIMessageDeviceNotification` with the code behind the
argument, to its drivers' `message()` and to whoever registered for general interest. GPEs that a device's `_PRW` names
for waking stay off, except those of the embedded controller, the lid and the buttons. `M27_LAPTOP=1` puts the boot-arg
on the stick; without it nothing of this runs, because no real firmware's event methods have been tried yet. Not there:
the fixed power button, embedded controller queries, GPIO interrupts. Method arguments may be packages (`_DSM` takes one).

### Keyboard and pointer

- `AnathemaPS2`: publishes a HID keyboard (with LEDs and the three volume keys) and a HID mouse (wheel when the
  device has one), on the interrupts of the firmware's `PNP0303`/`PNP0F13` nodes; without those it polls every 8 ms. A
  touchpad works in its mouse emulation: no gestures.
- `AnathemaI2CHID`: our own DesignWare I2C driver for Intel LPSS (PCI ids in `Info.plist`, Skylake to Meteor
  Lake) and AMD `AMDI0010`, then HID-over-I2C for each `PNP0C50` child in the ACPI tree. A device with an I/O APIC
  interrupt in `_CRS` is interrupt driven, one with a GPIO interrupt is polled. A PCI controller's ACPI node is found by
  its `_ADR` below the PCI root: our platform driver publishes no `acpi-path`. Precision touchpads stay in mouse mode.
- Both set `HIDDefaultBehavior` on their HID devices: 27's `IOHIDEventDriver` matches that property, and without it
  reports arrive and nothing happens.

Gaps: Haswell and Broadwell laptops expose LPSS I2C through ACPI (`INT33C2`, `INT3432`), not matched yet.
Synaptics and ELAN SMBus modes are not supported. Trackpoints behind PS/2 arrive as part of the mouse stream.

### Battery, AC, lid

`AnathemaPlatform` holds all of it, because the 27.3 KDK has no x86 `AppleACPIPlatform` and Apple's
`AppleACPIEC` and `AppleACPIButtons` exist only as Tahoe binaries, which this work does not add. All of it follows
`Notify()`. It polls without ACPI events, and on a machine with an embedded controller as well, because `_Qxx` queries
are not handled.

- `AnathemaEC` serves the embedded controller address space to the firmware's AML, so each vendor's own
  `_BST`/`_BIX` code reads the battery. No per-model offsets. Still never run.
- `AnathemaBattery` publishes a power source of class `AppleSmartBattery`. A battery that is taken out shows as
  `BatteryInstalled = No` there, while powerd, `pmset` and the menu bar go on showing its last state.
- `AnathemaLid` publishes `AppleClamshellState` on the root domain and tells its clients. With boot-arg
  `anlid_sleep=1` it notifies the root domain itself, which then sleeps the machine when the lid closes; off by
  default until waking up works. `kIOPMDisableClamshell` is no way to prevent that: IOGraphics turns it off again
  for a built-in display.
- Firmware that takes the ACPI global lock around EC access (`_GLK`) is not handled.

The `AppleSmartBatteryManager` and `AppleSMC` route was not taken: it needs an emulated SMC with the battery keys.

### Backlight

`AnathemaPanel` finds the output device with `_BCL`/`_BCM` and publishes the service `backlight` that IOGraphics
looks for; `AnathemaFB` then calls its first output on that adapter built in, and IOGraphics attaches
`AppleBacklightDisplay` ("Built-in Display" in System Settings). `AnathemaBacklight`, its parameter handler, turns the
display's `brightness` (0 to 1024) and `dsyp` (off, dimmed, on) into `_BCM`, and `_BQC` into `brightness`. With another
framebuffer than AnathemaFB there is no built-in display, only `AnathemaBrightness` (percent) through
`IORegistryEntrySetCFProperty` on `AnathemaBacklight`.

- Works from the kernel side: display sleep and wake, `IODisplaySetFloatParameter`, brightness keys (`Notify` 0x86 and
  0x87), levels the firmware sets itself.
- **Open: 27's brightness slider moves, but the panel does not follow it.** `corebrightnessd` accepts the value and
  logs it, and nothing changes in the registry: this userland no longer drives a display through
  `IODisplayParameters`. A brightness key therefore moves both: the panel (here) and the slider (as a HID key).
- A desktop board whose firmware lists such a panel too would have its monitor taken for a built-in one.
- Many newer laptops have no working `_BCM` without a native driver; the panel's PWM registers belong in AnathemaFB.
### Sleep

Not attempted. S3 needs every driver here and the graphics, USB, storage and network drivers to save and restore
state, and most laptops since 2020 offer only S0 low-power idle, which needs processor power management that does
not exist on these machines. Keep the machine awake (`pmset -a sleep 0`).

## Building

`M27_LAPTOP=1` with `70-stick.sh` or `70-stick-portable.sh` adds the three kexts. Off by default.

Host tests:

    cd tools/m27/kext/AnathemaPS2      && clang++ -std=gnu++17 -o /tmp/t test.cpp && /tmp/t
    cd tools/m27/kext/AnathemaPlatform && clang++ -std=gnu++17 -o /tmp/t test.cpp && /tmp/t
    cd tools/m27/kext/AnathemaI2CHID   && clang++ -std=gnu++17 -o /tmp/t test.cpp && /tmp/t
    ANATHEMA_KERNEL=<KDK>/System/Library/Kernels/kernel cargo test -p anathema-xboot

For QEMU, Anthem's fork has models of all of it but the embedded controller (`acpi-battery`, `acpi-ac-adapter`,
`acpi-lid`, `acpi-backlight`, `intel-lpss-i2c`, `i2c-hid-touchpad`). `AnathemaPlatform/fake_ssdt.py` writes an SSDT that
has one (`-acpitable file=...`). q35 has an i8042 for PS/2.

## Testing

Host tests and the kernel-file patch tests pass. **2026-12-15: the laptop drivers booted for the first time**, in QEMU
(27.3, headless and desktop) on models of the hardware (`M27_LAPTOP=1`): ACPI battery, AC adapter, lid and panel (with
`Notify()`), an Intel LPSS I2C controller (8086:9d60) with a HID-over-I2C precision touchpad, and q35's i8042. Nothing of
this has run on a real laptop, and the embedded controller driver not at all: the models have none.

- `pmset -g batt` and the menu bar follow charge, state and AC within a second or two. powerd gives a time remaining a
  minute or two after the power source changed.
- The PS/2 keyboard types (shift and command too), a PS/2 mouse moves the pointer. The I2C touchpad moves, clicks, taps
  and scrolls with two fingers.
- Raw precision touchpad reports (tried by switching the pad to precision mode) reach `IOHIDEventDriver`, which builds a
  digitizer from them, and then nothing: no pointer, no scrolling. No driver we tried makes gestures of a standard precision touchpad.
  QEMU's virtio multitouch device gets no input type from Apple's `AppleVirtIOInput` either. Real gestures need our own
  gesture code in front of `IOHIDEventService`.
- Apple's `AppleIntelLpssI2C` matches 9d60 but needs the property `acpi-path` on the PCI device. With it (a
  test change, not kept) the driver attaches and its controller gives up on a channel number ("getChannelNumber
  failed"). Apple ships no HID-over-I2C driver for x86 to sit on top of it either, so our own code stays.

## First real machines to try

1. rift's ThinkPad T480s (Intel 8th gen): PS/2 keyboard and trackpoint, battery behind a ThinkPad EC, I219
   Ethernet. Best first laptop. Whether its touchpad is PS/2 or I2C is not known here; read the ACPI tables.
2. rift's B550 + Ryzen desktop and m1guelkx's A520 + Ryzen 5 5500: the new core counts, with `cpus=1` removed.
3. A Dell or HP business laptop of 8th gen or later for I2C HID.
4. An AMD laptop (Zen 2 or later) after the above: expect heat and no sleep.
