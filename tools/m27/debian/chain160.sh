#!/bin/bash
# fix92 (UserAccountUpdater log + sample), then a diag boot with the extended freeze capture
cd ~/m27
while pgrep -f "^qemu-system-x86_64 " >/dev/null || pgrep -f chainaot >/dev/null; do sleep 5; done
: > chain160.status
INST=fix92.img ./run.sh inst fix151 900 &
(sleep 3; ./shotloop.sh fix151 20) &
for i in $(seq 1 170); do sleep 5; grep -aq "^fix: DONE" fix151.log 2>/dev/null && break; done
sleep 20; ./killqemu.sh; wait
grep -a "^fix:" fix151.log | tail -8 >> chain160.status
while pgrep -f "^qemu-system-x86_64 " >/dev/null || pgrep -f chainaot >/dev/null; do sleep 5; done
./diagboot2.sh boot178
echo CHAINDONE >> chain160.status
