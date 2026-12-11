#!/bin/sh
# fix90: install dscbase (prints this boot's dyld shared cache base) and a diag that ticks every 10 s, to place
# the post-login kernel fault storm (boot175) in time and map the frozen thread's user return addresses.
# Autologin from fix89 stays. revert: remove /usr/local/bin/dscbase; fix89's m27diag.sh.
MP=$1; W=$(dirname $0)
/bin/cp $W/dscbase $MP/usr/local/bin/dscbase && /bin/chmod 755 $MP/usr/local/bin/dscbase && echo "dscbase installed"
/bin/cp $W/m27diag.sh $MP/usr/local/bin/m27diag.sh && echo "m27diag.sh installed"
/bin/sync
