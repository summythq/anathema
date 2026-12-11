#!/bin/bash
# fix91 (loginwindow log + sample), then a diag boot with the extended freeze capture
cd ~/m27
while pgrep -f "^qemu-system-x86_64 " >/dev/null || pgrep -f chainaot >/dev/null; do sleep 5; done
: > chain159.status
INST=fix91.img ./run.sh inst fix150 900 &
(sleep 3; ./shotloop.sh fix150 20) &
for i in $(seq 1 170); do sleep 5; grep -aq "^fix: DONE" fix150.log 2>/dev/null && break; done
sleep 20; ./killqemu.sh; wait
grep -a "^fix:" fix150.log | tail -8 >> chain159.status
while pgrep -f "^qemu-system-x86_64 " >/dev/null || pgrep -f chainaot >/dev/null; do sleep 5; done
./diagboot2.sh boot177
echo CHAINDONE >> chain159.status
