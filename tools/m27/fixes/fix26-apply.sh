#!/bin/sh
MP=$1; W=$(dirname $0)
for f in lwA lwB m27diag.sh; do /bin/cp $W/$f $MP/usr/local/bin/$f && /bin/chmod 755 $MP/usr/local/bin/$f && /usr/sbin/chown root:wheel $MP/usr/local/bin/$f; done; echo "lwA lwB m27diag in place"; /bin/sync
