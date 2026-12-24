#!/bin/sh
# switches.sh ("w" on the stick): the QuartzCore switches WindowServer is started with. Systems made before 21 December (#384) set five; the software renderer
# needs only CA_DISABLE_OCCLUSION_CULLING, without which WindowServer crashes in a loop. The other four make it draw the whole screen for every small change.
#
#     sudo sh /Volumes/NAME/card/w          show them; changes nothing
#     sudo sh /Volumes/NAME/card/w set      keep a copy of the file, and take the four out. It counts from the next start of macOS on
#     sudo sh /Volumes/NAME/card/w undo     put the copy back (also from the disk: sudo sh /private/var/db/anathema-switches/w undo)
#
# After "set" a small guard looks at the next start: without a login window or a Dock after 150 s, or with a WindowServer that ends three times, or if that
# start is cut off, it puts the copy back and starts macOS again, without screen or keyboard. When the desktop comes, the guard goes; the copy stays. MIT licence.
P=/System/Library/LaunchDaemons/com.apple.WindowServer.plist; K=/private/var/db/anathema-switches; J=/Library/LaunchDaemons/net.summyt.anathema.switchguard.plist
KEEP=CA_DISABLE_OCCLUSION_CULLING OUT="CA_DISABLE_DIRTY_REGIONS CA_DISABLE_BACKDROP_CACHE CA_DISABLE_WINDOW_FLATTENING CA_ALWAYS_RENDER" LOG=/private/var/db/anathema-switches.log
B=/usr/libexec/PlistBuddy; [ "$(id -u)" = 0 ] || { echo "This needs sudo:  sudo sh $0"; exit 1; }
get() { "$B" -c "Print :EnvironmentVariables:$2" "$1" 2>/dev/null; }
drop() { [ ! -e "${1:?}" ] || unlink "${1:?}"; }        # one file, by its name
state() { echo "$1" > "${K:?}/state.new" && mv -f "${K:?}/state.new" "${K:?}/state" && sync; }
say() { echo "$(date -u '+%Y-%m-%d %H:%M:%S') $*" >> "$LOG"; sync; }
writable() { mount -uw / 2>/dev/null; touch /System/Library/LaunchDaemons/.w 2>/dev/null && unlink /System/Library/LaunchDaemons/.w; }
rest() { cp "$1" "$K/$2" && { "$B" -c "Delete :EnvironmentVariables" "$K/$2" > /dev/null 2>&1; plutil -convert xml1 "$K/$2"; }; }        # everything but the switches
place() { cp -p "$1" "$P.new" && chown root:wheel "$P.new" && chmod 644 "$P.new" && cmp -s "$1" "$P.new" && sync && mv -f "$P.new" "$P" && sync && cmp -s "$1" "$P"; }
back() { writable || { echo "The system volume cannot be written."; return 1; }; state undoing; drop "$P.new"; cmp -s "$K/old" "$P" || place "$K/old" || return 1; state undone; }
gone() { drop "$J"; drop "$J.new"; for f in old new a b w run state.new state; do drop "${K:?}/${f:?}"; done; rmdir /private/var/db/anathema-switches; sync; }
show() { echo "in the file (counts from the next start on):"; for k in $KEEP $OUT; do v=$(get "$P" "$k"); echo "   $k: ${v:-not set}"; done
	[ -f "$K/state" ] && echo "changed by this program: $(cat "$K/state")"; return 0; }
