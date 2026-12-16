#!/bin/sh
# test-only probe for the boot-counter fallback (installed in place of comptest.sh, see mk.sh). Each boot it reports
# the boot args, updater status and install.json as "comp:" serial lines, opens Anathema.app once, then does what the
# QEMU host's feed says in /cmd: "none", or "apply VERSION FILE..." (drop that signed release into the helper's spool,
# wait for it, restart).
c() { echo "comp: $*" > /dev/console; }
F=http://10.0.2.2:8093
report() {
	c "status $(/usr/bin/tr -d '\n' < /Library/Anathema/Updates/status.json 2>/dev/null)"
	c "install $(/usr/bin/tr -d '\n ' < /Library/Anathema/install.json 2>/dev/null)"
}
c "probe up $(/bin/date) bootargs: $(/usr/sbin/sysctl -n kern.bootargs)"
/bin/sleep 45
report
c "log $(/usr/bin/tail -n 4 /Library/Logs/Anathema/updater.log 2>/dev/null | /usr/bin/tr '\n' '|')"
cmd=$(/usr/bin/curl -s -m 20 $F/cmd)
c "cmd: $cmd"
set -- $cmd
if [ "$1" = apply ]; then
	v=$2; shift 2
	S=/private/var/tmp/stage-$v; /bin/rm -rf "$S"; /bin/mkdir -p "$S"
	for f in manifest.json manifest.json.sig "$@"; do /usr/bin/curl -s -m 120 -o "$S/$f" "$F/$v/$f" || c "download failed $f"; done
	Q=/Library/Anathema/Updates/requests
	printf '{"action":"apply","staged":"%s"}' "$S" > $Q/.fb.tmp; /bin/mv $Q/.fb.tmp $Q/fb.json
	i=0; while [ $i -lt 60 ]; do /bin/sleep 5; /usr/bin/grep -qE '"state": *"(done|failed)"' /Library/Anathema/Updates/status.json 2>/dev/null && break; i=$((i + 1)); done
	report
	c "restarting"; /bin/sync; /bin/sleep 5; /sbin/reboot
fi
u=$(/usr/bin/stat -f %u /dev/console)
[ "$u" != 0 ] && /bin/launchctl asuser "$u" /usr/bin/open -a /Applications/Anathema.app > /dev/console 2>&1 &
while :; do /bin/sleep 30; report; done
