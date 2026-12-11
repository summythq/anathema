# macOS 27 x86_64 userspace on the 27 kernel

Tooling for booting a macOS 27.2.1 (26B131) x86_64 root on the macOS 27 Intel kernel
(`xnu-13432.41.4~25` RELEASE_X86_64) with anathema-xboot. Nothing here contains Apple software:
every script reads Apple's files from the machine it runs on.

## Where the x86_64 code comes from

- Frameworks and dylibs: the Rosetta cryptex (`/System/Volumes/Preboot/Cryptexes/Rosetta`) ships an
  x86_64 dyld shared cache for macOS 27. Its code signatures are re-signed with 4 KiB pages
  (`resign_cache.py`), since x86 kernels reject 16 KiB pages.
- Executables: most of 27's executables are arm64-only. Until they have native x86_64 builds, the
  Tahoe (26.7) x86_64 build of the same path stands in, with imports missing from 27 marked weak
  (`machox.py`, `build_signed.py`).

## Building and installing the root

| Script | What it does |
|---|---|
| `build_root.py` | Streams the 27 root as a tar: the Data template, the running system, the Rosetta cryptex, every Mach-O thinned to x86_64. |
| `build_overlay.py` | Second batch of stand-ins and the boot diagnostic daemon. |
| `build_signed.py` | Stand-ins whose imports were weakened, re-signed ad hoc with Apple's identifier and entitlements. |
| `mkinst.sh`, `inst.sh` | Build the install disk (script in the first MiB, then the tars) that the recovery environment unpacks onto the target APFS volume. It also creates the test user. |
| `mkstick.sh` | Builds the boot stick for a given root volume UUID. |

## Fix passes

A fix pass edits the installed root without reinstalling it. `fix.sh` (marked `#INST-M27`) runs inside
the Tahoe recovery environment, mounts the 27 root, and runs `apply.sh` from the tar that follows it
on the same disk. `fixes/` keeps the `apply.sh` of every pass so far, in order.

## Diagnostics

- `m27diag.sh` is run by a launchd job in the 27 root and prints to the serial console.
- `exitwhy.c` spawns a program, keeps it as a zombie when it dies, and prints the kernel's exit
  reason (namespace, code, description) from `proc_pidinfo`.
- `debian/` holds the QEMU/KVM side: `run.sh` boots the installer or the root, `shotloop.sh` saves a
  screenshot whenever the screen changes, and the `*.py` scripts drive the QEMU gdb stub directly
  (hardware breakpoints, register and memory reads). The kernel runs with a KASLR slide of 0, so KDK
  addresses can be used as they are.
