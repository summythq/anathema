#!/bin/sh
# fix273h: swap 6 Tahoe stand-ins for their m27aot builds. Stand-ins are kept as X.tahoe-standin.
# revert: revert.sh in this payload (or mv X.tahoe-standin X for each path in list).
MP=$1; W=$(dirname $0); /bin/mkdir -p $MP/usr/local/aot
ok=0; miss=0
while IFS='	' read -r R F; do
	D="$MP/$R"
	if [ ! -f "$D" ] && [ ! -f "$D.tahoe-standin" ]; then echo "missing $R"; miss=$((miss+1)); continue; fi
	[ -f "$D.tahoe-standin" ] || /bin/mv "$D" "$D.tahoe-standin"
	M=$(/usr/bin/stat -f %Lp "$D.tahoe-standin"); O=$(/usr/bin/stat -f %u:%g "$D.tahoe-standin")
	/bin/cp "$W/bin/$F" "$D.aotnew" && /bin/chmod $M "$D.aotnew" && /usr/sbin/chown $O "$D.aotnew" && /bin/mv -f "$D.aotnew" "$D" && ok=$((ok+1))
done < $W/list
echo "swapped $ok, missing $miss"
[ -f $W/add ] && while IFS='	' read -r R F; do D="$MP/$R"
	if [ -e "$D" ] && [ ! -f "$D.aotadded" ]; then echo "exists, not added: $R"; continue; fi
	/bin/mkdir -p "$(dirname "$D")" && /bin/cp "$W/bin/$F" "$D" && /bin/chmod 755 "$D" && /usr/sbin/chown 0:0 "$D" && : > "$D.aotadded" && echo "added $R"
done < $W/add
[ -f $W/unswap ] && while IFS= read -r R; do D="$MP/$R"; [ -f "$D.tahoe-standin" ] && /bin/mv -f "$D.tahoe-standin" "$D" && echo "kept stand-in $R" && /usr/bin/sed -i '' "\#^$R	#d" $MP/usr/local/aot/list.* ; done < $W/unswap
[ -f $W/aottest.sh ] && /bin/cp $W/aottest.sh $MP/usr/local/aot/aottest.sh && /bin/chmod 755 $MP/usr/local/aot/aottest.sh
/bin/cp $W/list $MP/usr/local/aot/list.fix273h
/bin/rm -f $MP/tmp/m27aot.log $MP/private/tmp/m27aot.log $MP/usr/local/aot/watch.* $MP/usr/local/aot/trace.*
echo "fix273h installed"
/bin/sync
