#!/bin/sh
# fix98: bsstest2 = bsstest plus a 1 MiB r-x __XTEXT segment (0x5a bytes) right after __DATA in the file, laid out
# like the aot Dock6 (XTEXT fileoff = DATA fileoff+filesize, vmaddr = DATA vmaddr+vmsize). Dock6's bss read XTEXT file
# bytes; plain bsstest (LINKEDIT after DATA) read clean. Runs at diag start; gptest removed (any user #GP freezes the VM).
# revert: fix97.
MP=$1; W=$(dirname $0)
/bin/mkdir -p $MP/usr/local/lib
/bin/cp $W/bsstest $MP/usr/local/bin/bsstest && /bin/cp $W/bsstest.dylib $MP/usr/local/lib/bsstest.dylib && /bin/chmod 755 $MP/usr/local/bin/bsstest $MP/usr/local/lib/bsstest.dylib && echo "bsstest installed"
/bin/cp $W/bsstest2 $MP/usr/local/bin/bsstest2 && /bin/chmod 755 $MP/usr/local/bin/bsstest2 && echo "bsstest2 installed"
/bin/cp $W/m27diag.sh $MP/usr/local/bin/m27diag.sh && echo "m27diag.sh installed"
/bin/sync
