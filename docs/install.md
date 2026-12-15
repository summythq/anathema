# Install guide for testers

Use this guide to identify an image and decide what you can test. The [Dell report](hardware.md#tested-machines) covers password login and the installer agreement on an older image. A complete install and reboot on the current 27-only build still need verification.

> [!WARNING]
> Writing the USB image overwrites the entire USB device. Running the installer can then erase a second disk or partition. Back up first and disconnect drives you need to protect. The image [relaxes security checks](../ARCHITECTURE.md#security-limitations). Use a disposable test machine.

## Building the stick

Windows users can also [build in Debian WSL and install to a dedicated partition](windows-partition.md).
This experimental path uses the online image as a file and needs no USB or whole blank disk.

The [27.3 pipeline](../tools/m27/r273/pipeline/) lives on `main`. Identify your output by its producer and partition layout before using it.

| Producer | Output | What it can test |
| --- | --- | --- |
| [Online installer](../tools/m27/online/README.md) | 1,536 MiB Debian UEFI image for a 2 GB USB | Network and 27.3 catalog checks without a target. Installation requires a dedicated blank SATA or NVMe drive of at least 220 GiB. |
| `cargo build` for `anathema-xboot` | UEFI executable | Loader compilation. No kernel or root filesystem is included. |
| `anathema-setup` / `anathema-esp` | EFI partition or GPT image, depending on options | Media preparation. The desktop root is a separate input. |
| [Pipeline step 70](../tools/m27/r273/pipeline/70-stick.sh) | `$WORK/stick/stick.img`, a FAT32 EFI image | QEMU with a separate APFS target disk. The loader's `boot-uuid` must match that volume. |
| [USB packaging](../tools/m27/r273/usb/build_stick.sh) | `stick-out/stick.img` by default, a whole GPT disk | UEFI boot test with both the ESP and the APFS root on the same device. |

**Check the inputs first.** The target uses one Kernel Debug Kit, macOS 27.3 (26C5056a). [Preflight](../tools/m27/r273/pipeline/00-preflight.sh) checks for its kernel and extensions. The separate Tahoe installer check comes from step 10 in [run.sh](../tools/m27/r273/pipeline/run.sh), and the original guest helper also uses 26.x. A fresh checkout does not yet provide a single command that builds the desktop entirely from 27-only inputs.

* **Mac pipeline.** The [pipeline notes](../tools/m27/r273/pipeline/README.md) describe the matching Mac, Rosetta cache, Xcode tools and Linux QEMU/KVM host. Step 80 populates the target in a helper VM.
* **Linux pipeline.** The [portable scripts](m27-linux.md) can take the 27.3 installer as source. The default host path builds APFS and wraps the disk in steps 81 and 82 before step 70. The [installer core and runtime validation](../ARCHITECTURE.md#work-on-other-branches) are separate branch work.
* **USB packaging.** The [USB flow](../tools/m27/r273/usb/README.md#flow) adds the installer app and marker to an overlay of a populated target. `make_stick.sh` assembles the whole disk. The USB device must fit the full raw image. The Linux [writer](../tools/m27/r273/usb/write_stick.sh) requires the expected model and size and asks you to confirm the device name. Verify all three before writing.

## Booting the stick

Use the firmware's UEFI boot menu to select the test device. The loader expects UEFI mode with Secure Boot off. Check the [storage notes](hardware.md#sata-ahci-and-raid-mode) before changing any firmware settings. The Dell result only covers specific Intel controllers.

**For a boot test, stop at the login screen, desktop or installer agreement.** Record the last visible stage and whether the keyboard and mouse respond. You can file a report without selecting an installation target.

## The installer app

The [app](../tools/m27/r273/usb/app/M27Installer.m) and [copy script](../tools/m27/r273/usb/agent/install-to-disk.sh) check for an x86_64 27.3 system, build 26C5056a, root volume `M27` and the installer marker. The app asks for a target identifier and a second confirmation. The minimum target size is 64 GB.

* **Whole disk** erases every partition and creates a new GPT, EFI partition and APFS container.
* **Partition** erases the selected partition and **overwrites the EFI partition immediately before it**. This can replace another system's boot files even if its data partition survives.

The script copies the running root and writes the loader with the destination volume UUID. A completed copy and a successful boot from the destination without the USB device are separate milestones. Record both.

## When it fails

The installer writes `/var/log/m27-install.log`. For a kernel panic, [enable boot reporting](boot-report.md) before the test, then restart the loader after a warm reset. A power-off can lose the previous log. Photograph hangs and [report your hardware](hardware.md#reporting-your-hardware) with the last visible message.
