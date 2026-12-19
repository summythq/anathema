# Online installer for macOS 27.3

This experimental **1,536 MiB** UEFI image boots Debian into a text installer. A nominal 2 GB USB
is sufficient. The target PC needs no installed OS and no second computer during installation.
The USB contains the installer tools, drivers and compiler. The macOS files come from Apple's
catalog after license review. The engine fetches the matching kernel kit (KDK) itself.

> [!WARNING]
> Use a disposable test PC. Flashing the USB destroys its contents. Confirming installation erases
> a whole internal drive. Disconnect other disks and back up first. Anathema
> [relaxes macOS security checks](../../../ARCHITECTURE.md#security-limitations).
> There is no dual boot, rollback or automatic recovery of a failed install.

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

Choose the device name, review the terms, type `AGREE` if you accept them and set the password
for the `anathema` account. The final erase prompt includes the device name and the end of its
serial number. Entering anything else cancels. The installer checks the drive again before writing.

After confirmation it creates a 200 MiB EFI partition, the system partition and temporary
encrypted storage (see Disk layout). It downloads and builds on that same disk. The license
digest must still match before the engine downloads the full package. The engine recompiles the
27.3 userspace with m27aot and builds the kernel collection and APFS container. The volume gets no on-stick disk
installer, because it is already on its disk, and it stops at the login window. The installer
checks the boot UUID, writes both images and compares their SHA-256 readback. Only then does it
release the temporary partition and mark the final partitions as EFI and APFS.
The extra space stays unallocated. The installed macOS volume itself is unencrypted.

Leave power and networking connected. An interruption after confirmation may leave a partially
prepared disk. The temporary encryption key is disposable. There is no resume after shutdown.
The installer will refuse the partially partitioned disk on retry. Successful readback does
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
installed on this USB**, which chainloads `/EFI/anathema/BOOTX64.EFI` from the installer partition. Menu 7 copies the
loader and its files there at the end of the install (about 35 MB), because the loader reads its kernel from the volume
it was loaded from and GRUB does not hand it the second EFI partition.
Verified on real hardware so far: menu **7** picks the right partition on a stick. Not verified: the
partition rewrite, the GRUB chainload, and macOS booting from USB. Menu 7 stays marked experimental
until one end-to-end run has passed.

## Rebuild

The image is made from the release bundle of the Linux core, `anathema-beta1-linux-x86_64.tar.gz`
(`anathema-core`, `assets/` with m27aot, the runtime objects, the loader and the kexts, and `LICENSES/`).
The core must know `fetch --license-sha256`, which binds the download to the license text the user read.
Nothing from Apple is in the bundle or the image.

On an x86-64 Debian 13 host, as root, in a new Linux-native work directory:

```sh
sudo apt-get install debootstrap debian-archive-keyring ca-certificates squashfs-tools \
  grub-common grub-efi-amd64-bin gdisk mtools xz-utils zstd
sudo bash tools/m27/online/build.sh /var/tmp/online-build anathema-beta1-linux-x86_64.tar.gz
```

`package.sh WORK BUNDLE` repacks an existing tree after an installer or bundle change. The image and its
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
python3 -B tools/m27/online/smoke.py anathema-online.img \
  /usr/share/OVMF/OVMF_CODE_4M.fd /usr/share/OVMF/OVMF_VARS_4M.fd --online
# a whole install into a virtual NVMe disk over the serial console (KVM, about an hour):
python3 -B tools/m27/online/e2e.py anathema-online.img target.raw \
  /usr/share/OVMF/OVMF_CODE_4M.fd /usr/share/OVMF/OVMF_VARS_4M.fd
```

The smoke test uses a private firmware variables copy, attaches only a read-only USB and
exercises the serial menu. Omit `--online` for isolated networking. Set `QEMU` to override the
path to `qemu-system-x86_64`. No license acceptance or disk write occurs in the smoke test.
