# Windows partition installer (experimental)

This mode builds macOS 27.3 (26C5056a) in Debian WSL and installs to **one dedicated empty
partition**. It reads the [online installer image](../tools/m27/online/README.md) as a file.
You never have to flash it or boot Linux. The live USB mode still uses the whole-disk layout.

> [!WARNING]
> Installation destroys every byte in the selected partition and adds files to the Windows
> EFI System Partition (ESP). Use a test PC, a verified backup and accessible recovery keys.
> Anathema [relaxes macOS security checks](../ARCHITECTURE.md#security-limitations).
> The scripts do not resize, create or delete partitions. There is no rollback after writing starts.

## What you need

- Windows on x86-64 UEFI, PowerShell 7.3 or later, the Windows Storage and BitLocker modules
  and a firmware menu that can launch an EFI file. The installer refuses Secure Boot.
  It does not change firmware settings, Windows BCD or the default boot entry.
- An existing, healthy, fully decrypted **empty NTFS partition labeled `ANATHEMA`** with a
  drive letter, at least **32 GiB**, sized in whole MiB. The lower bound is a policy check.
  The actual system must fit and have room to run. The target must be basic data on an
  internal GPT SATA or NVMe disk with 512-byte logical sectors. It may share the Windows disk.
  Windows, recovery and system partitions are ineligible. A nonempty Recycle Bin also blocks setup.
- One accessible Windows FAT32 ESP containing the Microsoft boot manager, with enough free
  space for the built kernel, kernel collection, loader, support files and 16 MiB of headroom.
  Existing `\anathema` or `\EFI\Anathema` directories block installation.
- Temporary storage inside the Debian WSL2 filesystem. Budget roughly **100–150 GiB** of
  free host space for a typical build. This is an estimate based on the engine's staging
  requirements. Usage depends on the target size and build. Check Windows free space too.
  The virtual filesystem can advertise far more room than the Windows disk has.
- A trusted online image with the license-bound engine from PR #134. The default path
  is `artifacts\online-134\anathema-online.img` in this checkout. Other builds require
  `-Image` and an independently verified `-Sha256`. No preinstalled macOS is needed.

## Preview and build

Run the following from the repository root. The examples use **T** for the disposable
partition. Substitute its actual letter. The scripts never select a destination automatically.

1. In a regular PowerShell terminal, set up Debian's tools if needed and run the preview.
   This checks the image hash, extracts only the engine bundle, compiles a probe, queries
   Apple and stops at license review.

   ```powershell
   wsl.exe -d Debian -u root -- apt-get install -y python3 mtools squashfs-tools clang-19 less ca-certificates
   ./tools/m27/online/windows/Build.ps1
   ```

2. In an elevated PowerShell 7 terminal, inspect the destination. Without `-Install`
   this is a read-only plan. Record the exact `SizeMiB` value.

   ```powershell
   ./tools/m27/online/windows/Install.ps1 -DriveLetter T
   ```

3. In the **regular** terminal, pass that number. This example is for a 64 GiB partition.
   Review Apple's terms in the terminal. If you accept, enter the requested confirmation
   and choose a password for the `anathema` account. The engine rechecks the license digest,
   downloads the installer and matching KDK, and builds the APFS and EFI files.

   ```powershell
   ./tools/m27/online/windows/Build.ps1 -SizeMiB 65536
   ```

   The default is two compiler jobs. Add `-Jobs 6` to compile up to three binaries
   at once with two compiler jobs each. This uses more memory. The counter advances
   once per binary, so a large app can take several minutes between updates.
   Choose the job count when starting a build. Never run two builds in the same
   workspace. Keep the checkout's `tools/m27/aot/rt/aot.h` with the scripts.
   The preview verifies that header against the pinned runtime and compiles a probe.

4. Copy the printed WSL output directory into `$stage` in the elevated terminal under the
   same Windows account. Leave WSL available. Keep this directory private and unchanged.
   Check the partition, volume UUID, APFS digest, boot files and actual ESP space.

   ```powershell
   $stage = Read-Host 'WSL output directory'
   ./tools/m27/online/windows/Install.ps1 -DriveLetter T -Stage $stage
   ```

## Commit the installation

Proceed only if the displayed device, partition and size are correct and the entire
selected partition can be erased.

```powershell
./tools/m27/online/windows/Install.ps1 -DriveLetter T -Stage $stage -Install
```

The final prompt requires the drive letter and partition GUID. The installer checks the
target again, stages the EFI files, locks the selected volume and checks its single disk
extent. It writes and verifies the exact-size container before changing the selected GPT
type to APFS. It publishes the EFI loader last. A failed write may leave an unreadable
volume. Do not accept any Windows offer to format it.

After success use **Boot from EFI file** on the Windows ESP and select
`\EFI\Anathema\BOOTX64.EFI`. Windows Boot Manager and `\EFI\BOOT\BOOTX64.EFI` stay in place.
The installer does not restart the PC. Keep the build until you have confirmed a boot.
The WSL workspace, including the download cache, is under `~/.local/share/anathema/windows`.

## Verification scope

The [Windows tests](../tools/m27/online/windows/) cover partition selection, APFS identity,
a real container generated from test data, a disposable VHDX and adjacent NTFS contents.
The QEMU test uses a test-only selector to simulate choosing the loader on an internal NVMe
disk. It powers off from xboot before loading a kernel. A real Windows ESP, a full 27.3
installation, macOS login and physical dual boot still need validation.
