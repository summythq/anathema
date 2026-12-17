# m27 USB installer

This directory packages an installed target as a USB installer. See the [tester guide](../../../../docs/install.md) for the two different `stick.img` files, destructive operations and the limits of the recorded boots.

## Design

The stick is a 27.3 disk: GPT, an EFI System Partition (FAT32) holding the anathema loader
(`EFI/BOOT/BOOTX64.EFI`, `anathema/{xkernel,xkc.bin,xcp*.bin,xmark.bin,xargs.txt,xpatch-amd}`), and an APFS
container with one volume `M27` (the full root). `xargs.txt` carries `boot-uuid=<APFS volume UUID>`.

When `/usr/local/m27/installer-mode` exists on the root, the LaunchDaemon `m27.installer` runs
`m27-installer-agent.sh`: it waits for a console user (anathema, uid 501) plus Finder/Dock, then
starts `M27Installer.app` in that GUI session as root. Shipped builds stop at the login window, so someone logs in with the account password first; a test stick built with `M27_AUTOLOGIN=1` logs in by itself, and `install-to-disk.sh` takes `autoLoginUser` and `/etc/kcpassword` off the copy, so the installed disk stops at the login window either way. The app lists eligible disks and partitions of at least 64 GB, asks for the exact identifier and confirms the erase in an alert. A whole-disk install excludes the disk backing `/`. Partition mode can use another partition on that same disk and overwrites the preceding EFI partition. The following sequence describes whole-disk mode in [install-to-disk.sh](agent/install-to-disk.sh).

1. re-validates the target, `diskutil eraseDisk APFS M27 GPT`, resolves the new volume by device id, adds a VM-role
   volume to the new container (like the stick's)
2. copies the live root with `tar` (xattrs/ACLs/flags kept; excluded dirs recreated empty), recreates every
   `/System/Volumes/*` mount point (tar `--one-file-system` skips them, and without `/System/Volumes/VM` the first boot
   panics in `mount-phase-1`), removes the installer marker and re-enables DiskArbitrationAgent on the copy
3. raw-copies the stick's ESP to the new disk's ESP: FAT is never mounted (on m27, FAT mounts go through FSKit and fail
   with EBUSY). Every `boot-uuid=<36 chars>` in the image is patched in place to the new volume's UUID (same length, so
   no FAT metadata changes), then the written range is md5-verified

The app shows a percentage during the copy: the script prints `copy size: N MiB` once and
`... copying, M MiB used on target` every 30 s.

Logs: `/var/log/m27-install.log`. The app creates `/var/run/m27-install-started` when it launches the script, so
the agent only relaunches the app (once) if it died before the install began.

## Flow

The original helper VM used 26.x recovery. This describes the packaging process for reference. Check [pipeline dependencies](../../../../docs/install.md#building-the-stick) before attempting a new build.

1. pipeline install in the VM (`pipeline/80-install.sh`) produces the target disk image
2. `fix-usb/build.sh` writes `fix-usb/out/fix-usb.img` (installer app, scripts, plist, marker; `pay/apply.sh`)
3. `build_stick.sh --target <pipeline target.qcow2> --loader-dir <pipeline stick dir> --boot-uuid <uuid>
   --fix-vm-stick <helper stick.img> --fix-vm-root <helper root.img>` runs the fix pass on an overlay of the target in
   the pipeline's helper VM, then `make_stick.sh`, and leaves `stick-out/stick.img` (uuid is in `$WORK/target_uuid`)
4. `sudo write_stick.sh stick.img /dev/sdX --model "<model>" --size-gb <N>` (refuses unless the device is a USB
   disk with that model and size, not sda/sdb/sdc, nothing mounted; you type the device name to confirm)
5. boot the PC from the stick; the installer app appears; pick the internal disk; restart without the stick

## Sizes

The stick must be at least as big as the installed target image (the image is written 1:1). The internal disk
must be >= 64 GB.

## Safety gate

Both the app (`Gate.failure`, called first in `applicationDidFinishLaunching`) and `install-to-disk.sh` (top of file, before argument parsing) refuse unless: x86_64, no `hw.optional.arm64`, not Rosetta, build `26C62`, version 27.3, `/usr/local/m27/installer-mode` exists, root volume named `M27`. No flag or env var overrides it; `--dry-run` is gated too, so it only works on the stick or the VM.

## Dev / dry run

`app/build.sh` builds the arm64 app, which `anathema-core` translates to x86_64 with m27aot (`ARCHS=x86_64`, used by `fix-usb/`, builds one that runs as it is). `M27Installer --snapshots DIR` draws the screens from made-up disks; `swift test --package-path app` runs the gate, disk list and confirmation tests. `M27Installer --dry-run` (or `M27_DRYRUN=1`) lists disks (the root disk
is shown flagged instead of hidden) and runs the script with `--dry-run`, which only prints commands.


## Verification

The [Dell report](../../../../PROGRESS.md#2026-12-12) covers the agreement sheet on an older image. For a fresh test, report image creation, USB write and readback, installer launch, target copy and boot from the new disk separately. A dry run exercises no disk writes.
