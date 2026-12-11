#!/bin/bash
# fix93 (ScreenTimeUAU moved aside), then boot179 on the tripwire stick
cd ~/m27
while pgrep -f "^qemu-system-x86_64 |chainaot" >/dev/null; do sleep 5; done
: > chain162.status
INST=fix93.img ./run.sh inst fix152 900 &
(sleep 3; ./shotloop.sh fix152 20) &
for i in $(seq 1 170); do sleep 5; grep -aq "^fix: DONE" fix152.log 2>/dev/null && break; done
sleep 20; ./killqemu.sh; wait
grep -a "^fix:" fix152.log | tail -8 >> chain162.status
MSTICK=stick_m27trip.img ./diagboot2.sh boot179
echo CHAINDONE >> chain162.status
