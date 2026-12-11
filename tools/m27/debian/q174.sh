#!/bin/bash
# fix102 (diag adds ps by cpu time, mds state, launchd exit counts), then a chain155 diag boot (boot190, default stick, SMP=1).
# boot189: lsd blocks in an MDQuery during its database rebuild; launchd at 55% and coreaudiod at 24% cpu.
cd ~/m27
while pgrep -f "^qemu-system-x86_64 " >/dev/null; do sleep 10; done
: > q174.status
INST=fix102.img ./run.sh inst fix163 900 &
(sleep 3; ./shotloop.sh fix163 20) &
for i in $(seq 1 170); do sleep 5; grep -aq "^fix: DONE" fix163.log 2>/dev/null && break; done
sleep 20; ./killqemu.sh; wait
grep -a -E "^(fix|new|ls|lsd):" fix163.log | tail -100 >> q174.status
./chain155.sh boot190
echo CHAINDONE >> q174.status
