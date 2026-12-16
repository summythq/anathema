#!/bin/sh
# arm64 app translation guest test (root, test VM with a logged-in desktop): translate every app in Apps/ inside the
# guest with anathema-translated + m27aot, install them, launch each in the session and watch it.
# usage: sh guest-test.sh [APPNAME]   (expects m27aot, rt/, anathema-translated and Apps/ beside it; default RRTest, then Maccy). Output: /var/tmp/rr-result.txt
c() { echo "rr: $*"; }
say() { while IFS= read -r l; do c "$1 $l"; done; }
R=$(cd "$(/usr/bin/dirname "$0")" && pwd -P); ST=/Library/Anathema/Translation
apps=${1:-RRTest Maccy}
exec 2>&1
{
c "start $(/bin/date) os $(/usr/bin/sw_vers -buildVersion) arch $(/usr/bin/uname -m)"
u=$(/usr/bin/stat -f %u /dev/console)
c "session uid $u"
/bin/rm -rf $ST
t0=$(/bin/date +%s)
$R/anathema-translated --state $ST --translator $R/m27aot --watch $R/Apps --once 2>&1 | say daemon
c "translate secs $(($(/bin/date +%s) - t0))"
/bin/cat $ST/logs/*.json | /usr/bin/fold -w 800 | say report
for a in $apps; do
	APP=/Applications/$a.app
	/usr/bin/pkill -x $a; /bin/rm -rf $APP; /bin/cp -R $R/Apps/$a.app $APP
	/usr/bin/awk -F'\t' -v app="$R/Apps/$a.app" '$2==app && $5=="ready"{print $1"\t"$6}' $ST/manifest.tsv |
	while IFS="$(printf '\t')" read -r f o; do /bin/cp "$o" "$APP/${f#$R/Apps/$a.app/}"; c "installed ${f#$R/Apps/}"; done
	/usr/sbin/chown -R root:wheel $APP
	c "$a arch $($R/m27aot --arch $APP/Contents/MacOS/$a)"
	before=$(/bin/ls /Users/*/Library/Logs/DiagnosticReports /Library/Logs/DiagnosticReports 2>/dev/null)
	/bin/rm -f /tmp/$a.err /tmp/$a.out
	/bin/launchctl asuser "$u" /usr/bin/open --stdout /tmp/$a.out --stderr /tmp/$a.err $APP 2>&1 | say open
	n=0
	while [ $n -lt 8 ]; do
		/bin/sleep 15; n=$((n + 1))
		c "$a t=$((n * 15)) running=$(/bin/ps -ax -o comm= | /usr/bin/grep -c "/$a.app/Contents/MacOS/$a\$")"
	done
	/usr/bin/grep -v 'open() failed due to 2' /tmp/$a.err /tmp/$a.out | /usr/bin/head -n 40 | /usr/bin/cut -c1-600 | say "$a-err"
	for r in /Users/*/Library/Logs/DiagnosticReports/$a*.ips /Library/Logs/DiagnosticReports/$a*.ips; do
		[ -f "$r" ] && ! echo "$before" | /usr/bin/grep -qF "$(/usr/bin/basename "$r")" && { c "crash-report $r"; /bin/cp "$r" /var/tmp/; }
	done
	c "$a screenshot now, please"
done
c "DONE"
} | /usr/bin/tee /var/tmp/rr-result.txt
