#!/bin/sh
# test-only probe (root, from com.anathema.comptest.plist): opens Anathema.app in the logged-in session once, then
# reports the app, the updater and the ESP state to the serial console every 15 s as "comp:" lines.
c() { echo "comp: $*" > /dev/console; }
t() { "$@" 2>&1; }
c "probe up $(/bin/date) bootargs: $(/usr/sbin/sysctl -n kern.bootargs)"
opened=0; n=0
while :; do
	u=$(/usr/bin/stat -f %u /dev/console)
	if [ $opened = 0 ] && [ "$u" != 0 ] && /bin/ps -ax -o comm | /usr/bin/grep -q "Finder$"; then
		/bin/sleep 20
		c "open as uid $u: $(t /bin/launchctl asuser "$u" /usr/bin/open -a /Applications/Anathema.app)"
		opened=1
	fi
	c "n=$n console=$u app=$(/bin/ps -ax -o pid=,comm= | /usr/bin/grep -c '/Anathema.app/Contents/MacOS/Anathema$') helper=$(/bin/ps -ax -o pid=,comm= | /usr/bin/grep -c anathema-update-helper)"
	c "status $(/usr/bin/tr -d '\n' < /Library/Anathema/Updates/status.json 2>/dev/null)"
	c "install $(/usr/bin/tr -d '\n ' < /Library/Anathema/install.json 2>/dev/null)"
	c "requests $(/bin/ls -A /Library/Anathema/Updates/requests 2>&1 | /usr/bin/tr '\n' ' ')"
	c "log $(/usr/bin/tail -n 3 /Library/Logs/Anathema/updater.log 2>/dev/null | /usr/bin/tr '\n' '|') err $(/usr/bin/tail -n 3 /Library/Logs/Anathema/updater.err 2>/dev/null | /usr/bin/tr '\n' '|')"
	c "job $(t /bin/launchctl print system/net.summyt.anathema.updater | /usr/bin/grep -E 'state|path|last exit|runs' | /usr/bin/tr -s ' \n' ' ')"
	c "crashes $(/bin/ls /Library/Logs/DiagnosticReports /Users/*/Library/Logs/DiagnosticReports 2>/dev/null | /usr/bin/grep -iE 'anathema' | /usr/bin/tr '\n' ' ')"
	c "staged $(/bin/ls /Users/*/Library/Caches/Anathema/updates/* 2>/dev/null | /usr/bin/tr '\n' ' ')"
	n=$((n + 1)); /bin/sleep 15
done
