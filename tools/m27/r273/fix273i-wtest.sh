#!/bin/sh
# m27 27.3: find what raises SIGILL when the recompiled WallpaperAgent loads (before the aot runtime's constructors)
L=/var/tmp/m27diag.log
P=/System/Library/CoreServices/WallpaperAgent.app/Contents/MacOS/WallpaperAgent
/bin/sleep 40
for mode in loadonly user; do
	echo "wt === $mode at $(/bin/date +%T)" >> $L
	if [ $mode = loadonly ]; then
		DYLD_PRINT_LIBRARIES=1 DYLD_PRINT_INITIALIZERS=1 DYLD_PRINT_SEARCHING=1 M27AOT_LOADONLY=1 /usr/bin/perl -e 'alarm 30; exec @ARGV' $P </dev/null > /var/tmp/wt.$mode 2>&1
	else
		/bin/launchctl asuser 501 /usr/bin/sudo -u anathema DYLD_PRINT_LIBRARIES=1 DYLD_PRINT_INITIALIZERS=1 M27AOT_LOADONLY=1 /usr/bin/perl -e 'alarm 30; exec @ARGV' $P </dev/null > /var/tmp/wt.$mode 2>&1
	fi
	echo "wt rc=$? lines=$(/usr/bin/wc -l < /var/tmp/wt.$mode)" >> $L
	/usr/bin/grep -a -i -E "open\(\) failed|fail|error|not found" /var/tmp/wt.$mode | /usr/bin/head -20 | /usr/bin/cut -c1-250 | /usr/bin/sed 's/^/wt err /' >> $L
	/usr/bin/tail -40 /var/tmp/wt.$mode | /usr/bin/cut -c1-250 | /usr/bin/sed 's/^/wt /' >> $L
done
/usr/bin/sysctl -n machdep.cpu.features machdep.cpu.leaf7_features 2>&1 | /usr/bin/sed 's/^/wt cpu /' >> $L
echo "wt === done" >> $L
