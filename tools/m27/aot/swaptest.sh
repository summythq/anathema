#!/bin/sh
# m27aot swap check, run at boot by the aottest LaunchDaemon (root) and copied into the m27diag log.
# 1. every executable swapped in so far (/usr/local/aot/list.*) is started with M27AOT_LOADONLY=1: dyld
#    binds all imports and the libraries' initializers run, then the runtime exits 0 before main.
# 2. Dock, SystemUIServer and Finder are started in the console user's session and watched.
# 3. runtime crash lines (m27aot.log) are counted per binary.
[ "$1" = user ] && exit 0
U=$(/usr/bin/id -u anathema 2>/dev/null || echo 501)
log() { /usr/bin/sed -l 's/^/aot /' >> /var/tmp/m27diag.log; }
to() { /usr/bin/perl -e 'alarm shift; exec @ARGV' "$@"; }

/bin/sleep 20
{
	echo "=== load check at $(/bin/date +%T)"
	pass=0; fail=0; other=0
	/bin/cat /usr/local/aot/list.* 2>/dev/null | while IFS='	' read -r R F; do
		P="/$R"
		case "$(/usr/bin/file -b "$P" 2>/dev/null)" in
		*executable*) ;;
		*) echo "skip (not an executable) $R"; continue ;;
		esac
		O=$(M27AOT_LOADONLY=1 to 20 "$P" </dev/null 2>&1)
		rc=$?
		if [ $rc = 0 ] && echo "$O" | /usr/bin/grep -q "m27aot-loadonly.* ok"; then
			echo "LOAD OK $R"
		else
			echo "LOAD FAIL rc=$rc $R: $(echo "$O" | /usr/bin/tr '\n' ' ' | /usr/bin/cut -c1-300)"
		fi
	done
	echo "=== load check end $(/bin/date +%T)"
} 2>&1 | log
{
	echo "load summary: $(/usr/bin/grep -c "^aot LOAD OK" /var/tmp/m27diag.log) ok, $(/usr/bin/grep -c "^aot LOAD FAIL" /var/tmp/m27diag.log) fail"
} 2>&1 | log

for i in $(/usr/bin/jot 120); do [ "$(/usr/bin/stat -f %Su /dev/console)" != root ] && break; /bin/sleep 2; done
/bin/sleep 8
{
	echo "=== at $(/bin/date +%T) session apps"
	for L in com.apple.Dock.agent com.apple.SystemUIServer.agent com.apple.Finder com.apple.wallpaper.agent; do
		if to 20 /bin/launchctl print gui/$U/$L 2>/dev/null | /usr/bin/grep -q "runs = 0"; then
			to 30 /bin/launchctl kickstart gui/$U/$L 2>&1; echo "kickstart $L rc=$?"
		fi
	done
} 2>&1 | log
for t in 10 30 60 120; do
	/bin/sleep $t
	{
		echo "=== +$t at $(/bin/date +%T)"
		to 10 /bin/ps -axo pid,uid,stat,%cpu,etime,comm | /usr/bin/grep -E "Dock|Finder|SystemUIServer|Wallpaper" | /usr/bin/grep -v grep
		for L in com.apple.Dock.agent com.apple.SystemUIServer.agent com.apple.Finder com.apple.wallpaper.agent; do
			echo "-- $L"; to 20 /bin/launchctl print gui/$U/$L 2>&1 | /usr/bin/grep -E "^	state =|runs =|last terminat"
		done
		echo "--- runtime crashes by binary"
		/usr/bin/grep -a -o "m27aot\[[^]]*\]: [a-z]* [0-9]*" /tmp/m27aot.log 2>/dev/null | /usr/bin/sort | /usr/bin/uniq -c | /usr/bin/sort -rn | /usr/bin/head -30
		echo "--- first lines of each crash kind"
		/usr/bin/grep -a "m27aot\[" /tmp/m27aot.log 2>/dev/null | /usr/bin/awk '{k=$2" "$3" "$4; if (!(k in s)) {s[k]=1; print}}' | /usr/bin/head -20 | /usr/bin/cut -c1-260
		to 10 /bin/ls -t /Library/Logs/DiagnosticReports 2>&1 | /usr/bin/head -10
	} 2>&1 | /usr/bin/grep --line-buffered -v "open() failed" | log
done
