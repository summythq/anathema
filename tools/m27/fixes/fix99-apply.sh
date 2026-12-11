#!/bin/sh
# fix99: lwcrtest checks the guest's answer to AMFI's launch-constraint match (__mac_syscall("AMFI", 0x66)), which
# 27's libxpc asserts on when building XPC peer requirements (aot Dock died there). The answer itself comes from
# the stick's xmark.bin (debian/xmark-add-amficm.py). m27diag runs lwcrtest at start instead of bsstest2.
# revert: fix98's m27diag.sh; remove /usr/local/bin/lwcrtest.
MP=$1; W=$(dirname $0)
/bin/cp $W/lwcrtest $MP/usr/local/bin/lwcrtest && /bin/chmod 755 $MP/usr/local/bin/lwcrtest && echo "lwcrtest installed"
/bin/cp $W/m27diag.sh $MP/usr/local/bin/m27diag.sh && echo "m27diag.sh installed"
/bin/sync
