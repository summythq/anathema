#!/bin/sh
# fix102: m27diag adds ps by cpu time, mds state and launchd exit counts to the loginwindow/lsd samples (t8, t20).
MP=$1; W=$(dirname $0)
/bin/cp $W/m27diag.sh $MP/usr/local/bin/m27diag.sh && echo "m27diag.sh installed"
/bin/sync
