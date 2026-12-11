#!/bin/sh
# fix97: fix95's payload with bsstest and gptest (a deliberate user #GP) run right after m27diag starts,
# before its periodic loop and before the aot user test (fix96's t1/t2 slots ran too late). Answers whether every user #GP freezes the VM (bad IDT gate target seen in
# boot180/181) or only the one in the aot Dock path. revert: fix95's m27diag.sh.
MP=$1; W=$(dirname $0)
/bin/mkdir -p $MP/usr/local/lib
/bin/cp $W/bsstest $MP/usr/local/bin/bsstest && /bin/cp $W/bsstest.dylib $MP/usr/local/lib/bsstest.dylib && /bin/chmod 755 $MP/usr/local/bin/bsstest $MP/usr/local/lib/bsstest.dylib && echo "bsstest installed"
/bin/cp $W/gptest $MP/usr/local/bin/gptest && /bin/chmod 755 $MP/usr/local/bin/gptest
/bin/cp $W/m27diag.sh $MP/usr/local/bin/m27diag.sh && echo "m27diag.sh installed"
/bin/sync
