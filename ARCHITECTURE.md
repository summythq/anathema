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

- **Loader.** `anathema-xboot` is a `no_std` UEFI application. It reads `\anathema\xkernel`, `xkc.bin`, `xargs.txt` and the `xcp*.bin` stubs from the EFI system partition, builds a minimal device tree and `boot_args`, exits boot services, applies guarded byte patches (each is `expect` bytes, `replace` bytes and a reason, and is skipped if the bytes differ), and jumps into the kernel. The patches and stand-ins stand in for what Apple firmware and hardware give a real Mac: kernel collection header, EFI runtime services, TSC ratio, commpage, a sandbox stand-in policy, and Intel CPU identification on AMD. They are listed in `crates/anathema-xboot/src/patches.rs`.
- **Kext collection.** `tools/kcbuild.py` and `crates/anathema-kc` link Intel kexts from a Kernel Debug Kit into one prelinked block, `xkc.bin`, without `kmutil`. The collection has no Tahoe kexts, and our own ACPI platform kext replaces Apple's. Kext sources and patches that we keep (`AnathemaAccel` for the QEMU framebuffer, network driver patches) live under `tools/m27/kext/`. `tools/kc_parity.sh` checks the Rust and Python linkers produce identical output.
- **Userspace.** macOS 27 ships arm64e only. The userspace is built from the user's own Mac: the x86_64 shared cache comes from the Rosetta cryptex, and binaries with no x86_64 version are recompiled to x86_64 by `m27aot` (`tools/m27/aot`). The root volume is assembled locally, so the repo contains no Apple software.

## Build pipeline and installer

`tools/m27/r273/pipeline` is the ordered set of scripts that builds the 27.3 x86_64 target disk and its boot stick from the user's own Apple media. See its [README](tools/m27/r273/pipeline/README.md). The installer is meant to be one core CLI behind native front ends, specified in [docs/installer-spec.md](docs/installer-spec.md). Today the pieces are `anathema-setup` (Windows installer and `anathema-esp`, which writes the stick's ESP) and the pipeline scripts.

## Crates

| Crate | What it is |
| --- | --- |
| `anathema-xboot` | The UEFI loader described above. |
| `anathema-kc` | Rust port of `tools/kcbuild.py`: links Intel kexts from KDK `Extensions` directories into `xkc.bin`. |
| `anathema-media` | Apple media tooling: update feed, ranged download, zip, plist, IM4P, AEA decryption, APFS reader, dyld shared cache reader, and KDK unpacking (`kdk/`). |
| `anathema-setup` | Windows installer GUI and TUI, plus the `anathema-esp` CLI that writes the ESP and GPT disk images. Embeds `anathema-xboot`. |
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
