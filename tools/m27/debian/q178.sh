#!/bin/bash
# fix106 (winlist + user screencapture + WindowServer log at t9/t15), then a chain155 diag boot (boot193).
# aot36: recompiled Dock/Finder/SUIS up, but the screen goes black at launchWorkspace and stays black.
cd ~/m27
while pgrep -f "^qemu-system-x86_64 " >/dev/null; do sleep 10; done
: > q178.status
INST=fix106.img ./run.sh inst fix167 900 &
(sleep 3; ./shotloop.sh fix167 20) &
for i in $(seq 1 170); do sleep 5; grep -aq "^fix: DONE" fix167.log 2>/dev/null && break; done
sleep 20; ./killqemu.sh; wait
grep -a -E "^(fix|new|ls|lsd):" fix167.log | tail -100 >> q178.status
./chain155.sh boot193
for k in 0 1; do dd if=diag.img bs=1M skip=$((8 + 4*k)) count=4 2>/dev/null > /tmp/q178png; if head -c 6 /tmp/q178png | grep -q M27PNG; then n=$(head -c 19 /tmp/q178png | tail -c 12); tail -c +21 /tmp/q178png | head -c $((10#$n)) > shots/boot193_user$k.png; echo "png$k $n" >> q178.status; fi; done
echo CHAINDONE >> q178.status
