#!/bin/bash
# guardcheck.sh: host test of guard.sh and of "install.sh ok": the real files, with macOS's commands played by small stand-ins and a clock that runs as fast as
# it can. Each case says when WindowServer is there, how much processor time it has used, and from when on there is a picture. MIT licence.
here=$(cd "$(dirname "$0")" && pwd); W=$(mktemp -d); trap 'rm -rf "$W"' EXIT
one() { # NAME STATE KIND  RESULT(kept|back) FROM TO  LOGTEXT; the case's functions come from stdin
	local T="$W/$1"; mkdir -p "$T/bin" "$T/K"; cat > "$T/case"; echo 0 > "$T/now"; echo "$2" > "$T/K/state"; [ -z "$RUN" ] || echo card > "$T/K/run"; [ -z "$TWICE" ] || : > "$T/K/twice"
	sed "s#/private/var/db/anathema-desktop#$T/K#g; s#^K=$T/K; L=.K/log; O=$T/K.log; W=$T/K.why;#K=$T/K; L=\$K/log; O=$T/log; W=$T/why;#" "$here/guard.sh" > "$T/K/g"
	sed "s#/private/var/db/anathema-desktop#$T/K#g; s#^case \"\${1:-install}\" in#case \"\${1:-install}\" in\nback) state undone; exit 0;;#" "$here/install.sh" > "$T/K/i"
	cat > "$T/bin/x" <<X
#!/bin/bash
T="$T"; KIND="$3"; now=\$(cat \$T/now); pid() { echo 100; }; cpu() { echo 5; }; pic() { echo 0; }; at() { :; }; lit() { echo '"NVCleanNativeMode" = 1'; }; pipes() { :; }; args() { :; }; . \$T/case
case "\$(basename "\$0") \$*" in
"sleep 3") echo \$((now + 3)) > \$T/now; now=\$((now + 3)); at;;
"sleep 0"*) /bin/sleep 0.01;;
"sleep "*) ;;
"pgrep -x WindowServer") pid;;
"pgrep "*) [ -n "\$(pid)" ] && echo 90;;
"ps "*) s=\$(cpu); echo "\$((s / 60)):\$((s % 60)).00";;
"ioreg -r -c NVCleanFB"*) echo '"NVCleanPipePicture" = '\$(pic); lit;;
"ioreg "*) echo "class AnathemaGA"; pipes;;
"sysctl -n kern.bootsessionuuid") echo S-1;;
"sysctl "*) [ \$KIND = card ] && echo "a nvc_pipe=1 b" || echo "a \$(args) b";;
"id "*) echo 0;; "sw_vers "*) echo 26C62;; "shutdown "*) echo "\$now" > \$T/restart;;
esac
X
	chmod 755 "$T/bin/x"; for c in sleep pgrep ps ioreg sysctl id sw_vers shutdown dmesg sync reboot; do ln -s x "$T/bin/$c"; done
	PATH="$T/bin:$PATH" timeout 100 sh "$T/K/g" > "$T/out" 2>&1; local e=$? t; t=$(cat "$T/now"); [ -z "$8" ] || for i in $(seq 60); do grep -q "$8" "$T/ok" 2>/dev/null && break; /bin/sleep 0.05; done; local st; st=$(cat "$T/K/state"); local r=kept; [ "$st" = undone ] && [ -f "$T/restart" ] && r=back
	if [ $e = 0 ] && [ $r = "$4" ] && [ "$t" -ge "$5" ] && [ "$t" -le "$6" ] && grep -q "$7" "$T/K/log" && { [ -z "$8" ] || grep -q "$8" "$T/ok"; } && { [ $r = back ] || [ ! -e "$T/K/run" ]; }; then echo "ok    $1: $r after $t s"
	else echo "FAIL  $1: exit $e, $r after $t s, state $st"; sed 's/^/      /' "$T/K/log" "$T/out" "$T/ok" 2>/dev/null; : > "$W/bad"; fi; }
