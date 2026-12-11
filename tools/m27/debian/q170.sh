#!/bin/bash
# boot187: the AMFI cave on its own stick (stick_m27cave.img), gdbstub breakpoints on the cave, on the
# __mac_syscall exit site and on its stack-check failure call, to see why boot186 panicked at 0.1 s.
cd ~/m27
while ! grep -q CHAINDONE chainaot16.status 2>/dev/null; do sleep 20; done; while pgrep -f "^qemu-system-x86_64 " >/dev/null; do sleep 10; done
: > q170.status
MSTICK=stick_m27cave.img ./diagboot4.sh boot187 ffffff8000c42700 ffffff8000abbe6a ffffff8000abc049
echo CHAINDONE >> q170.status
