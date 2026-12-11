#!/bin/sh
# m27 27.3 combined probe after the home fix (fix273t): user tccd under exccatch, wallpaper + extension log, tccd log.
L=/var/tmp/m27diag.log; X=/usr/local/aot/exccatch
for i in $(/usr/bin/jot 60); do /usr/bin/pgrep -x WallpaperAgent > /dev/null && break; /bin/sleep 5; done
/bin/sleep 60
echo "wt === probe at $(/bin/date +%T)" >> $L
/usr/bin/perl /usr/local/aot/cs.pl $$ $(/usr/bin/pgrep -x WindowServer) $(/usr/bin/pgrep -x Dock) $(/usr/bin/pgrep -x containermanagerd | /usr/bin/head -1) 2>&1 | /usr/bin/sed "s/^/wt cs /" >> $L
/bin/launchctl asuser 501 /usr/bin/sudo -u anathema $X -t 20 /System/Library/PrivateFrameworks/TCC.framework/Support/tccd 2>&1 | /usr/bin/grep -v "open() failed" | /usr/bin/head -14 | /usr/bin/sed 's/^/wt tccd /' >> $L
/usr/bin/log show --last 4m --style compact --predicate '(process == "tccd" AND messageType >= 16) OR (process BEGINSWITH "Wallpaper" AND (messageType >= 16 OR eventMessage CONTAINS "SIGILL" OR eventMessage CONTAINS "Firing exit")) OR (process == "containermanagerd" AND messageType >= 16)' 2>&1 | /usr/bin/grep -v -E "activating connection|invalidated" | /usr/bin/awk '{ k=substr($0,25); gsub(/[0-9]+/,"",k); if (!(k in seen)) { seen[k]=1; print } }' | /usr/bin/tail -90 | /usr/bin/cut -c1-260 | /usr/bin/sed 's/^/wt log /' >> $L
/bin/ls -la "/Users/anathema/Library/Application Support/com.apple.TCC" /Users/anathema/Library/Containers 2>&1 | /usr/bin/head -12 | /usr/bin/sed 's/^/wt ls /' >> $L
echo "wt === done" >> $L
