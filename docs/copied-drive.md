# "Anathema has stopped before starting macOS"

This screen appears when two connected drives are exact copies of each other, for example after cloning the Anathema
drive onto a bigger SSD. macOS finds its drive by an identifier that a clone copies too, so it can use either drive and
change it, whichever one the PC was started from.

## What to do

1. Switch the PC off.
2. Disconnect all but one of the drives on the list. The list shows each drive's name, size, port and the end of its
   serial number where the PC gives them, and which one the PC started Anathema from.
3. Start again.

Once the remaining drive works, erase the other one before you connect it again.

## Starting anyway

- **Once:** press C on that screen. macOS may then change any of the listed drives.
- **Always** (for example with a mirror you keep on purpose): add `anxtwin=1` to the line in `\anathema\xargs.txt` on
  the EFI partition. The loader then only writes the copies to `\anathema\boot.log`.

## If the PC hangs before macOS starts

Firmware often connects only the drive it starts from. To see the others, the loader asks the firmware to connect every
controller that can have drives. On some PCs the firmware could hang there. The last line on the screen then ends in
`connecting`, for example `copies: SATA controller 00:17.0, class 010601: connecting`. The same lines are saved in
`\anathema\drives.log` before each controller is touched.

To switch off both the connecting and the check:

1. Switch the PC off. Connect the Anathema drive to another computer, or start this PC from a Linux stick.
2. Open the drive's small EFI partition (FAT32, with the folders `EFI` and `anathema`). Windows gives it no drive letter
   by itself: in an administrator command prompt, use `diskpart` (`list disk`, `select disk N`, `list partition`,
   `select partition N`, `assign letter=S`). On Linux, mount the partition. On a Mac, use
   `sudo diskutil mount /dev/diskNs1`.
3. Open `anathema\xargs.txt` in a plain text editor. It holds one long line. Add a space and `anxtwin=0` at the end of
   that line, and save.
4. If you can, keep a copy of `drives.log` and send it to the Anathema team.

With `anxtwin=0` nothing warns you about a copied drive any more, so never connect one.

## What is checked

Early in each start the loader has the firmware connect the NVMe, SATA and RAID controllers, then SD card readers, then
USB. Just before it starts macOS it reads the first 4 KiB of every partition the firmware shows and compares the
identifiers of the APFS containers. It stops for any container it finds twice, not only Anathema's own. The check itself
only reads. As on every start, the loader writes its log files to the EFI partition of the drive it was started from,
and to no other drive. The result is in `\anathema\boot.log`, in the lines that begin with `copies:`.

- A controller that cannot be connected or a drive that cannot be read is left out, with a line in the log.
- A drive that the firmware has no driver for cannot be checked, although macOS may find it.
- The two drives of a Mac's Fusion Drive are not copies of each other and do not stop the start.
