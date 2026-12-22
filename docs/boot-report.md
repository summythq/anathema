# Boot report for real hardware

When a test PC shows no boot text and has no serial port, the loader can still tell you how far the kernel got.
One failed boot is usually enough.

## Use it

1. Create an empty file `\anathema\xreport` on the stick's ESP.
2. Boot Anathema as usual. If the kernel panics, the PC now restarts by itself instead of hanging.
3. Boot Anathema once more. Before "leaving boot services" it writes `\anathema\report.txt` about the previous run.
   You can switch the PC off after that.
4. Review `report.txt` for private data before attaching it. For a shorter [hardware report](hardware.md#reporting-your-hardware), run `cargo run -p anathema-test -- hwinfo --boot-report report.txt` on the tested PC. It omits the panic text and raw logs.

A hang without a panic does not restart the PC, and switching it off clears the RAM used for this report.
For hangs after userspace starts, a diagnostic build can also [save snapshots on the boot USB](#persistent-single-stick-logs).
Take a photo of the screen instead (with `-v`, and without `serial=` on a PC that has no COM1 port, or the screen
stops at `kdp_core zlib memory`).

## Keeping the report when the kernel resets the machine: `\anathema\xbootnext`

The report above is written by the next loader start. If the PC was started from the firmware's one-time boot menu and the
kernel resets it (a CPU that never starts, a fault), the firmware goes on to its normal boot order, usually Windows, and
the RAM that held the kernel's log is gone before the loader can save it. With an empty `\anathema\xbootnext` on the ESP
the loader sets the UEFI variable `BootNext` to the entry it was started from (`BootCurrent`), deletes the marker, and
boots the kernel. One reset later the firmware starts the same loader again, which writes `report.txt`, `kernel-prev.log`
and the boot trail of the failed run before it boots the kernel a second time. The marker is deleted at once, so the
second reset goes to the normal boot order and there is no reset loop. Nothing here is a fix for the reset itself.
It needs this tree's loader; an older `BOOTX64.EFI` ignores the file. In the r273 portable recipe:
`M27_REPORT=1 M27_BOOTNEXT=1` (and `M27_WATCHDOG=SECONDS` for a hang), with `M27_CPUS=2` for a two-CPU test.
The loader's choice of entry could not be tried on a PC; the call compiles for the UEFI target. If the log says
`bootnext: BootCurrent not readable`, the firmware does not give the loader an entry number and the file does nothing.

`\anathema\xbootkeep` (recipe: `M27_REPORT=1 M27_BOOTNEXT=keep`; without `M27_REPORT=1` the recipe refuses it) stays on the
ESP and arms `BootNext` only on a start whose previous run left its log and ended in a shutdown or a restart. It does not arm
after a power-on, a panic or an unexplained reset. Some firmware clears the RAM on a reset; then no log is left, which looks
the same as a power-on, so it does not arm either: on such a PC the file does nothing, and `xbootnext` is the one to use.
A marker the loader cannot delete (a read-only or damaged ESP) does nothing at all, as with `xpoweroff`.

## Persistent single-stick logs

The experimental 27.3 option saves loader checkpoints on the EFI partition and userspace snapshots
on a dedicated partition on the same stick. A warm reset can also recover kernel checkpoints using
`xreport`. A hard power cut between the end of firmware boot services and the first userspace save
can still lose the kernel log. The EFI journal shows the last loader stage in that case.

### Build the diagnostic image

1. Put the Intel macOS executable from the CI artifact `intel-bootlog` at
   `$WORK/prebuilt/anathema-bootlog`. CI builds it from `crates/anathema-bootlog` and signs it ad hoc.
2. Export `M27_BOOTLOG=1` in the build shell before step 40 of the r273 pipeline. The build checks
   `26C62` and adds ARM-only logger utilities to m27aot. Step 50 checks for Intel executable
   slices in the staged translations or the 27.3 source. Rebuild the payload and target. Both
   the host and guest apply paths install the daemon. A binary check cannot establish runtime compatibility.
3. Keep that variable exported for `usb/make_stick.sh` (also used by `usb/build_stick.sh`).
   Only the newly generated whole-disk image grows, to the next MiB boundary plus 65 MiB.
   Check the final file size against the stick. The new partition holds 64 MiB, with room after it for the backup GPT.
   Use the matching loader from the same CI run. The standalone ESP image has no extra partition.

Leave the variable unset for ordinary builds. Existing sticks, including older diagnostic layouts, are not upgraded
in place. The USB installer excludes the logger and its LaunchDaemon when copying the root to a target.

### Windows beta1 diagnostic build

Use the `windows-beta1-bootlog` PR artifact in a separate installer testing directory. Keep its
`anathema-bridge.exe` and `bootlog-beta1.tar` together beside the original
`anathema-beta1-linux-x86_64.tar.gz`. Set `$env:M27_BOOTLOG = '1'` in PowerShell **before** launching
the installer that uses this bridge. Use the normal WSL2 probe and build flow. Clear the variable
for a standard build. This option is specific to the diagnostic bridge.

The bridge checks the original bundle and runtime, then verifies a separate SHA-256 for the add-on
before extracting it into the temporary build directory. The add-on includes the current
AnathemaACPIPlatform driver so Disk Arbitration can resolve disk bus paths. A diagnostic build uses a separate WSL
`out-bootlog` cache and produces an image 64 MiB larger for the same APFS container. The Windows
writer still checks the completed image size and both GPT copies. No completed stick is repartitioned.
The [beta1 source changes](../tools/m27/r273/beta1) apply to isolated checkouts of core `8b13168`
and bridge `ae201df` in CI. Recheck those changes when updating either pin.

### Early boot recovery

Both diagnostic builders add `xbootlog` and `xreport` under `\anathema` on the EFI partition.
The latter enables the panic reset hooks described above. The loader flushes each stage to
`early0.log`, `early1.log` or `early2.log` on that same filesystem. It reserves the previous boot's
last valid file and alternates the other two. The journal stops before `ExitBootServices`.

Copy the early files from the EFI partition into one folder and run the reader on that folder.
It checks each file's CRC32 and prints the complete record with the highest save number.
Missing or unreadable files do not block recovery from the other two. Use regular files
up to 4 MiB each. The reader skips symbolic links and larger files.

    anathema-bootlog recover-early saved-efi-logs

The last line describes how far the loader got. It cannot confirm the kernel started.
Use `report.txt` for warm-reset kernel checkpoints and the commands below for later userspace logs.

### Recover before booting the diagnostic stick again

After a freeze, return to the host OS first. Another diagnostic boot can overwrite both saves.
The reader opens the source read-only. Use a **new output filename** for each export. On Windows, get
`anathema-bootlog.exe` from the `windows-bootlog` artifact. In an elevated PowerShell window, identify
the USB by its size and model and substitute its number for `N`.

    Get-Disk | Where-Object BusType -eq USB | Select-Object Number,FriendlyName,Size
    .\anathema-bootlog.exe recover-disk \\.\PhysicalDriveN > bootlog.txt

For a captured whole-disk image or a copy of just the diagnostic partition, use the corresponding command
from the repository root on any host with Rust.

    cargo run --quiet -p anathema-bootlog -- recover-disk stick-after-test.img > bootlog.txt
    cargo run --quiet -p anathema-bootlog -- recover partition.img > bootlog.txt

The exported text is **private**. Kernel and system logs can contain identifiers, process names and paths.
Review and redact it before sharing. The daemon never uploads the log.

### What survives

The daemon looks for a single APFS physical store backing the running root on an external USB disk.
It requires a unique 64 MiB sibling of GPT type `6E766C6F-672D-616E-6174-68656D613031` and both
`ANATHEMA-BOOTLOG-V1` markers. Missing disk metadata or markers stop writes.
Every 15 seconds it attempts a snapshot of up to 512 KiB of recent kernel and unified logs, failed launchd
jobs, uptime and busy processes. A missing source is reported in the snapshot. Console-only output may be absent.

The two 32 MiB slots alternate. Each starts with a reserved 4 KiB marker. The next 4 KiB and the last 4 KiB
hold matching little-endian sequence, byte count and CRC32 fields. The daemon syncs the body before writing
the final stamp and syncs again afterwards. Recovery selects the highest complete sequence with a valid checksum.
An interrupted write can lose the newest sample. Flash or controller failures can still damage both slots.

### Reading damaged media

The read-only commands check each slot independently. If a read fails or a marker is
damaged, the reader warns on standard error and can still return a verified save from
the other slot. That save may be older. Recording still requires both markers.

If the primary GPT header or partition array is unreadable or fails its checksum,
`recover-disk` and `export-disk` try the backup at the last 512-byte sector. This requires
a source that supports seeking to its end. When the primary header is intact, the backup
must match its disk identifier, bounds and partition array checksum. A readable table
with overlapping partitions is rejected. The reader never repairs the source.

### Export a whole stick without mounting the EFI partition

Use `export-disk` to collect loader reports and the latest complete userspace save in one
new folder. Standard sticks can supply EFI reports even if they have no diagnostic partition.
Use a folder on the host with a name you haven't used before. The reader opens the source
read-only, refuses an existing destination and never uploads anything.

On Windows, get the `windows-bootlog` CI artifact. In an elevated PowerShell window, identify
the stick by model and capacity. Replace `N` with its disk number. No drive letter is needed.

    Get-Disk | Where-Object BusType -eq USB | Select-Object Number,FriendlyName,Size
    .\anathema-bootlog.exe export-disk \\.\PhysicalDriveN .\boot-01

For a whole-disk image, run the same reader without elevation from the repository root.

    cargo run --quiet -p anathema-bootlog -- export-disk stick.img boot-01

The reader only copies `boot.log`, `boot-try.log`, `report.txt`, `kernel-prev.log` and
`early0.log` through `early2.log` when present in `\anathema`. It preserves the raw early
files, including interrupted writes. `bootlog.txt` contains the newest verified userspace
snapshot. Files can come from different boots. Check them for private information before sharing.

This command expects a GPT disk with 512-byte logical sectors and at most one FAT32 EFI
partition and one diagnostic partition. It rejects ambiguous or overlapping partitions.
It skips unreadable EFI files and files larger than 4 MiB. A warning with a successful exit
means it recovered a partial set. If nothing was recoverable it exits with an error and
creates no folder. If writing fails, keep any files already saved and retry in a fresh folder.

## What the report contains

- CPU model, family and x2APIC state, firmware vendor and revision, and RAM size observed when writing the report.
- **Previous boot settings** come from the saved RAM header. They include the framebuffer address, resolution and stride passed to the kernel, whether the loader selected trial arguments or a trial kext collection, and decimal `cpus`, `anfb` and `serial` options when present. An older header shows these settings as unavailable. The loader never substitutes the next boot's settings.
- How the run ended: which reset hook ran (a panic exit) or none (the machine reset itself, often a triple fault).
- About 110 checkpoints: the kernel's boot path from `i386_init` into IOKit (the direct callees of the early boot
  functions, listed with `tools/callgraph.py`) plus the trap, interrupt and machine-check entries. For each: reached
  or not and how often, then the last one entered and the order of the last 256 entries.
- The panic text, and the last 80 lines of the kernel log and of the kernel's serial (`kprintf`) output.

Network hardware addresses and UUIDs are replaced, and lines that name serial numbers are dropped, so the report
can go into a public issue. Read it once before posting anyway. `\anathema\kernel-prev.log` holds the same logs
unfiltered and is meant for local use only.

## How it works

The loader moves the kernel's log buffers (`msgbuf`, the panic buffer) and a copy of its `kprintf` output into a
fixed area at 96 MiB that it reports as part of the kernel image. The next start reads that area before anything
else and writes the report. Checkpoints are 5-byte jumps at function starts into small routines that count the
entry and run the moved instructions; functions whose first instructions cannot move are listed as not hooked.
Panic exits get a jump into a routine that records its number, writes the caches back to RAM (`wbinvd`; a warm
reset drops dirty cache lines, and with them the panic text) and resets the machine.

## A run that hangs without a panic

With `\anathema\xreport`, a file `\anathema\xwatchdog` holding a number of seconds (10 to 7200) makes the kernel
panic that long after it started, so a hang still ends in a reset and a report. `\anathema\xwatchdog-try` does the
same only on a test boot (below). The check sits in front of the `_lapic_interrupt` checkpoint, so it needs timer
interrupts to still arrive; boot.log says whether it was armed.

## Trying a new kext collection or boot args once

Put the candidate next to the stable files as `\anathema\xkc-try.bin` and/or `\anathema\xargs-try.txt`. The next
start renames each to `xkc-tried.bin` / `xargs-tried.txt` before the kernel runs and boots with it, so whatever
happens, the start after that is back on `xkc.bin` and `xargs.txt`. That boot's `boot.log` is also kept as
`boot-try.log`. If a try file cannot be renamed (ESP full, read-only), the loader boots the stable files and leaves it.

For a black screen after a trial, compare the previous boot settings in `report.txt` with the local `boot-try.log`.
The framebuffer entry describes the firmware handoff. It cannot tell you whether a graphics driver later lit the display.
If the `framebuffer:` line in `boot.log` or `boot-try.log` says `BltOnly`, the active firmware mode offers no
direct framebuffer. The loader skips the video handoff, so early kernel text may be invisible even with `-v`.
A `BltOnly` entry in the list of available modes alone does not mean that mode was active.
Keep the full boot logs private because they can include the volume UUID and other command-line values.
If the loader says it could not save `report.txt`, an existing file may be stale.

## Compare saved boots offline

Copy the logs to your computer. From the repository root, run this with Python 3 and the paths to your copies.

```sh
python3 tools/boot_compare.py boot.log boot-try.log --report report.txt
```

On Windows you can use `py -3` in place of `python3`. The first log is your reference. After a trial and a
stable restart, that is usually the newer `boot.log`. The second log describes the trial. Omit `--report report.txt`
if you only have the loader logs. The tool reads local files and prints a comparison without the raw command lines.

Check `xargs-try` and `xkc-try` to see which trial files the loader actually used. The comparison includes
`cpus`, `anfb`, `serial`, verbose mode and the framebuffer. The optional report must come from the restart
immediately after the trial. The tool withholds the last checkpoint if the saved settings disagree, are missing,
or the trial log is incomplete or says logging was disabled. Matching settings can recur on different boots.
A checkpoint records entry into a function and cannot establish the cause of a failure.

## Hardware inventory: `\anathema\xhwdump`

With an empty `\anathema\xhwdump` on the ESP, the loader writes `\anathema\hwdump.txt` right after it opens the ESP,
before it reads the kernel: the PCI functions, the USB controllers' port counts, the USB devices the firmware
enumerated, SMBIOS model names (no serial numbers or UUID), the CPU brand and the ACPI table headers. It only reads,
and the boot goes on as usual. `anathema-drvcov` turns the file into a list of devices with and without a driver; see
[driver coverage](driver-coverage.md).

## For debugging: `\anathema\xstop`

Whitespace-separated tokens, kernel VAs in hex:

- `R<va>` reset there (shows up as the next reset hook number in the report)
- `P<va>` `ud2` there, to test the panic path
- `<va>` `jmp $` there (hang = reached)
- `L<n>` spin at loader stage n after boot services are gone (1: right after exit, 4: right before the jump)
- `A<va>` checkpoint right after the `call rel32` at that VA returns (listed as "after the call at ..." in the report)
- `B<va>=<hex>` write those bytes (up to 16) over kernel code at that VA, after every other patch, to try a fix
  without rebuilding the loader
