#!/bin/sh
# test.sh ("t" on the stick): is the desktop drawn by the card, and how fast? About three minutes; run it on the desktop, in Terminal:
#
#     sudo sh /Volumes/NAME/card/desktop/t
#
# Running it also tells the guard that somebody sees the desktop (install.sh, "ok"). Every step is written to the stick before it starts and has a time limit;
# a new error of the card, or a WindowServer that ended, stops the rest. Results: desktop-DATE.txt and .png beside this file. DESKTOP_GPU=llvmpipe: in a VM
# without a card, where the processor stands in for it. MIT licence.
D=$(cd "$(dirname "$0")" && pwd); [ "$(id -u)" = 0 ] || { echo "This needs sudo:  sudo sh $0"; exit 1; }
GPU=${DESKTOP_GPU:-NVIDIA}; U=${SUDO_USER:-}; { [ -n "$U" ] && [ "$U" != root ]; } || U=$(stat -f %Su /dev/console)
I=$(id -u "$U") && [ "$I" != 0 ] || { echo "nobody is logged in on the screen"; exit 1; }
S=$(date +%m%d-%H%M%S); O="$D"; ( echo > "$O/desktop-$S.txt" ) 2>/dev/null || { O=/private/var/root; echo "The stick cannot be written: the results go to $O"; }
R="$O/desktop-$S.txt"; T=$(mktemp -d /private/tmp/desktop.XXXXXX) && chmod 755 "$T" && cp -X "$D/bin/deskmove" "$D/bin/mtlwin" "$D/bin/shorts" "$T/" && chmod 755 "$T/deskmove" "$T/mtlwin" "$T/shorts" || exit 1
save() { echo "$*" >> "$R"; sync; }
tell() { echo "$*"; save "$*"; }
xids() { dmesg 2>/dev/null | grep -a -c "Xid"; }
ws() { pgrep -x WindowServer | paste -sd' ' -; }
num() { ioreg -r -c NVCleanFB -d 1 2>/dev/null | sed -n "s/.*\"NVCleanPipe$1\" = \([0-9]*\).*/\1/p" | head -1; }
irq() { ioreg -r -c NVCleanGPU -d 1 2>/dev/null | sed -n 's/.*"NVCleanInterrupt" = "\(.*\)"/\1/p' | head -1; }
storms() { irq | sed -n 's/.*storms \([0-9]*\).*/\1/p'; }
blank() { ioreg -r -c NVCleanFB -d 1 2>/dev/null | sed -n "s/.*\"NVCleanBlank$1\" = \"*\([^\"]*\)\"*/\1/p" | head -1; }
as() { launchctl asuser "$I" sudo -u "$U" "$@"; }
no=0; STOP=; X0=$(xids); W0=$(ws)
step() { # LIMIT NAME COMMAND...: its output is in $T/out
	max=$1; n=$2; shift 2; [ -z "$STOP" ] || { tell "not run  $n"; return 1; }
	save "-- $n: running"; ( cd "$T" && "$@" ) > "$T/out" 2>&1 < /dev/null & p=$!; t=0
	while kill -0 $p 2>/dev/null && [ $t -lt $((max * 5)) ]; do sleep 0.2; t=$((t + 1)); done
	if kill -0 $p 2>/dev/null; then pkill -9 -U "$I" -f "^$T/"; kill -9 $p; wait $p 2>/dev/null; echo "no end after $max s" >> "$T/out"; e=99; else wait $p; e=$?; fi
	grep -a -v "^dyld\[" "$T/out" | cut -c1-300 >> "$R"; sync
	[ "$(ws)" = "$W0" ] || STOP="WindowServer ended during $n"; [ "$(xids)" -le "$X0" ] || STOP="the card reported an error (Xid) during $n"
	return $e; }
res() { [ "$1" = 0 ] && tell "ok    $2" || { tell "FAIL  $2"; no=$((no + 1)); }; }
said() { grep -a "$1" "$T/out" | tail -1 | cut -c1-120; }
save "The desktop on the card, $(date -u '+%Y-%m-%d %H:%M:%S') UTC, macOS $(sw_vers -buildVersion)"
save "driver: $(tail -1 /private/var/db/nvclean.history 2>/dev/null | sed 's/ *$//')"
save "boot line: $(sysctl -n kern.bootargs | tr ' ' '\n' | grep -v -i uuid | paste -sd' ' -)"

