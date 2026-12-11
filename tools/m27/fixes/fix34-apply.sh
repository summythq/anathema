#!/bin/sh
MP=$1; W=$(dirname $0)
/bin/cp $W/m27diag.sh $MP/usr/local/bin/m27diag.sh && echo "m27diag updated"; /bin/sync
