#!/bin/sh
# Log to /var/tmp/m27diag.log and copy it to the host's raw diag disk (diag.img, found by its M27DIAGDISK header) every few seconds;
# also echo to the console, reopened per line (console writes stop reaching serial after loginwindow starts).
trap '' HUP PIPE
LOG=/var/tmp/m27diag.log; : > $LOG
DG=""
# the host writes M27DIAGDISK at the start of diag.img; the log goes 1 MiB in
for d in /dev/rdisk[0-9] /dev/rdisk[0-9][0-9]; do
	[ -e "$d" ] || continue
	/bin/dd if=$d bs=512 count=1 2>/dev/null | /usr/bin/grep -aq M27DIAGDISK && DG=$d && break
done
out() { echo "$*" >> $LOG; echo "$*" > /dev/console 2>/dev/null; }
say() { out "m27diag: $*"; }
flush() { [ -n "$DG" ] && /bin/dd if=$LOG of=$DG bs=64k seek=16 conv=notrunc,sync 2>/dev/null; }
say "up $(/bin/date) diagdisk=$DG"
NOISE="xpc:connection|libxpc|CFPreferences|CFPasteboard|User Defaults|CFBundle|appintents|CoreAnalytics|gestalt|Biome|corespotlight|HIDAnalytics|bluetooth|RemoteHID|appleevents|securityd:codedir"
trim() { /usr/bin/awk -v t="$1" '{ print t " " substr($0, 12, 250); fflush() }'; }
smp() {
	for n in SecurityAgent; do
		P=$(/usr/bin/pgrep -x $n | /usr/bin/head -1); [ -n "$P" ] || { echo "sm $n not running" >> $LOG; continue; }
		echo "sm === $n pid $P at $(/bin/date +%T)" >> $LOG
		/usr/bin/sample $P 3 -mayDie -file /tmp/$n.sample >> $LOG 2>&1
		/usr/bin/sed -n "/^Call graph:/,/^Total number in stack/p" /tmp/$n.sample 2>/dev/null | /usr/bin/head -150 | /usr/bin/cut -c1-220 | /usr/bin/sed "s/^/sm /" >> $LOG
	done
}
census() {
	echo "cn === jobs with a bad last exit at $(/bin/date +%T) (pid status label)" >> $LOG
	/bin/launchctl list 2>/dev/null | /usr/bin/awk 'NR>1 && $2!="0" && $2!="-9"' | /usr/bin/head -40 | /usr/bin/sed "s/^/cn /" >> $LOG
}
excs() {
	/usr/bin/log show --last 30m --style compact --predicate 'eventMessage CONTAINS "Terminating app due to uncaught exception"' 2>/dev/null | /usr/bin/grep -a "Terminating app" | /usr/bin/awk '{ k=$0; sub(/^[^ ]+ [^ ]+ +[A-Za-z]+ +/, "", k); sub(/\[[0-9]+:[0-9a-f]+\]/, "", k); c[k]++ } END { for (k in c) print "ex " c[k] "x " substr(k,1,260) }' | /usr/bin/head -40 >> $LOG
}
skd() {
	echo "sk === $1 at $(/bin/date +%T): $(/bin/ps -axo pid,state,time,comm | /usr/bin/grep -E 'storagekitd|diskarbitrationd|diskmanagementd' | /usr/bin/awk '{n=$4; sub(".*/","",n); printf "%s:%s:%s:%s ", $1,$2,$3,n}')" >> $LOG
	/bin/launchctl print system/com.apple.storagekitd 2>&1 | /usr/bin/grep -E "^.(state|runs|pid|last exit[a-z ]*|immediate reason) =|Could not" | /usr/bin/sed "s/^/sk /" >> $LOG
}
sklog() {
	/usr/bin/log show --last 30m --debug --info --style compact --predicate 'process == "storagekitd" OR process == "diskarbitrationd"' 2>/dev/null | /usr/bin/grep -vE "$NOISE" | /usr/bin/grep -a -m 250 -E "storagekitd|diskarbitrationd" | trim sl >> $LOG
}
dutl() {
	/usr/sbin/diskutil info / > /tmp/du.txt 2>&1 & p=$!; n=0
	while /bin/kill -0 $p 2>/dev/null && [ $n -lt 60 ]; do /bin/sleep 2; n=$((n+2)); done
	if /bin/kill -0 $p 2>/dev/null; then echo "du diskutil info / still running after ${n}s" >> $LOG; /bin/kill $p
	else wait $p; echo "du diskutil info / rc=$? after about ${n}s" >> $LOG; fi
	/usr/bin/head -30 /tmp/du.txt | /usr/bin/sed "s/^/du /" >> $LOG
}
dafail() { echo "da === DASessionCreate failures in the last 30m at $(/bin/date +%T): $(/usr/bin/log show --last 30m --style compact --predicate 'eventMessage CONTAINS "DASessionCreate failed"' 2>/dev/null | /usr/bin/grep -ac "DASessionCreate failed")" >> $LOG; }
crash() {
	echo "cr === reports at $(/bin/date +%T)" >> $LOG
	/bin/ls -t /Library/Logs/DiagnosticReports 2>/dev/null | /usr/bin/head -15 | /usr/bin/sed "s/^/cr /" >> $LOG
	f=$(/bin/ls -t /Library/Logs/DiagnosticReports/diskarbitrationd* /Library/Logs/DiagnosticReports/storagekitd* /Library/Logs/DiagnosticReports/SecurityAgent* 2>/dev/null | /usr/bin/head -1)
	[ -n "$f" ] && /usr/bin/head -c 5000 "$f" | /usr/bin/sed "s/^/cr /" >> $LOG
}
dasess() {
	echo "ds === diskarbitrationd session lines at $(/bin/date +%T)" >> $LOG
	/usr/bin/log show --last 30m --debug --info --style compact --predicate 'process == "diskarbitrationd" AND eventMessage CONTAINS "session"' 2>/dev/null | /usr/bin/grep -a "diskarbitrationd\[" | /usr/bin/head -40 | trim ds >> $LOG
}
hist() {
	echo "hs === log show at $(/bin/date +%T)" >> $LOG
	/usr/bin/log show --last 30m --debug --info --style compact --predicate 'process == "SecurityAgent" OR process == "loginwindow" OR (process == "authd" AND eventMessage CONTAINS "system.login")' 2>&1 | /usr/bin/grep --line-buffered -vE "$NOISE" | /usr/bin/head -12000 | trim hs >> $LOG
	echo "hs === log show done at $(/bin/date +%T)" >> $LOG
}
( while :; do /bin/sleep 5; flush; done ) &
/usr/bin/log stream --level debug --style compact --predicate 'process == "authd" OR process == "SecurityAgent" OR subsystem == "com.apple.Authorization" OR (process == "WindowServer" AND messageType == error) OR process == "loginwindow"' 2>/dev/null | /usr/bin/grep --line-buffered -vE "xpc:connection|libxpc|CFPreferences|CFPasteboard|User Defaults|CFBundle|appintents|CoreAnalytics|gestalt|Biome|corespotlight|HIDAnalytics|bluetooth|RemoteHID|runningboard|processmanager|xctest|launchservices|code requirement|CoreDisplay|SkyLight:default\] (Server root port|On-demand launch|Failed to look up)" | trim ls >> $LOG &
for i in 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18; do
	/bin/sleep 25
	[ $i = 1 ] && { say "kern.bootuuid=$(/usr/sbin/sysctl -n kern.bootuuid 2>/dev/null)"; say "diskarbitrationd md5 $(/sbin/md5 -q /usr/libexec/diskarbitrationd 2>/dev/null)"; skd t1; flush; }
	[ $i = 2 ] && { dutl; dasess; dafail; flush; }
	[ $i = 3 ] && { skd t3; sklog; census; excs; crash; flush; }
	[ $i = 6 ] && { skd t6; dasess; dafail; crash; flush; hist; flush; }
	[ $i = 9 ] && { smp; flush; }
	say "t$i $(/bin/date +%T) console=$(/usr/bin/stat -f %Su /dev/console 2>/dev/null) ps: $(/bin/ps -axo pid,uid,comm 2>/dev/null | /usr/bin/grep -E 'loginwindow|SecurityAgent|authorizationhost|Dock|Finder|WindowServer' | /usr/bin/grep -v grep | /usr/bin/awk '{n=$3; sub(".*/","",n); print $1":"$2":"n}' | /usr/bin/tr '\n' ' ')"
done
wait_n=0; while ! /usr/bin/grep -q "^hs === log show done" $LOG && [ $wait_n -lt 12 ]; do /bin/sleep 10; wait_n=$((wait_n+1)); done
say "end"; flush
