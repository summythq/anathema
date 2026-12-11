#!/bin/sh
# diag only: authd/authorizationhost around loginwindow's autologin. After fix74 (entitled logind) the session
# owner registers fine (result 0), but SecurityAgent returns "attempting login for user: nil" about a second in,
# loginwindow takes a direct exit and WindowServer restarts the session. Keeps fix72 autologin + fix75.
MP=$1; W=$(dirname $0)
/bin/cp $W/m27diag.sh $MP/usr/local/bin/m27diag.sh
/bin/sync
