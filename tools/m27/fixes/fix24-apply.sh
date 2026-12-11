#!/bin/sh
MP=$1; W=$(dirname $0); T=$MP/System/Library/CoreServices/loginwindow.app/Contents/MacOS/loginwindow
[ -f "$T.binsig" ] || /bin/cp -p "$T" "$T.binsig"
/bin/cp $W/loginwindow "$T" && /bin/chmod 755 "$T" && /usr/sbin/chown root:wheel "$T" && echo "loginwindow re-signed (com.apple.loginwindow + entitlements)"
/bin/cp $W/m27diag.sh $MP/usr/local/bin/m27diag.sh && /bin/chmod 755 $MP/usr/local/bin/m27diag.sh && echo "m27diag updated"
/bin/sync
