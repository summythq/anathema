#!/bin/sh
# fix106 (diag only): aot36 ends with a black screen (no cursor) from loginwindow's launchWorkspace on. m27diag runs
# winlist (CGWindowListCopyWindowInfo + display + session state) as root and as the user at t9 and t15, a user
# screencapture written raw to the diag disk at 8 MiB / 12 MiB ("M27PNG <size>" header), and WindowServer's log.
MP=$1; W=$(dirname $0)
/bin/cp $W/winlist $MP/usr/local/bin/winlist && /bin/chmod 755 $MP/usr/local/bin/winlist && echo "winlist installed"
/bin/cp $W/m27diag.sh $MP/usr/local/bin/m27diag.sh && echo "m27diag.sh installed"
/bin/sync
