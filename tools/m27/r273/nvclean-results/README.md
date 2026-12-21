# NVClean boot results

Once per boot, the system LaunchDaemon waits for a console user with Dock or Finder,
then waits 120 seconds. It checks the configured GPT partition UUID, USB transport,
external EFI type and FAT filesystem before mounting. Only a mount it opened is
released. Failures go to the macOS log under `anathema-nvclean`.

## Install once on the test PC

1. Plug in the SanDisk. From the repo root in Windows PowerShell, run the following
   and accept the one UAC prompt.

   ```powershell
   $setup = (Resolve-Path .\tools\m27\r273\nvclean-results\Install.ps1).Path
   Start-Process powershell.exe -Verb RunAs -ArgumentList "-NoProfile -NoExit -File `"$setup`""
   ```

   Keep the printed **partition UUID** for the next step. The installer checks
   the existing machine-specific helper's hash, reuses its SanDisk checks, verifies
   FAT32 and stages two files in `\anathema\nvclean-setup` on the USB. It saves
   `Stick.ps1.before-nvclean` and updates the protected helper in place. The
   scheduled task, other actions, boot files and partition tables stay unchanged.

2. In macOS Terminal, run `diskutil list external physical` and inspect the USB EFI
   candidate with `diskutil info diskNs1` (replace `diskNs1` everywhere with its
   actual identifier). **Stop unless** Protocol is USB and Disk / Partition UUID
   matches the printed ID. If unmounted, run `sudo diskutil mount diskNs1`.
   Get the actual mount point from `diskutil info diskNs1`. Use that path below
   in place of `/Volumes/EFI`. Use only the setup files you staged yourself.

   ```sh
   src="/Volumes/EFI/anathema/nvclean-setup"
   helpers=/Library/PrivilegedHelperTools
   [ -d "$helpers" ] || sudo install -d -o root -g wheel -m 755 "$helpers"
   sudo install -o root -g wheel -m 644 "$src/anathema-nvclean.sh" "$helpers/"
   sudo install -o root -g wheel -m 644 "$src/com.anathema.nvclean-results.plist" /Library/LaunchDaemons/
   ```

   Only if you mounted the USB above, run `sudo diskutil unmount diskNs1`.
   The daemon starts on subsequent boots. To collect this session too, run
   `sudo launchctl bootstrap system /Library/LaunchDaemons/com.anathema.nvclean-results.plist`.

## Check a boot

Stay at the desktop for about three minutes. The stick keeps the newest 20
`\anathema\nvclean-results\YYYYMMDDTHHMMSSZ\` folders (UTC). Each has
`uname.txt`, `sw_vers.txt`, `summary.txt` and any available `nvclean.history`,
`nvclean.state` and `nvclean.prev.state` from `/private/var/db`. The summary
lists missing files. Existing driver records can predate this boot.

Back in Windows run `Start-ScheduledTask -TaskName AnathemaStick-collect`.
Check `C:\Program Files\AnathemaStick\status.txt` for the new collection and
open `results\<collection time>\nvclean-results\<UTC>\` alongside the usual logs.
Compare the newest UTC stamp with the test time. Each collection copies up to 20
snapshots again. Partial folders, links, unknown files and files ≥16 MiB are skipped.

## Turn it off

```sh
sudo launchctl bootout system/com.anathema.nvclean-results
sudo rm -f /Library/LaunchDaemons/com.anathema.nvclean-results.plist /Library/PrivilegedHelperTools/anathema-nvclean.sh
```

If the job wasn't loaded, only the removal line is needed. To restore Windows
collection from the repo root, run the following. Existing results and USB setup
files are retained.

```powershell
$setup = (Resolve-Path .\tools\m27\r273\nvclean-results\Install.ps1).Path
Start-Process powershell.exe -Verb RunAs -ArgumentList "-NoProfile -NoExit -File `"$setup`" -Undo"
```

For fixture tests run `sh test-daemon.sh` in this directory and
`powershell.exe -NoProfile -File .\test-collect.ps1` on the test PC. Neither
runs a scheduled task or mounts a device.
