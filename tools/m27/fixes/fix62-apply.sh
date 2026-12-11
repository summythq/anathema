#!/bin/sh
# diag: send WindowServer's stdout/stderr to /var/log/ws.err (abort and assert messages go there, not to os_log).
# Keeps fix61's entitled WindowServer. Original plist kept as .plist.orig62; revert: move it back.
MP=$1; W=$(dirname $0)
P="$MP/System/Library/LaunchDaemons/com.apple.WindowServer.plist"
[ -f "$P.orig62" ] || /bin/cp -p "$P" "$P.orig62"
/usr/libexec/PlistBuddy -c "Delete :StandardErrorPath" "$P" 2>/dev/null
/usr/libexec/PlistBuddy -c "Delete :StandardOutPath" "$P" 2>/dev/null
/usr/libexec/PlistBuddy -c "Add :StandardErrorPath string /var/log/ws.err" -c "Add :StandardOutPath string /var/log/ws.err" "$P" && echo "WindowServer stderr -> /var/log/ws.err"
/usr/libexec/PlistBuddy -c "Print :StandardErrorPath" "$P"
/bin/cp $W/m27diag.sh $MP/usr/local/bin/m27diag.sh
/bin/sync
