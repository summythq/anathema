#!/bin/sh
# diag only (fix79): same as fix78, but m27diag survives console revoke (reopens /dev/console per line, ignores HUP).
# owner registers fine (result 0), but SecurityAgent returns "attempting login for user: nil" about a second in,
# loginwindow takes a direct exit and WindowServer restarts the session. Keeps fix72 autologin + fix75.
MP=$1; W=$(dirname $0)
/bin/cp $W/m27diag.sh $MP/usr/local/bin/m27diag.sh
/bin/sync
