#!/bin/bash
# fix103 (short diag: raw launchd exit lines, top exiting services, coreaudiod sample), then a chain155 diag boot (boot191).
# boot190: launchd at ~50% cpu with ~270 exit(1) service exits in 30 min; coreaudiod at ~25%.
cd ~/m27
while pgrep -f "^qemu-system-x86_64 " >/dev/null; do sleep 10; done
: > q175.status
INST=fix103.img ./run.sh inst fix164 900 &
(sleep 3; ./shotloop.sh fix164 20) &
for i in $(seq 1 170); do sleep 5; grep -aq "^fix: DONE" fix164.log 2>/dev/null && break; done
sleep 20; ./killqemu.sh; wait
grep -a -E "^(fix|new|ls|lsd):" fix164.log | tail -100 >> q175.status
./chain155.sh boot191
echo CHAINDONE >> q175.status
