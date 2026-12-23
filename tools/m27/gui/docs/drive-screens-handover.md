# Handover: the drive screens of the graphical installer (2026-12-22)

Everything is in `tools/m27/gui`. Two branches on destinal/anathema, based on release/0.1.1 (791efbf8):

- A `agent/installer-say-why` (1bb84080): says why a drive or a section isn't offered and how to make room; erasing is never ticked beforehand. No change to what is written to a drive.
- B `agent/installer-partitions` (this branch), on top of A: delete sections to make room (plan, question, typed word).
- `agent/installer-slow-clicks` (9191ad92): one small commit on today's release/0.1.1. The click fix is there already, but its two tests use a constant that only A has, so `cargo test` doesn't build there without this commit.

Neither branch touches efi.rs, boot entries or where the loader file goes.

## 1. State

Works in unit and UI tests: on Linux 113 unit and 47 UI tests on 79ef95ca, on macOS 75 and 47 (the Linux-only drive code is left out there). After that only a sentence in say.rs, documents and the VM scripts changed.
- The rules (`offer.rs`), their words (`say.rs`), the table (`gpt.rs`), the writes (`platform/linux/target.rs`), the screens (`screens.rs`: sections_view, replace_dialog).
- A test records every write, stops after each one and in the middle of each, and checks that nothing that should stay has changed and that the drive can be used again.
- Lost clicks: egui dropped any press longer than 0.8 s, and the login fields moved when the line about the download changed. On one busy processor A failed 14 of 16 runs before the fix and 0 of 32 after.
- All needed sizes come from `offer::need_beside()` and `need_whole()`, and are rounded up (`human_size_needed`). A whole drive was said to need 114 GB; it needs a little more, so it now says 115.

Half done or not done:
- **No VM has run either branch.** The runs never got a place and were cancelled. Nothing here has been seen on a block device, so partition nodes after the table change, mkfs, mounts and dm-crypt are untested for B. Don't ship B before that.
- The VM script `e2e-partitions.py`, `nvram.py` and `testos/` have never run in a VM either. Their parts that need no VM were tried on image files: making the drives, e2fsck, the comparison, reading and writing the firmware's entries. Expect small faults in the first run.
- An update of macOS next to a shared EFI partition: not tested. It waits for the updater fix.
- README, row "Deleting sections": says "not yet seen in a VM". DESIGN.md doesn't describe the sections screen.

Known to be wrong or weak:
- With a loader at \EFI\BOOT\BOOTX64.EFI, firmware may add its own entry first (your hub #2110). Both branches still have the old behaviour, and the sentences AFTER_WHOLE and AFTER_BESIDE go with it. They have to follow agent/own-boot-place.
- After a power cut nothing carries on: the state is in memory only. "Start over" deletes our partitions, and the download runs again. Follow-up: keep the checked download in the build area and offer it after "Start over".
- A table whose first copy arrived in the wrong order after a cut is refused, and the screen says what to do. We meant to add "start the PC again", because EDK2 firmware should mend the first copy from the second, but couldn't check that in OVMF, so the sentence is out. Worth a look: OVMF with a drive whose first copy has one wrong byte, compared before and after.
- At 1280x800 the third drive of a list is only partly visible since the text above got longer ("More below" shows).

## 2. Tests

Without a VM, in `tools/m27/gui`:
- `cargo test -p anathema-installer`: everything. On macOS the Linux drive code is left out, so run it on Linux too. `ANATHEMA_SGDISK=/path/to/sgdisk` lets sgdisk check our tables as well. `ANATHEMA_SLOW_TESTS=1` also reads an empty 150 GB section to the end (minutes).
- `installer/tests/repeat.sh`: one UI test many times on one busy processor. It finds clicks that get lost.
- `anathema-installer --shots DIR --only 20u`: pictures of the screens (20t to 20y are the sections).

In a VM (QEMU, OVMF, mtools, mke2fs; no root; image files only, never a real drive). Build the stick with `image/build.sh WORK --bundle ...`, then on branch B:

    python3 e2e-partitions.py STICK.img SCENARIO --license-sha256 HEX --out NEW_FOLDER --mem 6144 --smp 4

HEX is the digest of the licence you agreed to; the script stops at any other. OUT gets pictures, logs and SCENARIO.json with every check.

| Scenario | What it proves |
|---|---|
| reasons (A and B; `--mem 3000 --smp 2` is enough) | a full Windows-like drive, Linux with free space in pieces, an MBR drive and an empty one each get the right words, and every byte of all four is the same afterwards |
| windows | the big section of a full Windows-like drive is replaced; EFI, reserved and recovery sections, their table entries, sector 0 and a second drive stay the same; macOS starts to the login window |
| bitlocker | the same with a locked section |
| two-linux | the second of two Linux systems goes, the first stays |
| full | two sections side by side go, two others stay |
| cuts | two-linux, with the PC losing power three times (QEMU is killed while the table changes, while macOS is downloaded, while programs are translated); each time the installer has to offer a way on, and what stays is compared |
| `e2e-beside.py` | installing into free space, a cut at several points, "Start over", a drive swapped behind the installer's back |

"Windows-like" is a table with the right types and signatures and random data, not Windows. The ext4 sections are real file systems, and e2fsck reads the ones that stay before and after.

`--other-loader FILE` adds a boot loader for the other system: `testos/`, built with `cargo build --release --target x86_64-unknown-uefi`. It says its name on the serial port and switches the PC off. The other system then has its own entry, first in the firmware's list, and a copy at \EFI\BOOT\BOOTX64.EFI. The script checks that the list is as it was with our entry once at the end, that the first start is macOS, and that the second start is the other system again. With the old loader place this may fail; with agent/own-boot-place it must not. It is not known how OVMF treats these entries while the stick is started with `bootindex`; if it drops them, that is the script's fault and not the installer's. `nvram.py VARS.fd` prints the entries of any OVMF variable file.

## 3. partition-rules.md: what we'd do differently now

- Boot order belongs in the rules, and we missed it: with another system in the PC, no file at \EFI\BOOT, our entry last, and the order read back and restored. Rule 6 only protects bytes on the drive. It should say "the PC starts what it started before".
- State the rule for the EFI partition of another system in one place, for the installer and the updater alike: nothing outside our own folder is ever created or replaced.
- #400's points we took and would keep: a list of types that may be replaced instead of a list of forbidden ones; every byte of an "empty" section read before the first write; the drive held with O_EXCL from the last check to the last write; `dd` as the thing people reach for when they are stuck.
- Where we differ from #400: a section with something unrecognised in it can be deleted after an extra warning. #400 refuses it. We would keep ours, but it is the first thing to turn round if there is doubt: it is one line in `offer::may_delete`.
- Deleting is the riskiest thing in the installer, and most people can make room with their own system's tools. If time is short, ship A alone; it already tells people how. B can wait for its VM runs.
- The rules say "refused, never repaired" and then list exceptions for cuts of our own. A small note of the planned change, written to our own area before the table, would let the installer know for certain that a torn table is its own, instead of working it out from names.
