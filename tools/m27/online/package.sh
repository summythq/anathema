#!/bin/bash
# Repack a dedicated debootstrap tree without using loop devices or writing a disk.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
work=$(realpath "${1:?work dir}")
bundle=$(realpath "${2:?bundle dir}")
root=$work/root
[ "$work" != / ] && [ -d "$root/usr/lib/live/boot" ] && [ ! -L "$root" ] && [ ! -e "$root/proc/self" ] ||
    { echo "expected an unmounted Debian live build tree" >&2; exit 1; }
for f in anathema-core assets/{m27aot,BOOTX64.EFI,rt/rt.manifest,Anathema{Accel,ACPIPlatform}.kext/Contents/Info.plist}; do
    test -s "$bundle/$f" || { echo "missing $f" >&2; exit 1; }
done
grep -Fxq 'commit 8b13168b541ddfb2ff9c352060b411e0fc1ab288' "$bundle/assets/rt/rt.manifest"
grep -aq 'license-sha256' "$bundle/anathema-core" ||
    { echo "engine lacks the reviewed-license check" >&2; exit 1; }
(cd "$bundle/assets/rt"; awk '$1=="sha256" {print $2 "  " $3}' rt.manifest | sha256sum -c -)
dest=$root/opt/anathema
mkdir -p "$dest" "$root/etc/systemd/system/multi-user.target.wants"
cp -a --no-preserve=ownership "$bundle/anathema-core" "$bundle/assets" "$dest/"
install -m 755 "$here/installer.py" "$dest/"
install -m 644 "$here/online.service" "$root/etc/systemd/system/"
ln -sfn ../online.service "$root/etc/systemd/system/multi-user.target.wants/online.service"
for service in getty@tty1 serial-getty@ttyS0 NetworkManager-wait-online; do
    ln -sfn /dev/null "$root/etc/systemd/system/$service.service"
done
# Do not ship the builder's identity, DNS config, or package caches.
echo anathema > "$root/etc/hostname"
: > "$root/etc/machine-id"
: > "$root/var/lib/dbus/machine-id"
ln -sfn /run/systemd/resolve/stub-resolv.conf "$root/etc/resolv.conf"
chroot "$root" /usr/bin/ldd /opt/anathema/anathema-core
chroot "$root" /usr/bin/clang-19 --version
chroot "$root" /usr/bin/python3 -B /opt/anathema/installer.py --check-assets

mksquashfs "$root" "$work/filesystem.squashfs" -noappend -no-progress -comp zstd -processors 4 \
    -e boot var/cache/apt var/lib/apt/lists var/log var/lib/systemd/random-seed usr/share/doc usr/share/man
grub-mkstandalone -O x86_64-efi --locales="" --fonts="" \
    --modules="part_gpt fat search search_fs_file linux normal serial" \
    -o "$work/BOOTX64.EFI" "boot/grub/grub.cfg=$here/grub.cfg"

# Leave slack on nominal 2 GB devices. Build FAT in a file to avoid probing any host drives.
img=$work/anathema-online.img
[ ! -e "$img" ] && [ ! -L "$img" ] || { echo "output already exists" >&2; exit 1; }
truncate -s 1536M "$img"
sgdisk -n 1:2048:+1534M -t 1:ef00 -c 1:ANATHEMA "$img"
fat=$img@@1048576
mformat -i "$fat" -F -T $((1534*2048)) -H 2048 -v ANATHEMA ::
mmd -i "$fat" ::EFI ::EFI/BOOT ::live
mcopy -i "$fat" "$work/BOOTX64.EFI" ::EFI/BOOT/
mcopy -i "$fat" "$root"/boot/vmlinuz-* ::live/vmlinuz
mcopy -i "$fat" "$root"/boot/initrd.img-* ::live/initrd.img
mcopy -i "$fat" "$work/filesystem.squashfs" ::live/
sgdisk -v "$img"
(cd "$work"; sha256sum anathema-online.img | tee anathema-online.img.sha256)
