#!/bin/sh
# bring-up: crashes of system daemons are logged, not turned into kernel panics
MP=$1
n=0
for p in $MP/System/Library/LaunchDaemons/*.plist; do
	if /usr/bin/grep -q _PanicOnCrash "$p"; then
		/usr/bin/plutil -remove _PanicOnCrash "$p" 2>&1 && n=$((n+1))
	fi
done
echo "removed _PanicOnCrash from $n plists"
/usr/bin/grep -l _PanicOnCrash $MP/System/Library/LaunchDaemons/*.plist 2>/dev/null | /usr/bin/head -3
