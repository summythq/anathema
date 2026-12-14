# Online installer for 27.3 (26C5056a)

This experimental **1,536 MiB** UEFI image boots Debian into a text installer. A nominal 2 GB USB
is sufficient. The target PC needs no installed OS and no second computer during installation.
The USB contains the installer tools, drivers and compiler. The macOS files come from Apple's
catalog after license review. The engine fetches the matching KDK from its pinned mirror.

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
sectors and at least 220 GiB (a nominal 256 GB SSD is a practical choice). The installer
refuses USB, hot-plug, read-only, partitioned, mounted or signature-bearing targets.
A disk containing an empty GPT still counts as partitioned. Do not use a disk with data to keep.

Choose the device name, review the terms, type `AGREE` if you accept them and set the password
for the `anathema` account. The final erase prompt includes the device name and the end of its
serial number. Entering anything else cancels. The installer checks the drive again before writing.

After confirmation it creates a 200 MiB EFI partition, a 64 GiB system partition and temporary
encrypted storage in the remaining space. It downloads and builds on that same disk. The license
digest must still match before the engine downloads the full package. The engine recompiles the
27.3 userspace with m27aot and builds the kernel collection and APFS container. The installer
checks the boot UUID, writes both images and compares their SHA-256 readback. Only then does it
release the temporary partition and mark the final partitions as EFI and APFS.
The extra space stays unallocated. The installed macOS volume itself is unencrypted.

Leave power and networking connected. An interruption after confirmation may leave a partially
prepared disk. The temporary encryption key is disposable. There is no resume after shutdown.
The installer will refuse the partially partitioned disk on retry. Successful readback does
not establish that macOS can boot on a given PC. During QEMU shutdown Debian reported that the
read-only live medium was still busy after the temporary build volume was detached, then powered off.

## Rebuild

Use both `online-Linux` and `online-macOS` artifacts from the same trusted run of
[Online installer assets](../../../.github/workflows/online.yml). Extract the two inner
tarballs into one empty directory. They contain project-built components, including the
macOS SDK-built runtime. The [pinned core](https://github.com/summythq/anathema/tree/8b13168b541ddfb2ff9c352060b411e0fc1ab288/crates/anathema-core)
is the 27-only engine with the [license digest check](license.patch) applied.

On an x86-64 Debian 13 build host or Debian WSL, use a new Linux-native work directory.
The builder needs root for debootstrap and chroot. No physical media is opened.

```sh
sudo apt-get install debootstrap debian-archive-keyring ca-certificates squashfs-tools \
  grub-common grub-efi-amd64-bin gdisk mtools xz-utils zstd
mkdir bundle
tar xzf online-Linux.tar.gz -C bundle
tar xzf online-macOS.tar.gz -C bundle
sudo bash tools/m27/online/build.sh /var/tmp/online-build "$PWD/bundle"
```

The image and its checksum are in the work directory. The Debian packages come from
signed trixie repositories, so later builds can have different package revisions and hashes.

## Tests

```sh
python3 -B tools/m27/online/test_installer.py
python3 -B tools/m27/online/smoke.py anathema-online.img \
  /usr/share/OVMF/OVMF_CODE_4M.fd /usr/share/OVMF/OVMF_VARS_4M.fd --online
```

The smoke test uses a private firmware variables copy, attaches only a read-only USB and
exercises the serial menu. Omit `--online` for isolated networking. Set `QEMU` to override the
path to `qemu-system-x86_64`. No license acceptance or disk write occurs in the smoke test.
