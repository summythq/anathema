# Online installer for macOS 27.3

This experimental **1,536 MiB** UEFI image boots Debian into a text installer. A nominal 2 GB USB
is sufficient. The target PC needs no installed OS and no second computer during installation.
The USB contains the installer tools, drivers and compiler. The macOS files come from Apple's
catalog after license review. The engine fetches the matching kernel kit (KDK) itself.

> [!WARNING]
> Use a disposable test PC. Flashing the USB destroys its contents. Confirming installation erases
> a whole internal drive unless you choose menu 8. Back up first. Anathema
> [relaxes macOS security checks](../../../ARCHITECTURE.md#security-limitations).
> There is no rollback or automatic recovery of a failed install.

## Try the installer without installing

1. Verify the image with `sha256sum -c anathema-online.img.sha256` or compare
   `Get-FileHash .\anathema-online.img` with the supplied checksum.
2. Write the raw image to a disposable USB in disk-image mode. Select its UEFI entry in the boot menu.
3. Use **1** to see the engine's hardware assessment for the target OS. The Linux installer's
   networking drivers are separate. Wired Ethernet uses DHCP. Use **2** for NetworkManager's
   interface, including Wi-Fi when supported by the bundled drivers and firmware.
4. **3** tests Apple HTTPS. **5** searches the Apple catalog and retrieves the 27.3 license for
   review readiness. Neither starts the full package download or prepares any destination disk.
5. **0** powers off. These checks also work with the internal drives physically disconnected.

## Install on a blank test drive

**4** lists only empty, fixed SATA or NVMe devices with a serial number, 512-byte logical
sectors and at least 103 GiB (a nominal 256 GB SSD is a practical choice). The installer
refuses USB, hot-plug, read-only, partitioned, mounted or signature-bearing targets.
A disk containing an empty GPT still counts as partitioned. Do not use a disk with data to keep.

Choose the device name, review the terms and type `AGREE` if you accept them. Then pick the keyboard
layout (Enter is English (US)), your full name, the account name and a password, by the graphical
installer's rules, and type the time zone macOS should use, a city such as Berlin or Chicago. Where
another system is in the PC it asks which system should start when you turn on the PC, with the other
one preselected. The final erase prompt includes the device name and the end of its serial number.
Entering anything else cancels. The installer checks the drive again before writing.

After confirmation it creates a 200 MiB EFI partition, the system partition and temporary
encrypted storage (see Disk layout). It downloads and builds on that same disk. The license
digest must still match before the engine downloads the full package. The engine recompiles the
27.3 userspace with m27aot and builds the kernel collection and APFS container. The volume gets no on-stick disk
installer, because it is already on its disk, and it stops at the login window. The installer
hands the rest to `anathema-boot place`, the graphical installer's own last steps: it checks the boot
UUID and the APFS container, writes the boot files, releases the temporary partition, marks the final
partitions as EFI and APFS, gives the loader its name and makes the boot entries.
The extra space stays unallocated. The installed macOS volume itself is unencrypted.

Leave power and networking connected. An interruption after confirmation may leave a partially
prepared disk. The temporary encryption key is disposable. There is no resume after shutdown.
Menus **4** and **6** refuse the partially partitioned disk on retry. Menu **9** clears it: it takes only a drive
that holds exactly our three unfinished partitions, and asks for `START OVER <name> <serial tail>`. A drive left by the
0.1.0 text installer has no partition names, so it isn't recognised there. Successful readback does
not establish that macOS can boot on a given PC. During QEMU shutdown Debian reported that the
read-only live medium was still busy after the temporary build volume was detached, then powered off.

## Install on a USB drive (experimental)

Two extra menu items for people without a spare internal SSD. Menu **4** is unchanged and still
refuses USB drives.

**6** installs onto an empty USB drive. It needs a second USB drive, because the installer refuses
the stick it booted from. The target follows the same rules as **4** (empty, 512-byte sectors, a
serial number, no partitions, signatures or mounts, and the minimum size). The erase phrase is
`ERASE USB <name> <serial tail>`. If the installer cannot tell which disk it booted from, the list is
empty. No UEFI boot entry is written for a USB target.

**7** (experimental) installs onto the stick the installer booted from. Lay the stick out as the
installer's EFI partition followed by exactly one more partition (for example an empty exFAT data
partition) of at least the minimum size. **7** replaces only that last partition with the EFI
partition, the system partition (size chosen as in menu 4) and the scratch space. It never rewrites the
partition table from scratch and refuses unless that partition is unmounted, not busy and large
enough. The erase phrase is `ERASE PARTITION <name> <serial tail>`. The installer partition is kept.

