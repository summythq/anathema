#!/bin/sh
# test.sh ("t" on the stick): is the desktop drawn by the card, how fast, and where does the time go? About five minutes; run it on the desktop, in Terminal:
#
#     sudo sh /Volumes/NAME/card/desktop/t
#
# Running it also tells the guard that somebody sees the desktop (install.sh, "ok"). Every step is written to the stick before it starts and has a time limit;
# a new error of the card, or a WindowServer that ended, stops the rest. Results: desktop-DATE.txt and .png beside this file. DESKTOP_GPU=llvmpipe: in a VM
# without a card, where the processor stands in for it.
#
# The middle part compares ways to bring a frame to the screen, all in this one start (pipectl.c). It asks you to drag a window by hand twice, 10 seconds each,
# and which time was better. One press of return starts both, after 20 seconds in which the mouse can take the keyboard's place (a PC with two USB ports). At the end the switches are as the boot line says. MIT licence.
D=$(cd "$(dirname "$0")" && pwd); [ "$(id -u)" = 0 ] || { echo "This needs sudo:  sudo sh $0"; exit 1; }
GPU=${DESKTOP_GPU:-NVIDIA}; U=${SUDO_USER:-}; { [ -n "$U" ] && [ "$U" != root ]; } || U=$(stat -f %Su /dev/console)
I=$(id -u "$U") && [ "$I" != 0 ] || { echo "nobody is logged in on the screen"; exit 1; }
S=$(date +%m%d-%H%M%S); O="$D"; ( echo > "$O/desktop-$S.txt" ) 2>/dev/null || { O=/private/var/root; echo "The stick cannot be written: the results go to $O"; }
R="$O/desktop-$S.txt"; T=$(mktemp -d /private/tmp/desktop.XXXXXX) && chmod 755 "$T" && cp -X "$D/bin/deskmove" "$D/bin/mtlwin" "$D/bin/shorts" "$D/bin/pipectl" "$T/" && chmod 755 "$T/deskmove" "$T/mtlwin" "$T/shorts" "$T/pipectl" || exit 1
save() { echo "$*" >> "$R"; sync; }
tell() { echo "$*"; save "$*"; }
xids() { dmesg 2>/dev/null | grep -a -c "Xid"; }
ws() { pgrep -x WindowServer | paste -sd' ' -; }
num() { ioreg -r -c NVCleanFB -d 1 2>/dev/null | sed -n "s/.*\"NVCleanPipe$1\" = \([0-9]*\).*/\1/p" | head -1; }
irq() { ioreg -r -c NVCleanGPU -d 1 2>/dev/null | sed -n 's/.*"NVCleanInterrupt" = "\(.*\)"/\1/p' | head -1; }
storms() { irq | sed -n 's/.*storms \([0-9]*\).*/\1/p'; }
blank() { ioreg -r -c NVCleanFB -d 1 2>/dev/null | sed -n "s/.*\"NVCleanBlank$1\" = \"*\([^\"]*\)\"*/\1/p" | head -1; }
as() { launchctl asuser "$I" sudo -u "$U" "$@"; }
arg() { sysctl -n kern.bootargs | tr ' ' '\n' | sed -n "s/^$1=//p" | tail -1; }       # a number on the boot line
onoff() { case "${1:-$2}" in 0) echo off;; *) echo on;; esac; }
cpu() { ps -o time= -p "$(pgrep -x WindowServer | head -1)" 2>/dev/null | awk -F: '{ s = 0; for (i = 1; i <= NF; i++) s = s * 60 + $i; print s }'; }
as_the_line_says() { "$T/pipectl" hold "$(onoff "$(arg nvc_pipehold)" 1)" queue "$(onoff "$(arg nvc_pipequeue)" 0)" boost "$(arg nvc_boost | grep '^[012]$' || echo 0)" > /dev/null 2>&1; }
count() { n=$1; while [ $n -gt 0 ]; do printf '\rDragging, %s, starts in %2d s ' "$2" $n; sleep 1; n=$((n - 1)); done; echo; }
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
	if ! "$T/pipectl" hold on > "$T/out" 2>&1; then tell "--    this driver has no switches to compare with: $(tail -1 "$T/out")"; else
		tell "      the same window, 8 seconds each way. Longest gaps and all numbers: in the file"
		for way in "off off 0 as before" "on off 0 WindowServer goes on while the card draws" "on on 0 and the copies on their own engine" "on on 2 and the highest clocks" "on off 2 the highest clocks, copies as before" "off off 0 as before, again"; do
			[ -z "$STOP" ] || break; h=${way%% *}; w=${way#* }; q=${w%% *}; w=${w#* }; b=${w%% *}; w=${w#* }
			"$T/pipectl" hold "$h" queue "$q" boost "$b" >> "$R" 2>&1; sleep 1; c0=$(cpu)
			( sleep 2.5; "$T/pipectl" measure on ) >> "$R" 2>&1 & mp=$!       # deskmove shows its window and holds it still for 1.5 s: those two gaps are not the desktop's
			step 40 "$w" as "$T/deskmove" move 8; wait $mp; f=$(said deskmove | sed 's/^deskmove move: \([0-9.]*\).*/\1/')
			"$T/pipectl" measure off > "$T/m" 2>&1; cat "$T/m" >> "$R"; save "  WindowServer's processor time: $(echo "$(cpu) $c0" | awk '{ printf "%.2f", $1 - $2 }') s"; sync
			long=$(sed -n 's/^ *\([0-9]*\) us at .*most of it \([^:]*\):.*/\1 \2/p' "$T/m" | head -1); tell "--    $(printf '%-46s' "$w") ${f:-?} a second, longest gap ${long:-?}" ; done
		as_the_line_says
		if [ -t 0 ] && [ -z "$STOP" ]; then
			echo; echo "Now by hand: after return there are 20 seconds, to put the mouse in the keyboard's place if you must. Then take this window by its title bar and"
			echo "drag it around FAST for 10 seconds, let go, and once more for 10 seconds. The stick stays where it is."
			printf "Ready? Press return. "; read -r x; count 20 "the first time"
			for k in 1 2; do [ $k = 1 ] && h=off || { h=on; count 5 "the second time"; }; "$T/pipectl" hold $h > /dev/null 2>&1; "$T/pipectl" measure on > /dev/null; printf '\a'; echo "DRAG NOW ($k of 2) ..."; sleep 10
				save "-- dragged by hand, number $k (hold $h)"; "$T/pipectl" measure off > "$T/m" 2>&1; cat "$T/m" >> "$R"; sync; printf '\a'; echo "Stop."; done
			echo "That was all by hand: the keyboard can go back."
			printf "Which one was smoother, 1, 2, or the same (s)? "; read -r x; save "smoother by hand: $x (1: as before, 2: WindowServer goes on while the card draws)"
			tell "      by hand: noted"; as_the_line_says; fi
		[ -n "$STOP" ] || { ( sleep 3; sample WindowServer 3 -mayDie -file "$T/sample" > "$T/said" 2>&1 ) & sp=$!; step 30 "a look into WindowServer" as "$T/deskmove" move 6; wait $sp; if [ -s "$T/sample" ]; then head -c 400000 "$T/sample" > "$O/windowserver-$S.txt"; else tell "--    macOS gives no look into WindowServer: $(tail -1 "$T/said" | cut -c1-120)"; fi; }
	fi
	step 30 scroll as "$T/deskmove" scroll 10; r=$?; res $r "a scrolling text: $(said deskmove | sed 's/^deskmove scroll: //')"
	step 60 window as env ANATHEMA_METAL=1 ANATHEMA_METAL_VK="$GPU" "$T/mtlwin" --seconds 10 --size 1280x800; r=$?; res $r "the Metal window: $(said "fps\|frames")"
	# macOS has this app draw its large list itself; without a Metal device the list is blank (gate.m, kWithDisplay). A program of that name must get one unasked
	cp "$T/mtlwin" "$T/Activity Monitor"; step 30 "Activity Monitor's device" as "$T/Activity Monitor" --seconds 3 --size 320x200; r=$?; res $r "Activity Monitor gets the card for its list: $(said "^window")"
	# WindowServer died of this filter on 26C62 (metal/runtime/nullcall.mm); Digital Color Meter uses it
	wsnow=$(pgrep -x WindowServer); step 20 "display-aware filter" as "$T/deskmove" invert 3; sleep 2; [ -n "$wsnow" ] && [ "$(pgrep -x WindowServer)" = "$wsnow" ]; res $? "WindowServer survives a filter that asks for the display's inversion"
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
save ""; save "== the Metal layer in WindowServer"; # the other styles come out without their text on this macOS. "compiled in N ms": WindowServer stood still for that long, once for each new shader
step 60 "its messages" sh -c "log show --last boot --style syslog --predicate 'subsystem == \"net.summyt.anathema\" AND process == \"WindowServer\"' | sed 's/^[^]]*][^]]*] //' | tail -n 300" || true
c=$(grep -a "compiled in [0-9]* ms" "$T/out" | sed 's/.*compiled in \([0-9]*\) ms.*/\1/' | sort -n | awk '{ n++; m = $1 } END { print n + 0, m + 0 }'); tell "--    shaders WindowServer waited for, 100 ms or more each, since the start: ${c% *}, longest ${c#* } ms"
save "== the guard"; tail -n 30 /private/var/db/anathema-desktop.log >> "$R" 2>/dev/null
save "== the framebuffer"; ioreg -r -c NVCleanFB -d 1 | grep "NVClean" | cut -c1-360 >> "$R"
save "== the driver's messages"; dmesg | grep -a "nvclean\|NVRM\|Xid\|anathema-\(ga\|dp\)" | tail -n 150 | cut -c1-300 >> "$R"
echo; [ -z "$STOP" ] || tell "STOPPED: $STOP"
[ $no = 0 ] && [ -z "$STOP" ] && r=0 || r=1; tell "RESULT $([ $r = 0 ] && echo PASS || echo "FAIL ($no wrong)")"; echo "All of it is in $R"
for f in out m sample said lsof s.png "Activity Monitor" deskmove mtlwin shorts pipectl; do [ ! -e "${T:?}/${f:?}" ] || unlink "${T:?}/${f:?}"; done; rmdir "${T:?}"; sync; exit $r
