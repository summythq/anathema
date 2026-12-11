#!/bin/bash
# fix97 (gptest at diag start), then boot183 on the tripwire stick. Named q166 so chainaot* queue checks do not wait on it.
cd ~/m27
while ! grep -q CHAINDONE chainaot8.status 2>/dev/null; do sleep 20; done; while pgrep -f "^qemu-system-x86_64 " >/dev/null; do sleep 10; done
: > q166.status
INST=fix97.img ./run.sh inst fix156 900 &
(sleep 3; ./shotloop.sh fix156 20) &
for i in $(seq 1 170); do sleep 5; grep -aq "^fix: DONE" fix156.log 2>/dev/null && break; done
sleep 20; ./killqemu.sh; wait
grep -a "^fix:" fix156.log | tail -8 >> q166.status
MSTICK=stick_m27trip.img ./diagboot2.sh boot183
echo CHAINDONE >> q166.status
