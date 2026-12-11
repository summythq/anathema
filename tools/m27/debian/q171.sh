#!/bin/bash
# fix99 (lwcrtest) again, then boot188 on stick_m27cave.img with the AMFI constraint-match cave moved to 0xc42900
# (boot186/187: at 0xc42700 it overwrote the loader early vm stub and panicked at 0.1 s).
cd ~/m27
while pgrep -f "^qemu-system-x86_64 " >/dev/null; do sleep 10; done
: > q171.status
INST=fix99.img ./run.sh inst fix160 900 &
(sleep 3; ./shotloop.sh fix160 20) &
for i in $(seq 1 170); do sleep 5; grep -aq "^fix: DONE" fix160.log 2>/dev/null && break; done
sleep 20; ./killqemu.sh; wait
grep -a "^fix:" fix160.log | tail -8 >> q171.status
MSTICK=stick_m27cave.img ./diagboot2.sh boot188
echo CHAINDONE >> q171.status
