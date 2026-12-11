#!/bin/sh
# fix92: diag only. boot177: after autologin loginwindow launches 27's UserAccountUpdater (first login, removal
# count 2) and waits in wait4 for it; Dock/Finder are launched only after it returns, and it never does. Log
# UserAccountUpdater and sample it to see what it blocks on. revert: fix91's m27diag.sh.
MP=$1; W=$(dirname $0)
/bin/cp $W/m27diag.sh $MP/usr/local/bin/m27diag.sh && echo "m27diag.sh installed"
/bin/sync
