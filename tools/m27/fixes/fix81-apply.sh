#!/bin/sh
# diag only (fix81): m27diag also keeps its log in /var/tmp/m27diag.log and copies it 1 MiB into a raw disk the
# host attaches for diag boots (diag.img), because console writes stop reaching serial about a minute in.
MP=$1; W=$(dirname $0)
/bin/cp $W/m27diag.sh $MP/usr/local/bin/m27diag.sh
/bin/sync
