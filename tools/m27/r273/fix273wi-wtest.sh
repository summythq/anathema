#!/bin/sh
# m27 27.3 probe (fix273wi): the image wallpaper extension drops its connection on makeWallpaper (b273zl).
# excwatch on WallpaperImageExtension + its whole log.
L=/var/tmp/m27diag.log
echo "wt === excwatch start $(/bin/date +%T)" >> $L
/usr/local/aot/excwatch -t 900 -n 6 "WallpaperImageExtension.appex/Contents/MacOS" 2>&1 | /usr/bin/cut -c1-200 | /usr/bin/sed 's/^/wt xw /' >> $L &
for i in $(/usr/bin/jot 60); do /usr/bin/pgrep -x WallpaperAgent > /dev/null && break; /bin/sleep 5; done
/bin/sleep 150
echo "wt === probe at $(/bin/date +%T)" >> $L
/usr/bin/log show --last 5m --style compact --predicate '(process == "WallpaperImageExtension") OR (process == "launchd" AND eventMessage CONTAINS "wallpaper.extension.image") OR (process == "WallpaperAgent" AND eventMessage CONTAINS[c] "image")' 2>&1 | /usr/bin/grep -v -E "activating connection" | /usr/bin/awk '{ k=substr($0,25); gsub(/[0-9]+/,"",k); if (!(k in seen)) { seen[k]=1; print } }' | /usr/bin/tail -200 | /usr/bin/cut -c1-260 | /usr/bin/sed 's/^/wt log /' >> $L
echo "wt === done" >> $L
