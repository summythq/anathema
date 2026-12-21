#!/bin/bash
# Boot the loader published by test_partition_loop.py on a copy of its private NVMe image.
set -euo pipefail
disk=$(realpath "${1:?exported loop disk}")
fixture=$(realpath "${2:?fixture directory}")
test -f "$disk"
test "$(stat -c %s "$disk")" = 1073741824
if pgrep -f '^qemu-system'; then echo 'QEMU busy'; exit 1; fi
dir=$(mktemp -d)
trap 'rm -rf -- "$dir"' EXIT
cd "$dir"
cp --sparse=always "$disk" internal.img
fat=internal.img@@1048576
printf preserved > sentinel
mcopy -i "$fat" ::EFI/BOOT/BOOTX64.EFI - | cmp sentinel -
# The fallback simulates choosing the file in firmware. Installation never adds GRUB.
printf '%s\n' 'search --file --set=root /EFI/Anathema/BOOTX64.EFI' \
    'chainloader /EFI/Anathema/BOOTX64.EFI' 'boot' > grub.cfg
grub-mkstandalone -O x86_64-efi --locales="" --fonts="" --modules="part_gpt fat search search_fs_file chain" \
    -o selector.efi boot/grub/grub.cfg=grub.cfg
mcopy -o -i "$fat" selector.efi ::EFI/BOOT/BOOTX64.EFI
# xboot consumes this flag and logs its shutdown before trying to read the kernel.
mcopy -i "$fat" sentinel ::anathema/xpoweroff
cp /usr/share/OVMF/OVMF_VARS_4M.fd vars.fd
if pgrep -f '^qemu-system'; then echo 'QEMU busy'; exit 1; fi
timeout 90 qemu-system-x86_64 -machine q35,accel=kvm:tcg -m 2048 -display none -serial file:boot.log \
    -monitor none -no-reboot -nic none -drive if=pflash,format=raw,readonly=on,file=/usr/share/OVMF/OVMF_CODE_4M.fd \
    -drive if=pflash,format=raw,file=vars.fd -drive if=none,id=test,format=raw,file=internal.img \
    -device nvme,drive=test,serial=AnathemaFixture,bootindex=1 || { tail -c 1600 boot.log; exit 1; }
grep -F 'anathema-xboot: start' boot.log
mcopy -i "$fat" ::anathema/boot.log - | grep -F 'xpoweroff found and deleted'
mcopy -i "$fat" ::EFI/Microsoft/Boot/bootmgfw.efi - | cmp sentinel -
mcopy -i "$fat" ::EFI/debian/grubx64.efi - | cmp sentinel -
mcopy -i "$fat" ::EFI/Anathema/BOOTX64.EFI - | cmp "$fixture/esp/EFI/BOOT/BOOTX64.EFI" -
mcopy -i "$fat" ::EFI/BOOT/BOOTX64.EFI - | cmp selector.efi -
cmp -i "$((193*1048576)):0" -n "$(stat -c %s "$fixture/apfs.img")" internal.img "$fixture/apfs.img"
sgdisk -v internal.img
