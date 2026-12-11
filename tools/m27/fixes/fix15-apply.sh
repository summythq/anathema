#!/bin/sh
MP=$1
D=$(dirname $0)
/bin/cp $D/fbopen $MP/usr/local/bin/fbopen && /bin/chmod 755 $MP/usr/local/bin/fbopen
/bin/cp $D/m27diag.sh $MP/usr/local/bin/m27diag.sh && echo "fbopen + m27diag in place"
