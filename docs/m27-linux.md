# Building the macOS 27.3 target and boot stick on Linux

The [portable pipeline](../tools/m27/r273/pipeline/) reads a 26C62 installer on an x86_64 Linux host. Steps 81 and 82 can create a target disk without a guest. The EFI image built by step 70 still needs that disk.

> [!WARNING]
> The commands below document the original pipeline for maintainers. Its preflight and step 10 still require Tahoe inputs. They do not reproduce a build from 27-only inputs. The [separate installer branch](../ARCHITECTURE.md#work-on-other-branches) requires a runtime built with the macOS SDK after an SDK-free build stalled before login. See [the two QEMU runs](../PROGRESS.md#2026-12-13).

What runs on Linux, and what still needs something else:

| step | script | on Linux |
|---|---|---|
| 05 | `05-src-portable.sh` | 27.3 system tree from the 26C62 installer (new) |
| 10 | `10-tahoe-portable.sh` | yes (already portable) |
| 20 | `20-exports-portable.sh` | yes (new) |
| 30 | `30-root-portable.sh` | yes (new) |
| 40 | `40-aot-portable.sh` | yes (already portable) |
| 50 | `50-payload-portable.sh` | yes (new) |
| 60 | `60-target-portable.sh` | yes (already portable) |
| 70 | `70-stick-portable.sh` | yes: our kexts build with LLVM clang + `anathema-kextld` once the SDK's kernel headers are fetched (below) |
| 81 + 82 | `81-install-host.sh`, `82-disk-host.sh` | yes, **default**: replaces 60 and 80, no macOS guest (see "Host path") |
| 60 / 80 | install | only with `INSTALL=guest`: needs a macOS guest that runs `guest/inst.sh` (see step 80) |
| 90 | `90-boot.sh` | yes, with `DEB=local` |

## Licenses

macOS 27.3 (26C62) and Tahoe 26.7.3 (25G342) come under Apple's normal macOS license, which also says where macOS
may be installed and virtualized. `fetch_apple.py` shows it and stops unless you type `AGREE`. The Kernel Debug Kits
are Apple's too. Read the terms yourself; this page is not legal
advice. Do not share the downloads, the extracted trees or the images you build.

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

The steps read `tools/m27/r273/pipeline/config.sh`, which loads `$WORK/config.local.sh`. Pick a work directory on a
disk with room and write:

```
# $WORK/config.local.sh
export WORK=/data/m27            # this directory
export DEB=local                 # QEMU runs on this machine
export DEBDIR=$WORK/deb          # images for QEMU (inst.img, target.qcow2, stick)
export M27_DMG=apple             # or the path of a 26C62 SharedSupport.dmg you already have
export TAHOE=apple               # or the path of a 25G342 SharedSupport.dmg / InstallAssistant.pkg
export KDK_DIR=$WORK/kdk
# Arch, Fedora: OVMF is not in /usr/share/OVMF
# export OVMF_CODE=/usr/share/edk2/x64/OVMF_CODE.4m.fd OVMF_VARS=/usr/share/edk2/x64/OVMF_VARS.4m.fd
```

Then, in every shell: `export WORK=/data/m27` (the steps find `config.local.sh` through it) and
`cd tools/m27/r273/pipeline`.

## 2. Apple inputs

- 27.3 and Tahoe installers: steps 05 and 10 fetch them with `M27_DMG=apple` / `TAHOE=apple` (18.7 GB and 18.4 GB,
  from Apple's software update servers, after the license prompt). Or fetch them first:
  `python3 fetch_apple.py 26C62 --dest $WORK/dl27` and `python3 fetch_apple.py 25G342 --dest $WORK/dl`.
- The target needs only KDK 26C60 (26C62 has no KDK of its own, 26C60 has the same kernel source). Run this from the repository root with `WORK` set. If you configured a custom `KDK_DIR`, export it in this shell too.

  ```
  cargo build --release -p anathema-media
  M=target/release/anathema-media
  KDK_DIR=${KDK_DIR:-"${WORK:?set WORK first}/kdk"}
  dmg=$("$M" kdk fetch 26C60 --out "$KDK_DIR")
  "$M" kdk extract "$dmg" "$KDK_DIR/k_26C60/kdk_files"
  cd tools/m27/r273/pipeline
  ```

## 3. Steps 05-70

```
./05-src-portable.sh        # 27.3 tree -> $WORK/root27 (39 GiB)                          ~3 min
./10-tahoe-portable.sh      # Tahoe stand-ins, sha256 checked (1.4 GB)                      ~1.5 min
./20-exports-portable.sh    # $WORK/exports_all.txt (4.7 M symbols)                         ~1 min
./30-root-portable.sh       # $DEBDIR/pipe273.inst.img (27 GiB root) + overlay + signed     ~2 min
```

Step 40 reads runtime objects from `AOT_RT_OBJS` (default `$WORK/prebuilt/rt`). Use objects built with the macOS SDK. [40-aot-portable.sh](../tools/m27/r273/pipeline/40-aot-portable.sh) checks for the object files. The separate installer branch also verifies a runtime manifest.

```
./40-aot-portable.sh        # recompile the paths in aot_targets.txt
./50-payload-portable.sh    # $WORK/payload.tar (6.7 GiB)                                   ~15 s
./60-target-portable.sh     # blank target qcow2 + the full install image                   ~15 s
../../kext/fetch_kernel_headers.py  # Apple's SDK license, then Kernel.framework headers -> $WORK/sdk  ~70 MB
M27_KEXT_LINUX=1 ./70-stick-portable.sh   # builds our kexts (opt-in), $WORK/stick/stick.img   ~1 min
```

`fetch_kernel_headers.py` shows the license of Apple's Command Line Tools SDK (from its distribution file in Apple's
update catalog) and downloads nothing until you type AGREE; then it keeps only `Kernel.framework/Headers` from the SDK
package. Step 70 builds AnathemaACPIPlatform, AnathemaAccel and AnathemaUSBMap from source against them: clang
compiles with `-target x86_64-apple-macos`, and `anathema-kextld` (crates/anathema-kc) links the objects into a kext
(what `ld -kext` does on a Mac). A prebuilt AnathemaAccel still works with `ACCEL_KEXT=`.

Steps 60 and 70 above show the guest workflow. That path sets `boot-uuid` after step 80. The default host path skips step 60 and runs 70 after 82.

## Host path (default, no guest VM for disk assembly)

`./run.sh` on Linux runs `00-preflight, 05, 10, 20, 30, 40, 50, 81-install-host, 82-disk-host, 70-stick-portable, 90-boot`
(`INSTALL=host`, the default; `INSTALL=guest` runs the old 60/80 way of section 4). `./run.sh 81` restarts at the install.
No step uses ssh or a toolbox VM (`DEB=local` and `DEBDIR=$WORK/deb` are the Linux defaults); 60-target-portable is not needed.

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

Space (host path, measured on btrfs with zstd): tree ~28 GB + container ~28 GB (41 GB on disk together), then the qcow2 ~28 GB.
Short of disk: `TREE=/dev/shm/tree273 ./81-install-host.sh` (tmpfs, 32 GB), and `DELETE_CONTAINER=1 ./82-disk-host.sh`
(the peak of 82 is container + qcow2). From scratch (05 on): two SharedSupport images and one KDK, root27 39 GiB, 16 GiB for
the stand-ins/payload, inst.img 35 GiB, then 81/82 as above: about 150 GB (delete root27 after 50, and the Tahoe/dmg files after 10/05, to get under ~100 GB).

Known gaps: `config/KerberosKDC.plist` and `config/shadowhash.plist` are missing without `DONOR_DSLOCAL` (it booted to the desktop
anyway, with the test build's autologin); the kernel warns `fs_alloc_count mismatch` at mount (cause open); AnathemaAccel.kext still needs a prebuilt one;
only the first boot was timed (wallpaper after ~5 min, the Mac-made reference ~150 s, not investigated); a run of the whole
pipeline from step 05 on has not been done in one go, and the boot was only tried in QEMU, not on hardware (see docs/apfs-writer.md).

## 4. Step 80: install (`INSTALL=guest` only)

`guest/inst.sh` (in MiB 0 of `$DEBDIR/pipe273.inst.img`) has to run as root in an x86_64 macOS guest that sees the
install image and the blank target. `guest/prep_target.sh` makes the APFS volume `M27` on the one disk that is
exactly 36507222016 bytes and empty, then the root, overlays and payload are unpacked and `apply.sh` runs. Two ways:

**a. The install helper (`80-install.sh`).** `debian/vm.sh inst` boots Apple's Tahoe recovery (BaseSystem) with a
boot hook that runs MiB 0. The stock part is made on Linux (`debian/mk_helper.sh`), but the hook is an edit inside
APFS, and Linux has no APFS writer, so `ws_inst.img` comes from `mk_helper_mac.sh` on a Mac (any Mac that runs
`hdiutil`, once). `stick_inst.img` comes from `mk_helper_stick.sh` (needs KDK 26B131, see its header). Put both in
`$DEBM27` (default `~/m27`), then `./80-install.sh` (20-30 min).

**b. A macOS VM you already have.** Any x86_64 macOS guest in QEMU on this host where you have a root shell (tested
with Tahoe 26.7.3) works without the helper. Shut it down, add the two disks to its QEMU command line, boot it:

```
-drive id=inst,if=none,format=raw,snapshot=on,cache=unsafe,file=$DEBDIR/pipe273.inst.img -device ide-hd,bus=<free port>,drive=inst
-drive id=target,if=none,format=qcow2,cache=writeback,file=$DEBDIR/pipe273.target.qcow2 -device ide-hd,bus=<free port>,drive=target
```

In the guest, as root:

```
for d in /dev/disk[0-9]; do dd if=$d bs=512 count=1 2>/dev/null | grep -q '#INST-M27' && echo $d; done   # the install disk
INST=/dev/diskN
dd if=$INST bs=1024 count=64 2>/dev/null | tr -d '\000' > /tmp/inst.sh
sed -i '' 's|exec > /dev/console 2>&1|exec > /tmp/inst.log 2>\&1|' /tmp/inst.sh        # log to a file instead
sh /tmp/inst.sh $INST                                                                  # ~5 min
tail /tmp/inst.log            # ends with "apply: apply done", "inst: UUID ...", "inst: DONE"
diskutil eject /Volumes/M27
```

Copy `/tmp/inst.log` to the host as `$DEBDIR/pipe273-inst.log` (where way a leaves its serial log), shut the guest
down, and run `qemu-img check $DEBDIR/pipe273.target.qcow2`. How to get such a VM is up to you and Apple's license (see Licenses);
the guest's own disk should be attached `snapshot=on` so it comes out unchanged.

Either way, then:

```
./70-stick-portable.sh --set-uuid      # reads the UUID from $DEBDIR/pipe273-inst.log, writes it into stick.img
```

## 5. Step 90: boot

```
CPU=host SECS=900 ./90-boot.sh      # stick + target in QEMU (target snapshot=on), screenshots every 20 s
```

`vm.sh` serves VNC on `127.0.0.1:5901` and writes `$DEBDIR/pipe273-boot.log` (serial) and `$WORK/shots/pipe273-boot/`.
It runs with `-smp 1` (27.3 panics with more CPUs here). On an AMD host `CPU=EPYC-Rome,kvm=on` was tested.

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
device found at 37 s instead of 69 s). virtio-blk does not work for the target: AppleVirtIO does not attach on x86
here and the kernel waits for the root device forever.

## Autologin (`M27_AUTOLOGIN=1`, test builds only)

A shipped build has no autologin: the system stops at the macOS login window and you type the account password (the
one `run.sh` prints at the end, also in `$WORK/credentials/password`). `M27_AUTOLOGIN=1` (default `0`) builds the
test variant: set it for `50-payload-portable.sh` (the payload then carries `creds/kcpassword`) and `81-install-host.sh`
(which passes `--autologin` to `m27-apply`), for example with `M27_AUTOLOGIN=1 ./run.sh`. It adds `autoLoginUser`,
`/etc/kcpassword` and `autoLoginUserScreenLocked=false`; without it none of the three is in the image, and the boot
fix script (`anathema-bootfix`) only touches the lock flag of a machine that has an auto-login user. Use it for VM
test machines that nobody types a password into. The USB installer stick works either way: its agent waits for a
console user, so somebody logs in at the login window (or the stick was built with `M27_AUTOLOGIN=1`), and
`install-to-disk.sh` takes autologin off the copy it writes to the internal disk. A headless image has no
loginwindow, so the flag makes no difference there.

## Headless (`M27_HEADLESS=1`)

Opt-in, for test machines. Set `M27_HEADLESS=1` for both `70-stick-portable.sh` and `81-install-host.sh`:

- the target gets `anathema-media m27-headless`: `com.apple.WindowServer` and `com.apple.loginwindow` are disabled in
  launchd's `disabled.plist` (nothing is removed; `launchctl enable system/LABEL` brings them back), and a job prints
  `anathema-booted: Ns after kernel start, root rw yes, ttys: ...` on the serial console once launchd runs jobs;
- the stick also links IOSerialFamily and AppleVirtIO, whose console driver publishes a VirtIO console port as
  `/dev/cu.<port name>`: QEMU's `-device virtio-serial-pci,disable-modern=on,vectors=0` with
  `-device virtconsole,chardev=...,name=adb` is `/dev/cu.adb`. Only that form of the device works on 27.3 (the
  modern one hangs the driver's start and MSI-X panics on open; `91-headless-vm.sh` says why). Measured with adb
  push and pull of 200 MB: about 29 MB/s into the guest and 19 MB/s out. A VM only: a PC has no VirtIO hardware;
- with `ADBD=<nocry-adbd binary>` and `ADBD_ON` (comma-separated: lines `/dev/cu.X`, one of which may be a
  glob such as `/dev/cu.usbserial*`, and addresses `ADDR:PORT`), the target runs nocry-adbd from launchd
  (KeepAlive). **That is a root shell without authentication** for whoever reaches the line or port: use it only
  on a test machine, and with tcp bind it to an address nobody else reaches (QEMU user networking with a `hostfwd`
  on 127.0.0.1).

The recipe for a VM you adb into over a VirtIO console, whatever its network does:

```
M27_HEADLESS=1 ./70-stick-portable.sh
M27_HEADLESS=1 ADBD=$WORK/adbd/nocry-adbd ADBD_ON=/dev/cu.adb ./81-install-host.sh && ./82-disk-host.sh
./91-headless-vm.sh start      # returns once adb answers (about a minute)
adb -s 127.0.0.1:6555 shell
./91-headless-vm.sh stop
```

`nocry-adbd` comes from `tools/m27/adbd/build.sh OUTDIR`, and the bridge `91-headless-vm.sh` runs on the host from
`tools/m27/adbd/adb-serial-bridge.py` (`BRIDGE=` for another path). The VM has no network unless `NET=1`; every
start is a fresh boot (the target is `snapshot=on`). Measured in QEMU on 4 CPUs: adb answers 56 s after QEMU starts,
a 1 MiB push takes ~20 s and a pull ~9 s with matching SHA-256, and a restarted bridge is served again within a
second.

`M27_CPUS=N` sets the stick's `cpus=` boot-arg (default 1); `M27_CPUS=0` leaves it out.

## Disk space

| what | size |
|---|---|
| downloads: two SharedSupport images and the 26C60 KDK | 37 GB + 1.26 GB before KDK extraction |
| `$WORK/root27` (step 05; delete after step 50) | 39 GiB |
| `$WORK/tahoe_x86*`, exports, aot, payload dir, `payload.tar` | ~16 GiB |
| `$DEBDIR`: `inst.img` (35 GiB) + `overlay`/`signed` tars | ~36 GiB |
| `$DEBDIR/pipe273.target.qcow2` after step 80 or 82 | ~29 GiB |

Copy-on-write filesystems (btrfs, xfs with reflink) need noticeably less.

## Limits

- **Our kexts** build on Linux with the SDK's Kernel.framework headers (`tools/m27/kext/fetch_kernel_headers.py`,
  under Apple's SDK license) and `anathema-kextld`, when step 70 is run with `M27_KEXT_LINUX=1`. That is opt-in: the
  Linux builds are not yet shown equivalent to the Mac-built ones (`tools/m27/kext/README.md`), so without it step 70
  wants Mac-built kexts (`ACPI_KEXT=`, `ACCEL_KEXT=`, `USBMAP_KEXT=`). Only the kexts step 70 builds (ACPIPlatform, Accel, USBMap) are
  wired up; the others' `build.sh` run the same way through `tools/m27/kext/portable/build.sh DIR`.
- **Step 80** needs a Mac once for `ws_inst.img`, or a macOS VM of your own (above).
- `xkc.bin` and `BOOTX64.EFI` differ from the Mac's build (directory order on non-APFS filesystems, PE timestamp;
  see `README-portable.md`). Everything else on the stick is byte-identical.
- With Arch's OVMF the loader panics early in `pmap` unless it hands the kernel only `map_size` bytes of the UEFI
  memory map. The fix ("xboot: hand the kernel only map_size bytes of the memory map") is required for the QEMU boot
  here; Debian's OVMF is what the Mac pipeline was tested with.
- The export list differs from the Mac's by ~0.01% (`README.md`, "Off-Mac pieces"); the boot is not affected.
