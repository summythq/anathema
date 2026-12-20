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

## What is checked

Before each start the loader reads the first 4 KiB of every partition the firmware shows and compares the identifiers
of the APFS containers. It stops for any container it finds twice, not only Anathema's own. The check itself only reads.
As on every start, the loader writes its log files to the EFI partition of the drive it was started from, and to no
other drive. The result is in `\anathema\boot.log`, in the lines that begin with `copies:`.

- A drive that cannot be read is left out, with a line in the log.
- A drive the firmware does not show cannot be checked. Some PCs skip drives when "Fast Boot" is on in the firmware
  settings, and macOS can still find such a drive.
- The two drives of a Mac's Fusion Drive are not copies of each other and do not stop the start.
