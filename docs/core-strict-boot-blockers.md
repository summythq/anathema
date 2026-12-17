# How far a strict anathema-core build boots

Build: `anathema-core fetch` then `build` then `write-stick --disk image:...` on Debian (Linux only, no Mac, no VM),
from Apple's InstallAssistant.pkg. No Tahoe binaries. Boot test: `vm.sh boot` (QEMU q35, KVM, 8 GB, USB stick), 2026-12-11.

## What works
- fetch, extract, 1067 aot recompiles (0 left out), root, apfs, kc, esp, write-stick (read back verified).
- OVMF loads the Rust loader and the kernel collection; xnu 27.3 starts, sizes memory, brings up pmap and the screen.
- the three xboot patches apply (csrctl, platform uuid, exec).

## Blockers, in boot order
Fixed on the way (each was a core bug, not a platform one):
- No ACPI platform driver (panic `IOPlatformExpert.cpp:2387`): the KC now carries `AnathemaACPIPlatform`.
- `Image4: unable to setup /product node`: the installer had a stale `BOOTX64.EFI`. The loader must be built from the
  same xboot commit as the rest of the installer.
- `Still waiting for root device`: apfs and IOUSBHostFamily link `AppleEFINVRAM` and `AppleBusPowerController`, which 27.3
  does not ship for x86. Core's kc step now passes the same `drop_lib` the no-tahoe recipe uses.

Boot test of 2026-12-12 with all three fixed: the USB stick is found, the APFS root mounts, `/sbin/launchd` starts and
libignition runs (the preboot lookup fails with "needs entitlement", same as the known-good no-tahoe boot), then
1. **launchd exits (current stop).** `initproc exited -- exit reason namespace 2 subcode 0xb`, namespace 2 is dyld, no
   description, right after dyld maps the shared cache. The loader, kernel and boot log up to that line are identical to
   the known-good no-tahoe boot (`ntb`), which carries a Tahoe launchd stand-in. Here pid 1 is the m27aot build of
   27.3's own arm64e launchd (2.5 MB, 2053 starts, 656 imports), and `NO_TAHOE.md` tier 7 already says m27aot's runtime
   has never been pid 1. This is m27aot/runtime work (launchd uses Swift), not core. Next: find which dyld check returns
   code 11 for this binary, with a fallback boot entry.
2. Untested until 1 is fixed: everything after launchd (daemons, WindowServer, loginwindow).
3. Known: WindowManager is blocked on the aot sret bug, and typing the password at loginwindow hangs (the coordinator
   owns that one).
