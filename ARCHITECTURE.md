# Architecture

How the pieces of Anathema fit together and where to find them. Current status lives in [PROGRESS.md](PROGRESS.md).

## Boot path

```
UEFI firmware
  -> anathema-xboot            (our Rust UEFI loader)
  -> macOS 27.3 Intel kernel   (patched in memory)
  -> our kext collection       (xkc.bin, zero Tahoe kexts)
  -> launchd and macOS 27 userspace
```

1. **Firmware and loader.** UEFI starts `EFI/BOOT/BOOTX64.EFI`. [xboot](crates/anathema-xboot/src/main.rs) reads the kernel, `xkc.bin`, `xargs.txt` and `xcp*.bin` from `\anathema\` on the EFI system partition (ESP). It prepares the device tree, memory map and boot arguments, exits boot services and transfers control to the Intel kernel. Check [patches.rs](crates/anathema-xboot/src/patches.rs) for expected bytes and build-specific addresses. A skipped patch can explain a failure after a kernel change.
2. **Kernel and drivers.** The [Mac stick builder](tools/m27/r273/pipeline/70-stick.sh) links 26C60 Intel kexts with project drivers using `tools/kcbuild.py`. [AnathemaACPIPlatform](tools/m27/kext/AnathemaACPIPlatform/) supplies platform services. Driver selection varies by builder. Check the collection actually loaded before relying on a driver in the source tree.
3. **Root volume.** The loader's `boot-uuid` argument selects the APFS system volume. QEMU can attach the ESP and root as separate disks. The [USB installer](tools/m27/r273/usb/) puts both on one GPT disk and updates the UUID when copying to a new target.
4. **Userspace.** The builder keeps native x86_64 slices and the Rosetta cryptex's x86_64 shared cache, and puts the App cryptex (Safari) under `/System/Cryptexes/App`. [m27aot](tools/m27/aot/) recompiles the [listed arm64e programs](tools/m27/r273/pipeline/aot_targets.txt) ahead of time. Its runtime bridges calls into Intel libraries. A mismatch in how a caller and callee pass a structure can compile cleanly and still crash a service such as `launchd`.

## Security limitations

The [AMFI stand-ins](crates/anathema-xboot/src/patches.rs) let processes read entitlements **without a verified signature**. A hash check against a code directory does not authenticate the signer. The kernel's own entitlement questions are answered from what the program declares ([source](tools/amfi_entitlement.c)): a program that declares nothing gets nothing, one that signs itself with an entitlement has it. Hardened process, hardened heap and dyld-ro, which the kernel asks about the file at exec, are not answered and stay off. The loader also skips the normal signature upcall to `taskgated`, changes the SIP status reported to programs and uses a [stand-in Sandbox policy](tools/xcp/loadkexts.c). Treat the entire image as an untrusted test environment.

## Build pipeline and installer

[run.sh](tools/m27/r273/pipeline/run.sh) selects a Mac or Linux path. The Mac path takes its source from a running 27.3 system. Linux can extract the installer and build APFS on the host with steps 81 and 82. The [tester guide](docs/install.md#building-the-stick) covers the remaining 26.x input dependencies, image formats and limits of the Windows setup tool.

### Work on other branches

These snapshots were reviewed against `main` at `bbdcec0` on December 13, 2026. Follow the pinned links for code and test context.

| Area | What to look for |
| --- | --- |
| [Installer core at 3278b2a](https://github.com/summythq/anathema/tree/3278b2a170e7afa8a0272833c212b701c7f0242b/crates/anathema-core) | Library, CLI and build-time runtime manifest check. Compare with the [installer specification](docs/installer-spec.md). |
| [Host patching at 57ab4d4](https://github.com/summythq/anathema/tree/57ab4d4e724f04bdc54d78157d247a2adde4a4d7/crates/anathema-rootapply) | Separate `anathema-rootapply` crate. This checkout has [m27_apply.rs](crates/anathema-media/src/m27_apply.rs) in the media crate. |
| [Recompiler at 2460b14](https://github.com/summythq/anathema/tree/2460b14d6d2d32d1f767585e772bda568e7f1ffb/tools/m27/aot) | Runtime synchronization and handling of large structures passed by value. The `full5` boot predates those changes. |
| [Driver notes at 05e1042](https://github.com/summythq/anathema/blob/05e10424b56005ad8664b04f101681c031f9402e/docs/handoff/drivers.md) | Framebuffer and multi-CPU experiments, including the four-CPU `launchd` crash. |

## Crates

| Crate | What it is |
| --- | --- |
| `anathema-xboot` | The UEFI loader described above. |
| `anathema-kc` | Rust port of `tools/kcbuild.py`: links Intel kexts from KDK `Extensions` directories into `xkc.bin`. |
| `anathema-media` | Apple media tooling: update feed, ranged download, zip, plist, IM4P, AEA decryption, APFS reader, dyld shared cache reader, and KDK unpacking (`kdk/`). |
| `anathema-setup` | Windows setup interfaces and the `anathema-esp` CLI for EFI and GPT images. A desktop root must be supplied separately. |
| `anathema-test` | Cross-platform test runner: KDK and ESP setup, QEMU boots, parallel matrix runs, snapshots and reports. |

## Tools

| Path | What it is |
| --- | --- |
| `tools/kcbuild.py`, `mkkc.sh`, `kc-roots.txt`, `kc_parity.sh` | Kext collection linking and the parity check. |
| `tools/xcp/` | Flat x86_64 C stubs (commpage, kext loader) built into `xcp*.bin` for the loader. |
| `tools/qemu/xrun_esp.sh` | Boots an ESP image in QEMU and prints the debug buffer and serial log. |
| `tools/images/patchroot2.sh`, `tools/mountpayload.sh`, `tools/payload.plist` | Guest-side scripts that prepare the root and mount the payload partition. |
| `tools/extract/kdk_*.py` | Unpack Apple KDK packages (xar, pbzx, cpio). |
| `tools/m27/r273/pipeline/` | The build pipeline. |
| `tools/m27/aot/` | `m27aot`, the arm64e to x86_64 recompiler. |
| `tools/m27/kext/` | Our own kext sources, third-party driver patches and a collection wrapper. |
| `tools/m27/fixes/` | Patch scripts the pipeline calls to adapt individual binaries. |
| `tools/m27/*.py` | Mach-O, dyld cache and kernel helpers (`machox.py`, `kmap.py`, `kwin.py`, `dscaddr.py`, `cacheport.py`, and others). |
| `tools/callgraph.py` | Lists kernel functions reachable from early boot roots, for loader checkpoints. |

Do not commit Apple binaries or keys. The build tools fetch what they need.
