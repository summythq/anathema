#!/bin/bash
# fix101 (read-only listing of what the aot21/aot22 inst passes wrote), no boot
cd ~/m27
while pgrep -f "^qemu-system-x86_64 " >/dev/null; do sleep 10; done
: > q173.status
INST=fix101.img ./run.sh inst fix162 900 &
for i in $(seq 1 170); do sleep 5; grep -aq "^fix: DONE" fix162.log 2>/dev/null && break; done
sleep 10; ./killqemu.sh; wait
grep -a "^fix:" fix162.log >> q173.status
echo CHAINDONE >> q173.status
