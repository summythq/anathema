#!/bin/bash
# shotloop.sh TAG [secs]: while a VM runs, screendump through the monitor socket every secs into shots/TAG/NNN.png,
# keeping only frames that differ from the last one
cd ~/m27; TAG=$1; N=${2:-15}; D=shots/$TAG; mkdir -p $D; i=0; last=""
sleep 5
while pgrep -f "^qemu-system-x86_64 " >/dev/null; do
  echo "screendump /tmp/sl_$TAG.ppm" | socat - UNIX-CONNECT:$HOME/m27/mon.sock >/dev/null 2>&1
  sleep 1
  if [ -s /tmp/sl_$TAG.ppm ]; then
    h=$(md5sum < /tmp/sl_$TAG.ppm | cut -c1-32)
    if [ "$h" != "$last" ]; then pnmtopng /tmp/sl_$TAG.ppm > $D/$(printf %03d $i)_$(date +%H%M%S).png 2>/dev/null; last=$h; i=$((i+1)); fi
  fi
  sleep $N
done
