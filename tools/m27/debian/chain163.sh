#!/bin/bash
# fix94 (gptest), then boot180 on the tripwire stick
cd ~/m27
while pgrep -f "^qemu-system-x86_64 |chainaot" >/dev/null; do sleep 5; done
: > chain163.status
INST=fix94.img ./run.sh inst fix153 900 &
(sleep 3; ./shotloop.sh fix153 20) &
for i in $(seq 1 170); do sleep 5; grep -aq "^fix: DONE" fix153.log 2>/dev/null && break; done
sleep 20; ./killqemu.sh; wait
grep -a "^fix:" fix153.log | tail -8 >> chain163.status
MSTICK=stick_m27trip.img ./diagboot2.sh boot180
echo CHAINDONE >> chain163.status
