# tools/

Scripts, C stubs and helpers used to build the kext collection, assemble the macOS 27.3 root and boot stick, and run QEMU tests. KDK download and extraction and `xkc.bin` linking have also been ported to Rust in `crates/anathema-kc` and `crates/anathema-setup`.

## Top level: kext collection and payload mount
The Rust build reads `tools/kc-roots.txt`, so these stay at the top of `tools/`.

- `kcbuild.py` — Links Intel kexts from KDK extension trees into `xkc.bin` (Rust port: `crates/anathema-kc`).
- `mkkc.sh` — Wrapper around `kcbuild.py` using `kc-roots.txt`.
- `kc-roots.txt` — Root kext bundle IDs included in `xkc.bin`.
- `kc_parity.sh` — Verifies that `anathema-kc` and `kcbuild.py` produce identical `xkc.bin` output.
- `callgraph.py` — Lists kernel functions reachable from early boot roots, for loader checkpoints.
- `mountpayload.sh` / `payload.plist` — Guest-side script and launchd plist that mount the payload partition.

## `xcp/`: loader stubs
- `mkxcp.sh` / `xcplink.py` — Builds and links the flat x86_64 C stubs (`commpage_stub.c`, `commpage_enter.c`, `loadkexts.c`) into `xcp*.bin` for `anathema-xboot`.

## `images/`
- `patchroot2.sh` — Guest-side script that prepares the root (pmset stub, payload mount).

## `qemu/`
- `xrun_esp.sh` — Boot an ESP image (e.g. from `anathema-esp`) in QEMU on Linux or macOS and print the debug buffer and serial log.

## `extract/`: KDK extraction
- `kdk_xar_extract.py` / `kdk_pbzx.py` / `kdk_cpio_extract.py` — Extract `.xar`, `pbzx` and `cpio` payloads from Apple KDK packages.

## `m27/`: the macOS 27.3 build
- `r273/pipeline/` — The ordered build pipeline, see its README. `r273/README.md` has the notes on the native-boot work and `r273/RELEASE-NOTES.md` the release notes.
- `aot/` — `m27aot`, the arm64e to x86_64 recompiler (its own Cargo workspace).
- `kext/` — Our own kext sources and third-party driver patches.
- `fixes/` — Patch scripts that the pipeline calls for individual binaries.
- `debian/` — `xmark-*` loader mark tools and the AMFI call-map cave.
- `build_root.py`, `build_overlay.py`, `build_signed.py`, `mkesp_mac.sh` — Root, overlay and ESP builders.
- `machox.py`, `kmap.py`, `kwin.py`, `dscaddr.py`, `cacheport.py`, `kpatch_csvalid.py`, `resign_cache.py` — Mach-O, kernel and dyld cache helpers.
