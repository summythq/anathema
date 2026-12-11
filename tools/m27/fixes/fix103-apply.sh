#!/bin/sh
# fix103: short m27diag (16 rounds): raw launchd exit lines, top exiting services and a coreaudiod sample at t6.
MP=$1; W=$(dirname $0)
/bin/cp $W/m27diag.sh $MP/usr/local/bin/m27diag.sh && echo "m27diag.sh installed"
/bin/sync
