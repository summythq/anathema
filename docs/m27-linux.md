# Building the macOS 27.3 target and boot stick on Linux

The [portable pipeline](../tools/m27/r273/pipeline/) reads a 26C62 installer on an x86_64 Linux host. Steps 81 and 82 can create a target disk without a guest. The EFI image built by step 70 still needs that disk.

> [!IMPORTANT]
> Start with a fresh work directory. Set `TAHOE=none` and `INSTALL=host` for the macOS 27-only path. The [recorded 26C62 run](../PROGRESS.md#2026-12-15) reached Finder and the Dock with four virtual CPUs. Default settings use one CPU. Use [disposable test credentials](../ARCHITECTURE.md#security-limitations).

| Step | Result |
| --- | --- |
| 05 | Extract the 26C62 system, Data template and cryptexes. |
| [10](../tools/m27/r273/pipeline/10-tahoe-portable.sh) | With `TAHOE=none`, check that both stand-in directories are empty and write the completion marker. No second installer is read. |
| 20, 30, 40, 50 | Build the export list, root archives, recompiled programs and payload. |
| [81](../tools/m27/r273/pipeline/81-install-host.sh), [82](../tools/m27/r273/pipeline/82-disk-host.sh) | Apply the root changes, write APFS, save its UUID and wrap the volume in a GPT disk. |
| [70](../tools/m27/r273/pipeline/70-stick-portable.sh) | Build a separate EFI image that selects the APFS volume by UUID. |
| [90](../tools/m27/r273/pipeline/90-boot.sh) | Boot the two images together under QEMU/KVM. |

## Licenses

Review the agreements presented by the download tools. Keep Apple downloads, extracted trees and finished images private.

## Host

- x86_64 Linux with KVM (`/dev/kvm`), and about **170 GB free** at the peak (see Disk space).
- Packages, Debian/Ubuntu:

  ```
  sudo apt install build-essential clang lld make git curl python3 zstd libssl-dev \
      qemu-system-x86 qemu-utils ovmf socat netpbm dosfstools mtools
  ```

  Arch:

  ```
  sudo pacman -S --needed base-devel clang lld make git curl python zstd openssl \
      qemu-base edk2-ovmf socat netpbm dosfstools mtools
  ```

- Rust from rustup (not the distro package) and the UEFI target for the loader:
  `rustup target add x86_64-unknown-uefi`. `rust-toolchain.toml` pins the version.
- clang >= 17 (m27aot compiles the lifted code with it; any clang works for the rest).

## 1. Settings

From the repository root, choose a new work directory on a volume with enough room. [config.sh](../tools/m27/r273/pipeline/config.sh) also reads `$WORK/config.local.sh`. Keep these settings in the same shell for the following steps.

```sh
export WORK="$HOME/m27pipe-26C62"
export KDK_DIR="$WORK/kdk"
export DEB=local DEBDIR="$WORK/deb" INSTALL=host
export M27_DMG=apple TAHOE=none
export M27_KEXT_LINUX=1
mkdir -p "$WORK" "$DEBDIR"
```

To reuse the installer, set `M27_DMG` to the absolute path of its 26C62 `SharedSupport.dmg`. On systems with a different OVMF layout, set `OVMF_CODE` and `OVMF_VARS` to the matching firmware files.

## 2. Apple inputs

[The build pins](../tools/m27/r273/pipeline/builds.conf) use system 26C62 and KDK 26C60. See the [kernel comparison](../tools/m27/r273/PORT-26C62.md). Fetch and extract the kit, then prepare the SDK kernel headers for step 70.

```sh
cargo build --release --locked -p anathema-media
M=target/release/anathema-media
dmg=$("$M" kdk fetch 26C60 --out "$KDK_DIR")
"$M" kdk extract "$dmg" "$KDK_DIR/k_26C60/kdk_files"
python3 tools/m27/kext/fetch_kernel_headers.py
cd tools/m27/r273/pipeline
```

[Step 40](../tools/m27/r273/pipeline/40-aot-portable.sh) also needs a matching m27aot runtime built with the macOS SDK. Prepare it on the Mac with `m27aot --build-rt DIR` and put `aot_rt.c.o`, `aot_abi.c.o` and `aot_x86.s.o` in `$WORK/prebuilt/rt` or set `AOT_RT_OBJS` to their directory. Keep the runtime and recompiler revision together.

m27aot runs with Cranelift for program code, clang glue and its default vector mode (beta1 itself still ships the C
backend; this follows after a re-gate). `AOT_BACKEND=cranelift` is the default (the steps build m27aot with `--features cranelift`, or check that
`$M27AOT --backends` lists it). The glue Cranelift's units need (entry stubs, tables, bridges) still goes through
clang (`AOT_GLUE=clang`, which sets `M27AOT_CL_CGLUE=1`): a system whose glue Cranelift wrote itself crashed launchd
at boot. `M27AOT_CL_VMEM` is unset for every step: with it the Dock ran but was never drawn, and m27aot refuses it.
`AOT_BACKEND=c` goes back to the C backend (every unit through clang). Outputs made with
other settings are rebuilt (`$WORK/aot/.backend`).

## 3. Build on the host

Run [`./run.sh`](../tools/m27/r273/pipeline/run.sh) for the default sequence including the QEMU boot. On the shared Debian host, check `pgrep -f "^qemu-system"` first and wait for the slot to be free. To inspect the images before booting or add the companion, run these individual steps instead.

```sh
./00-preflight.sh
./05-src-portable.sh
./10-tahoe-portable.sh
./20-exports-portable.sh
./30-root-portable.sh
./40-aot-portable.sh
# Optional companion overlay goes here.
./50-payload-portable.sh
./81-install-host.sh
./82-disk-host.sh
./70-stick-portable.sh
```

To include [Anathema.app](companion-app.md), set `COMPANION_APP` to the built arm64 bundle with its update helper and run `./45-companion.sh` after step 40. The default run list skips step 45. Step 81 picks up an existing `$DEBDIR/$NAME.companion.tar`, so check for an old overlay when reusing a directory.

## Host path (default, no guest VM for disk assembly)

On Linux, `DEB=local` and `DEBDIR=$WORK/deb` are the defaults. To restart at the host installation step, use `./run.sh 81` after checking for leftover target files. The runner continues through the boot test.

- 81: `anathema-media m27-untar` unpacks the root tars as an ordinary user into a tree (owners/modes in `meta.json`),
  `m27-apply` does what `guest/apply.sh` did, `apfs-mkfs --from-dir` writes the APFS container, and the tree is deleted
  (`KEEP_TREE=1` keeps it). It writes the volume UUID to `$WORK/target_uuid`. `anathema-media` comes from `ANATHEMA_MEDIA`,
  `target/release`, `PATH`, or is built with cargo. ~3 min.
- 82: GPT + 200 MiB ESP + the container become `$DEBDIR/pipe273.target.qcow2` (36507222016 bytes, like diskutil's layout),
  written with `qemu-img convert -n` at offsets, ~1 min. `DELETE_CONTAINER=1` removes the container afterwards.
- 70 (after 82) reads `$WORK/target_uuid`, so the stick gets its `boot-uuid` directly. `70-stick-portable.sh --set-uuid`
  also works: without an install log it takes `$WORK/target_uuid`.
- 90 boots stick + qcow2 (snapshot=on). `vm.sh` takes `MEM` (8G), `VNC` (display 1), `CPU` (`EPYC-Rome,kvm=on` on AMD),
  finds Arch's OVMF itself and converts screenshots with ImageMagick when `pnmtopng` is missing.
- `00-preflight.sh` (Linux branch) checks tools (python3, cargo, clang, zstd, qemu-img, qemu-system-x86_64, socat, mkfs.vfat,
  mtools), anathema-media, the 26C60 kernel and extensions, `/dev/kvm`, OVMF, and free space for the step you start from.

The [APFS writer notes](apfs-writer.md) cover disk layout and tests. [Host patching](../crates/anathema-media/src/m27_apply.rs) installs a [boot-time helper](../tools/m27/r273/pipeline/guest/anathema-bootfix.sh) that mounts a separate Data volume for Spotlight. A running `mds` process alone does not confirm that searches return results.

## 4. Guest installation

The original [step 80](../tools/m27/r273/pipeline/80-install.sh) uses a legacy recovery helper. Skip it for 27-only builds. Host steps 81 and 82 replace the guest disk preparation.

## 5. Step 90: boot

```
CPU=host SECS=900 ./90-boot.sh      # stick + target in QEMU (target snapshot=on), screenshots every 20 s
```

`vm.sh` serves VNC on `127.0.0.1:5901` and writes `$DEBDIR/pipe273-boot.log` (serial) and `$WORK/shots/pipe273-boot/`.
[vm.sh](../tools/m27/r273/pipeline/debian/vm.sh) defaults to `-smp 1`. For a four-CPU test, build step 70 with `M27_CPUS=0` to omit `cpus=1` and launch step 90 with `SMP=4`. See [CPU notes](hardware.md#cpu).

On an Intel host, `CPU=host` can panic before the first kernel line. The 27.3 kernel takes Skylake and later
families (Comet Lake, an i9-10850K here) to `tsc_init`'s CPUID leaf 0x15 path, and KVM leaves that leaf zero, so
it divides by zero (`Kernel trap at 0xffffff8000403d89, type 0=divide error`). Give a Haswell model instead, with
stepping 3, because QEMU's Haswell is stepping 1 and 27.3 panics on it (`Haswell pre-C0 steppings are not
supported`):

```
CPU=Haswell-noTSX,stepping=3 SECS=900 ./90-boot.sh
```

### Faster boots: the target on NVMe

QEMU's q35 always has an AHCI controller with six ports. Apple's AHCI driver waits about 10 s on each empty port (two
5 s link timeouts), so the root disk shows up about 45 s late. Turning the controller off and giving the target to
QEMU's NVMe device (IONVMeFamily is in the collection) takes that away; the stick stays on USB:

```
-machine q35,sata=off ... -drive file=TARGET.qcow2,format=qcow2,if=none,id=target -device nvme,serial=m27,drive=target
```

Headless image at 1 CPU, QEMU start to launchd running jobs with root writable: 134 s on AHCI, 69 s on NVMe (root
device found at 37 s instead of 69 s). The same configuration stalled waiting for a virtio-blk root. The later modern VirtIO test below used a patched QEMU.

## Autologin (`M27_AUTOLOGIN=1`, test builds only)

By default the system stops at the login window. The generated password is in `$WORK/credentials/password` and printed by `run.sh`. Keep the build log private. For an isolated test VM, set `M27_AUTOLOGIN=1` for both steps 50 and 81. This puts login material in the image. The USB installer disables auto-login on the copy written to the destination disk.

## Headless and desktop VM tests

[`anathema-media m27-headless`](../crates/anathema-media/src/main.rs) can disable GUI jobs in an unpacked tree and install a serial boot marker. Step 81 does not invoke it. Setting `M27_HEADLESS=1` alone has no effect in this checkout.

[PR #124](https://github.com/summythq/anathema/pull/124) was closed. Its reported tests used these additional steps outside `main`.

1. Step 81 with `KEEP_TREE=1` retains the installed tree and metadata.
2. `92-vm-images.sh` copies that tree, runs `anathema-media m27-vm` and creates matching EFI and APFS images for desktop or headless tests.
3. `91-headless-vm.sh` starts and stops the VM. Modern VirtIO mode requires a QEMU build that orders PCI capabilities in ascending order. The reported four-CPU desktop run used that patch. See the [test log](../PROGRESS.md#2026-12-14).

> [!WARNING]
> The branch requires external `nocry-adbd` and serial bridge tools. Anyone who reaches the guest's adb console or TCP listener gets an unauthenticated root shell. Keep test VMs isolated and host forwarding bound to loopback.

## Disk space

| what | size |
|---|---|
| downloads | one 26C62 SharedSupport image plus the 26C60 KDK and SDK headers |
| `$WORK/root27` | about 39 GiB |
| `$DEBDIR` root archives | about 36 GiB |
| step 81 tree and APFS container | about 28 GB each before compression |
| step 82 target | about 29 GiB on disk |

The estimates come from earlier runs. The tree is normally removed after step 81. Keep additional space for the payload, compiler output and any cached artifacts.

## Limits

- **Our kexts** build on Linux with the SDK's Kernel.framework headers (`tools/m27/kext/fetch_kernel_headers.py`,
  under Apple's SDK license) and `anathema-kextld`, when step 70 is run with `M27_KEXT_LINUX=1`. That is opt-in: the
  Linux builds are not yet shown equivalent to the Mac-built ones (`tools/m27/kext/README.md`), so without it step 70
  requires prebuilt AnathemaACPIPlatform and AnathemaAccel. AnathemaUSBMap is optional.
  [Portable step 70](../tools/m27/r273/pipeline/70-stick-portable.sh) also builds AnathemaAMFI by default when compiling kexts, and can add [Ethernet and Wi-Fi](hardware.md#ethernet) with `M27_NET=1` and optional `M27_WIFI=native` or `intel`.
- **Step 80** belongs to the legacy guest path. The host path uses 81 and 82.
- Older comparisons in [the portable pipeline notes](../tools/m27/r273/pipeline/README-portable.md) apply to their recorded inputs. Recheck image contents and boot results after changing a build pin, compiler or driver set.
