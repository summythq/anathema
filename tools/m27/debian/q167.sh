#!/bin/bash
# fix97 again, then boot184 with the gdbstub tracer (diagboot3). Waits for chainaot8b.
cd ~/m27
while ! grep -q CHAINDONE chainaot8b.status 2>/dev/null; do sleep 20; done; while pgrep -f "^qemu-system-x86_64 " >/dev/null; do sleep 10; done
: > q167.status
INST=fix97.img ./run.sh inst fix157 900 &
(sleep 3; ./shotloop.sh fix157 20) &
for i in $(seq 1 170); do sleep 5; grep -aq "^fix: DONE" fix157.log 2>/dev/null && break; done
sleep 20; ./killqemu.sh; wait
grep -a "^fix:" fix157.log | tail -8 >> q167.status
MSTICK=stick_m27trip.img ./diagboot3.sh boot184
echo CHAINDONE >> q167.status
