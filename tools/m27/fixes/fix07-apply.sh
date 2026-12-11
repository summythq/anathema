#!/bin/sh
MP=$1
for d in LaunchDaemons LaunchAgents; do
	for f in $MP/System/Library/$d/com.apple.mediaremoted*.plist $MP/System/Library/$d/com.apple.mediaremoteagent*.plist; do
		[ -f "$f" ] && /bin/mv "$f" "$f.off" && echo "off $(basename $f)"
	done
done
/bin/cp "$(dirname $0)/m27diag.sh" $MP/usr/local/bin/m27diag.sh && echo "m27diag updated"
