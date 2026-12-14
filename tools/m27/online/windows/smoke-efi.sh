#!/bin/bash
# Boot the new EFI path from a private internal NVMe image. No real Windows or Apple files.
set -euo pipefail
loader=$(realpath "${1:?path to BOOTX64.EFI}")
apfs=$(realpath "${2:?small APFS fixture}")
dir=$(mktemp -d)
trap 'rm -rf -- "$dir"' EXIT
cd "$dir"
truncate -s 512M internal.img
sgdisk -n 1:2048:+200M -t 1:ef00 -n 2:0:+32M -t 2:0700 -n 3:0:+128M -t 3:af0a internal.img
test "$(stat -c %s "$apfs")" = 134217728
dd if="$apfs" of=internal.img bs=1M seek=233 conv=notrunc status=none
fat=internal.img@@1048576
mformat -i "$fat" -F -T 409600 -H 2048 ::
mmd -i "$fat" ::EFI ::EFI/BOOT ::EFI/Microsoft ::EFI/Microsoft/Boot ::EFI/Anathema ::anathema
echo sentinel > windows
mcopy -i "$fat" windows ::EFI/Microsoft/Boot/bootmgfw.efi
# The fallback simulates choosing the file in firmware. Installation never adds GRUB.
printf '%s\n' 'search --file --set=root /EFI/Anathema/BOOTX64.EFI' \
    'chainloader /EFI/Anathema/BOOTX64.EFI' 'boot' > grub.cfg
grub-mkstandalone -O x86_64-efi --locales="" --fonts="" --modules="part_gpt fat search search_fs_file chain" \
    -o selector.efi boot/grub/grub.cfg=grub.cfg
mcopy -i "$fat" selector.efi ::EFI/BOOT/BOOTX64.EFI
mcopy -i "$fat" "$loader" ::EFI/Anathema/BOOTX64.EFI
# xboot consumes this flag and logs its shutdown before trying to read the kernel.
mcopy -i "$fat" windows ::anathema/xpoweroff
cp /usr/share/OVMF/OVMF_VARS_4M.fd vars.fd
if pgrep -f '^qemu-system'; then echo 'QEMU busy'; exit 1; fi
timeout 90 qemu-system-x86_64 -machine q35,accel=kvm:tcg -m 2048 -display none -serial file:boot.log \
    -monitor none -no-reboot -nic none -drive if=pflash,format=raw,readonly=on,file=/usr/share/OVMF/OVMF_CODE_4M.fd \
    -drive if=pflash,format=raw,file=vars.fd -drive if=none,id=test,format=raw,file=internal.img \
    -device nvme,drive=test,serial=AnathemaFixture,bootindex=1 || { tail -c 1600 boot.log; exit 1; }
grep -F 'anathema-xboot: start' boot.log
mcopy -i "$fat" ::anathema/boot.log - | grep -F 'xpoweroff found and deleted'
mcopy -i "$fat" ::EFI/Microsoft/Boot/bootmgfw.efi - | cmp windows -
mcopy -i "$fat" ::EFI/BOOT/BOOTX64.EFI - | cmp selector.efi -
dd if=internal.img bs=1M skip=233 count=128 status=none | cmp "$apfs" -
sgdisk -v internal.img
