# Install to one dedicated partition without a USB

**Experimental, planned for after 0.1.3.** This path stages an installed macOS 27.3 (26C62) system in Linux storage. You can run it from native Linux or from Windows with Debian WSL2. The machine keeps its existing operating system and EFI boot entries. No USB stick or whole blank disk is required.

> [!WARNING]
> **Installation erases the entire selected partition** and adds files to the existing EFI System Partition (ESP). Use a disposable test machine, verified backups, a test password and accessible recovery keys. A failed write can leave an unusable partition. EFI rollback cannot recover erased partition data. Anathema [relaxes macOS security checks](../ARCHITECTURE.md#security-limitations).

## Before you start

- Use an x86-64 UEFI PC with a firmware option to boot an EFI file. Save your BitLocker recovery key first, then turn Secure Boot off. The scripts refuse installation when they cannot confirm Secure Boot is off. The installer needs permission to read and update UEFI boot entries. Back up recovery keys before any firmware change. BitLocker may request one at the next boot, and without it the Windows files are lost. Fully shut down Windows before working from Linux. Do not write to an ESP shared with a hibernated Windows installation.
- Use a dedicated 40–512 GiB partition on a fixed internal SATA or NVMe GPT disk with 512-byte logical sectors. Both the start and size must be multiples of 4 KiB. Copy the **exact byte count** from the plan, even when it includes a partial MiB. A 75,000,000,512-byte target needs 18,310,547 APFS blocks. The scripts do not create, delete, move or resize partitions.
- Disconnect any clone of the target. Both hosts refuse another attached disk with the same GPT disk ID, even if the hardware serials differ. Each destination drive must also have a nonblank, unique serial number.
- Both copies of each destination GPT must be intact and equal, with 128 entries of 128 bytes, a protective MBR and no hybrid MBR. The installer refuses overlapping entries, mismatched tables and the GPT “required by the platform” flag on either the target or the ESP. Stop if the disk tool reports damage. The installer never repairs a table or clears a required flag.
- For a **fresh install**, prepare an empty partition as described for your host below. To replace an existing Anathema system, go directly to [Reinstall](#reinstall). Keep the old partition and boot files intact for identification.
- The existing FAT32 ESP needs space for the kernel, kernel collection, loader, support files and 16 MiB of headroom. Existing `/anathema` or `/EFI/Anathema` entries block a fresh install. Budget for a complete second set on reinstall, plus 64 KiB per new file for allocation and directory entries. A 100 MiB ESP can be too small. The staged plan checks actual file sizes. After verifying a successful boot, you can back up and remove obsolete `anathema-previous-*` archives that you have identified as yours. If space is still short, stop. Do not delete another system’s boot files.
- Use a trusted **Linux x86-64 core bundle** (`.tar.gz`) or the uncompressed **1,536 MiB text installer image** (`.img`) with the 26C62 engine, Cranelift and a verified runtime. Obtain the SHA-256 of that exact file from its publisher. The GUI USB image, compressed USB downloads and the old #134 build are incompatible. The staging script checks the digest before extracting or executing the tools. It also requires a [shared-ESP compatible updater and loader](#reinstall-after-a-system-update).
- Use Debian 13 or equivalent with Python 3.12 or newer, `less`, coreutils and CA certificates. Reading the raw text image also needs `mtools` and `squashfs-tools`. Staging uses a private directory on ext4, XFS or Btrfs. Allow roughly 100–150 GiB of free space for a typical build, plus room for larger images if needed. On Windows check free space on the physical drive holding WSL too.

Run commands from the repository root. The preview fetches catalog and license data and stops **before acceptance or full download**. Only supply a size after inspecting the plan. That starts the interactive license review and prompts for a new password for the `anathema` account. The engine checks the license digest again before downloading the installer and KDK. The default compiler job budget is two.

## Which system starts first

Both hosts ask **Which system should start when you turn on this PC?** Press Enter for your other system on a fresh install. On reinstall, Enter keeps your saved choice. A preview saves nothing. Repeat the choice on the install command, or give `--first other` / `--first macos` on Linux or `-First other` / `-First macos` on Windows. Check the other loader path, Anathema entry number and both boot orders in the read-only plan.

| Choice | UEFI BootOrder after confirmation | If you start Anathema |
| --- | --- | --- |
| Other system | Its existing entry first, remaining entries in their existing order, Anathema last | Choose macOS within five seconds. Otherwise the menu requests a one-time start of the other system and restarts. |
| macOS | Anathema first, the other system immediately behind it, remaining entries in their existing order | The menu starts xboot after five seconds unless you choose otherwise. |

The installer creates one `Anathema` entry if necessary. It leaves `BootNext` and BCD alone and refuses a pending one-time start of its own entry. Firmware can change its order later. Keep the PC's own boot menu available. **The other system must already have an active named UEFI entry on this ESP.** The first eligible entry in BootOrder wins. Its GPT identity, partition geometry and EFI file are checked. A fallback file alone is insufficient. A second xboot at the fallback path would take precedence over the installed loader and stops the plan.

The [graphical chooser](../tools/m27/gui/chooser/README.md) runs at `\EFI\Anathema\menu.efi` beside `BOOTX64.EFI` (xboot) and `.contentVisibility` (`Disabled`). `anathema/start.cfg` contains the default, display name, ESP GUID in EFI byte order and other loader path. `anathema/boot-order-before.txt` keeps the order before the first installation. Reinstall validates, archives and regenerates the menu while retaining that original order. The shared ESP's `\EFI\BOOT\BOOTX64.EFI` stays exactly as found, even when unknown or absent.

Before writing APFS, the installer stages and verifies the new EFI files, flushes them and checks that firmware kept the planned entries and order. It publishes the directories after APFS readback. On a reported failure or Ctrl+C it attempts to undo the EFI moves and firmware changes. Sudden power loss or a failing device can prevent rollback. Until the final moves, the new firmware entry may refer to a file that has not yet been published.

### Build the planner before previewing

Use a trusted checkout of the same revision for planning, staging and installing. Compile the small shared Rust planner without elevation for the **host** that runs the plan. Use the pinned Rust toolchain from `rust-toolchain.toml`. On Windows, install the native Rust toolchain and MSVC linker as well as Rust inside Debian WSL2.

Linux

```sh
rustc --edition=2021 tools/m27/online/boot-plan.rs -o tools/m27/online/boot-plan
```

Windows PowerShell

```powershell
rustc --edition=2021 tools/m27/online/boot-plan.rs -o tools/m27/online/boot-plan.exe
```

Staging needs Cargo, Bash and the `x86_64-unknown-uefi` Rust target on Linux or inside Debian WSL2. Run `rustup target add x86_64-unknown-uefi` there before building. Staging builds the actual chooser with its locked dependencies and the graphical installer's build flags. It may need network access to fetch Rust dependencies.

## How this differs from the graphical installer

[Destinal’s partition rules](https://github.com/destinal/anathema/blob/agent/installer-say-why/tools/m27/gui/docs/partition-rules.md) cover choosing space during a separate installer boot. These commands run from the installed host OS.

| Decision | Dedicated partition installer |
| --- | --- |
| Running system | The running host and mounted neighbors may share the disk. Its system volume cannot be the target. Linux uses a mounted ESP on that disk. Windows uses its own system ESP, which can be on a second disk. |
| Space and choice | You supply one existing partition and type a confirmation. No automatic choice, free-space allocation, deletion, combining or resizing. Use the exact 4 KiB-aligned size, including a partial final MiB. |
| Fresh target | One type per host. Linux requires APFS type and reads every byte for zeros instead of sampling. Windows requires fully decrypted Basic Data NTFS and checks emptiness again under lock. |
| Existing contents | No override for unknown data, encrypted volumes or other filesystems. Replacement requires matching Anathema APFS and boot evidence. Only Linux supports a recorded interrupted write with the same build. |
| GPT and writing | No exception for two valid tables that disagree after a power cut. The target stays locked through full readback. On a fresh Windows install the handle stays open while Windows takes over the type change. Both hosts read every image byte back. Only a fresh Windows install changes a GPT entry, and only its type. |
| Boot choice | Same chooser and boot-order rules. Only a known system on this shared ESP can be chosen. No format, fallback placement or scan of unrelated boot partitions. |

The [shared Rust code](../tools/m27/gui/installer/src/bootplan.rs) supplies the question, settings, EFI option handling and ordering on both hosts. At [`50724bcc`](https://github.com/summythq/anathema/blob/50724bcc/tools/m27/gui/installer/src/textcli.rs), `anathema-boot place` requires the dedicated installer layout and formats the ESP. `find` scans other drives and returns a question without a verified loader path or proposed variable changes. `change --esp` and `repair --esp` operate on an existing loader and can write the fallback. A direct command integration would need a read-only plan limited to the supplied ESP, explicit control over fallback placement, and a way to stage, verify and undo changes under the caller's lock. The portable planner takes a firmware snapshot instead. It runs without that branch.

## Native Linux

The target must already have GPT type **Apple APFS** (`7C3457EF-0000-11AA-AA11-00306543ECAC`, gdisk `AF0A`) and GPT partition name **ANATHEMA**. This is a partition type and name only. It must have **no filesystem**, signatures, mounts, holders or data. The installer checks every byte for zeros before writing. A partition created over old data can fail this check. Linux leaves the GPT unchanged.

The FAT32 ESP must be mounted read-write on the **same disk**, with an existing `EFI` directory. The planner uses `lsblk`, `findmnt`, `sfdisk`, `wipefs` and `udevadm` from util-linux, fdisk and udev. Use the actual mount point and the direct device name of the prepared partition.

```sh
lsblk -o NAME,MODEL,SIZE,TYPE,PARTTYPE,PARTLABEL,FSTYPE,MOUNTPOINTS
read -r -p 'Dedicated empty partition device: ' target
read -r -p 'Mounted ESP directory: ' esp
sudo python3 -B tools/m27/online/partition.py --target "$target" --esp "$esp"
```

Copy the exact byte count printed by the plan. Never round the size. Preview and build **as your ordinary user**.

```sh
read -r -p 'Linux bundle or raw text image: ' image
read -r -p 'Published SHA-256: ' digest
python3 -B tools/m27/online/stage.py "$image" "$digest"
read -r -p 'Bytes from the plan: ' size
python3 -B tools/m27/online/stage.py "$image" "$digest" --size-bytes "$size"
```

Use `--work-dir /path/to/private/storage` for another native filesystem or `--jobs 6` to change the job budget. Copy the output directory printed on success. Run the verification plan first.

```sh
read -r -p 'Staged output directory: ' stage
sudo python3 -B tools/m27/online/partition.py --target "$target" --esp "$esp" --stage "$stage"
```

Only if the device, size, GPT partition UUID and ESP are correct and the target can be erased, enable installation.

```sh
sudo python3 -B tools/m27/online/partition.py --target "$target" --esp "$esp" --stage "$stage" --install
```

Type the displayed phrase containing the device and partition UUID. The writer holds an exclusive partition handle, rechecks the target and image, copies the boot files to a temporary directory, writes the partition and verifies a complete readback. It then publishes the boot files with the loader last.

## Windows with WSL2

Use PowerShell 7.3 or newer with the Windows Storage and BitLocker modules. The target must be a healthy, fully decrypted, empty NTFS basic data partition with a drive letter and **volume label ANATHEMA**. The Windows, system and recovery partitions are ineligible. Even an empty per-user Recycle Bin folder fails the check. Use a freshly formatted, disposable NTFS target. Windows must have one accessible FAT32 system ESP containing Microsoft Boot Manager.

In **elevated PowerShell**, inspect the plan. Replace `T` with the disposable partition’s letter. Record `Bytes` exactly.

```powershell
./tools/m27/online/windows/Install.ps1 -DriveLetter T
```

In **ordinary PowerShell**, preview and stage in Debian WSL2. Leave WSL available. Use `-Distro` to select a different distribution or `-Jobs` to change the job budget.

```powershell
$image = Read-Host 'Linux bundle or raw text image'
$digest = Read-Host 'Published SHA-256'
./tools/m27/online/windows/Build.ps1 -Image $image -Sha256 $digest
$size = Read-Host 'Bytes from the plan'
./tools/m27/online/windows/Build.ps1 -Image $image -Sha256 $digest -SizeBytes $size
```

Back in **elevated PowerShell** under the same Windows account, verify the output path printed by the build.

```powershell
$stage = Read-Host 'WSL output directory'
./tools/m27/online/windows/Install.ps1 -DriveLetter T -Stage $stage
```

Only after verifying the disk, drive letter, partition GUID and available EFI space, enable installation.

```powershell
./tools/m27/online/windows/Install.ps1 -DriveLetter T -Stage $stage -Install
```

The erase phrase includes the drive letter and partition GUID. The writer verifies the volume’s single disk extent, locks it, checks the image again and reads NTFS file records through the locked handle before dismounting. Only the Windows system metadata directory and an empty Recycle Bin are allowed at the root. Use a newly formatted volume. The initialized part of its NTFS master file table must fit in the first extent and be at most 32 MiB. Unsupported layouts stop the write.

After full readback, Windows changes the selected GPT type to APFS, checks both copies again, removes the converted target’s drive letter if still assigned, and publishes the loader last. It flushes the staged files and the directory moves to the ESP. Decline any Windows offer to format the result.

## Reinstall

**Reinstall erases the entire selected APFS partition, including every account and file.** Back up the old system and boot files independently first. The installer cannot recover them after a failed write. This is a clean replacement. It does not migrate user data.

Keep the partition unmounted. The same disk, size, alignment and EFI requirements apply. The planner checks the latest supported APFS checkpoint for one unencrypted Anathema-created M27 volume, optionally followed by Preboot. A system that has been started also has the two volumes macOS adds by itself: VM (swap) and the updater's Update. It refuses any other volume, unknown formats and inconsistent metadata. Shut macOS down normally first. New images always require both M27 and Preboot.

The previous boot arguments must contain one `rd=uuid` and one `boot-uuid` matching that M27 volume. There are two supported layouts.

- **Boot files already on the destination ESP.** Both Anathema directories must be present, with a recognizable xboot, matching arguments, kernel and collection. Unknown files and partial installations stop the plan. The ESP needs room for the complete new set alongside the old one. After APFS readback, the installer moves the previous directories, including recognized logs and firmware dumps, under `/anathema-previous-<unique-id>/`. This archive contains boot files only.
- **Boot files on a separate USB.** Leave the destination paths free. Supply the previous `anathema/xargs.txt` from that USB or a saved copy of the previous build. The installer only reads this file. Keep it accessible through verification. Save it outside the staging workspace before starting another build there.

### Reinstall after a system update

Keep the updater’s files in place. The installer recognizes the pending, undo and rollback records, plus `.prev`, `.new` and empty `.prev-absent` markers for known boot payloads. It verifies the active `BOOTX64.EFI` and any `.prev` or `.new` loader in `EFI/Anathema` using xboot’s own identifying strings. An unrelated file with the same suffix still stops the plan.

The archive includes xboot settings, empty presence switches such as `xreport` and `xnosmt`, trial files, logs and recognized firmware dumps. A quoted UUID is accepted in previous arguments. Trial and saved argument files must also identify this M27 volume. A changed file stops the write. The new system gets the staged files plus the planned menu settings and saved order. The archive also keeps Companion driver packages, requested build and proof files. Unknown files, including personal ACPI tables, still stop the plan. Back them up outside the boot directories and identify their owner before proceeding.

Use a bundle containing the rebuilt Companion helper with shared-ESP support from [#442](https://github.com/summythq/anathema/pull/442) before applying system updates. An older helper can overwrite another system’s fallback loader. Staging checks the actual helper for its shared-partition refusal string and xboot for its two-location marker. The helper can be older than the loader in a repacked bundle. These checks identify compatibility, not authenticity. Both hosts require a new version 2 receipt. Stage a separate image for each system so volume UUIDs remain unique.

### Preview from Linux

Use the same mounted FAT32 ESP and direct partition device as in the [Linux instructions](#native-linux). Reinstall identifies the old volume from APFS and its boot files, so it also accepts the GPT name left by Windows.

```sh
read -r -p 'Existing Anathema partition device: ' target
read -r -p 'Mounted ESP directory: ' esp
read -r -p 'Previous xargs.txt on separate USB, or Enter for this ESP: ' old_args
options=(--target "$target" --esp "$esp" --reinstall)
if [ -n "$old_args" ]; then options+=(--previous-args "$old_args"); fi
sudo python3 -B tools/m27/online/partition.py "${options[@]}"
```

Use Bash for this example. Build as your ordinary user with `stage.py --size-bytes` as above, then verify the complete staging directory.

```sh
read -r -p 'Staged output directory: ' stage
sudo python3 -B tools/m27/online/partition.py "${options[@]}" --stage "$stage"
```

### Preview from Windows

In elevated PowerShell, identify the unlettered APFS partition by disk and partition number. The destination is the Windows system ESP, which can be on a different disk. Do not format the APFS partition or assign a drive letter.

```powershell
Get-Partition | Format-Table DiskNumber,PartitionNumber,DriveLetter,Size,Guid,GptType
$selection = @{
    Reinstall = $true
    DiskNumber = Read-Host 'Disk number'
    PartitionNumber = Read-Host 'Anathema partition number'
}
$oldArgs = Read-Host 'Previous xargs.txt on separate USB, or Enter for the Windows ESP'
if ($oldArgs) { $selection.PreviousArgs = $oldArgs }
./tools/m27/online/windows/Install.ps1 @selection
```

Use the [ordinary PowerShell build steps](#windows-with-wsl2) with `-SizeBytes`, then return to the elevated session and check the staged files.

```powershell
$stage = Read-Host 'WSL output directory'
./tools/m27/online/windows/Install.ps1 @selection -Stage $stage
```

### Confirm replacement

The previews above leave the disks unchanged. Only after checking the old volume UUID, GPT partition ID, disk, size, destination ESP and backups, repeat the staged preview with **`--install` on Linux or `-Install` on Windows**. The separate `REINSTALL` phrase contains the device or disk and partition numbers, GPT partition ID and old volume UUID. The writer checks the confirmed APFS identity again under lock before writing. Reinstall keeps the GPT unchanged on both hosts. Do not interrupt the write or automatically retry a failed operation.

## After a cut

If the power went or the installer stopped **after "Writing and verifying"**, the partition holds part of the new system. Find the reason first: a failing disk or cable will fail again. Neither the fresh nor the reinstall path accepts such a partition.

**On Linux**, repeat the staged command with `--retry` in place of `--reinstall` (or added to a fresh install), and with the **same staging directory**.

```sh
sudo python3 -B tools/m27/online/partition.py --target "$target" --esp "$esp" --stage "$stage" --retry
sudo python3 -B tools/m27/online/partition.py --target "$target" --esp "$esp" --stage "$stage" --retry --install
```

It starts again from the beginning. It accepts the partition only if three things agree: the record `started.json` that the installer left in an `ana-…` folder on the ESP before its first write, the partition’s GPT identity, start and size, and the partition’s first block, which must be that image’s. The boot directories on the ESP must be the old system’s or the new one’s, unchanged except for xboot’s logs. The old ones are archived as in a normal reinstall. The `ana-…` folder goes away when the installation is complete.

A retry also requires the recorded menu settings and original boot order. It keeps that choice automatically and refuses to rewrite a system whose two boot folders have both been published. If the system is already complete, check its boot files and APFS identity before deciding whether to reinstall.

**Without the matching stage, or on Windows**, automatic retry is unavailable. First start the other system using its existing firmware entry. Record the current boot order and keep an independent backup of the ESP. Compare the device, GUID, size and offset against the original plan using a read-only listing.

```sh
lsblk -o NAME,MODEL,SERIAL,SIZE,START,PARTUUID,PARTTYPE,PARTLABEL,FSTYPE,MOUNTPOINTS
```

```powershell
Get-Partition | Format-Table DiskNumber,PartitionNumber,DriveLetter,Size,Offset,Guid,GptType
```

If any identifier is uncertain, stop. If both the target and its data are disposable, use your partition tool to prepare only that verified partition again. Linux needs the entire extent zero-filled with the original APFS type and ANATHEMA name. Removing a signature or formatting it is insufficient. On Windows, recreate the disposable partition as empty Basic Data NTFS labeled ANATHEMA, then check its new GUID. Never accept a format prompt for an unidentified volume.

Inspect the **recorded ESP** separately. Preserve both Anathema folders, any archive and any `started.json` off the ESP before moving confirmed remnants of that installation out of the way. Never assume a drive letter is free or that a mounted letter names the right ESP. Leave other loaders and the fallback in place. If firmware still points at a missing menu, use the original system's named entry. Repeat the read-only fresh plan and check every identifier before staging again.

An `ana-…` folder on the ESP without `started.json` comes from an installation that stopped before it wrote anything. The next installation removes it, on both hosts, if only the installer’s own files are in it.

## Boot and verification limits

Choose **Anathema** in firmware, or open `\EFI\Anathema\menu.efi` directly. Opening xboot directly skips the menu. Neither installer restarts the PC.

Keep the build private and intact until boot is verified. By default, the Linux or WSL workspace is `~/.local/share/anathema/partition/<source-sha256>/`. The `partition.json` receipt records the image size, volume UUID and SHA-256 hashes for the APFS image and each boot file. These detect changes since staging. Trust only a build you produced yourself.

A new build in the same workspace invalidates the previous receipt. It can reuse downloaded and recompiled files, but it regenerates the APFS image, kernel collection and EFI files before issuing a new receipt. Do not start another build while installing from that workspace.

The [partition workflow](../.github/workflows/partition.yml) checks two synthetic 671,690,752-byte images with different UUIDs on a Linux loop disk and a Windows VHDX. Both include a partial last MiB. The loop test substitutes the disk transport, firmware state and minimum size. The Windows test uses a disposable FAT32 volume in place of the machine’s system ESP.

At `c6c8c1af` the Linux loop image passed fresh installation, preservation of the earlier default on reinstall and retry, and refusal before writing when the mock firmware rejected BootOrder. Every target byte remained zero in the refusal case. The Windows file-only plan test passed with the same chooser. The VHDX and both OVMF defaults still awaited CI at the time of writing.

The menu tests use simulated firmware snapshots and a shared FAT32 test layout. The CI smoke test is designed to launch the installed chooser in OVMF with each default. It uses a GRUB stand-in for the other system and stops xboot before kernel load. The results below predate the menu changes.

Separate [Debian 13 tests](../PROGRESS.md#2026-12-20) in QEMU/KVM exercised the unmodified Linux installer on virtual NVMe and SATA disks. Each had a 160 MiB FAT32 ESP, a mounted 32 MiB ext4 neighbor and a 40 GiB target. After shutdown, the host compared the full synthetic APFS image, GPT, neighbor and boot files. A test selector simulated choosing the installed EFI file on a copy of each disk. Both copies started xboot and powered off before kernel load.

The [full-size reinstall tests](../PROGRESS.md#2026-12-21) used a 75,000,000,512-byte virtual SATA partition. The first used an external arguments file to replace a synthetic single-volume system with M27 and Preboot. A copy launched xboot and shut down before loading a kernel. A second reinstall on that copy archived all 12 existing Anathema files, including xboot’s logs. The host verified every partition byte, the GPT, the ext4 neighbor and the EFI files after both runs.

[Partition CI on `fdeba2ad`](https://github.com/summythq/anathema/actions/runs/51440901186) passed both jobs. The Windows VHDX kept the late file and the Recycle Bin entry intact on refusal, then completed install and reinstall after the test removed those files. Linux verified a retry after an interrupted write.

The update and switch tests use constructed boot directories. Clone and serial refusals use simulated disk inventories. No physical disk, real Windows system ESP, attached hardware clone, actual Companion update followed by reinstall, or Windows power-cut recovery was tested in this revision. The CI smoke boot stops in xboot before kernel load. A fresh macOS 27.3 build, kernel boot and desktop login through this path remain unverified.
