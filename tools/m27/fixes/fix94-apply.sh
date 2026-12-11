#!/bin/sh
# fix94: test the #GP path. boot179 (tripwire kernel) froze when a user thread in libunwind did `call *%rax` with a
# non-canonical rax (0x0020019008070c10, an unrebased chained-fixup-looking value) -> #GP(0) on IST1 -> the CPU's
# fetch at the gate target dblmap+0xa2dc00 faulted. gptest does the same call on purpose after login (t25).
# revert: remove /usr/local/bin/gptest; fix93's m27diag.sh.
MP=$1; W=$(dirname $0)
/bin/cp $W/gptest $MP/usr/local/bin/gptest && /bin/chmod 755 $MP/usr/local/bin/gptest && echo "gptest installed"
/bin/cp $W/m27diag.sh $MP/usr/local/bin/m27diag.sh && echo "m27diag.sh installed"
/bin/sync
