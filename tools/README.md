# tools/

Scripts, C stubs and helpers used to build the kext collection, assemble the macOS 27.3 root and boot stick, and run QEMU tests. KDK download and extraction and `xkc.bin` linking have also been ported to Rust in `crates/anathema-kc` and `crates/anathema-setup`.

## Top level: kext collection and payload mount
The Rust build reads `tools/kc-roots.txt`, so these stay at the top of `tools/`.

- `kcbuild.py` — Links Intel kexts from KDK extension trees into `xkc.bin` (Rust port: `crates/anathema-kc`). Lists kext imports outside their KPI sets and libraries (`--kpi error` fails on them).
- `mkkc.sh` — Wrapper around `kcbuild.py` using `kc-roots.txt`.
- `kc-roots.txt` — Root kext bundle IDs included in `xkc.bin`.
- `kc_parity.sh` — Verifies that `anathema-kc` and `kcbuild.py` produce identical `xkc.bin` output.
- `callgraph.py` — Lists kernel functions reachable from early boot roots, for loader checkpoints.
- [`boot_compare.py`](../docs/boot-report.md#compare-saved-boots-offline) — Compares two saved xboot logs and checks an optional warm-reset report offline.
- `mountpayload.sh` / `payload.plist` — Guest-side script and launchd plist that mount the payload partition.

## `hwprobe/`: hardware inventory
- [`hwprobe.sh`](../docs/driver-coverage.md#from-linux-hwprobesh) — POSIX shell probe for a Linux live USB: PCI, USB, HD Audio codecs, DMI, CPU, ACPI table headers and devices, without serial numbers or MAC addresses.
- `hwprobe.ps1` — The same for Windows (untested on real machines).
- `fixtures/` — Inventories for tests and examples: a guessed Dell XPS 8900 and a loader dump of a QEMU q35 machine.
- The [driver coverage check](../docs/driver-coverage.md) (`anathema-drvcov` in `crates/anathema-kc`) reads them.

## `xcp/`: loader stubs
- `mkxcp.sh` / `xcplink.py` — Builds and links the flat x86_64 C stubs (`commpage_stub.c`, `commpage_enter.c`, `loadkexts.c`) into `xcp*.bin` for `anathema-xboot`.

## `images/`
- `patchroot2.sh` — Guest-side script that prepares the root (pmset stub, payload mount).

## `qemu/`
- `xrun_esp.sh` — Boot an ESP image (e.g. from `anathema-esp`) in QEMU on Linux or macOS and print the debug buffer and serial log.

## `extract/`: KDK extraction
- `kdk_xar_extract.py` / `kdk_pbzx.py` / `kdk_cpio_extract.py` — Extract `.xar`, `pbzx` and `cpio` payloads from Apple KDK packages.

## `m27/`: the macOS 27.3 build
- [r273/pipeline/](m27/r273/pipeline/README.md) — Builds separate EFI and APFS images for QEMU. Check its legacy input dependencies before using the scripts.
- [r273/usb/](m27/r273/usb/README.md) — Packages a full installer disk. See [image types](../docs/install.md#building-the-stick) before writing media.
- [drivers/](m27/drivers/) — Hardware design notes and test checklists, including the [OptiPlex 9020](m27/drivers/OPTIPLEX-9020.md).
- `aot/` — `m27aot`, the arm64e to x86_64 recompiler (its own Cargo workspace).
- `kext/` — Our own kext sources and third-party driver patches.
- `fixes/` — Patch scripts that the pipeline calls for individual binaries.
- `debian/` — `xmark-*` loader mark tools and the AMFI call-map cave.
- `build_root.py`, `build_overlay.py`, `build_signed.py`, `mkesp_mac.sh` — Root, overlay and ESP builders.
- `machox.py`, `kmap.py`, `kwin.py`, `dscaddr.py`, `cacheport.py`, `kpatch_csvalid.py`, `resign_cache.py` — Mach-O, kernel and dyld cache helpers.
