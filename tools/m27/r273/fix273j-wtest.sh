#!/bin/sh
# m27 27.3: dlopen each library the recompiled WallpaperAgent links, one per process, to find the one that SIGILLs
L=/var/tmp/m27diag.log
P=/System/Library/CoreServices/WallpaperAgent.app/Contents/MacOS/WallpaperAgent
/bin/sleep 40
echo "wt === dlopen at $(/bin/date +%T) perl=$(/usr/bin/file -b /usr/bin/perl | /usr/bin/cut -c1-60)" >> $L
while read -r lib; do
	O=$(/usr/bin/perl -MDynaLoader -e 'alarm 20; my $h = DynaLoader::dl_load_file($ARGV[0], 0); print $h ? "ok" : "err ".DynaLoader::dl_error()' "$lib" 2>&1 </dev/null)
	rc=$?
	[ "$rc" = 0 ] && [ "$O" = ok ] || echo "wt dl rc=$rc $lib $(echo $O | /usr/bin/tr '\n' ' ' | /usr/bin/cut -c1-200)" >> $L
done < /usr/local/aot/wt.libs
echo "wt dlopen end $(/bin/date +%T)" >> $L
M27AOT_LOADONLY=1 /usr/bin/perl -e 'alarm 30; exec @ARGV' $P </dev/null >/dev/null 2>&1; echo "wt agent rc=$?" >> $L
/bin/sleep 2
/usr/bin/log show --last 3m --style compact --predicate 'process == "WallpaperAgent" OR (process == "kernel" AND eventMessage CONTAINS[c] "wallpaper") OR eventMessage CONTAINS[c] "WallpaperAgent"' 2>&1 | /usr/bin/tail -50 | /usr/bin/cut -c1-260 | /usr/bin/sed 's/^/wt log /' >> $L
/bin/launchctl print gui/501/com.apple.wallpaper.agent 2>&1 | /usr/bin/grep -a -i -E "exit|reason|state|runs" | /usr/bin/sed 's/^/wt lc /' >> $L
echo "wt === done" >> $L
