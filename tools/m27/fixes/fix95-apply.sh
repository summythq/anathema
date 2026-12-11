#!/bin/sh
# fix95: test zero-fill. m27aot saw whole bss pages of an executable's __DATA read the file bytes that follow
# __DATA (vmsize mapped from the file instead of filesize + zero fill). bsstest (exe with 16 KiB __DATA data +
# 256 KiB bss, and the same in a dlopen'd dylib) reports nonzero bss bytes at diag t2. gptest from fix94 stays.
# revert: remove /usr/local/bin/bsstest and /usr/local/lib/bsstest.dylib; fix94's m27diag.sh.
MP=$1; W=$(dirname $0)
/bin/mkdir -p $MP/usr/local/lib
/bin/cp $W/bsstest $MP/usr/local/bin/bsstest && /bin/cp $W/bsstest.dylib $MP/usr/local/lib/bsstest.dylib && /bin/chmod 755 $MP/usr/local/bin/bsstest $MP/usr/local/lib/bsstest.dylib && echo "bsstest installed"
/bin/cp $W/gptest $MP/usr/local/bin/gptest && /bin/chmod 755 $MP/usr/local/bin/gptest
/bin/cp $W/m27diag.sh $MP/usr/local/bin/m27diag.sh && echo "m27diag.sh installed"
/bin/sync
