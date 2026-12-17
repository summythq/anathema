#!/bin/sh
# arm64 app translation guest test (root, test VM with a logged-in desktop): run anathema-translated --install as a
# watcher, copy each app in Apps/ into the watched folder as a user would, wait for the daemon to install the
# translation, launch it in the session, then undo it and compare with what was copied in.
# usage: sh guest-test.sh [APPNAME...]   (expects m27aot, rt/, anathema-translated and Apps/ beside it; default every app)
# Output: /var/tmp/rr-result.txt
c() { echo "rr: $*"; }
say() { while IFS= read -r l; do c "$1 $l"; done; }
R=$(cd "$(/usr/bin/dirname "$0")" && pwd -P); ST=/Library/Anathema/Translation; DEST=/Applications/ArmApps
if [ $# -eq 0 ]; then cd "$R/Apps" || exit 1; set -- *.app; cd /; fi
exec 2>&1
{
c "start $(/bin/date) os $(/usr/bin/sw_vers -buildVersion) arch $(/usr/bin/uname -m)"
u=$(/usr/bin/stat -f %u /dev/console)
c "session uid $u"
/bin/rm -rf $ST $DEST; /bin/mkdir -p $DEST
$R/anathema-translated --state $ST --translator $R/m27aot --socket /var/run/rr.sock --watch $DEST --install > /var/tmp/rr-daemon.log 2>&1 &
daemon=$!
/bin/sleep 3
for a in "$@"; do
	a=${a%.app}; APP="$DEST/$a.app"
	exe=$(/usr/bin/plutil -extract CFBundleExecutable raw "$R/Apps/$a.app/Contents/Info.plist")
	before=$(/bin/ls /Users/*/Library/Logs/DiagnosticReports /Library/Logs/DiagnosticReports 2>/dev/null)
	t0=$(/bin/date +%s)
	/usr/bin/ditto "$R/Apps/$a.app" "$APP"
	n=0
	while [ $n -lt 180 ] && ! /usr/bin/grep -qF "installed $APP (" /var/tmp/rr-daemon.log && ! /usr/bin/grep -qF "$APP: not installed" /var/tmp/rr-daemon.log; do
		/bin/sleep 5; n=$((n + 1))
	done
	if /usr/bin/grep -qF "installed $APP (" /var/tmp/rr-daemon.log; then c "$a INSTALLED after $(($(/bin/date +%s) - t0)) s"; else c "$a NOT-INSTALLED"; fi
	c "$a arch $($R/m27aot --arch "$APP/Contents/MacOS/$exe")"
	/bin/rm -f /tmp/rr.err /tmp/rr.out
	/bin/launchctl asuser "$u" /usr/bin/open --stdout /tmp/rr.out --stderr /tmp/rr.err "$APP" 2>&1 | say open
	n=0
	while [ $n -lt 4 ]; do
		/bin/sleep 15; n=$((n + 1))
		c "$a t=$((n * 15)) processes: $(/bin/ps -ax -o comm= | /usr/bin/grep -F "$DEST/$a.app/" | /usr/bin/sed "s|$DEST/$a.app/||" | /usr/bin/tr '\n' ' ')"
	done
	c "$a screenshot now, please"
	/bin/sleep 20
	/usr/bin/grep -hv 'open() failed due to 2' /tmp/rr.err /tmp/rr.out | /usr/bin/head -n 30 | /usr/bin/cut -c1-600 | say "$a-err"
	/bin/ls /Users/*/Library/Logs/DiagnosticReports/*.ips /Library/Logs/DiagnosticReports/*.ips 2>/dev/null | while read -r r; do
		echo "$before" | /usr/bin/grep -qF "$(/usr/bin/basename "$r")" || { c "$a crash-report $r"; /bin/cp "$r" /var/tmp/; }
	done
	/usr/bin/pkill -f "$DEST/$a.app/"; /bin/sleep 3
	$R/anathema-translated --state $ST --translator $R/m27aot --undo "$APP" 2>&1 | say "$a-undo"
	if /usr/bin/diff -r "$R/Apps/$a.app" "$APP" >/dev/null 2>&1; then c "$a UNDO-IDENTICAL"; else c "$a UNDO-DIFFERS"; fi
done
/bin/kill $daemon
/usr/bin/grep -v '^translated ' /var/tmp/rr-daemon.log | /usr/bin/cut -c1-600 | say daemon
for f in $ST/logs/*.json; do /usr/bin/fold -w 800 "$f"; done | say report
c "DONE"
} | /usr/bin/tee /var/tmp/rr-result.txt
