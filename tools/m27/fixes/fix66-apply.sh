#!/bin/sh
# diag only: what the Installer app and loginwindow wait on now that WindowServer composites
MP=$1; W=$(dirname $0)
/bin/cp $W/m27diag.sh $MP/usr/local/bin/m27diag.sh
/bin/sync
