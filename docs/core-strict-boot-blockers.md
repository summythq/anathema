# How far a strict anathema-core build boots

Build: `anathema-core fetch` then `build` then `write-stick --disk image:...` on Debian (Linux only, no Mac, no VM),
from Apple's InstallAssistant.pkg. No Tahoe binaries. Boot test: `vm.sh boot` (QEMU q35, KVM, 8 GB, USB stick), 2026-12-11.

## What works
- fetch, extract, 1067 aot recompiles (0 left out), root, apfs, kc, esp, write-stick (read back verified).
- OVMF loads the Rust loader and the kernel collection; xnu 27.3 starts, sizes memory, brings up pmap and the screen.
- the three xboot patches apply (csrctl, platform uuid, exec).

## Blockers, in boot order
1. **No ACPI platform driver (current stop).** Panic at `IOPlatformExpert.cpp:2387`,
   `Unable to find driver for this platform: "ACPI"`. The strict kernel collection has no `AppleACPIPlatform`, because the
   nine Intel platform kexts exist only in the Tahoe 25G342 KDK. Fix: the drivers session's `AnathemaACPIPlatform`
   (`tools/m27/kext/AnathemaACPIPlatform`, branch `claude/drivers-f16c07`) has to be built (it needs the kernel SDK headers,
   so on macOS, like AnathemaAccel), shipped in the installer assets and added to the roots of core's kc step.
2. Untested until 1 is fixed: the three unresolved AppleMobileFileIntegrity symbols (expected, AMFI is codeless), then
   NVMe and USB (they load only if the platform driver does), the APFS root mount, launchd start.
3. Untested: userspace. Known: WindowManager is blocked on the aot sret bug, and typing the password at loginwindow hangs
   (the coordinator owns that one).
