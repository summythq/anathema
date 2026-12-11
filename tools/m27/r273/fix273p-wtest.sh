#!/bin/sh
# m27 27.3: WallpaperAgent is past NSApplication init (fix273o); the aerials extension exits over and over. Why.
L=/var/tmp/m27diag.log
for i in $(/usr/bin/jot 60); do /usr/bin/pgrep -x WallpaperAgent > /dev/null && break; /bin/sleep 5; done
/bin/sleep 90
P=$(/usr/bin/pgrep -x WallpaperAgent | /usr/bin/head -1)
echo "wt === wallpaper at $(/bin/date +%T) agent=$P" >> $L
/bin/launchctl print pid/$P/com.apple.wallpaper.extension.aerials 2>&1 | /usr/bin/grep -a -i -E "path|program|exit|reason|state|runs|spawn" | /usr/bin/head -20 | /usr/bin/sed 's/^/wt lc /' >> $L
/usr/bin/log show --last 5m --style compact --predicate 'process BEGINSWITH "Wallpaper" OR subsystem BEGINSWITH "com.apple.wallpaper" OR eventMessage CONTAINS "extension.aerials"' 2>&1 | /usr/bin/grep -v -E "libsystem_info|Retrieve User|Membership API|activating connection|invalidated|LowerCase" | /usr/bin/awk '{ k=substr($0,25); if (!(k in seen)) { seen[k]=1; print } }' | /usr/bin/tail -150 | /usr/bin/cut -c1-260 | /usr/bin/sed 's/^/wt log /' >> $L
/bin/ls -t /Users/anathema/Library/Logs/DiagnosticReports /Library/Logs/DiagnosticReports 2>/dev/null | /usr/bin/head -10 | /usr/bin/sed 's/^/wt dr /' >> $L
/bin/ls -la "/Users/anathema/Library/Application Support/com.apple.wallpaper/Store" 2>&1 | /usr/bin/sed 's/^/wt store /' >> $L
echo "wt === done" >> $L
