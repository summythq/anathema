#!/bin/sh
# m27 27.3 probe after kernel try 3 (csops status has CS_SIGNED): what still keeps the wallpaper off.
# b273y's probe hung after cs.pl (no "done"), so every step here runs under a perl alarm.
L=/var/tmp/m27diag.log
T() { s=$1; shift; /usr/bin/perl -e 'alarm shift; exec @ARGV' "$s" "$@"; }
for i in $(/usr/bin/jot 60); do /usr/bin/pgrep -x WallpaperAgent > /dev/null && break; /bin/sleep 5; done
/bin/sleep 60
P=$(/usr/bin/pgrep -x WallpaperAgent | /usr/bin/head -1)
echo "wt === probe at $(/bin/date +%T) agent=$P" >> $L
T 20 /usr/bin/perl /usr/local/aot/cs.pl $$ $P $(/usr/bin/pgrep -x containermanagerd | /usr/bin/head -1) 2>&1 | /usr/bin/grep -v "open() failed" | /usr/bin/sed "s/^/wt cs /" >> $L
echo "wt tccd pids: $(/usr/bin/pgrep -x tccd | /usr/bin/tr '\n' ' ')" >> $L
T 20 /bin/launchctl print pid/$P/com.apple.wallpaper.extension.aerials 2>&1 | /usr/bin/grep -a -i -E "path|program|exit|reason|state|runs|spawn" | /usr/bin/head -20 | /usr/bin/sed 's/^/wt lc /' >> $L
echo "wt --- log" >> $L
T 120 /usr/bin/log show --last 4m --style compact --predicate '(process == "tccd" AND messageType >= 16) OR (process BEGINSWITH "Wallpaper" AND (messageType >= 16 OR eventMessage CONTAINS "SIGILL" OR eventMessage CONTAINS "Firing exit")) OR (process == "containermanagerd" AND messageType >= 16) OR (process == "launchd" AND eventMessage CONTAINS "wallpaper")' 2>&1 | /usr/bin/grep -v -E "activating connection|invalidated" | /usr/bin/awk '{ k=substr($0,25); gsub(/[0-9]+/,"",k); if (!(k in seen)) { seen[k]=1; print } }' | /usr/bin/tail -120 | /usr/bin/cut -c1-260 | /usr/bin/sed 's/^/wt log /' >> $L
T 10 /bin/ls -t /Users/anathema/Library/Logs/DiagnosticReports /Library/Logs/DiagnosticReports 2>&1 | /usr/bin/head -12 | /usr/bin/sed 's/^/wt dr /' >> $L
T 10 /bin/ls -la "/Users/anathema/Library/Application Support/com.apple.wallpaper/Store" 2>&1 | /usr/bin/sed 's/^/wt store /' >> $L
echo "wt === done" >> $L
