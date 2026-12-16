# Replacing the 9 Tahoe Intel platform kexts (scope only, nothing built)

27.3 ships no x86 build of these. Measured from the 25G342 and 26C5056a KDKs (symbols and plists), 2026-12-10.

## What 27.3 itself still needs from them

No 27.3 kext in our collection imports a single symbol from any of the 9. Two only declare one in
`OSBundleLibraries`: apfs (AppleEFINVRAM) and IOUSBHostFamily (AppleBusPowerController). `kcbuild.py --drop-lib`
removes those entries. What the system needs is not their symbols but the services they publish at boot.

The interfaces to implement are still in 27.3: `IOACPIFamily` (IOACPIPlatformExpert, IOACPIPlatformDevice) covers all
118 symbols AppleACPIPlatform imports from it, and `IOPCIFamily` (IOPCIHostBridge, IOPCIDevice) all 74.

Also Tahoe only, not in the list of 9: `AppleVmxnet3Ethernet` (M27_NET=1). It has no 27.3 build. Drop it.

## Per kext

Line counts are estimates, not measurements.

| kext | what it publishes | needed to boot? | replacement |
|---|---|---|---|
| AppleACPIPlatform | platform expert, ACPI device nubs, PCI roots, CPU objects, interrupt routing | yes, everything hangs off it | big, see below |
| AppleAPIC | IOAPIC interrupt controller | yes for anything on a line interrupt (AHCI/legacy), unclear for MSI-only | small, ~500 lines |
| AppleRTC | `IORTC` service (CMOS clock) | very likely (wall clock) | small, ~200 lines |
| AppleHPET | HPET timer service | probably not | skip, confirm by boot |
| AppleSMBIOS | model and serial properties | probably not, userspace may want them | small, ~200 lines |
| AppleEFIRuntime | EFI runtime calls | no (needed for NVRAM) | later |
| AppleEFINVRAM | NVRAM | no, loader already patches around its absence | later |
| AppleBusPowerController | USB bus power | no, its personality was already dropped | none |
| hfs.encodings | non-Roman HFS names | no | none |

## AppleACPIPlatform

About 68% of its symbols (1307 of 1924) are ACPICA, Intel's AML interpreter. ACPICA is open source (BSD-3 licence
option), so the practical route is our own kext with ACPICA vendored in, which is a call for aiyan since it is outside
code. Writing our own AML interpreter is the other route and is many times larger (our loader's `usbmap.rs` walker only
reads names and packages, it does not execute methods in general).

Our own glue on top, roughly 4,000 to 6,000 lines:

1. Platform expert: subclass IOACPIPlatformExpert, matched on `IOPlatformExpertDevice` with compatible `ACPI`.
2. Namespace walk: one IOACPIPlatformDevice nub per device, with _HID/_CID/_CRS, plus `evaluateObject` and notifies.
3. PCI root: subclass IOPCIHostBridge for `PNP0A03`/`PNP0A08`: config space (ECAM from MCFG, 0xCF8 fallback), bus
   range, memory and IO windows from _CRS.
4. Interrupts: _PRT routing, system vector allocation, the CPU interrupt controller and one IOCPU per processor.
5. Power: shutdown and reboot through the FADT. Sleep (S3): see PLATFORM.md.

Open question to settle first: who creates the MSI controller on x86 (IOPCIFamily has IOPCIMessagedInterruptController,
AppleACPIPlatform does not import it by name).

## Critical path for the drivers

All of ethernet, USB, audio, framebuffer and Wi-Fi are IOPCIDevice drivers: they need 1, 2, 3, 4. PS/2, battery/lid and
I2C HID also need the ACPI nubs (2). So the order is: ACPICA + platform expert, PCI root, interrupts (IOAPIC + MSI),
RTC. Nothing else blocks driver work.
