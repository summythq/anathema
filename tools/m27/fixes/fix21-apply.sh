#!/bin/sh
MP=$1; W=$(dirname $0); T=$MP/System/Library/PrivateFrameworks/SkyLight.framework/Versions/A/Resources/WindowServer
[ -f "$T.tahoe-orig" ] || /bin/cp -p "$T" "$T.tahoe-orig"
/bin/cp $W/WindowServer "$T" && /bin/chmod 755 "$T" && /usr/sbin/chown root:wheel "$T" && echo "WindowServer stand-in patched (27 BKTouch services)"
/bin/cp $W/m27diag.sh $MP/usr/local/bin/m27diag.sh && /bin/chmod 755 $MP/usr/local/bin/m27diag.sh && echo "m27diag updated"
/bin/sync
