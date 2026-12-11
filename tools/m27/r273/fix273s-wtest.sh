#!/bin/sh
# m27 27.3: the user containermanagerd exits 0 after ~250 ms over and over; the user tccd needs it for its base dir.
L=/var/tmp/m27diag.log
for i in $(/usr/bin/jot 60); do /usr/bin/pgrep -x Dock > /dev/null && break; /bin/sleep 5; done
/bin/sleep 30
echo "wt === containermanagerd at $(/bin/date +%T)" >> $L
/usr/bin/log show --last 3m --info --debug --style compact --predicate 'process == "containermanagerd" AND NOT eventMessage CONTAINS "activating connection"' 2>&1 | /usr/bin/grep -v -E "libsystem_info|Retrieve User|Membership API" | /usr/bin/awk '{ k=substr($0,25); if (!(k in seen)) { seen[k]=1; print } }' | /usr/bin/tail -120 | /usr/bin/cut -c1-260 | /usr/bin/sed 's/^/wt log /' >> $L
/bin/launchctl print user/501/com.apple.containermanagerd 2>&1 | /usr/bin/grep -a -i -E "program|arguments|exit|state|runs|path" | /usr/bin/head -15 | /usr/bin/sed 's/^/wt lc /' >> $L
/bin/ls -la /Users/anathema/Library/Containers 2>&1 | /usr/bin/head -5 | /usr/bin/sed 's/^/wt ls /' >> $L
echo "wt === done" >> $L
