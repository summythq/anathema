#!/bin/bash
# fix104 (BTAudioHALPlugin moved out, short diag), then a chain155 diag boot (boot192): does the session come up?
# boot191: coreaudiod spins in BTAudioHALPlugin re-looking-up a bluetooth service; launchd ~50% cpu serving it.
cd ~/m27
while pgrep -f "^qemu-system-x86_64 " >/dev/null; do sleep 10; done
: > q176.status
INST=fix104.img ./run.sh inst fix165 900 &
(sleep 3; ./shotloop.sh fix165 20) &
for i in $(seq 1 170); do sleep 5; grep -aq "^fix: DONE" fix165.log 2>/dev/null && break; done
sleep 20; ./killqemu.sh; wait
grep -a -E "^(fix|new|ls|lsd):" fix165.log | tail -100 >> q176.status
./chain155.sh boot192
echo CHAINDONE >> q176.status
