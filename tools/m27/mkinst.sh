#!/bin/bash
# builds E:\stickcopy\m27\inst.img: [0,1MiB) installer script, then the main tar (MiB-aligned), then the overlay tar
set -e
cd /mnt/e/stickcopy/m27
L() { echo "[$(date +%H:%M:%S)] $*" >> live.log; echo "$*"; }
L "verifying upload (sha256 of the 4 parts)"
h=$(cat part0 part1 part2 part3 | sha256sum | cut -c1-64)
[ "$h" = "$(cut -c1-64 root27.sha)" ] || { L "SHA MISMATCH $h"; exit 1; }
L "sha256 ok $h"
rm -f inst.img
L "decompressing the 27 root into inst.img (24.6 GB)"
cat part0 part1 part2 part3 | zstd -d -q | dd of=inst.img bs=1M seek=1 conv=notrunc status=none
sz=$(( $(stat -c %s inst.img) - 1048576 ))
mainmb=$(( (sz + 1048575) / 1048576 ))
truncate -s $(( (mainmb + 1) * 1048576 )) inst.img
dd if=overlay.tar of=inst.img bs=1M seek=$((mainmb + 1)) conv=notrunc status=none
sed "s/@MAINMB@/$mainmb/" inst.sh > inst_final.sh
[ $(stat -c %s inst_final.sh) -lt 1048576 ]
dd if=/dev/zero of=inst.img bs=1M count=1 conv=notrunc status=none
dd if=inst_final.sh of=inst.img conv=notrunc status=none
L "inst.img ready: main tar $mainmb MiB, overlay $(stat -c %s overlay.tar) B, total $(stat -c %s inst.img) B"
rm -f target.qcow2
"/mnt/c/Program Files/qemu/qemu-img.exe" create -f qcow2 'E:\stickcopy\m27\target.qcow2' 48G >/dev/null
L "blank 48 GB target.qcow2 created"
