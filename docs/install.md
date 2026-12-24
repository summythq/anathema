# Install guide for testers

Use this guide to identify an image and decide what you can test. The [Dell report](hardware.md#tested-machines) covers password login and the installer agreement on an older image. A complete install and reboot on the current 27-only build still need verification.

> [!WARNING]
> Writing the USB image overwrites the entire USB device. Running the installer can then erase a second disk or partition. Back up first and disconnect drives you need to protect.
>
> **Use disposable test passwords only.** Rebuild older sticks with the [keyboard fix](../ARCHITECTURE.md#security-limitations). The system still trusts self-declared entitlements.

For an existing Linux or Windows PC with a dedicated empty partition, see the experimental
[USB-free partition installer](partition-install.md). Installation erases that partition, adds files to the ESP and applies the boot order shown in the plan.

## Building the stick

The [27.3 pipeline](../tools/m27/r273/pipeline/) lives on `main`. Identify your output by its producer and partition layout before using it.

| Producer | Output | What it can test |
| --- | --- | --- |
| [Online installer](../tools/m27/online/README.md) | 1,536 MiB Debian UEFI image for a 2 GB USB | Network and 27.3 catalog checks without a target. Installation requires a dedicated blank SATA or NVMe drive of at least 103 GiB. |
| `cargo build` for `anathema-xboot` | UEFI executable | Loader compilation. No kernel or root filesystem is included. |
| `anathema-setup` / `anathema-esp` | EFI partition or GPT image, depending on options | Media preparation. The desktop root is a separate input. |
| [Pipeline step 70](../tools/m27/r273/pipeline/70-stick.sh) | `$WORK/stick/stick.img`, a FAT32 EFI image | QEMU with a separate APFS target disk. The loader's `boot-uuid` must match that volume. |
| [USB packaging](../tools/m27/r273/usb/build_stick.sh) | `stick-out/stick.img` by default, a whole GPT disk | UEFI boot test with both the ESP and the APFS root on the same device. |

**Use matching inputs.** The [build pins](../tools/m27/r273/pipeline/builds.conf) pair macOS 27.3 (26C62) with KDK 26C60. Start in a new work directory when moving from 26C5056a. The kernel patches, cache and build stamps are version-specific.

* **Linux pipeline.** Follow the [27-only host workflow](m27-linux.md) with `TAHOE=none` and `INSTALL=host`. Steps 81 and 82 build the APFS target and wrap it in GPT. Step 70 then uses the volume UUID for the EFI image.
* **Mac pipeline.** The [original Mac steps](../tools/m27/r273/pipeline/README.md) read a matching Mac system and Rosetta cache. The Mac step 10 and guest helper still depend on legacy media. Use the Linux host workflow for a 27-only build.
* **USB packaging.** The [USB flow](../tools/m27/r273/usb/README.md#flow) adds the installer app and marker to an overlay of a populated target. `make_stick.sh` assembles the whole disk. The USB device must fit the full raw image. The Linux [writer](../tools/m27/r273/usb/write_stick.sh) requires the expected model and size and asks you to confirm the device name. Verify all three before writing.

### Retrying kernel preparation

If kernel preparation was interrupted, rerun `anathema-setup` or use the same
`anathema-esp --cache` directory. Setup first checks the saved kernel and kext
collection against their build stamp and hashes. If it needs to rebuild them, it
checks the extracted 27.3 kernel's SHA-256 and UUID before reusing it.

A missing or mismatched kernel triggers a replacement using the pinned kit.
Allow about 2.6 GB of free space on the cache drive for a full replacement.
Setup credits an existing download toward that estimate and keeps the old
extraction until it saves the new outputs. A permissions error still needs to
be resolved before retrying.

If a replacement was cut off by a power loss or a killed process, its staging
folder (`repair-*` in the cache, about 1 GB) is left behind. The next run
removes it before it checks free space and counts the space that frees.

## The USB flasher

Beta 1 is installed from a small live USB drive that downloads macOS from Apple and builds Anathema on the PC's own disk. The apps and the terminal program in this repository only put that drive together: they download the installer image from the release, check its SHA-256 and the release signature, write it to a USB drive you pick, and read it back to check it. Nothing from Apple is downloaded or built on the computer you flash from.

| Where | How |
| --- | --- |
| Windows | `Anathema.exe` (WinUI), or `anathema-flash.exe` in a terminal |
| macOS | `Anathema.app` (SwiftUI), or `anathema-flash` in a terminal |
| Linux | `anathema-installer` (GTK4), or `anathema-flash` in a terminal |

Drives inside the computer and the drive it runs from are never offered, and the program refuses them even if asked by name. How it works and how it is tested: [apps/shared/FLASHER.md](../apps/shared/FLASHER.md).

## Experimental installers

These are separate proposals outside `main`. Check which tool produced your media before following the [installer app instructions](#the-installer-app).

| Path | What it writes | Test boundary |
| --- | --- | --- |
| [Windows app, #139](https://github.com/summythq/anathema/pull/139) | Builds 26C62 in WSL 2, then writes a whole removable USB device from Windows. | The [candidate's guide](https://github.com/summythq/anathema/blob/9712cc33f7e5e7508e9eb666075b376ed562a001/installers/windows/README.md) separates preflight and fixture checks from a full installation. |
| [Online USB, #134](https://github.com/summythq/anathema/pull/134) | Boots a small Linux USB and uses an entire empty internal SATA or NVMe disk of at least 220 GiB for the build and destination. | QEMU and a [physical Ryzen 5 5500 PC](hardware.md#tested-machines) reached the license preview. A separate virtual disk test used a synthetic payload. Installation on the Ryzen PC remains untested. |
| [Linux or Windows partition](partition-install.md), [#400](https://github.com/summythq/anathema/pull/400) | Builds in Linux or Debian WSL2, erases one dedicated empty partition and adds files to the existing ESP. | The plan and write tests use synthetic APFS images. Physical dual boot remains unverified. |

The [native Windows helper, #185](https://github.com/summythq/anathema/pull/185) uses [a separate 26C62 core, #189](https://github.com/summythq/anathema/pull/189) and keeps WSL as a fallback. Check the candidate's revision before choosing prerequisites. The [macOS and Linux installers, #192](https://github.com/summythq/anathema/pull/192) are also separate from the shell pipeline.

## Booting the stick

If Windows on the PC uses BitLocker, save its recovery key first: Windows can ask for it afterwards. Use the firmware's UEFI boot menu to select the test device. The loader expects UEFI mode with Secure Boot off. Check the [storage notes](hardware.md#sata-ahci-and-raid-mode) before changing any firmware settings. The Dell result only covers specific Intel controllers.

**For a boot test, stop at the login screen, desktop or installer agreement.** Record the last visible stage and whether the keyboard and mouse respond. You can file a report without selecting an installation target.

## The installer app

The [app](../tools/m27/r273/usb/app/M27Installer.m) and [copy script](../tools/m27/r273/usb/agent/install-to-disk.sh) check for an x86_64 27.3 system, build 26C62, root volume `M27` and the installer marker. The app asks for a target identifier and a second confirmation. The minimum target size is 64 GB.

* **Whole disk** erases every partition and creates a new GPT, EFI partition and APFS container.
* **Partition** erases the selected partition and **overwrites the EFI partition immediately before it**. This can replace another system's boot files even if its data partition survives.

The script copies the running root and writes the loader with the destination volume UUID. A completed copy and a successful boot from the destination without the USB device are separate milestones. Record both.

## When it fails

- **Diagnostic stick with persistent logs.** [Export the disk](boot-report.md#export-a-whole-stick-without-mounting-the-efi-partition) before booting it again. The reader can recover early EFI records even if userspace never started.
- **Warm-reset report.** Enable [boot reporting](boot-report.md#use-it) before the test. After a kernel panic, restart the loader after a warm reset. A power-off can lose the previous log.
- **Installer app.** Check `/var/log/m27-install.log`. Photograph hangs and [report your hardware](hardware.md#reporting-your-hardware) with the last visible message. Remove private data before sharing.