case "${1:-show}" in
show) show;;
set) [ -d "$K" ] && { echo "Changed already: $(cat "$K/state" 2>/dev/null). First: sudo sh $0 undo"; exit 1; }
	[ "$(cat /private/var/db/anathema-desktop/state 2>/dev/null)" = new ] && { echo "The desktop on the card is installed and not confirmed yet. One change at a time: do this after it. Nothing changed."; exit 1; }
	plutil -lint -s "$P" > /dev/null || { echo "$P is not readable. Nothing changed."; exit 1; }
	[ -n "$(get "$P" $KEEP)" ] || { echo "$KEEP is not set here, so this is not the kind of system this was made for. Nothing changed."; exit 1; }
	n=0; for k in $OUT; do [ -z "$(get "$P" "$k")" ] || n=$((n + 1)); done; [ $n -gt 0 ] || { echo "Only the switch that is needed is set. Nothing to do."; exit 0; }
	writable || { echo "The system volume cannot be written. Nothing changed."; exit 1; }
	mkdir "$K" && chmod 700 "$K" && cp -p "$P" "$K/old" && cmp -s "$P" "$K/old" && cp -p "$P" "$K/new" && cp -X "$0" "$K/w" && cmp -s "$0" "$K/w" || { gone; echo "No copy could be made. Nothing changed."; exit 1; }
	for k in $OUT; do [ -z "$(get "$K/new" "$k")" ] || "$B" -c "Delete :EnvironmentVariables:$k" "$K/new" > /dev/null; done
	ok=1; for k in $OUT; do [ -z "$(get "$K/new" "$k")" ] || ok=; done; [ "$(get "$K/new" $KEEP)" = "$(get "$P" $KEEP)" ] || ok=
	rest "$P" a; rest "$K/new" b; cmp -s "$K/a" "$K/b" || ok=; plutil -lint -s "$K/new" > /dev/null || ok=; drop "$K/a"; drop "$K/b"
	[ -n "$ok" ] || { gone; echo "The new file is not right. Nothing changed."; exit 1; }
	printf '%s\n' '<?xml version="1.0" encoding="UTF-8"?>' '<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">' '<plist version="1.0"><dict>' \
		'<key>Label</key><string>net.summyt.anathema.switchguard</string>' "<key>ProgramArguments</key><array><string>/bin/sh</string><string>$K/w</string><string>guard</string></array>" \
		'<key>RunAtLoad</key><true/>' '<key>ExitTimeOut</key><integer>5</integer>' '<key>ProcessType</key><string>Interactive</string>' '</dict></plist>' > "$J.new"
	plutil -lint -s "$J.new" > /dev/null && chown root:wheel "$J.new" && chmod 644 "$J.new" && state changing && mv -f "$J.new" "$J" && sync || { gone; echo "The guard could not be installed. Nothing changed."; exit 1; }
	place "$K/new" || { back && gone; echo "The file could not be put in place; it is as before."; exit 1; }
	state new; show; echo "DONE. Start macOS again. Undo: sudo sh $K/w undo";;
undo) [ -d "$K" ] || { echo "Nothing to take back."; exit 1; }
	back || { echo "NOT BACK. The copy is $K/old"; exit 1; }; gone; show; echo "TAKEN BACK. It counts from the next start on.";;
guard) st=$(cat "$K/state" 2>/dev/null); say "start, state $st"
	away() { say "PUT BACK: $1"; back && { gone; say "the file is as before"; } || say "NOT BACK"; [ -n "$2" ] && exit 0; say "macOS starts again"; shutdown -r now > /dev/null 2>&1 & sleep 45; reboot -q & sleep 20; reboot -nq; exit 0; }
	case "$st" in new) ;; good) drop "$J"; exit 0;; undone) gone; exit 0;; *) away "a change was cut off" stay;; esac
	[ -f "$K/run" ] && away "the last start was cut off"
	trap 'drop "$K/run"; say "macOS shuts down"; exit 0' TERM; : > "$K/run"; sync; t=0; ends=0; ws=; since=
	while [ $t -lt 150 ]; do
		p=$(pgrep -x WindowServer | head -1); [ -n "$p" ] && [ "$p" != "$ws" ] && { [ -z "$ws" ] || ends=$((ends + 1)); ws=$p; since=; }
		[ $ends -ge 3 ] && away "WindowServer ended $ends times"
		if [ -n "$p" ] && pgrep -x "Dock|loginwindow" > /dev/null; then : "${since:=$t}"; [ $((t - since)) -ge 60 ] && break; else since=; fi
		sleep 3 & wait $!; t=$((t + 3)); done
	[ -n "$since" ] && [ $((t - since)) -ge 30 ] || away "no desktop after $t s"
	state good; drop "$K/run"; drop "$J"; say "all is well after $t s ($ends restarts of WindowServer); the guard goes, the copy stays";;
*) sed -n '2,11p' "$0"; exit 1;;
esac
