#!/bin/sh
# m27 27.3 WallpaperAgent probe (fix273wc): catch the recompiled WallpaperAgent SIGSEGV (~65 s after start) in place with excwatch
# (WindowManager.agent is started by launchd, so exccatch cannot spawn it).
L=/var/tmp/m27diag.log
echo "wt === excwatch start $(/bin/date +%T)" >> $L
/usr/local/aot/excwatch -t 900 -n 4 "WallpaperAgent.app/Contents/MacOS/WallpaperAgent" 2>&1 | /usr/bin/cut -c1-200 | /usr/bin/sed 's/^/wt xw /' >> $L &
for i in $(/usr/bin/jot 60); do /usr/bin/pgrep -x WallpaperAgent > /dev/null && break; /bin/sleep 5; done
/bin/sleep 200
echo "wt === probe at $(/bin/date +%T)" >> $L
/usr/bin/log show --last 4m --style compact --predicate '((process == "WallpaperAgent" OR process == "WindowManager" OR process == "Dock") AND messageType >= 16)' 2>&1 | /usr/bin/grep -v -E "activating connection" | /usr/bin/awk '{ k=substr($0,25); gsub(/[0-9]+/,"",k); if (!(k in seen)) { seen[k]=1; print } }' | /usr/bin/tail -120 | /usr/bin/cut -c1-280 | /usr/bin/sed 's/^/wt log /' >> $L
echo "wt === done" >> $L