Afterwards the stick has two EFI partitions. The installer's GRUB menu gains **Boot Anathema macOS
installed on this USB**, which finds `/anathema/xkernel` on the new partition and chainloads its loader.
Verified on real hardware so far: menu **7** picks the right partition on a stick. Not verified: the
partition rewrite, the GRUB chainload, and macOS booting from USB. Menu 7 stays marked experimental
until one end-to-end run has passed.

## Install beside other systems (menu 8)

Menu **8** installs into unallocated space on an internal GPT disk (or into one empty partition you pick) and keeps
everything else: Windows, Linux or data. It only adds partitions inside that space, never writes a new partition
table, never moves, resizes or deletes existing partitions, and checks after the partitioning that every existing
entry is identical. The only entry it ever deletes is the empty partition you chose (no filesystem signature, first
MiB all zeros, not a boot, reserved or recovery partition). It lists the partitions that are kept before it asks for
the confirmation phrase (`INSTALL BESIDE <disk> <serial tail>`). It needs about 101 GiB of free space (200 MiB boot
partition, 40 GiB or more for macOS, 60 GiB of temporary build area that is removed again) and shares the macOS size
choice with menu 4.

The boot partition is Anathema's own: a new 200 MiB EFI partition is added. Windows' boot manager and its EFI
partition are not modified. Safe rules after miguel's #135.

## Which system starts

The text installer decides nothing about this itself. It runs `anathema-boot`
(`tools/m27/gui/installer/src/textcli.rs`), a small program from the graphical installer's crate, so both use the
same code to judge drives, find other systems, place boot files and set boot entries. One command per run, one JSON
answer:

| Command | What it does |
| --- | --- |
| `drives` | every drive, and why one is not offered (RAID, unreadable, same serial number and so on) |
| `find --disk sda [--beside]` | the other system, and the question to ask about it |
| `place --disk sda ... --start other\|macos` | boot files, final partition table and boot entries |
| `change --disk sda [--start other\|macos\|drive]` | "Change which system starts first" |
| `repair --disk sda` | the start menu and boot order put back as chosen |
| `once --disk sda` | one start of macOS |
| `account`, `keyboards`, `keymap --layout de` | the account rules, the layouts, and typing with one on this PC's screen |

Where another system is in the PC, the loader goes to `\EFI\Anathema\BOOTX64.EFI`, the start menu
(`tools/m27/gui/chooser`) takes `\EFI\BOOT\BOOTX64.EFI`, and the boot order puts the chosen system first.
Without another system nothing changes: the loader is at the removable path.

Menu **10** is "Change which system starts first", for a PC that has Anathema already. It also finds installations of
the first text installer, which gave its partitions no names: the only EFI partition with an APFS partition directly
behind it, and only if Anathema's loader is on it.

Drives are offered only if both the text installer's rules and the graphical installer's rules allow them. The one
exception is the graphical size limit: the text installer checks its own sizes.

The keyboard layout is loaded into the Linux console from the graphical installer's own tables, so a password is typed
with the same characters in both. Accents beyond Latin-1 (such as the caron) are not dead keys on the console. Over a
serial line your own computer's layout applies.

## For other installers

`anathema-boot` is the one program that sets up the start menu. A Linux installer that puts the loader at
`EFI/Anathema/BOOTX64.EFI` (and `anathema/`) on an EFI partition shared with other systems can call it:

