#!/bin/bash
# fix90 (dscbase + 10 s diag ticks), then a diag boot with the extended freeze capture
cd ~/m27
while pgrep -f "^qemu-system-x86_64 " >/dev/null; do sleep 5; done
: > chain158.status
INST=fix90.img ./run.sh inst fix149 900 &
(sleep 3; ./shotloop.sh fix149 20) &
for i in $(seq 1 170); do sleep 5; grep -aq "^fix: DONE" fix149.log 2>/dev/null && break; done
sleep 20; ./killqemu.sh; wait
grep -a "^fix:" fix149.log | tail -8 >> chain158.status
while pgrep -f "^qemu-system-x86_64 " >/dev/null; do sleep 5; done
./diagboot2.sh boot176
echo CHAINDONE >> chain158.status
