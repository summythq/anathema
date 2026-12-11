#!/bin/bash
# fix95 (bsstest + gptest), then boot181 on the tripwire stick
cd ~/m27
while pgrep -f "^qemu-system-x86_64 " >/dev/null; do sleep 5; done
: > chain164.status
INST=fix95.img ./run.sh inst fix154 900 &
(sleep 3; ./shotloop.sh fix154 20) &
for i in $(seq 1 170); do sleep 5; grep -aq "^fix: DONE" fix154.log 2>/dev/null && break; done
sleep 20; ./killqemu.sh; wait
grep -a "^fix:" fix154.log | tail -8 >> chain164.status
MSTICK=stick_m27trip.img ./diagboot2.sh boot181
echo CHAINDONE >> chain164.status
