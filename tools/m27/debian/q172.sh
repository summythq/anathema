#!/bin/bash
# fix100 (diag that samples loginwindow and every lsd, lists root files changed since 2026-12-04), then a chain155 diag boot
# (boot189, default stick, SMP=1). Since aot23 loginwindow blocks in _LSOpenApplicationURL waiting on lsd.
cd ~/m27
while pgrep -f "^qemu-system-x86_64 " >/dev/null; do sleep 10; done
: > q172.status
INST=fix100.img ./run.sh inst fix161 900 &
(sleep 3; ./shotloop.sh fix161 20) &
for i in $(seq 1 170); do sleep 5; grep -aq "^fix: DONE" fix161.log 2>/dev/null && break; done
sleep 20; ./killqemu.sh; wait
grep -a -E "^(fix|new|ls|lsd):" fix161.log | tail -100 >> q172.status
./chain155.sh boot189
echo CHAINDONE >> q172.status
