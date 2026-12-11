#!/bin/sh
MP=$1; W=$(dirname $0)
for f in h0 h1 h2 lwG lwH m27diag.sh; do /bin/cp $W/$f $MP/usr/local/bin/$f && /bin/chmod 755 $MP/usr/local/bin/$f && /usr/sbin/chown root:wheel $MP/usr/local/bin/$f; done; echo "variants in place"; /bin/sync
