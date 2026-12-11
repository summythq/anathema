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
scr() {
	echo "ws === windows at $(/bin/date +%T) (root)" >> $LOG
	/usr/local/bin/winlist 2>&1 | /usr/bin/head -80 | /usr/bin/cut -c1-200 | /usr/bin/sed "s/^/ws /" >> $LOG
	echo "ws --- as user" >> $LOG
	/bin/launchctl asuser 501 /usr/bin/sudo -u anathema /usr/local/bin/winlist 2>&1 | /usr/bin/head -80 | /usr/bin/cut -c1-200 | /usr/bin/sed "s/^/ws /" >> $LOG
	/bin/rm -f /tmp/s.png; /bin/launchctl asuser 501 /usr/bin/sudo -u anathema /usr/sbin/screencapture -x -t png /tmp/s.png 2>&1 | /usr/bin/sed "s/^/ws screencapture: /" >> $LOG
	if [ -s /tmp/s.png ] && [ -n "$DG" ]; then
		sz=$(/usr/bin/stat -f %z /tmp/s.png); echo "ws screencapture $sz bytes -> diag disk at 8 MiB + 4*$1 MiB" >> $LOG
		/usr/bin/printf "M27PNG %012d\n" $sz > /tmp/s.hdr; /bin/cat /tmp/s.hdr /tmp/s.png > /tmp/s.blob
		/bin/dd if=/tmp/s.blob of=$DG bs=64k seek=$((128 + $1 * 64)) conv=notrunc,sync 2>/dev/null
	fi
	echo "ws --- WindowServer log" >> $LOG
	/usr/bin/log show --last 10m --info --style compact --predicate 'process == "WindowServer" AND (messageType == error OR messageType == fault OR eventMessage CONTAINS[c] "login" OR eventMessage CONTAINS[c] "transition" OR eventMessage CONTAINS[c] "fade" OR eventMessage CONTAINS[c] "shield" OR eventMessage CONTAINS[c] "blank")' 2>&1 | /usr/bin/tail -150 | trim ws >> $LOG
	echo "ws === done" >> $LOG
}
census() {
	echo "cn === jobs with a bad last exit at $(/bin/date +%T) (pid status label)" >> $LOG
	/bin/launchctl list 2>/dev/null | /usr/bin/awk 'NR>1 && $2!="0" && $2!="-9"' | /usr/bin/head -40 | /usr/bin/sed "s/^/cn /" >> $LOG
}

