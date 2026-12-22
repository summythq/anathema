#!/bin/sh
# g4probe.sh SECONDS [ENV=VALUE ...]: T2-G4 frame-rate probe, run as root in the guest (adb). Starts mtlwin in the
# console user's GUI session with the given environment (MTLWIN_* switches, see mtlwin.m) and, every 0.5 s, prints
# WindowServer's and mtlwin's accumulated CPU time and the IOSurface object count, so a change in frame rate can be
# lined up with what WindowServer does at that moment. mtlwin's own lines (MTLWIN_TRACE=0.5) come at the end.
set -u
secs=${1:-10}
shift
here=$(cd "$(dirname "$0")" && pwd)
user=$(stat -f %Su /dev/console)
uid=$(id -u "$user")
out=/var/tmp/metalt1/g4.$$.out
ws=$(pgrep -x WindowServer | head -1)
launchctl asuser "$uid" sudo -u "$user" env ANATHEMA_METAL=1 MTLWIN_TRACE=0.5 "$@" "$here/mtlwin" --seconds "$secs" >"$out" 2>&1 &
sleep 0.3
app=$(pgrep -n mtlwin)
n=0
while kill -0 "$app" 2>/dev/null; do
	wst=$(ps -o time= -p "$ws" | tr -d ' ')
	apt=$(ps -o time= -p "$app" 2>/dev/null | tr -d ' ')
	ios=$(ioclasscount IOSurface 2>/dev/null | awk '{print $NF}')
	echo "probe $n: WindowServer cpu $wst, mtlwin cpu $apt, IOSurface objects $ios"
	n=$((n + 1))
	sleep 0.5
done
cat "$out"
rm -f "$out"