OK='sh $T/K/i ok > $T/ok 2>&1'
one normal-start new card kept 150 156 "all is well" "guard has noted" <<< "pic() { [ \$now -ge 9 ] && echo 4 || echo 0; }; at() { [ \$now = 60 ] && { $OK & }; }" &
one normal-later-start good card kept 150 156 "all is well" <<< 'pic() { [ $now -ge 9 ] && echo 4 || echo 0; }' &
one plain-line new normal kept 150 156 "all is well" <<< '' &
one slow-first-start new card kept 255 270 "waiting on" "guard has noted" <<< "cpu() { echo \$((now * 7 / 10)); }; pic() { [ \$now -ge 230 ] && echo 1 || echo 0; }; at() { [ \$now = 255 ] && { $OK & }; }" &
one slow-later-start good card kept 230 236 "waiting on" <<< 'cpu() { echo $((now * 7 / 10)); }; pic() { [ $now -ge 230 ] && echo 1 || echo 0; }' &
one black-and-idle new card back 150 156 "is not working on one" <<< '' &
one black-idle-later good card back 150 156 "is not working on one" <<< '' &
one works-then-idle new card back 330 366 "is not working on one" <<< 'cpu() { [ $now -lt 330 ] && echo $((now * 7 / 10)) || echo 231; }' &
one black-and-busy new card back 600 606 "no picture on the card's display after 60" <<< 'cpu() { echo $now; }' &
one nobody-says new card back 600 606 "nobody said" <<< 'pic() { echo 3; }' &
one ok-without-picture new card kept 150 156 "somebody sees" "guard has noted" <<< "at() { [ \$now = 90 ] && { $OK & }; }" &
one ok-late-while-busy new card kept 300 312 "somebody sees" "guard has noted" <<< "cpu() { echo \$now; }; at() { [ \$now = 300 ] && { $OK & }; }" &
one ok-of-an-older-start good card back 150 156 "is not working on one" <<< 'at() { echo S-0 > $T/K/seen; }' &
one windowserver-ends new card back 30 40 "WindowServer ended 3 times" <<< 'pid() { [ $now -ge 30 ] && echo 104 || echo $((100 + now / 10)); }; pic() { echo 1; }' &
one windowserver-ends-after-ok new card back 78 84 "WindowServer ended 3 times" "guard has noted" <<< "pid() { [ \$now -ge 90 ] && echo 104 || [ \$now -lt 60 ] && echo 100 || echo \$((95 + now / 10)); }; pic() { echo 1; }; at() { [ \$now = 30 ] && { $OK & }; }" &
one no-windowserver new card back 150 156 "no login window" <<< 'pid() { :; }' &
RUN=1 one first-start-cut-off new card back 0 0 "did not get to its end" <<< '' &
RUN=1 one good-start-cut-off-once good card kept 150 156 "did not get to its end" <<< 'pic() { echo 1; }' &
RUN=1 TWICE=1 one good-start-cut-off-twice good card back 0 0 "two starts in a row" <<< '' &
one other-drivers-no-pipe good normal kept 150 156 "all is well" <<< 'lit() { :; }' &
one other-drivers-no-pipe-0 good normal kept 150 156 "all is well" <<< 'lit() { :; }; args() { echo anaiop=0; }' &
one other-display-with-pipe good normal back 150 156 "did not light" <<< $'lit() { :; }; pipes() { echo \'"AnathemaDisplayPipeFramebuffers" = (1)\'; }' &
one other-display-offers-a-pipe good normal back 150 156 "did not light" <<< $'lit() { :; }; pipes() { echo \'"IOAccelDisplayPipeCapabilities" = {}\'; }' &
one other-display-by-the-line good normal back 150 156 "did not light" <<< 'lit() { :; }; args() { echo anaiop=1; }' &
wait; [ ! -e "$W/bad" ] && echo "guardcheck: ok" || { echo "guardcheck: FAILED"; exit 1; }
