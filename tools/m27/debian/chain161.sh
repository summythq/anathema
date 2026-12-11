#!/bin/bash
# boot178: fix92 diag (already applied by chain160) on the tripwire kernel stick (stick_m27trip.img: the trampoline
# halts with cli;hlt when entered from kernel mode with a user GS base, so the first fault frame survives)
cd ~/m27
while pgrep -f "^qemu-system-x86_64 " >/dev/null; do sleep 5; done
: > chain161.status
MSTICK=stick_m27trip.img ./diagboot2.sh boot178
echo CHAINDONE >> chain161.status
