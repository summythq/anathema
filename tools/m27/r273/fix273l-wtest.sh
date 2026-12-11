#!/bin/sh
# m27 27.3: WallpaperAgent runs (no sandbox) but draws no window. Sample it, dump its log and the aot runtime log.
L=/var/tmp/m27diag.log
for i in $(/usr/bin/jot 60); do /usr/bin/pgrep -x WallpaperAgent > /dev/null && break; /bin/sleep 5; done
/bin/sleep 75
P=$(/usr/bin/pgrep -x WallpaperAgent | /usr/bin/head -1)
echo "wt === WallpaperAgent pid=$P at $(/bin/date +%T)" >> $L
if [ -n "$P" ]; then
	/usr/bin/sample $P 3 -mayDie -file /tmp/wa.sample > /dev/null 2>&1
	/usr/bin/sed -n "/^Call graph:/,/^Total number in stack/p" /tmp/wa.sample | /usr/bin/head -400 | /usr/bin/cut -c1-220 | /usr/bin/sed "s/^/wt sm /" >> $L
fi
for f in /tmp/m27aot.log /private/tmp/m27aot.log; do [ -f $f ] && { echo "wt aotlog $f" >> $L; /usr/bin/tail -60 $f | /usr/bin/cut -c1-250 | /usr/bin/sed 's/^/wt aot /' >> $L; break; }; done
/usr/bin/log show --last 6m --info --debug --style compact --predicate 'process == "WallpaperAgent" OR (process == "Dock" AND (category CONTAINS[c] "wallpaper" OR subsystem CONTAINS[c] "wallpaper")) OR (process == "WindowServer" AND eventMessage CONTAINS[c] "wallpaper")' 2>&1 | /usr/bin/grep -v -E "libsystem_info|Retrieve User" | /usr/bin/tail -150 | /usr/bin/cut -c1-260 | /usr/bin/sed 's/^/wt log /' >> $L
/bin/launchctl print gui/501/com.apple.wallpaper.agent 2>&1 | /usr/bin/grep -a -i -E "exit|reason|state|runs|pid" | /usr/bin/sed 's/^/wt lc /' >> $L
echo "wt === done" >> $L
