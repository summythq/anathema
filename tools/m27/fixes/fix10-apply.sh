#!/bin/sh
MP=$1
/bin/cp "$(dirname $0)/m27diag.sh" $MP/usr/local/bin/m27diag.sh && /bin/chmod 755 $MP/usr/local/bin/m27diag.sh && echo "m27diag updated"
