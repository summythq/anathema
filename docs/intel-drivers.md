# Intel drivers: what a 4th to 11th generation PC needs

Written 2026-12-24. The plan for every Intel part that a PC with a 4th to 11th generation Core processor can have: what
Anathema already drives, who has it, which source we may port, how it can be tested without the part, and how much work is
left, counted in steps that each end in something that can be shown. There are no dates: nobody has a basis for them.

Rules for all of it: no Apple or firmware files in git, sources only under BSD, ISC or MIT terms and named in
[THIRD_PARTY.md](../THIRD_PARTY.md), an unknown chip is left alone, a boot argument switches each driver off, and a new driver
stays off until a real PC has run it. Every pull request says what ran on a model only and what ran on hardware.

Ids are from OpenBSD's `sys/dev/pci/pcidevs` (revision 2bf812c) and Linux's `include/drm/intel/pciids.h` (MIT), unless a line
says otherwise. All are vendor `8086`.

## At a glance

| Part | State | Who | Left |
| --- | --- | --- | --- |
| Graphics, 4th generation (Haswell) | runs with a real HD 4600 passed through to a VM | destinal | theirs; aiyan's OptiPlex tests it natively |
| Graphics, 5th generation (Broadwell) | nothing | open, after Gen9 | 5 steps |
| Graphics, 6th to 10th generation (Gen9) | kernel core started, on a model only | this plan | 9 steps |
| Graphics, 10th (Ice Lake) and 11th generation | nothing for these chips | ask Knaphixis first, whose AnathemaXe drives the related Raptor Lake | see below |
| Wi-Fi 9260, 9560, 9462, AX200 to AX211 | in main, off by default | done; faults only | a real card joining a network |
| Wi-Fi 8260, 8265 | written, off by default, on a fake card only | this plan | a real card |
| Wi-Fi 7260, 7265, 3160, 3165, 3168 | nothing | this plan | 3 steps |
| Wired (I217 to I219, I210, I225, I226, 10 Gbit) | in main | done | every id of the 4th to 11th generation is matched |
| Touchpad controllers (I2C) | in main | done | 7 missing ids, 1 step |
| Touchpad interrupts (GPIO), 6th generation and newer | written, `agent/intel-gpio` | destinal | a real laptop |
| Touchpad interrupts, 4th and 5th generation | polled today | open | 1 step |
| Analog sound (HDA) | in main | done | sleep; class `0401` controllers |
| HDMI and DisplayPort sound | nothing | this plan, after graphics | 3 steps |
| Microphones behind the sound DSP (SOF) | nothing | open, last | 5 steps |
| Temperatures and fans | nothing | this plan | 4 steps |
| Bluetooth | nothing | this plan | 4 steps |
| SATA in AHCI mode | Apple's driver | done | |
| SATA in RAID mode | 41 ids, and a guard for the drives of a real RAID | done | a real PC with one of the 38 new ids |
| NVMe behind RST or VMD | invisible to macOS | open | 2 and 4 steps |

## Graphics

### The chips

| Generation of Core | Graphics | Ids | Mesa's Vulkan driver |
| --- | --- | --- | --- |
| 4th, Haswell | 7.5 | `04xx 0Axx 0Cxx 0Dxx` (60) | hasvk ("incomplete" for Haswell, destinal has patches) |
| 5th, Broadwell | 8 | GT1 `1602 1606 160A 160B 160D 160E`, GT2 `1612 1616 161A 161B 161D 161E`, GT3 `1622 1626 162A 162B 162D 162E` | hasvk |
| 6th, Skylake | 9 | GT1 `1902 1906 190A 190B 190E 1913 1915 1917`, GT2 `1912 1916 191A 191B 191D 191E 1921`, GT3 `1923 1926 1927 192A 192B 192D`, GT4 `1932 193A 193B 193D` | anv |
| 7th and some 8th, Kaby Lake | 9 | GT1 `5902 5906 5908 590A 590B 590E 5913 5915`, GT2 `5912 5916 5917 591A 591B 591C 591D 591E 5921 87C0`, GT3 `5923 5926 5927`, GT4 `593B` | anv |
| 8th and 9th, Coffee and Whiskey Lake | 9 | GT1 `3E90 3E93 3E99 3E9C 3EA1 3EA4`, GT2 `3E91 3E92 3E94 3E96 3E98 3E9A 3E9B 3EA0 3EA3 3EA9 87CA`, GT3 `3EA2 3EA5 3EA6 3EA7 3EA8` | anv |
| 10th, Comet Lake | 9 | GT1 `9B21 9BA2 9BA4 9BA5 9BA8 9BAA 9BAC`, GT2 `9B41 9BC2 9BC4 9BC5 9BC6 9BC8 9BCA 9BCC 9BE6 9BF6` | anv |
| 10th, Ice Lake | 11 | `8A50 8A51 8A52 8A53 8A54 8A56 8A57 8A58 8A59 8A5A 8A5B 8A5C 8A5D 8A71` | anv |
| 11th, Tiger and Rocket Lake | 12 | `9A40 9A49 9A59 9A60 9A68 9A70 9A78 9AC0 9AC9 9AD9 9AF8`, `4C8A 4C8B 4C8C 4C90 4C9A` | anv |

