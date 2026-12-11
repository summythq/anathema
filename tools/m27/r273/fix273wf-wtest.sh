#!/bin/sh
# m27 27.3 wallpaper probe (fix273wf): what happens after the aerials extension's acquire (b273zi), and the VM's
# own wallpaper Store/Index.plist (format reference for picking a static picture).
L=/var/tmp/m27diag.log
for i in $(/usr/bin/jot 60); do /usr/bin/pgrep -x WallpaperAgent > /dev/null && break; /bin/sleep 5; done
/bin/sleep 150
echo "wt === probe at $(/bin/date +%T)" >> $L
S="/Users/anathema/Library/Application Support/com.apple.wallpaper/Store"
/bin/ls -la "$S" 2>&1 | /usr/bin/sed 's/^/wt st /' >> $L
/usr/bin/plutil -p "$S/Index.plist" 2>&1 | /usr/bin/head -80 | /usr/bin/cut -c1-240 | /usr/bin/sed 's/^/wt ix /' >> $L
/usr/bin/log show --last 5m --style compact --predicate '(process == "WallpaperAgent" OR process == "WindowManager" OR process BEGINSWITH "Wallpaper") AND NOT (subsystem BEGINSWITH "com.apple.coremedia") AND (messageType >= 16 OR subsystem BEGINSWITH "com.apple.wallpaper")' 2>&1 | /usr/bin/grep -v -E "activating connection|performance_instrumentation" | /usr/bin/awk '{ k=substr($0,25); gsub(/[0-9]+/,"",k); if (!(k in seen)) { seen[k]=1; print } }' | /usr/bin/tail -300 | /usr/bin/cut -c1-260 | /usr/bin/sed 's/^/wt log /' >> $L
echo "wt === done" >> $L
