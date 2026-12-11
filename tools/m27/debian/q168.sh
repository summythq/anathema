#!/bin/bash
# fix98 (bsstest2: r-x segment after __DATA, Dock6 layout), then boot185. Waits for q167.
cd ~/m27
while ! grep -q CHAINDONE q167.status 2>/dev/null; do sleep 20; done; while pgrep -f "^qemu-system-x86_64 " >/dev/null; do sleep 10; done
: > q168.status
INST=fix98.img ./run.sh inst fix158 900 &
(sleep 3; ./shotloop.sh fix158 20) &
for i in $(seq 1 170); do sleep 5; grep -aq "^fix: DONE" fix158.log 2>/dev/null && break; done
sleep 20; ./killqemu.sh; wait
grep -a "^fix:" fix158.log | tail -8 >> q168.status
MSTICK=stick_m27trip.img ./diagboot2.sh boot185
echo CHAINDONE >> q168.status
