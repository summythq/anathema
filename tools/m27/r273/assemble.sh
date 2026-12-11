#!/bin/bash
# after the root stream: inst.img = [MiB 0: inst_final.sh][MiB 1: main tar][MiB MAINMB+1: overlay2.tar]
set -e
cd ~/m27/r273
sz=$(( $(stat -c %s inst.img) - 1048576 ))
mainmb=$(( (sz + 1048575) / 1048576 ))
truncate -s $(( (mainmb + 1) * 1048576 )) inst.img
dd if=overlay2.tar of=inst.img bs=1M seek=$((mainmb + 1)) conv=notrunc status=none
sed "s/^MAINMB=.*/MAINMB=$mainmb/" ../inst_final.sh > inst_final.sh
[ $(stat -c %s inst_final.sh) -lt 1048576 ]
dd if=/dev/zero of=inst.img bs=1M count=1 conv=notrunc status=none
dd if=inst_final.sh of=inst.img conv=notrunc status=none
echo "inst.img: main $mainmb MiB, overlay $(stat -c %s overlay2.tar) B, total $(stat -c %s inst.img) B"