- which EFI partition: `--disk nvme0n1 --esp 1`, and `--menu PATH/start-menu.efi` outside the installer image
- which other systems: `find --disk nvme0n1 --beside` (the one this PC starts now, or a drive it can't read)
- which starts first: `change --disk nvme0n1 --esp 1 --start other|macos`
- repair: `repair --disk nvme0n1 --esp 1` puts the menu and boot order back as they were chosen
- way back: `change ... --start drive`. One start of macOS: `once --disk nvme0n1 --esp 1`
- answers are one JSON object with `ok`, and `error` in plain words. Run as root in UEFI mode. No Windows build.

## Rebuild

The image is made from the release bundle of the Linux core, `anathema-beta1-linux-x86_64.tar.gz`
(`anathema-core`, `assets/` with m27aot, the runtime objects, the loader and the kexts, and `LICENSES/`).
The core must know `fetch --license-sha256`, which binds the download to the license text the user read.
Nothing from Apple is in the bundle or the image.

`tools.sh` builds `anathema-boot` and the start menu first, without root (rustup with the targets
`x86_64-unknown-linux-musl` and `x86_64-unknown-uefi`).

On an x86-64 Debian 13 host, as root, in a new Linux-native work directory:

```sh
sudo apt-get install debootstrap debian-archive-keyring ca-certificates squashfs-tools \
  grub-common grub-efi-amd64-bin gdisk mtools xz-utils zstd
bash tools/m27/online/tools.sh /var/tmp/online-tools
sudo bash tools/m27/online/build.sh /var/tmp/online-build anathema-beta1-linux-x86_64.tar.gz /var/tmp/online-tools
```

`package.sh WORK BUNDLE TOOLS` repacks an existing tree after an installer or bundle change. The image and its
checksum are in the work directory (about 1.5 GiB raw, 400 MiB of squashfs). The base is Debian 13 with its
6.12 LTS kernel and firmware for common Wi-Fi (Intel, Realtek, Atheros, Broadcom, MediaTek) and Ethernet chips.
The Debian packages come from signed trixie repositories, so builds on different days differ.

## Disk layout

A 200 MiB EFI partition, then the system container (you choose its size: 40 GiB minimum, 64 GiB standard, or all
that fits up to 512 GiB), then an encrypted scratch partition of at least 60 GiB. Scratch holds the download (10 GB with the
range fetch), the unpacked installer, the translated programs and the compression spill while the volume is built, and
is deleted at the end, so its space stays unallocated. The engine writes the volume straight onto its partition
(`build --target`), so no image is kept in scratch; a full install peaked at 52.3 GiB of scratch.

## Tests

```sh
python3 -B tools/m27/online/test_installer.py
(cd tools/m27/gui && cargo test)
python3 -B tools/m27/online/smoke.py anathema-online.img \
  /usr/share/OVMF/OVMF_CODE_4M.fd /usr/share/OVMF/OVMF_VARS_4M.fd --online
# a whole install into a virtual NVMe disk over the serial console (KVM, about an hour):
python3 -B tools/m27/online/e2e.py anathema-online.img target.raw \
  /usr/share/OVMF/OVMF_CODE_4M.fd /usr/share/OVMF/OVMF_VARS_4M.fd
# the same beside a Windows-like layout (menu 8), with an EFI program standing in for Windows' loader:
python3 -B tools/m27/online/e2e.py anathema-online.img target.raw CODE VARS --beside --second standin.efi
```

The smoke test uses a private firmware variables copy, attaches only a read-only USB and
exercises the serial menu. Omit `--online` for isolated networking. Set `QEMU` to override the
path to `qemu-system-x86_64`. No license acceptance or disk write occurs in the smoke test.

## Hardware coverage check

`hwboot.py` boots the built image read-only in QEMU with NVMe, AHCI, xHCI, UAS and three NIC models, opens a rescue shell on the serial console and runs `hwcheck.sh`, which lists which storage, network, Wi-Fi, input and USB4 modules exist and which firmware files their modules declare but the image lacks. Run it under `~/m27/bin/slot`. The boot menu has a safe-graphics entry (`nomodeset`) and a PS/2 fallback entry (`i8042.*`).
