# fwsim: PC firmware that mishandles boot entries

OVMF follows the UEFI specification, many mainboards don't. This runs the installer's boot entry designs against
simulated boards and says which system starts at each start, and whether ours can still be chosen.

    ./run.py                              every design, firmware and PC (a table, and all details in work/results.tsv)
    ./run.py -d menu -q book,by-drive     only some; -p windows/two for PCs
    ./run.py --cold                       a real restart between the starts instead of a return to the quirk layer
    ./opencore.py                         the same question with a real OpenCore on the other drive

Needs Linux with KVM, qemu, OVMF (`/usr/share/OVMF/*_4M.fd`), mtools, dosfstools, and rust with the target
x86_64-unknown-uefi. Two VMs of 256 MB at most; it waits while less than 600 MB are free. Only image files in `work/`.

## How it works

- `efi/src/bin/layer.rs`, the quirk layer, is started with QEMU's `-kernel`. OVMF runs that before its own boot manager
  reads or changes a boot variable, so the layer alone decides. It changes `Boot####`, `BootOrder` and `BootNext` as
  the firmware would, chooses, and starts the file with its full device path and the entry's optional data.
  EDK2's own boot manager isn't patched: each quirk is a few lines here, with no EDK2 build.
- The variables are the real ones of OVMF, in one OVMF_VARS file per PC, and last over restarts.
- `efi/src/bin/standin.rs` is every installed system: it says its name on the serial port and restarts. As `menu` it
  acts like a boot menu of ours: nobody there, so BootNext to the other system's entry and a restart; the second time
  within one start, it starts the other system's file itself; the third time it stays and waits.
- `install/` calls the installer's own `efi.rs` for each design, on a folder like Linux's efivarfs.
- A PC first starts three times without us, then ours is installed, then: 5 restarts, ours from the boot menu,
  3 restarts, the other system from the boot menu.
- The boot menu lists BootOrder, then the files the firmware finds by itself. An entry outside BootOrder is not listed,
  as in EDK2 ([BootManagerMenu.c](https://github.com/tianocore/edk2/blob/master/MdeModulePkg/Application/BootManagerMenuApp/BootManagerMenu.c)).
- To test a changed `efi.rs`, run this in that branch. A new design is a line in `DESIGNS` (run.py) and one in
  `install/src/main.rs`.

## Firmware profiles

Reported = somebody saw it on a real PC. Assumed = no report found, or a detail that the report doesn't give.

| Profile | Does | Source |
|---|---|---|
| book | UEFI 2.10, chapter 3 | [specification](https://uefi.org/specs/UEFI/2.10/03_Boot_Manager.html) |
| uefi-last, uefi-first | adds "UEFI OS" with the bytes 00 00 42 4F for each fallback file | reported on AMI: [first](https://github.com/Drive-Trust-Alliance/sedutil/issues/409), [last](https://github.com/systemd/systemd/issues/41488) |
| uefi-double-* | the same beside a named entry for that file | assumed |
| new-first | puts a new named entry first | assumed. AMI has a setting for it on [server boards](https://www.manualslib.com/manual/1218167/Tyan-S5539.html?page=87) |
| new-drive-first | makes the order anew once when a drive is new, that drive first | assumed for the B550I. |
| setup-order | makes the order anew at every start from the setup's list of drives | reported: [MSI Z690](https://github.com/omacom/omarchy/pull/22340). Newest drive first: assumed |
| by-drive | ignores BootOrder, goes by drive | reported: [Acer](https://github.com/rhboot/efibootmgr/issues/19). Newest drive first: assumed |
| ignore-named | starts only the Microsoft and fallback paths | reported: [HP](https://wiki.archlinux.org/title/Laptop/HP) |
| drop-named | deletes entries it didn't make | reported: [Acer](https://github.com/rhboot/shim/pull/419), [ThinkPad](https://wiki.archlinux.org/title/Unified_Extensible_Firmware_Interface) |
| deactivate-named | clears the ACTIVE flag of entries it doesn't know | reported: [MSI GS63VR](https://github.com/omacom/omarchy/issues/22317) |
| prune-unlisted | deletes entries outside BootOrder | reported: [MSI Z690](https://github.com/omacom/omarchy/pull/22340) (deleted or hidden); the specification allows it |
| ignore-next | ignores BootNext | reported: [HP Envy](https://github.com/omacom/omarchy/issues/21794). That it still clears it: assumed |
| next-listed-only | ignores BootNext for inactive entries and those outside BootOrder | reported: [ASUS X570](https://github.com/CachyOS/CachyOS-Settings/issues/315), [B550-E](https://github.com/CachyOS/CachyOS-Settings/issues/330) |
| keep-next | never clears BootNext | assumed, no report found |
| f12-default | the third choice in a row in the boot menu makes that system the default | reported by a user of a Gigabyte board; "a few times" = 3 is assumed |
| dell-a14 | sorts BootOrder by kind of device at every start; "UEFI OS" for the drive's fallback file right behind the named entries of that drive, without the bytes 00 00 42 4F; dead entries removed. Which internal drive is first: both, by port | measured by destinal on a Dell XPS 8700, BIOS A14 |
| asus-415 | "UEFI OS" made anew and last at every start, but not beside our entry for the fallback file; dead numbers and entries of missing drives cleaned up; an order written by Linux kept; paths in capitals | measured by destinal on an ASUS GV301QE, AMI BIOS 415 |
| cmos | forgets everything before the third start, then makes its own entries by port | assumed |
| stale-* | not a quirk: a PC whose BootOrder names an entry that is gone | assumed. The reported Gigabyte once had two Linux systems that were deleted |
| self-first | the other system puts itself first when it starts | [bcdboot](https://learn.microsoft.com/en-us/windows-hardware/manufacture/desktop/bcdboot-command-line-options-techref-di) does at upgrades; at a normal start [one PC](https://7ji.github.io/booting/2023/04/18/stay-low-make-windows-bootloader-behave.html) |

## The start menu

`start-other` and `start-macos` run the real menu (tools/m27/gui/chooser) as it is, with both of its defaults. Put the
built file at `work/anathema-start-menu.efi` and name the designs: `./run.py -d start-other,start-macos`,
`./opencore.py start-other start-macos`. Needs an `efi.rs` with `arrange()`. These runs always restart for real.

`-q guard` is for its guard against loops: 90 profiles, all on firmware that starts ours first at every start.

| Part | Values |
|---|---|
| BootNext | works; ignored and deleted; ignored and left |
| boot counter | real (OVMF's own, one more at every reset); always the same; an error; from 0 after every power-off; not counting warm restarts (the menu's are cold, the other system's warm); 2 more at every reset |
| clock | good (each start a day later, a restart 20 seconds); slow (good, but a restart takes 90 seconds); none; stuck; the same date after every power-off |

Where BootNext works, every start has to reach the other system. Where it is ignored, the menu has to wait for a key
(WAITS) after a few tries and never restart for ever (LOOP).

`-q long`: a healthy PC without a clock, 24 starts in a row. `?` marks the starts where the menu waited and somebody
picked the other system.

## What it can't show

Which of these a given board does. Time (a slow drive that isn't ready), setup menus, Fast Boot, Secure Boot, TPM and
BitLocker, NVMe or USB drives, full or failing variable storage, and what the real Windows, macOS and loader do.
