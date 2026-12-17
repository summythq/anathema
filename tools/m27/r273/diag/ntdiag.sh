#!/bin/sh
# throwaway probe (never shipped): installed as icdiag.sh on an overlay. lists every job that exited non-zero or is
# not running, the mds/Spotlight state, and launches System Settings, then halts the guest.
exec > /dev/console 2>&1
T() { s=$1; shift; o=$(/usr/bin/mktemp /tmp/nd.XXXXXX); "$@" > $o 2>&1 & p=$!; ( /bin/sleep $s; /bin/kill -9 $p 2>/dev/null ) & w=$!; wait $p 2>/dev/null; /bin/kill $w 2>/dev/null; /usr/bin/sed 's/^/ntdiag: /' < $o; /bin/rm -f $o; }
echo "ntdiag: start $(/bin/date)"
n=0
until /usr/bin/pgrep -x Dock >/dev/null; do /bin/sleep 10; n=$((n + 1)); [ $n -gt 180 ] && break; done
echo "ntdiag: Dock up, settling 150 s"
/bin/sleep 150
echo "ntdiag: ==== system jobs (pid status label), non-running or nonzero"
T 40 /bin/sh -c '/bin/launchctl list | /usr/bin/awk "NR>1 && (\$1==\"-\" || \$2!=0) {print}" | /usr/bin/head -150'
echo "ntdiag: ==== user jobs"
T 40 /bin/sh -c '/bin/launchctl asuser 501 /bin/launchctl list | /usr/bin/awk "NR>1 && (\$1==\"-\" || \$2!=0) {print}" | /usr/bin/head -150'
echo "ntdiag: ==== key processes"
T 20 /bin/sh -c '/bin/ps -axo pid,etime,stat,comm | /usr/bin/grep -E "mds|WindowManager|Spotlight|Dock|Finder|SystemUIServer|loginwindow|WindowServer|corespotlight" | /usr/bin/grep -v grep'
echo "ntdiag: ==== mds job"
T 30 /bin/launchctl print system/com.apple.metadata.mds
echo "ntdiag: ==== m27aot faults"
T 20 /bin/sh -c '/usr/bin/grep -c . /tmp/m27aot.log; /usr/bin/tail -40 /tmp/m27aot.log'
echo "ntdiag: ==== System Settings"
T 120 /bin/launchctl asuser 501 /usr/bin/sudo -u anathema /usr/bin/open -a "System Settings"
/bin/sleep 40
T 20 /bin/sh -c '/bin/ps -axo pid,etime,stat,comm | /usr/bin/grep -i "System Settings" | /usr/bin/grep -v grep; echo settings-ps-done'
T 20 /bin/sh -c '/bin/ls -t /Library/Logs/DiagnosticReports /Users/*/Library/Logs/DiagnosticReports 2>/dev/null | /usr/bin/head'
echo "ntdiag: ==== DONE"
/sbin/halt -q
