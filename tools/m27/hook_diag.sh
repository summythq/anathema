#!/bin/sh
# Tahoe recovery root hook (/usr/local/bin/diag.sh): if a disk carries an INST script in its first MiB, run it.
# Otherwise behave like the old diag (bluetoothd out, one WindowServer restart).
exec > /dev/console 2>&1
echo "hook: up"
i=0
while [ $i -lt 40 ]; do
	for d in /dev/disk[0-9] /dev/disk[0-9][0-9]; do
		[ -e "$d" ] || continue
		/bin/dd if="$d" bs=1m count=1 of=/tmp/inst.sh 2>/dev/null || continue
		if [ "$(/usr/bin/head -c 20 /tmp/inst.sh | /usr/bin/sed -n 2p)" = "#INST-M27" ]; then
			echo "hook: INST on $d"
			exec /bin/sh /tmp/inst.sh "$d"
		fi
	done
	/bin/sleep 3
	i=$((i + 1))
done
echo "hook: no INST disk"
/bin/sleep 30
/bin/launchctl bootout system/com.apple.bluetoothd
/bin/sleep 5
/bin/launchctl kickstart -k system/com.apple.WindowServer
