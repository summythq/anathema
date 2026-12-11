#!/bin/bash
# xmark.bin with the AMFI constraint-match answer on both sticks (while no qemu runs), fix99 (lwcrtest), boot186.
cd ~/m27
while ! grep -q CHAINDONE chainaot15.status 2>/dev/null; do sleep 20; done; while pgrep -f "^qemu-system-x86_64 " >/dev/null; do sleep 10; done
: > q169.status
for s in stick_m27.img stick_m27trip.img; do mcopy -o -i $s xmark-amficm.bin ::/anathema/xmark.bin; cmp <(mtype -i $s ::/anathema/xmark.bin) xmark-amficm.bin && echo "xmark $s ok" >> q169.status; done
INST=fix99.img ./run.sh inst fix159 900 &
(sleep 3; ./shotloop.sh fix159 20) &
for i in $(seq 1 170); do sleep 5; grep -aq "^fix: DONE" fix159.log 2>/dev/null && break; done
sleep 20; ./killqemu.sh; wait
grep -a "^fix:" fix159.log | tail -8 >> q169.status
MSTICK=stick_m27trip.img ./diagboot2.sh boot186
echo CHAINDONE >> q169.status
