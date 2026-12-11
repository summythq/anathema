#!/bin/bash
# fix105 (MiniBuddyLaunch = false for loginwindow), fix pass only; aot36 then boots with it.
cd ~/m27
while pgrep -f "^qemu-system-x86_64 " >/dev/null; do sleep 10; done
: > q177.status
INST=fix105.img ./run.sh inst fix166 900 &
for i in $(seq 1 170); do sleep 5; grep -aq "^fix: DONE" fix166.log 2>/dev/null && break; done
sleep 10; ./killqemu.sh; wait
grep -a "^fix:" fix166.log >> q177.status
echo CHAINDONE >> q177.status
