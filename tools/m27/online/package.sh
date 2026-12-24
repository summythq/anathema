#!/bin/bash
# Repack a dedicated debootstrap tree without using loop devices or writing a disk.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
work=$(realpath "${1:?work dir}")
bundle=$(realpath "${2:?bundle dir}")
tools=$(realpath "${3:?the folder tools.sh made}")
for f in anathema-boot start-menu.efi; do
    test -s "$tools/$f" || { echo "missing $tools/$f (tools.sh makes it)" >&2; exit 1; }
done
root=$work/root
[ "$work" != / ] && [ -d "$root/usr/lib/live/boot" ] && [ ! -L "$root" ] && [ ! -e "$root/proc/self" ] ||
    { echo "expected an unmounted Debian live build tree" >&2; exit 1; }
# The bundle is the release tarball of the Linux core: anathema-core, assets/ and LICENSES/. The core checks its own
# runtime objects against assets/rt/rt.manifest.
tmp=$(mktemp -d "$work/bundle.XXXXXX")
case "$bundle" in
    *.tar.gz) tar -xzf "$bundle" -C "$tmp" --strip-components=1 ;;
    *) echo "give the bundle as anathema-beta1-linux-x86_64.tar.gz" >&2; exit 1 ;;
esac
bundle=$tmp
for f in anathema-core assets/{m27aot,BOOTX64.EFI,rt/rt.manifest,Anathema{Accel,ACPIPlatform}.kext/Contents/Info.plist}; do
    test -s "$bundle/$f" || { echo "missing $f" >&2; exit 1; }
done
grep -aq 'license-sha256' "$bundle/anathema-core" ||
    { echo "this core cannot bind a download to the reviewed license (needs fetch --license-sha256)" >&2; exit 1; }
grep -aq -- '--full-name' "$bundle/anathema-core" && grep -aq -- '--keyboard' "$bundle/anathema-core" ||
    { echo "this core cannot set the full name and keyboard layout (needs build --full-name --keyboard)" >&2; exit 1; }
dest=$root/opt/anathema
mkdir -p "$dest" "$root/etc/systemd/system/multi-user.target.wants"
cp -a --no-preserve=ownership "$bundle/anathema-core" "$bundle/assets" "$dest/"
[ ! -d "$bundle/LICENSES" ] || cp -a --no-preserve=ownership "$bundle/LICENSES" "$dest/"
# a bundle can carry an older list
install -D -m 644 "$here/../../../THIRD_PARTY_CRATES.txt" "$dest/LICENSES/THIRD_PARTY_CRATES.txt"
rm -rf "$tmp"
install -m 755 "$here/installer.py" "$tools/anathema-boot" "$dest/"
install -D -m 644 "$tools/start-menu.efi" "$root/usr/share/anathema/start-menu.efi"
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
chroot "$root" /usr/bin/clang-19 --version
chroot "$root" /usr/bin/python3 -B /opt/anathema/installer.py --check-assets
# the core asks m27aot for its Cranelift backend by default; a bundle built without that feature would only fail on
# the user's PC, at the first program
chroot "$root" /opt/anathema/assets/m27aot --backends | grep -qx cranelift ||
    { echo "the bundle's m27aot has no cranelift backend (build it with --features cranelift)" >&2; exit 1; }
# a runtime older than m27aot passes every step up to here, and then the installed disk panics at launchd
chroot "$root" /opt/anathema/assets/m27aot --check-rt /opt/anathema/assets/rt ||
    { echo "the bundle's assets/rt does not go with its m27aot: build both from the same commit (the rt on a Mac, tools/m27/rt-manifest.sh)" >&2; exit 1; }

mksquashfs "$root" "$work/filesystem.squashfs" -noappend -no-progress -comp zstd -processors 4 \
    -e boot var/cache/apt var/lib/apt/lists var/log var/lib/systemd/random-seed usr/share/doc usr/share/man
grub-mkstandalone -O x86_64-efi --locales="" --fonts="" \
    --modules="part_gpt fat search search_fs_file linux chain normal serial test" \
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
