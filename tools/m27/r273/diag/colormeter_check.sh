#!/bin/sh
# Digital Color Meter must show the screen's colors without taking the window server down (cache patch fix273hf,
# ../pipeline/gen_cache.py). It asks for an extended range capture, which only matters where the window server copies the
# screen by processor: run this on a PC or VM without a graphics driver.
# usage, as root on the installed system with somebody logged in: sh colormeter_check.sh
# It logs that person out again if the check fails.
u=$(stat -f %Su /dev/console)
[ "$u" != root ] || { echo "FAIL: nobody is logged in"; exit 1; }
before=$(pgrep -x WindowServer)
launchctl asuser "$(id -u "$u")" sudo -u "$u" open -n "/System/Applications/Utilities/Digital Color Meter.app"
sleep "${1:-30}"
after=$(pgrep -x WindowServer)
[ "$before" = "$after" ] || { echo "FAIL: the window server restarted ($before -> $after)"; exit 1; }
pgrep -x "Digital Color Meter" > /dev/null || { echo "FAIL: Digital Color Meter is not running"; exit 1; }
echo "PASS: Digital Color Meter is running and the window server kept running ($after)"