U=anathema
procs() { /bin/ps -axo pid,uid,comm 2>/dev/null | /usr/bin/awk '$2==501 || /loginwindow|SecurityAgent|WindowServer/ {n=$3; sub(".*/","",n); printf "%s:%s:%s ", $1,$2,n}'; }
gui() {
	echo "gu === launchctl gui/501 at $(/bin/date +%T)" >> $LOG
	/bin/launchctl print gui/501 2>&1 | /usr/bin/head -12 | /usr/bin/sed "s/^/gu /" >> $LOG
	echo "gu --- gui/501 jobs with a bad last exit" >> $LOG
	/bin/launchctl print gui/501 2>&1 | /usr/bin/awk '/^\tservices = \{/,/^\t\}/' | /usr/bin/awk '$2!="0" && $2!="-" && NF>=3' | /usr/bin/head -40 | /usr/bin/sed "s/^/gu /" >> $LOG
	for j in com.apple.Dock.agent com.apple.Finder com.apple.SystemUIServer.agent com.apple.controlcenter; do
		/bin/launchctl print gui/501/$j 2>&1 | /usr/bin/grep -E "^.(state|runs|pid|last exit[a-z ]*|immediate reason|job state) =|Could not" | /usr/bin/sed "s/^/gu $j /" >> $LOG
	done
}
crash() {
	echo "cr === reports at $(/bin/date +%T)" >> $LOG
	/bin/ls -t /Library/Logs/DiagnosticReports /Users/$U/Library/Logs/DiagnosticReports 2>/dev/null | /usr/bin/head -30 | /usr/bin/sed "s/^/cr /" >> $LOG
	for n in Dock Finder SystemUIServer loginwindow; do
		f=$(/bin/ls -t /Users/$U/Library/Logs/DiagnosticReports/$n* /Library/Logs/DiagnosticReports/$n* 2>/dev/null | /usr/bin/head -1)
		[ -n "$f" ] && { echo "cr --- $f" >> $LOG; /usr/bin/head -c 4000 "$f" | /usr/bin/sed "s/^/cr /" >> $LOG; }
	done
}
excs() {
	/usr/bin/log show --last 30m --style compact --predicate 'eventMessage CONTAINS "Terminating app due to uncaught exception" OR eventMessage CONTAINS "Library not loaded" OR eventMessage CONTAINS "Symbol not found"' 2>/dev/null | /usr/bin/grep -aE "Terminating app|Library not loaded|Symbol not found" | /usr/bin/awk '{ k=$0; sub(/^[^ ]+ [^ ]+ +[A-Za-z]+ +/, "", k); sub(/\[[0-9]+:[0-9a-f]+\]/, "", k); c[k]++ } END { for (k in c) print "ex " c[k] "x " substr(k,1,300) }' | /usr/bin/head -40 >> $LOG
}
lwh() {
	echo "lw === UserAccountUpdater log since boot; ps: $(/bin/ps -axo pid,uid,state,time,command | /usr/bin/grep -a UserAccountUpdater | /usr/bin/grep -v grep | /usr/bin/cut -c1-200 | /usr/bin/tr "\n" "|") at $(/bin/date +%T)" >> $LOG
	/usr/bin/log show --last 30m --info --debug --style compact --predicate 'process == "UserAccountUpdater" OR (process == "loginwindow" AND eventMessage CONTAINS "UserAccountUpdater") OR subsystem == "com.apple.mac.install"' 2>&1 | /usr/bin/grep -avE "$NOISE" | /usr/bin/head -6000 | trim lw >> $LOG
	echo "lw === done at $(/bin/date +%T)" >> $LOG
}
lwsmp() {
	P=$(/usr/bin/pgrep -x UserAccountUpdater | /usr/bin/head -1); [ -n "$P" ] || P=$(/usr/bin/pgrep -x loginwindow | /usr/bin/head -1)
	echo "sm === UserAccountUpdater (or loginwindow) pid $P at $(/bin/date +%T)" >> $LOG
	/usr/bin/sample $P 3 -mayDie -file /tmp/lw.sample >> $LOG 2>&1
	/usr/bin/sed -n "/^Call graph:/,/^Total number in stack/p" /tmp/lw.sample 2>/dev/null | /usr/bin/head -700 | /usr/bin/cut -c1-220 | /usr/bin/sed "s/^/sm /" >> $LOG
	for L in $(/usr/bin/pgrep -x lsd); do
		echo "sl === lsd pid $L $(/bin/ps -o uid=,state=,time=,etime= -p $L) at $(/bin/date +%T)" >> $LOG
		/usr/bin/sample $L 3 -mayDie -file /tmp/lsd.sample >> $LOG 2>&1
		/usr/bin/sed -n "/^Call graph:/,/^Total number in stack/p" /tmp/lsd.sample 2>/dev/null | /usr/bin/head -400 | /usr/bin/cut -c1-220 | /usr/bin/sed "s/^/sl /" >> $LOG
	done
	echo "sl --- top" >> $LOG
	/usr/bin/top -l 2 -o cpu -n 12 -stats pid,command,cpu,time,state 2>&1 | /usr/bin/tail -14 | /usr/bin/sed "s/^/sl /" >> $LOG
	echo "sl --- lsd log" >> $LOG
	/usr/bin/log show --last 30m --info --style compact --predicate 'process == "lsd" AND (messageType == error OR messageType == fault OR eventMessage CONTAINS[c] "database" OR eventMessage CONTAINS[c] "rebuild")' 2>&1 | /usr/bin/tail -120 | trim sl >> $LOG
	echo "sl --- csstore" >> $LOG
	/bin/ls -la /private/var/folders/*/*/0/com.apple.LaunchServices* /private/var/folders/*/*/C/com.apple.LaunchServices* 2>&1 | /usr/bin/head -20 | /usr/bin/sed "s/^/sl /" >> $LOG
	echo "sy --- ps by cpu time" >> $LOG
	/bin/ps -axo pid,ppid,uid,state,time,etime,comm -r 2>/dev/null | /usr/bin/head -25 | /usr/bin/cut -c1-160 | /usr/bin/sed "s/^/sy /" >> $LOG
	echo "sy --- mds/spotlight procs" >> $LOG
	/bin/ps -axo pid,state,time,etime,comm | /usr/bin/grep -aiE "mds|mdworker|spotlight|corespot" | /usr/bin/grep -v grep | /usr/bin/sed "s/^/sy /" >> $LOG
	/bin/launchctl print system/com.apple.metadata.mds 2>&1 | /usr/bin/grep -E "^.(state|runs|pid|last exit[a-z ]*|immediate reason|job state) =|Could not" | /usr/bin/sed "s/^/sy mds /" >> $LOG
	echo "sy --- bluetooth procs: $(/bin/ps -axo pid,state,time,comm | /usr/bin/grep -ai blue | /usr/bin/grep -v grep | /usr/bin/tr -s " " | /usr/bin/tr "\n" "|")" >> $LOG
	echo "sy --- launchd exits, raw tail" >> $LOG
	/usr/bin/log show --last 30m --style compact --predicate 'process == "launchd" AND (eventMessage CONTAINS "exited" OR eventMessage CONTAINS "throttl")' 2>/dev/null > /tmp/ld.txt
	/usr/bin/tail -150 /tmp/ld.txt | /usr/bin/cut -c1-230 | /usr/bin/sed "s/^/sy /" >> $LOG
	echo "sy --- launchd exits, top services" >> $LOG
	/usr/bin/grep -aoE "(system|gui/[0-9]+|user/[0-9]+|pid/[0-9]+)/[^ ]+" /tmp/ld.txt | /usr/bin/sed -E "s/ ?\[[0-9]+\]//; s/:$//" | /usr/bin/sort | /usr/bin/uniq -c | /usr/bin/sort -rn | /usr/bin/head -40 | /usr/bin/sed "s/^/sy /" >> $LOG
	P=$(/usr/bin/pgrep -x coreaudiod | /usr/bin/head -1); echo "sy --- sample coreaudiod $P" >> $LOG
	/usr/bin/sample $P 2 -mayDie -file /tmp/ca.sample >/dev/null 2>&1
	/usr/bin/sed -n "/^Call graph:/,/^Total number in stack/p" /tmp/ca.sample 2>/dev/null | /usr/bin/head -120 | /usr/bin/cut -c1-200 | /usr/bin/sed "s/^/sy /" >> $LOG
	echo "sy --- mds log" >> $LOG
	/usr/bin/log show --last 30m --style compact --predicate 'process BEGINSWITH "mds" AND messageType == error' 2>/dev/null | /usr/bin/tail -30 | trim sy >> $LOG
	echo "sm === done at $(/bin/date +%T)" >> $LOG
}
hist() {
	echo "hs === log show at $(/bin/date +%T)" >> $LOG
	/usr/bin/log show --last 30m --info --style compact --predicate 'process == "loginwindow" OR process == "logind" OR (process == "opendirectoryd" AND messageType == error) OR process == "Dock" OR process == "Finder" OR process == "SystemUIServer"' 2>&1 | /usr/bin/grep --line-buffered -vE "$NOISE" | /usr/bin/head -8000 | trim hs >> $LOG
	echo "hs === log show done at $(/bin/date +%T)" >> $LOG
}
say "bsstest $(/usr/local/bin/bsstest 2>&1 | /usr/bin/tr '\n' ' ')"; flush
( while :; do /bin/sleep 5; flush; done ) &
/usr/bin/log stream --level info --style compact --predicate 'process == "loginwindow" OR process == "logind" OR (process == "opendirectoryd" AND messageType == error) OR (process == "authd" AND messageType == error) OR process == "Dock" OR process == "Finder" OR process == "SystemUIServer" OR (process == "WindowServer" AND messageType == error)' 2>/dev/null | /usr/bin/grep --line-buffered -vE "$NOISE|runningboard|xctest|code requirement|CoreDisplay" | trim ls >> $LOG &
for i in $(/usr/bin/seq 1 16); do
	/bin/sleep 10
	[ $i = 1 ] && { say "dsc $(/usr/local/bin/dscbase 2>&1)"; say "autoLoginUser=$(/usr/bin/defaults read /Library/Preferences/com.apple.loginwindow autoLoginUser 2>&1) kcpassword=$(/bin/ls -l /etc/kcpassword 2>&1)"; flush; }
	case $i in 9) scr 0; flush;; 15) scr 1; flush;; esac
	case $i in 14) gui; crash; excs; census; flush;; esac
	[ $i = 99 ] && { /usr/local/bin/bsstest >> $LOG 2>&1; say "bsstest exit $?"; /usr/bin/sudo -u anathema /usr/local/bin/bsstest >> $LOG 2>&1; say "bsstest (user) exit $?"; flush; }
	[ $i = 99 ] && { lwh; flush; }
	[ $i = 99 ] && { say "gptest start"; flush; /bin/sleep 3; /usr/local/bin/gptest >> $LOG 2>&1; say "gptest exit $?"; flush; }
	case $i in 6) lwsmp; flush;; esac
	[ $i = 50 ] && { hist; flush; }
	say "t$i $(/bin/date +%T) console=$(/usr/bin/stat -f %Su /dev/console 2>/dev/null) ps: $(procs)"
done
wait_n=0; while ! /usr/bin/grep -q "^sm === done" $LOG && [ $wait_n -lt 60 ]; do /bin/sleep 10; wait_n=$((wait_n+1)); done
wait_n=99; while ! /usr/bin/grep -q "^hs === log show done" $LOG && [ $wait_n -lt 12 ]; do /bin/sleep 10; wait_n=$((wait_n+1)); done
say "end"; flush
