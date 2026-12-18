#!/bin/sh
# test-only probe (root, from com.anathema.comptest.plist): opens Anathema.app in the logged-in session once, then
# reports the app, the updater and the ESP state to the serial console every 15 s as "comp:" lines.
c() { echo "comp: $*" > /dev/console; }
t() { "$@" 2>&1; }
c "probe up $(/bin/date) bootargs: $(/usr/sbin/sysctl -n kern.bootargs)"
opened=0; n=0
while :; do
	u=$(/usr/bin/stat -f %u /dev/console)
	app=$(/bin/ps -ax -o pid=,comm= | /usr/bin/grep -c '/Anathema.app/Contents/MacOS/Anathema$')
	if [ "$u" != 0 ] && [ "$app" = 0 ] && [ $opened -lt 5 ] && /bin/ps -ax -o comm | /usr/bin/grep -q "Finder$"; then
		[ $opened = 0 ] && { /bin/sleep 20; c "feed check: $(/usr/bin/curl -s -m 10 -o /dev/null -w '%{http_code}' http://10.0.2.2:8088/releases.json)"; }
		# open --stderr keeps the app's stderr (m27aot faults of a uid-501 process only show up there)
		# in the background: open can block, and a stuck probe reports nothing
		/bin/launchctl asuser "$u" /usr/bin/open -a /Applications/Anathema.app --stdout /tmp/anathema.out --stderr /tmp/anathema.err > /dev/console 2>&1 &
		c "open #$opened as uid $u"
		opened=$((opened + 1))
	fi
	# new stderr of the app since the last round, minus dyld's harmless open() noise
	sz=$(/usr/bin/stat -f %z /tmp/anathema.err 2>/dev/null || echo 0)
	if [ "$sz" -gt "${seen:-0}" ]; then
		/usr/bin/tail -c +$((${seen:-0} + 1)) /tmp/anathema.err | /usr/bin/grep -v "open() failed due to 2" | /usr/bin/head -n 40 | while IFS= read -r l; do c "app-err $l"; done
		seen=$sz
	fi
	c "reports $(/bin/ls -t /Library/Logs/DiagnosticReports /Users/*/Library/Logs/DiagnosticReports 2>/dev/null | /usr/bin/grep -i anathema | /usr/bin/head -3 | /usr/bin/tr '\n' ' ')"
	for r in /Users/*/Library/Logs/DiagnosticReports/Anathema*.ips /Library/Logs/DiagnosticReports/Anathema*.ips; do
		[ -f "$r" ] && [ ! -f "$r.sent" ] && { /usr/bin/head -c 6000 "$r" | /usr/bin/tr '\n' ' ' | /usr/bin/fold -w 900 | while IFS= read -r l; do c "ips $l"; done; : > "$r.sent"; }
	done
	c "n=$n console=$u app=$(/bin/ps -ax -o pid=,comm= | /usr/bin/grep -c '/Anathema.app/Contents/MacOS/Anathema$') helper=$(/bin/ps -ax -o pid=,comm= | /usr/bin/grep -c anathema-update-helper)"
	c "status $(/usr/bin/tr -d '\n' < /Library/Anathema/Updates/status.json 2>/dev/null)"
	c "install $(/usr/bin/tr -d '\n ' < /Library/Anathema/install.json 2>/dev/null)"
	c "requests $(/bin/ls -A /Library/Anathema/Updates/requests 2>&1 | /usr/bin/tr '\n' ' ')"
	# the helper's whole stderr and stdout whenever they grow (the 3-line tails below cut a Rust panic off)
	for f in err log; do
		z=$(/usr/bin/stat -f %z /Library/Logs/Anathema/updater.$f 2>/dev/null || echo 0)
		eval "w=\${seen_$f:-0}"
		if [ "$z" -gt "$w" ]; then
			/usr/bin/tail -c +$((w + 1)) /Library/Logs/Anathema/updater.$f | /usr/bin/head -n 60 | while IFS= read -r l; do c "updater-$f $l"; done
			eval "seen_$f=$z"
		fi
	done
	c "log $(/usr/bin/tail -n 3 /Library/Logs/Anathema/updater.log 2>/dev/null | /usr/bin/tr '\n' '|') err $(/usr/bin/tail -n 3 /Library/Logs/Anathema/updater.err 2>/dev/null | /usr/bin/tr '\n' '|')"
	c "job $(t /bin/launchctl print system/net.summyt.anathema.updater | /usr/bin/grep -E 'state|path|last exit|runs' | /usr/bin/tr -s ' \n' ' ')"
	c "crashes $(/bin/ls /Library/Logs/DiagnosticReports /Users/*/Library/Logs/DiagnosticReports 2>/dev/null | /usr/bin/grep -iE 'anathema' | /usr/bin/tr '\n' ' ')"
	c "staged $(/bin/ls /Users/*/Library/Caches/Anathema/updates/* 2>/dev/null | /usr/bin/tr '\n' ' ')"
	n=$((n + 1)); /bin/sleep 15
done
