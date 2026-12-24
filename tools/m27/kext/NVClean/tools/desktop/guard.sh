#!/bin/sh
# guard.sh ("g"): started by launchd at every start of macOS while the desktop on the card is installed (install.sh). It takes the installation back and starts
# macOS again when
#   - the last start it watched ended in the middle: a panic, a freeze, the power (a normal shutdown does not count);
#   - 150 s after its start there is no login window and no Dock, or, with nvc_pipe=1 on the boot line, no picture in the memory the display shows;
#   - WindowServer ended three times in that time;
#   - on any boot line, the accelerator serves a display that NVClean did not light. With the changed cache macOS then runs without showing anything: seen in
#     QEMU on its own graphics card, where the screen stayed at the boot text. (Without an accelerator, as with nvc=0, the desktop is there.);
#   - with nvc_pipe=1, nobody said within 10 minutes that the desktop can be seen (install.sh ok, or the test command). Once is enough, for all later starts.
# An installation or an undo that was cut off is taken back at the next start as well. It needs no screen and no keyboard. MIT licence.
K=/private/var/db/anathema-desktop; L=$K/log; O=/private/var/db/anathema-desktop.log; W=/private/var/db/anathema-desktop.why; WAIT=150 SAY=600
say() { echo "$(date -u '+%Y-%m-%d %H:%M:%S') $*" >> "$L"; tail -n 200 "$L" > "$O"; sync; }
drop() { [ ! -e "${1:?}" ] || unlink "${1:?}"; }
ST=$(cat "$K/state" 2>/dev/null); KIND=normal; case " $(sysctl -n kern.bootargs) " in *" nvc_pipe=1 "*) KIND=card;; esac
# LIMIT (fifths of a second) FILE COMMAND...: what asks the kernel or the stick may never answer when the driver is stuck. Then we go on without it
lim() { n=$1; o=$2; shift 2; "$@" > "$o" 2>/dev/null & lp=$!
	while kill -0 $lp 2>/dev/null && [ $n -gt 0 ]; do sleep 0.2; n=$((n - 1)); done; kill -9 $lp 2>/dev/null; }
num() { drop "$K/num"; lim 25 "$K/num" ioreg -r -c NVCleanFB -d 1; sed -n "s/.*\"NVCleanPipe$1\" = \([0-9]*\).*/\1/p" "$K/num" | head -1; }
has() { drop "$K/num"; lim 25 "$K/num" ioreg -r -c "$1" -d 1; grep -q "$2" "$K/num"; }
to_sticks() { for v in /Volumes/*/desktop /Volumes/*/card/desktop; do [ -f "$v/i" ] && cp -X "$O" "$v/guard-log.txt" && cp -X "$W" "$v/guard-why.txt"; done; }
nap() { sleep 3 & wait $!; t=$((t + 3)); }     # a signal is heard at once
way_back() { # why, and "stay" to go on without another start
	say "TAKING IT BACK: $1"
	if sh "$K/i" back >> "$L" 2>&1; then say "taken back"; else say "NOT ALL OF IT IS BACK; tried again at the next start"; fi
	lim 50 "$K/why" dmesg       # only now: nothing here may stand in the way of the line above
	{ echo "== why: $1"; echo "== WindowServer: $(pgrep -x WindowServer | paste -sd' ' -), frames $(num Frames), looks with a picture $(num Picture), black $(num Black)"
	  grep -a "nvclean\|NVRM\|Xid\|anathema-\(ga\|dp\)" "$K/why" | tail -n 120; } > "$W" 2>&1
	lim 100 /dev/null to_sticks
	drop "$K/run"; sync; [ -n "$2" ] && return
	say "macOS starts again"; shutdown -r now > /dev/null 2>&1 & sleep 45; reboot -q & sleep 20; reboot -nq; exit 0; }
trap 'drop "$K/run"; say "macOS shuts down"; exit 0' TERM
say "start: $KIND boot, state $ST, build $(sw_vers -buildVersion)"
case "$ST" in
new|good) ;;
undone) say "taken back before this start: the rest can go"; sh "$K/i" gone; exit 0;;
*) way_back "an installation or undo was cut off (state '$ST')" stay; exit 0;;
esac
if [ -f "$K/run" ]; then
	N=$(cat "$K/run"); [ "$ST" = new ] && way_back "the last start ($N) did not get to its end"
	[ -f "$K/twice" ] && way_back "two starts in a row did not get to their end"
	say "the last start ($N) did not get to its end"; : > "$K/twice"
fi
echo $KIND > "$K/run"; sync
t=0; ends=0; ws=; seen=; pic=
while :; do
	p=$(pgrep -x WindowServer | head -1)
	[ -n "$p" ] && [ -n "$ws" ] && [ "$p" != "$ws" ] && { ends=$((ends + 1)); say "WindowServer ended and started again ($ends)"; }
	[ -n "$p" ] && ws=$p
	[ $ends -ge 3 ] && way_back "WindowServer ended $ends times"
	[ -z "$seen" ] && [ -n "$p" ] && pgrep -x "Dock|loginwindow" > /dev/null && { seen=1; say "WindowServer and the login window are there after $t s"; }
	[ $KIND = card ] && [ -z "$pic" ] && [ "$(num Picture)" -gt 0 ] 2>/dev/null && { pic=1; say "the card's display shows a picture after $t s"; }
	if [ $t -ge $WAIT ]; then
		[ -n "$seen" ] || way_back "no login window after $t s"
		has AnathemaGA "class AnathemaGA" && ! has NVCleanFB '"NVCleanNativeMode"' && way_back "the accelerator is on a display that NVClean did not light: nothing would be shown"
		[ $KIND = normal ] || [ -n "$pic" ] || way_back "no picture on the card's display after $t s"
		[ $KIND = normal ] || [ "$ST" = good ] || [ -f "$K/seen" ] || { [ $t -ge $SAY ] && way_back "nobody said in $t s that the desktop can be seen"; nap; continue; }
		break
	fi
	nap
done
[ $KIND = card ] && [ -f "$K/seen" ] && echo good > "$K/state"
drop "$K/run"; drop "$K/twice"; say "all is well after $t s ($KIND boot, $ends restarts of WindowServer)"
