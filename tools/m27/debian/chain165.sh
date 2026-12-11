#!/bin/bash
# fix96 (bsstest + gptest), then boot182 on the tripwire stick
cd ~/m27
while pgrep -f "^qemu-system-x86_64 " >/dev/null; do sleep 5; done
: > chain165.status
INST=fix96.img ./run.sh inst fix155 900 &
(sleep 3; ./shotloop.sh fix155 20) &
for i in $(seq 1 170); do sleep 5; grep -aq "^fix: DONE" fix155.log 2>/dev/null && break; done
sleep 20; ./killqemu.sh; wait
grep -a "^fix:" fix155.log | tail -8 >> chain165.status
MSTICK=stick_m27trip.img ./diagboot2.sh boot182
echo CHAINDONE >> chain165.status
