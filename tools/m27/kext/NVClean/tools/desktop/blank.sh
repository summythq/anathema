#!/bin/sh
# blank.sh ("b" on the stick): the vertical blank and the card's interrupt on any boot line, about a minute, in Terminal on the desktop:
#
#     sudo sh /Volumes/NAME/card/b
#
# Run it in two boots, one of them with nvc_vbl=0 on the line, and compare (docs/VBLANK.md). It changes nothing. The Metal windows need the Metal layer and
# anametal=1; without them the rest is still written down. Every step has a time limit. Result: blank-DATE.txt beside this file. BLANK_GPU=llvmpipe: in a VM. MIT licence.
D=$(cd "$(dirname "$0")" && pwd); [ "$(id -u)" = 0 ] || { echo "This needs sudo:  sudo sh $0"; exit 1; }
GPU=${BLANK_GPU:-NVIDIA}; U=${SUDO_USER:-}; { [ -n "$U" ] && [ "$U" != root ]; } || U=$(stat -f %Su /dev/console)
I=$(id -u "$U") && [ "$I" != 0 ] || { echo "nobody is logged in on the screen"; exit 1; }
S=$(date +%m%d-%H%M%S); O="$D"; ( echo > "$O/blank-$S.txt" ) 2>/dev/null || { O=/private/var/root; echo "The stick cannot be written: the result goes to $O"; }
R="$O/blank-$S.txt"; T=$(mktemp -d /private/tmp/blank.XXXXXX) && chmod 755 "$T" && cp -X "$D/desktop/bin/mtlwin" "$D/desktop/bin/shorts" "$T/" && chmod 755 "$T/mtlwin" "$T/shorts" || exit 1
tell() { echo "$*"; echo "$*" >> "$R"; sync; }
prop() { ioreg -r -c "$1" -d 1 2>/dev/null | sed -n "s/.*\"$2\" = \"*\([^\"]*\)\"*/\1/p" | head -1; }
storms() { prop NVCleanGPU NVCleanInterrupt | sed -n 's/.*storms \([0-9]*\).*/\1/p'; }
run() { # LIMIT COMMAND...: as the user; the line with its result, or its last one
	max=$(($1 * 5)); shift; echo "-- $*: running" >> "$R"; sync
	launchctl asuser "$I" sudo -u "$U" env ANATHEMA_METAL=1 ANATHEMA_METAL_VK="$GPU" "$@" > "$T/out" 2>&1 < /dev/null & p=$!; t=0
	while kill -0 $p 2>/dev/null && [ $t -lt $max ]; do sleep 0.2; t=$((t + 1)); done
	kill -0 $p 2>/dev/null && { pkill -9 -U "$I" -f "^$T/"; kill -9 $p; echo "no end in time" >> "$T/out"; }; wait $p 2>/dev/null
	grep -a "^window\|^shorts" "$T/out" | tail -1 | cut -c1-150 | grep . || grep -a -v "^dyld\[" "$T/out" | tail -1 | cut -c1-150; }
X0=$(dmesg 2>/dev/null | grep -a -c Xid); s0=$(storms)
tell "The vertical blank, $(date -u '+%Y-%m-%d %H:%M:%S') UTC, macOS $(sw_vers -buildVersion)"
tell "driver: $(tail -1 /private/var/db/nvclean.history 2>/dev/null | sed 's/ *$//')"
tell "boot line: $(sysctl -n kern.bootargs | tr ' ' '\n' | grep -v -i uuid | paste -sd' ' -)"
c0=$(prop NVCleanFB NVCleanBlankCard); t0=$(prop NVCleanFB NVCleanBlankTimer)
tell "window 1280x800:       $(run 30 "$T/mtlwin" --seconds 8 --size 1280x800)"
tell "window 160x100:        $(run 20 "$T/mtlwin" --seconds 5 --size 160x100)"
tell "window without sync:   $(run 20 env MTLWIN_NOSYNC=1 "$T/mtlwin" --seconds 5 --size 1280x800)"
b=$(prop NVCleanFB NVCleanBlank); c1=$(prop NVCleanFB NVCleanBlankCard); t1=$(prop NVCleanFB NVCleanBlankTimer)
if [ -z "$b" ]; then tell "vertical blank:        none from the driver (nvc_vbl=0, or no display of ours)"
else tell "vertical blank:        $((c1 - c0)) from the card and $((t1 - t0)) from the timer in that time"
	[ $((c1 - c0 + t1 - t0)) -gt 0 ] || tell "                       macOS did not listen in that time; the next line begins with who would give it"; tell "                       $b"; fi
tell "$(run 30 "$T/shorts" 6)"; sleep 1; s1=$(storms)
if [ -n "$s1" ]; then tell "interrupt storms:      $s1 since the start, ${s0:-0} before the short jobs"; else tell "interrupt storms:      not known, the driver has counted no interrupt of the card"; fi
tell "                       $(prop NVCleanGPU NVCleanInterrupt)"
tell "new errors of the card: $(($(dmesg 2>/dev/null | grep -a -c Xid) - X0))"
echo "== the driver's messages" >> "$R"; dmesg | grep -a "nvclean\|NVRM\|Xid" | tail -n 60 | cut -c1-300 >> "$R"
for f in out mtlwin shorts; do [ ! -e "${T:?}/${f:?}" ] || unlink "${T:?}/${f:?}"; done; rmdir "${T:?}"; sync; echo "All of it is in $R"
