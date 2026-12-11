#!/bin/bash
# fix89 (autologin + login diag), then a diag boot with freeze capture
cd ~/m27
while pgrep -f "^qemu-system-x86_64 " >/dev/null; do sleep 5; done
: > chain157.status
INST=fix.img ./run.sh inst fix148 900 &
(sleep 3; ./shotloop.sh fix148 20) &
for i in $(seq 1 170); do sleep 5; grep -aq "^fix: DONE" fix148.log 2>/dev/null && break; done
sleep 20; ./killqemu.sh; wait
grep -a "^fix:" fix148.log | tail -12 >> chain157.status
./chain155.sh boot175
echo CHAINDONE >> chain157.status
