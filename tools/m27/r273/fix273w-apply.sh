#!/bin/sh
# fix273w: replace the one-shot probe with fix273w-wtest.sh (no exccatch tccd step, every step under a timeout)
MP=$1; W=$(dirname $0)
/bin/cp $W/wtest.sh $MP/usr/local/aot/wtest.sh && /bin/chmod 755 $MP/usr/local/aot/wtest.sh && /usr/sbin/chown 0:0 $MP/usr/local/aot/wtest.sh
/bin/ls -l $MP/Library/LaunchDaemons/m27.wtest.plist $MP/usr/local/aot/wtest.sh $MP/usr/local/aot/cs.pl
echo "fix273w done"
/bin/sync
