# Install guide for testers

This is how installing works today. It is for testers who are comfortable building things, not a polished installer. There is no one-click download yet.

What to expect: in QEMU, the stick boots to a macOS 27.3 desktop and the installer has been run there. On real hardware, the one PC tried so far (see [docs/hardware.md](hardware.md)) got through the loader and then hit a kernel panic. Installing on a real PC has not been shown to work.

## Requirements

* **A Mac running macOS 27.3 (build 26C5056a).** The pipeline reads Apple's files from the Mac that runs it, so it must be exactly that build. The repository itself contains no Apple software.
* **A Linux machine with QEMU/KVM** to run the pipeline's virtual machine steps.
* **A USB stick** at least as big as the installed target image (the image is written 1:1), and a target PC with an internal disk of **64 GB or more**.
* A PC with UEFI firmware. See [docs/hardware.md](hardware.md) for what has been tried.

## Building the stick

The pipeline is in [`tools/m27/r273/`](https://github.com/summythq/anathema/tree/m27-273/tools/m27/r273) on the `m27-273` branch. It is **not merged into `main` yet**, so check out that branch to follow along. Its README and `usb/README.md` are the full reference. In short:

1. **Build the root.** From the 27.3 Mac, the pipeline builds the macOS 27.3 root (x86_64 code thinned from the install, Tahoe stand-ins where no x86_64 build exists, a patched dyld shared cache) and streams it to the Linux host.
2. **Populate a blank target.** A blank APFS volume named `M27` is converted to a disk image, the root is unpacked onto it in a recovery VM, and a series of fix passes is applied (about 45 so far).
3. **Run the install pipeline** (`pipeline/80-install.sh`) to produce the target disk image.
4. **Add the installer app.** `fix-usb/build.sh` builds the installer app and scripts, and `build_stick.sh` applies them to an overlay of the target and produces `stick.img`: a GPT disk with an EFI partition holding the Anathema loader, kernel and kext collection, plus an APFS volume with the full root.
5. **Write the stick.** `write_stick.sh stick.img /dev/sdX` refuses unless the device is a USB disk of the model and size you pass, is not mounted, and you type the device name to confirm. Check the device carefully: the command overwrites it.

The stick build, the installer's real (non-dry) run on real hardware, and the installer inside the recovery VM are listed as untested in the pipeline's own notes. Expect rough edges.

## BIOS settings

* **UEFI mode**, with **Secure Boot off** and **CSM (legacy boot) off**.
* **SATA mode:** AHCI or RAID both work. Controllers left in RAID mode (PCI class 0x0104) are handled by a driver override built into the stick.
* Boot from the stick using the firmware's boot menu.

## Booting the stick

Boot the PC from the stick. The loader starts the kernel, and on the stick the installer app comes up in the desktop session (the stick logs in automatically). Boot text appears first, and a cold boot can take several minutes.

If you only want to test whether your PC boots, you can stop here and report the result. See [reporting](#when-it-fails).

## The installer app

The app lists candidate disks: physical disks of at least 64 GB, never the disk the stick is running from. Then:

1. You pick a disk and **type its id** to confirm.
2. A second alert asks for confirmation.
3. The installer **erases the chosen target disk** (an APFS volume named `M27` on a new GPT), copies the system onto it, and copies the stick's EFI partition to the target's EFI partition with the boot volume UUID updated. A copy takes a long time (about 51 minutes in QEMU) and the app shows progress.
4. When it finishes, restart without the stick.

**Everything on the chosen disk is lost.** Back up first, and unplug disks you do not want to risk. The installer can also target a single partition (the partition is erased, and the EFI partition right before it becomes the target's), which lets the stick and the install share one disk. Target partitions should have a plain data partition type.

The installer refuses to run unless it is on the stick (x86_64, macOS 27.3 build 26C5056a, root volume named `M27`, installer marker present).

## When it fails

After a failed boot, the loader writes a report about that run to `\anathema\report.txt` on the stick's EFI partition, including the kernel's own log. It survives a warm reset. The installer logs to `/var/log/m27-install.log` on the stick.

Attach `report.txt` to a report, with your CPU, board, GPU and storage mode:

* `#hardware-support` on Discord, for help.
* `#hardware-reports` on Discord, for a structured report (its button files a GitHub issue).

See [reporting your hardware](hardware.md#reporting-your-hardware).
