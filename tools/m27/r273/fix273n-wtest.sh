#!/bin/sh
# m27 27.3: the user tccd still SIGILLs after the sandbox cache patches. Dump its log and run it by hand.
L=/var/tmp/m27diag.log
for i in $(/usr/bin/jot 60); do /usr/bin/pgrep -x Dock > /dev/null && break; /bin/sleep 5; done
/bin/sleep 60
echo "wt === tccd at $(/bin/date +%T)" >> $L
/usr/bin/log show --last 4m --info --debug --style compact --predicate 'process == "tccd" AND NOT eventMessage CONTAINS "tccd.system"' 2>&1 | /usr/bin/grep -v -E "libsystem_info|Retrieve User|Membership API" | /usr/bin/tail -70 | /usr/bin/cut -c1-260 | /usr/bin/sed 's/^/wt log /' >> $L
/bin/launchctl asuser 501 /usr/bin/sudo -u anathema /usr/bin/perl -e 'alarm 15; exec @ARGV' /System/Library/PrivateFrameworks/TCC.framework/Support/tccd > /var/tmp/wt.tccd 2>&1
echo "wt tccd by hand rc=$?" >> $L
/usr/bin/tail -30 /var/tmp/wt.tccd | /usr/bin/cut -c1-250 | /usr/bin/sed 's/^/wt out /' >> $L
for f in $(/bin/ls -t /Users/anathema/Library/Logs/DiagnosticReports/tccd* /Library/Logs/DiagnosticReports/tccd* 2>/dev/null | /usr/bin/head -1); do /usr/bin/head -c 6000 $f | /usr/bin/sed 's/^/wt ips /' >> $L; done
echo "wt === done" >> $L
