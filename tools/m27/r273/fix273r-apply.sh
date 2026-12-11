#!/bin/sh
# fix273r: read-only, dump the m27aot trap log and the wallpaper agent's traces from the last boot
MP=$1
for f in $MP/private/tmp/m27aot.log $MP/private/var/tmp/m27aot.log; do
	[ -f "$f" ] || continue
	echo "aotlog: $f $(/usr/bin/wc -c < $f) bytes"
	/usr/bin/grep -a -c "" $f | /usr/bin/sed 's/^/aotlog: lines /'
	/usr/bin/grep -a -n -i -E "wallpaper" $f | /usr/bin/head -60 | /usr/bin/cut -c1-300 | /usr/bin/sed 's/^/aotlog: /'
	echo "aotlog: --- tail"
	/usr/bin/tail -60 $f | /usr/bin/cut -c1-300 | /usr/bin/sed 's/^/aotlog: /'
done
/bin/ls -la $MP/private/tmp | /usr/bin/head -40 | /usr/bin/sed 's/^/aotlog: tmp /'
echo "fix273r done"
