#!/bin/sh
# m27 27.3 wallpaper probe (fix273we, after the fresh WallpaperAgent of fix273wd): catch the wallpaper extensions' SIGILL in place with excwatch
# (they are XPC services launchd spawns for WallpaperAgent, exccatch can't start them).
L=/var/tmp/m27diag.log
echo "wt === excwatch start $(/bin/date +%T)" >> $L
/usr/local/aot/excwatch -t 600 -n 6 ".appex/Contents/MacOS/Wallpaper" 2>&1 | /usr/bin/cut -c1-200 | /usr/bin/sed 's/^/wt xw /' >> $L &
for i in $(/usr/bin/jot 60); do /usr/bin/pgrep -x WallpaperAgent > /dev/null && break; /bin/sleep 5; done
/bin/sleep 120
echo "wt === probe at $(/bin/date +%T)" >> $L
/usr/bin/log show --last 4m --style compact --predicate '(process BEGINSWITH "Wallpaper") OR (subsystem BEGINSWITH "com.apple.wallpaper") OR (subsystem BEGINSWITH "com.apple.extensionkit") OR (process == "launchd" AND eventMessage CONTAINS[c] "wallpaper")' 2>&1 | /usr/bin/grep -v -E "activating connection" | /usr/bin/awk '{ k=substr($0,25); gsub(/[0-9]+/,"",k); if (!(k in seen)) { seen[k]=1; print } }' | /usr/bin/tail -260 | /usr/bin/cut -c1-280 | /usr/bin/sed 's/^/wt log /' >> $L
echo "wt === done" >> $L
