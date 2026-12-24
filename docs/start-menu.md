# How the PC decides what starts

This page is about version 0.1.2 and the small start menu the installer puts on a PC that has another system.

## What the PC does on its own

When you turn on a PC, its firmware (often just called the BIOS) picks what to start:

1. It keeps a list of entries, one for each system, and an order for them. It takes the first one that works.
2. One start can be asked for in advance. It is used once and then forgotten.
3. You can pick another entry yourself in the boot menu while the PC starts.
4. A drive can also carry a standard start-up file. The firmware uses it when a drive has no entry of its own.

Firmware differs a lot. Some add entries of their own, some reorder the list by kind of drive. That is why Anathema does not rely on the order alone.

## What the installer does

| On the PC | What the installer sets up |
| --- | --- |
| Only Anathema | An entry that starts macOS directly. There is no start menu. |
| Another system, and you keep it first (the preselected choice) | The other system first in the order, Anathema last. |
| Another system, and you choose macOS first | Anathema first, the other system right behind it. |
| A drive that could not be read | Anathema last in the order. Its menu asks. Nothing of the other system is moved. |

If the PC does not keep the order it was given, the installer puts the old order back and says so.

With another system, the Anathema entry starts the start menu, not macOS. The same menu is also the drive's standard start-up file, so a firmware that picks the drive by itself lands in the menu too.

## How the menu fits in

```mermaid
flowchart TD
    on([You turn on the PC]) --> firmware{"Firmware: which entry is first,<br/>or which did you pick?"}
    firmware -- your other system --> other[Your other system starts]
    firmware -- Anathema --> menu{"Anathema start menu<br/>counts down 5 seconds"}
    menu -- "macOS (chosen by you,<br/>or macOS first)" --> loader[Anathema loader] --> macos[macOS starts]
    menu -- "other system (the default<br/>unless macOS is first)" --> once["Ask the firmware for one start<br/>of the other system, then restart"]
    once --> other
    menu -- "something is wrong" --> wait[The menu stays and asks]
```

- **The countdown goes to what you chose.** Any key stops it.
- **The other system starts its usual way.** The menu asks the firmware for one start of it and restarts the PC. The other system's start-up files are not changed, so Windows with BitLocker stays quiet.
- **"Started from here"** starts the other system from the menu without a restart. It is there for PCs where the restart does not work. Windows with BitLocker may ask for its recovery key this way.
- **It does not go round in circles.** If the PC keeps coming back to the menu, the menu stops and waits.
- **With OpenCore** in front, the menu steps aside and lets OpenCore decide.

## Changing your mind

Make a USB drive with the 0.1.2 app and start your PC from it. Go on until "Choose a drive". At the drive with macOS, click "Change which system starts first…". This erases nothing.

For what to do when the wrong system starts, see [troubleshooting](troubleshooting.md#which-system-starts).

## Where it lives

| File on Anathema's boot partition | What it is |
| --- | --- |
| `\EFI\Anathema\menu.efi` | the start menu, started by Anathema's boot entry |
| `\EFI\BOOT\BOOTX64.EFI` | the standard start-up file, a copy of the menu |
| `\EFI\Anathema\BOOTX64.EFI` | the loader that starts macOS |
| `\anathema\start.cfg` | your choice and where the other system is |

The source is in `tools/m27/gui/chooser` (the menu) and `tools/m27/gui/installer/src/efi.rs` (the boot entries).
