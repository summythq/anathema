#!/bin/bash
# 27.3 export list: x86 cache dylibs + on-disk x86_64 Mach-O in the host system + Rosetta cryptex + Tahoe stand-ins
O=$1; T=$O.tmp; mkdir -p $T
W=~/aiyansclaude-work
dump() { xargs -0 -n 100 -P 8 nm -arch x86_64 -gUj 2>/dev/null | grep -v -e ':$' -e '^$'; }
[ -s $T/cache.txt ] || find $W/x86dsc-26C5056a -type f -print0 | dump > $T/cache.txt
{ find /System /usr /bin /sbin \( -path /System/Volumes -o -path /usr/local \) -prune -o -type f -size +4k -print0
  find /System/Volumes/Preboot/Cryptexes/Rosetta -type f -size +4k -print0; } 2>/dev/null | \
  xargs -0 -n 500 -P 4 file --no-pad -F '|' 2>/dev/null | grep 'x86_64' | cut -d'|' -f1 | tr '\n' '\0' | dump > $T/disk.txt
find $W/m27/tahoe_x86 $W/m27/tahoe_x86b -type f -print0 | dump > $T/tahoe.txt
wc -l $T/*.txt
cat $T/*.txt | LC_ALL=C sort -u > $O
wc -l $O
