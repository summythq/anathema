#!/bin/sh
MP=$1
D=$(dirname $0)
/bin/cp $D/iogdiagnose $MP/usr/local/bin/iogdiagnose && /bin/chmod 755 $MP/usr/local/bin/iogdiagnose
/bin/cp $D/m27diag.sh $MP/usr/local/bin/m27diag.sh && echo "iogdiagnose + m27diag in place"
