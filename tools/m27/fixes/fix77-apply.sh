#!/bin/sh
# diag only: step-by-step progress after the SecurityAgent fix (fix75), autologin from fix72 still on
MP=$1; W=$(dirname $0)
/bin/cp $W/m27diag.sh $MP/usr/local/bin/m27diag.sh
/bin/sync
