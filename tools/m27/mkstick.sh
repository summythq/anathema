#!/bin/bash
# usage: mkstick.sh <volume uuid>  -> m27/stick_m27.img: stick_dk.img with boot-uuid set to the 27 root
set -e
cd /mnt/e/stickcopy
cp oc/stick_dk.img m27/stick_m27.img
mtype -i m27/stick_m27.img ::/anathema/xargs.txt | sed -E "s/boot-uuid=[0-9A-Fa-f-]+/boot-uuid=$1/" | tr -d '\n' > m27/xargs_m27.txt
mdel -i m27/stick_m27.img ::/anathema/xargs.txt
mcopy -i m27/stick_m27.img m27/xargs_m27.txt ::/anathema/xargs.txt
mtype -i m27/stick_m27.img ::/anathema/xargs.txt; echo
echo "[$(date +%H:%M:%S)] stick_m27.img: boot-uuid=$1 (the new 27 root)" >> m27/live.log