: > "$T/out"; case " $(sysctl -n kern.bootargs) " in *" nvc_pipe=1 "*) r=0;; *) r=1; STOP="this start does not use the card for the desktop";; esac; res $r "nvc_pipe=1 is on the boot line"
if [ -z "$STOP" ]; then
	step 60 "the installed files" sh "$D/i" check; res $? "the installed files are right"
	lsof -p "$(echo "$W0" | tr ' ' ,)" 2>/dev/null > "$T/lsof"; grep -q libanametal "$T/lsof"; res $? "WindowServer uses our Metal layer"
	drv=$(grep -o "libvulkan_[a-z]*" "$T/lsof" | sort -u | paste -sd, -); case "$GPU $drv" in "NVIDIA "*nouveau*|"llvmpipe "*lvp*) r=0;; *) r=1;; esac; res $r "and the Vulkan driver below it is right for $GPU: ${drv:-none}"
	a=$(num Frames); b=$(num Picture); [ "${a:-0}" -gt 0 ] && [ "${b:-0}" -gt 0 ]; r=$?; res $r "the display shows its frames: $a, looks with a picture $b, black $(num Black)"
	[ $r = 0 ] && sh "$D/i" ok >> "$R" 2>&1
	step 100 still as "$T/deskmove" still 5; save "$(said deskmove)"
	c0=$(blank Card); t0=$(blank Timer)
	step 60 move as "$T/deskmove" move 10; r=$?; res $r "a moving window: $(said deskmove | sed 's/^deskmove move: //')"
	# the vertical blank while it moved (the display pipe listens only then): from the card, or did the timer have to do it?
	if [ -z "$c0" ]; then tell "--    no vertical blank from the driver (nvc_vbl=0): the accelerator's own timer does it"
	else c1=$(blank Card); t1=$(blank Timer); c=$((c1 - c0)); t=$((t1 - t0)); [ $c -gt 100 ] && [ $t = 0 ] && r=ok || r=--; tell "$r    vertical blanks in that time: $c from the card, $t from the timer"; tell "      $(blank "")"; fi
	step 30 scroll as "$T/deskmove" scroll 10; r=$?; res $r "a scrolling text: $(said deskmove | sed 's/^deskmove scroll: //')"
	step 60 window as env ANATHEMA_METAL=1 ANATHEMA_METAL_VK="$GPU" "$T/mtlwin" --seconds 10 --size 1280x800; r=$?; res $r "the Metal window: $(said "fps\|frames")"
	# only to compare (docs/DESKTOP-TU116.md, "The window at 15.6 frames a second"): is it the size, or the pace at which macOS takes frames?
	step 20 "small window" as env ANATHEMA_METAL=1 ANATHEMA_METAL_VK="$GPU" "$T/mtlwin" --seconds 5 --size 160x100; tell "--    the same, 160x100: $(said "^window")"
	step 20 "window without sync" as env MTLWIN_NOSYNC=1 ANATHEMA_METAL=1 ANATHEMA_METAL_VK="$GPU" "$T/mtlwin" --seconds 5 --size 1280x800; tell "--    the same, not waiting for the display: $(said "^window")"
	if [ -z "$STOP" ]; then # macOS refuses it in some places, whoever draws the desktop: that says nothing about the card
		step 20 screenshot launchctl asuser "$I" screencapture -x "$T/s.png"
		if [ -s "$T/s.png" ] && cp -X "$T/s.png" "$O/desktop-$S.png"; then res 0 "a screenshot: desktop-$S.png"; else tell "--    macOS gives no screenshot here: please take a photo of the screen"; fi; fi
	# very many short jobs: an older driver took their interrupts for a storm and switched the interrupt off (docs/DESKTOP-TU116.md)
	s0=$(storms); step 30 "short jobs" as env ANATHEMA_METAL=1 ANATHEMA_METAL_VK="$GPU" "$T/shorts" 6; r=$?; res $r "$(said "^shorts")"; sleep 1; s1=$(storms)
	if [ -n "$s1" ]; then [ "$s1" = "${s0:-0}" ]; res $? "no new interrupt storm: $s1 since the start"; tell "      interrupts: $(irq)"
	elif [ "$GPU" = NVIDIA ]; then res 1 "interrupt storms: not known, the driver has counted no interrupt of the card"; else tell "--    interrupt storms: not known, no interrupt of a card here"; fi
	[ "$(ws)" = "$W0" ]; res $? "WindowServer never ended"
	[ "$(xids)" -le "$X0" ]; res $? "no new error of the card"
fi
save ""; save "== the guard"; tail -n 30 /private/var/db/anathema-desktop.log >> "$R" 2>/dev/null
save "== the framebuffer"; ioreg -r -c NVCleanFB -d 1 | grep "NVClean" | cut -c1-360 >> "$R"
save "== the driver's messages"; dmesg | grep -a "nvclean\|NVRM\|Xid\|anathema-\(ga\|dp\)" | tail -n 150 | cut -c1-300 >> "$R"
echo; [ -z "$STOP" ] || tell "STOPPED: $STOP"
[ $no = 0 ] && [ -z "$STOP" ] && r=0 || r=1; tell "RESULT $([ $r = 0 ] && echo PASS || echo "FAIL ($no wrong)")"; echo "All of it is in $R"
for f in out lsof s.png deskmove mtlwin shorts; do [ ! -e "${T:?}/${f:?}" ] || unlink "${T:?}/${f:?}"; done; rmdir "${T:?}"; sync; exit $r