anv refuses everything before Gen9, so **Broadwell goes with Haswell's hasvk**, although its kernel side (contexts, 4 levels of
page tables) is nearly Gen9's. It therefore needs both this plan's kernel part and destinal's hasvk patches. Apollo and Gemini
Lake (`5A84`, `3184` and others) are Gen9 without a shared last level cache: they aren't in this plan and are left alone.

### Sources

All 60 files of i915 that a Gen8 or Gen9 driver touches carry an MIT header, and OpenBSD ships every one of them in
`sys/dev/pci/drm/i915` (checked file by file, 2026-12-24). The trap is around them: Linux's `dma-fence.c`, `list.h`, `rbtree.c`
and `i2c-algo-bit.c` are GPL. We write a small core of our own from the MIT files and use none of the DRM layer. Mesa is MIT.

No firmware is needed: Gen9 submits work through execlists without the GuC, which is Linux's default too, and the display runs
without the DMC. What is lost without the DMC are the deep display power states, so a laptop uses more power when idle.

### Shape

    WindowServer, apps
    AnathemaMetal                    shared (tools/m27/metal)
    Mesa anv                         MIT, a backend for our interface
    AnathemaGPU user client          shared (NVClean's gpuclient, gpusync, gpulimit)
    AnathemaGen9: g9.cpp             new: engine, page tables, contexts, reset
    AnathemaAccel, AnathemaFB        shared: display pipe, screen modes

destinal asks that the user client with its limits, AnathemaAccel, AnathemaFB's display pipe and the Metal layer stay shared
and aren't forked. Own per generation: engine start, page tables, contexts, isolation between programs, display clocks and planes.

**Programs are kept apart** by the chip, unlike on Haswell: each has a context with page tables of its own, its commands run
without privilege, and only a short list of registers can be written from them. Two things remain the driver's duty. What a
program leaves in the execution units is cleared at each change of context (CVE-2019-14615), and the copy engine isn't offered,
because its batches would have to be checked by software on this generation (CVE-2019-0155).

### Steps for Gen9

Each is useful or provable by itself. "Model" is a simulated chip on the development PC, "real" a Gen9 PC.

1. **Kernel core**: chip table, wake-up, page tables, contexts, submission, hang detection, reset of the render engine only. Model.
2. A Linux program that runs the same core on a real chip through vfio, as destinal did for Haswell. The first real proof: a
   batch that writes a number, two clients at the same address, a hang and the recovery from it.
3. The kext around it, off without a boot argument, with a self test. Real, in a VM with the chip passed through or natively.
4. The shared user client on top, for our own test programs only.
5. anv on macOS on that interface. Knaphixis has done this for Raptor Lake with a layer that translates Xe calls; the same layer
   should serve here, so it has to be read before anything is written.
6. Metal's tests on it, then the desktop, on top of the shared display pipe.
7. Clock and power: ask for the clock (the engine otherwise stays at its lowest), let it sleep when idle.
8. The screen: Gen9's part of destinal's `idisp` (`agent/intel-display`) needs its clock (DPLL), watermarks with a data buffer
   split, plane and scaler registers and interrupts. In order: the modes of an HDMI or DisplayPort monitor, a real vertical
   blank, waking up, a second screen. Laptop panels keep the firmware's timing, which is their own resolution already.
9. On by default for a chip once a real PC with it has run a day without a hang.

Tests on real Gen9: rift's ThinkPad T480s (an 8th generation laptop, its graphics id is still to be read), destinal's PC with a
UHD 630, alexcv's UHD 630, testers on Discord. aiyan's OptiPlex and destinal's Dell are Haswell and can't run any of this.

**Broadwell** afterwards: chip table and fuses, its workarounds and cache table, a smaller context image, the clearing at a change
of context, hasvk. **Ice Lake** (Gen11) submits through another register block and has more units; **Tiger and Rocket Lake** are
Xe-LP, which AnathemaXe already drives on Raptor Lake: those are a question for Knaphixis before they are work for us.

## Wi-Fi

| Card | Ids | State | Firmware (never in git) |
| --- | --- | --- | --- |
| 3160 | `08B3 08B4` | new | `iwlwifi-3160-17` |
| 7260 | `08B1 08B2` | new | `iwlwifi-7260-17` |
| 7265 | `095A 095B` | new | `iwlwifi-7265-17`, D step `iwlwifi-7265D-29` |
| 3165 | `3165 3166` | new | `iwlwifi-7265D-29` |
| 3168 | `24FB` | new | `iwlwifi-3168-29` |
| 8260 | `24F3 24F4` | new | `iwlwifi-8000C-36` |
| 8265 | `24FD` | new, **first**: rift's T480s | `iwlwifi-8265-36` |
| 9260, 9560, 9462 | `2526 9DF0 A370 31DC` | in main | |
| AX200 to AX211 | `2723 02F0 06F0 34F0 43F0 A0F0 2725 51F0` and others | in main | |

Source: OpenBSD `if_iwm.c` (ISC, with Intel's BSD notice). The macOS side (joining, keys, sleep, settings) stays as it is; only
the card's part is new. Today's `gen1` part serves the 9000 family alone, so there is less to extend than its name suggests:

1. A model of the 8265 for the host tests, then its receive path: the older cards have one queue and send signal and frame apart.
2. Its device table, memory layout for the calibration data (NVM), firmware start. The 8000 family starts like the 9000.
3. Scan and join on the 8265. Real: rift's T480s.
4. The 7000 family: firmware start without signed sections, the APMG power registers, the older NVM.
5. The older scan command (LMAC) that firmware 17 needs, and queue numbers from before dynamic queues.
6. 3168's own NVM format.

Stock QEMU has no Intel Wi-Fi card. The project's patched one has the AX200, AX201, AX210 and 9260 only.

## Bluetooth

On the same cards, but a USB device (vendor `8087`): `07DC 0A2A 0AA7` (7000 family loader), `0A2B 0AAA 0025 0026 0029` (8000),
`0032 0033 0035 0036` (9000 and later). Source: FreeBSD `iwmbtfw` (BSD-2-Clause) for loading the firmware. macOS 27 has the
Bluetooth stack for x86 but no driver that carries it over USB, so that is ours to write. Steps: carrier with a software
controller behind it, firmware loading, pairing a keyboard and mouse on a real card, sound.

## Wired

`AnathemaEM`, `AnathemaGbE`, `AnathemaIGC` and `AnathemaIX` match every id that OpenBSD and FreeBSD know for these generations.
Only what a real chip proves wrong is work here.

## Sound

- **Analog**: `AnathemaHDA` takes every controller of class `0403`. Laptops with a DSP may show class `0401`, which it doesn't
  take: one step, with a real laptop to try it.
- **HDMI and DisplayPort**: the codec of the graphics (`80862807` Haswell, `08` Broadwell, `09` Skylake, `0B` Kaby Lake and
  later Gen9, `0F` Ice Lake, `12` Tiger Lake, `16` Rocket Lake) is seen and skipped. It needs the display driver to switch its
  power on and pass on the monitor's abilities. Steps: power and the monitor's list, one stream, plugging in and out.
- **Smart sound (SST, SOF)**: needed for the built-in microphones of many laptops from the 8th generation on; speakers and jacks
  mostly work without it. The SOF firmware's source is BSD, the signed files are Intel's own licence, so the PC would fetch them.
  Linux's SOF driver is partly GPL only: each file has to be checked.

## Touchpads

- I2C controllers missing from `AnathemaI2CHID`: `A3E0` to `A3E3` (10th generation), `43D8 43EA 43EB` (11th). One small step.
- `AnathemaIntelGPIO` (destinal) covers `INT344B INT345D INT3451 INT34BB INT3450 INT3455 INT34C3 INT34C5 INT34C6` and newer ones.
  4th and 5th generation laptops (`INT33C7 INT3437`) could follow from NetBSD's `igpio` (BSD-2-Clause).

## Temperatures and fans

Reading only, for the companion app. Nothing is ever written to a fan controller.

1. The processor: registers `19C` and `1B1` (distance to the limit) and `1A2` (the limit). Checked with CPUID first, because a VM
   may not have them.
2. The chipset's sensor (`8C24 9C24 9CA4 A131 9D31 A2B1 A379 9DF9 02F9 06F9 A3B1`): OpenBSD `pchtemp.c` (ISC).
3. Fans of desktop boards: Nuvoton and Winbond (OpenBSD `wbsio`, ISC), ITE (`it.c`, BSD-2-Clause).
4. ThinkPad fans through ACPI (OpenBSD `acpithinkpad.c`, ISC). For Dell no source under a free enough licence was found.

macOS has no place that shows these by itself, so the companion app reads them from the registry.

## Storage

- **RAID mode**: the 41 ids in `INTEL_RAID_IDS` (`crates/anathema-core/src/kc.rs`), those that Linux or FreeBSD drives as plain
  AHCI. All found the driver and a drive in a VM, only `2822` on a real PC. Neither system drives `A355 A357 9DD5 9DD7 02D5
  06D5 A384 34D5 34D7 A0D7`, so they stay out until a real one has shown that it is AHCI. The drives of a real RAID are left alone
  by `AnathemaDriveGuard`; without it in the collection only the three shared ids are matched.
- **NVMe behind RST** (the drive hidden behind the SATA controller): FreeBSD `nvme_ahci.c` and `ahci_pci.c` (BSD-2-Clause).
- **VMD** (`9A0B`, from the 11th generation on): FreeBSD `vmd.c` (BSD-2-Clause) as a PCI bridge. QEMU has neither.
  Until then the way out is the BIOS setting (AHCI, VMD off).

## Order

1. Gen9 graphics, steps 1 to 3.
2. 8265 Wi-Fi, steps 1 to 3, as rift waits for it.
3. The small ones: touchpad ids, processor temperature (the RAID ids are done).
4. Gen9 graphics to the desktop, then the screen.
5. The 7000 Wi-Fi family, Bluetooth, HDMI sound, Broadwell. One at a time.
