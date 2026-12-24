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

**Use disposable credentials.** Older r273 sticks allowed an ordinary program to receive keyboard events. [PR #173](https://github.com/summythq/anathema/pull/173) restored Apple's unchanged IOHIDFamily and changed how the loader answers entitlement queries. Rebuild the stick to get both changes. The same unentitled test program was refused in QEMU on 26C5056a and 26C62.

The [AMFI stand-in](tools/m27/kext/AnathemaAMFI/amfi_rules.c) (AnathemaAMFI's answers to the kernel's AMFI interface; the loader only puts a refuse-everything table there until the kext starts) reads a program's declared entitlements **without verifying the signer**. A self-signed program can still grant itself entitlements. Hardened process, hardened heap and dyld-ro checks at exec remain unanswered and those protections stay off. Portable step 70 includes [AnathemaAMFI](tools/m27/kext/AnathemaAMFI/) by default when compiling kexts. It relaxes dyld launch policy for loads such as `@rpath`. It also answers Security.framework's trust cache query (AMFI call 0x5f) from an unsigned list our build compiles into it, so the build's recompiled programs and the Apple binaries it ships (unchanged, or patched and re-signed by the build) pass `anchor apple` and get the keychain access of Apple's own programs; on a Mac only an Apple-signed trust cache can do that ([details](tools/m27/kext/README.md#the-build-time-trust-cache-amfi-call-0x5f)).

The [loader](crates/anathema-xboot/src/patches.rs) skips the usual signature upcall to `taskgated` and changes the reported SIP status. The [Sandbox stand-in](tools/xcp/loadkexts.c) tracks state without enforcing isolation. Treat the whole machine as an untrusted test environment.

## Build pipeline and installer

[Build settings](tools/m27/r273/pipeline/builds.conf) and [Rust pins](crates/anathema-media/src/kdk/pin.rs) pair the 26C62 system with KDK 26C60. The [port notes](tools/m27/r273/PORT-26C62.md) document the kernel comparison and patch checks.

[run.sh](tools/m27/r273/pipeline/run.sh) selects the host path. On [Linux](docs/m27-linux.md), portable step 10 accepts `TAHOE=none`. Steps 81 and 82 prepare APFS and GPT on the host before step 70 uses the new volume UUID. The Mac and legacy guest workflows have different input requirements. See the [tester guide](docs/install.md#building-the-stick).

The [companion app](docs/companion-app.md) and update helper are a separate overlay. [Step 45](tools/m27/r273/pipeline/45-companion.sh) packages them for step 81 when a built app is available. The default run list skips step 45.

### Work on other branches

Checked against [4d5065f](https://github.com/summythq/anathema/commit/4d5065fd1cfd898b5dd242a599767c4c4170c792) on December 16, 2026.

| Area | What differs from this checkout |
| --- | --- |
| [Native Windows core, #189](https://github.com/summythq/anathema/pull/189) | The builder lives on a separate 26C62 core branch. [#185](https://github.com/summythq/anathema/pull/185) runs that core directly from Windows with WSL as a fallback. See [installer variants](docs/install.md#experimental-installers). |
| [macOS and Linux front ends, #192](https://github.com/summythq/anathema/pull/192) | Updates to the [macOS installer](installers/macos/) and a Linux front end for the shared core. Compare the [installer specification](docs/installer-spec.md) with the implementation before using its CLI examples. |
| [VM images, #124](https://github.com/summythq/anathema/pull/124) | Closed proposal for steps 91 and 92. The [Linux guide](docs/m27-linux.md#headless-and-desktop-vm-tests) distinguishes those tests from the scripts in this tree. |

For recompiler work, see [m27aot known issues](tools/m27/aot/KNOWN-ISSUES.md). For hardware, start with the [device reports](docs/hardware.md#devices).

## Crates

| Crate | What it is |
| --- | --- |
| `anathema-xboot` | The UEFI loader described above. |
| [`anathema-bootlog`](crates/anathema-bootlog/) | Saves userspace snapshots on diagnostic media and [exports EFI and userspace logs](docs/boot-report.md#export-a-whole-stick-without-mounting-the-efi-partition) from a disk or image. |
| `anathema-kc` | Rust port of `tools/kcbuild.py`: links Intel kexts from KDK `Extensions` directories into `xkc.bin`. |
| `anathema-media` | Apple media tooling: update feed, ranged download, zip, plist, IM4P, AEA decryption, APFS reader, dyld shared cache reader, and KDK unpacking (`kdk/`). |
| [`anathema-flash`](crates/anathema-flash/) | The USB flasher behind every host app and the terminal app: signed release sums (ed25519), resumable image download, the drive safety gate, write and read back. Contract: [apps/shared/FLASHER.md](apps/shared/FLASHER.md). |
| `anathema-setup` | The FAT32, GPT and kernel file writers used by `anathema-core`, and the `anathema-esp` CLI for EFI and GPT images. A desktop root must be supplied separately. |
| `anathema-test` | Cross-platform test runner for KDK and ESP setup, QEMU boots, snapshots and reports. |
| [`anathema-translate`](crates/anathema-translate/) | Detects arm64 apps and manages optional translation, installation and undo. |
| [`anathema-update`](crates/anathema-update/) | System update and fallback logic for Anathema. |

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
