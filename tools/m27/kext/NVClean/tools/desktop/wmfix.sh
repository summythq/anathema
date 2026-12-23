#!/bin/sh
# wmfix.sh ("m" on the stick): a newer translation of macOS's own WindowManager, for systems whose windows vanish while they are dragged (docs/WINDOW-DRAG.md).
# The translated file is made from macOS: it is only on the stick, in card/wm, never in the repository.
#
#     sudo sh /Volumes/NAME/card/m          look: which one is installed? changes nothing
#     sudo sh /Volumes/NAME/card/m set      keep a copy of the old one, put the new one in its place. It counts from the next start of macOS on
#     sudo sh /Volumes/NAME/card/m undo     put the old one back (also from the disk: sudo sh /private/var/db/anathema-wm/m undo)
#
# After "set" a small guard looks at the next start: without a login window or a Dock after 150 s, with a WindowManager that ends three times or does not come
# once the Dock is there, or if that start is cut off, it puts the old one back and starts macOS again, without screen or keyboard. If all is well for a minute on
# the desktop, the guard goes; the copy stays. MIT licence.
P=/System/Library/CoreServices/WindowManager.app/Contents/MacOS/WindowManager; K=/private/var/db/anathema-wm; J=/Library/LaunchDaemons/net.summyt.anathema.wmguard.plist
LOG=/private/var/db/anathema-wm.log; D=$(cd "$(dirname "$0")" && pwd); [ "$(id -u)" = 0 ] || { echo "This needs sudo:  sudo sh $0"; exit 1; }
sum() { shasum -a 256 "$1" 2>/dev/null | cut -c1-64; }
drop() { [ ! -e "${1:?}" ] || unlink "${1:?}"; }        # one file, by its name
state() { echo "$1" > "${K:?}/state.new" && mv -f "${K:?}/state.new" "${K:?}/state" && sync; }
say() { echo "$(date -u '+%Y-%m-%d %H:%M:%S') $*" >> "$LOG"; sync; }
writable() { mount -uw / 2>/dev/null; touch "${P%/*}/.w" 2>/dev/null && unlink "${P%/*}/.w"; }
# a new file with the old name: what runs now keeps the one it has open
place() { drop "$P.new"; cp -X "$1" "$P.new" && chown root:wheel "$P.new" && chmod 755 "$P.new" && cmp -s "$1" "$P.new" && sync && mv -f "$P.new" "$P" && sync && cmp -s "$1" "$P"; }
back() { writable || { echo "The system volume cannot be written."; return 1; }; state undoing; cmp -s "$K/old" "$P" || place "$K/old" || return 1; drop "$P.new"; state undone; }
gone() { drop "$J"; drop "$J.new"; for f in old new sums m run state.new state; do drop "${K:?}/${f:?}"; done; rmdir /private/var/db/anathema-wm; sync; }
which() { s=$(sum "$P"); l=$(grep "^[a-z]* $s" "$1" | cut -d' ' -f1); echo "installed: WindowManager ${l:-unknown to this program} ($(echo "$s" | cut -c1-12))"; [ -f "$K/state" ] && echo "changed by this program: $(cat "$K/state")"; return 0; }
case "${1:-show}" in
show) if [ -f "$D/wm/sums" ]; then which "$D/wm/sums"; else which "$K/sums"; fi;;
set) [ -d "$K" ] && { echo "Changed already: $(cat "$K/state" 2>/dev/null). First: sudo sh $0 undo"; exit 1; }
	for o in desktop switches; do [ "$(cat /private/var/db/anathema-$o/state 2>/dev/null)" = new ] && { echo "Another change ($o) is not confirmed yet. One at a time: do this after it. Nothing changed."; exit 1; }; done
	[ "$(sw_vers -buildVersion)" = "$(sed -n 's/^build //p' "$D/wm/sums")" ] || { echo "Made for macOS $(sed -n 's/^build //p' "$D/wm/sums"), this is $(sw_vers -buildVersion). Nothing changed."; exit 1; }
	n=$(sed -n 's/^new //p' "$D/wm/sums"); s=$(sum "$P"); [ -n "$n" ] && [ "$(sum "$D/wm/WindowManager")" = "$n" ] || { echo "The new file is damaged. Nothing changed."; exit 1; }
	[ "$s" = "$n" ] && { echo "The new one is installed already. Nothing to do."; exit 0; }
	grep -q "^old $s" "$D/wm/sums" || { echo "This WindowManager ($(echo "$s" | cut -c1-12)) is not one this was made for. Nothing changed."; exit 1; }
	writable || { echo "The system volume cannot be written. Nothing changed."; exit 1; }
	mkdir "$K" && chmod 700 "$K" && cp -p "$P" "$K/old" && [ "$(sum "$K/old")" = "$s" ] && cp -X "$D/wm/WindowManager" "$K/new" && [ "$(sum "$K/new")" = "$n" ] && cp -X "$0" "$K/m" && cmp -s "$0" "$K/m" \
		&& cp -X "$D/wm/sums" "$K/sums" || { gone; echo "No copy could be made. Nothing changed."; exit 1; }
	printf '%s\n' '<?xml version="1.0" encoding="UTF-8"?>' '<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">' '<plist version="1.0"><dict>' \
		'<key>Label</key><string>net.summyt.anathema.wmguard</string>' "<key>ProgramArguments</key><array><string>/bin/sh</string><string>$K/m</string><string>guard</string></array>" \
		'<key>RunAtLoad</key><true/>' '<key>ExitTimeOut</key><integer>5</integer>' '<key>ProcessType</key><string>Interactive</string>' '</dict></plist>' > "$J.new"
	plutil -lint -s "$J.new" > /dev/null && chown root:wheel "$J.new" && chmod 644 "$J.new" && state changing && mv -f "$J.new" "$J" && sync || { gone; echo "The guard could not be installed. Nothing changed."; exit 1; }
	place "$K/new" || { back && gone; echo "The file could not be put in place; the old one is there."; exit 1; }
	state new; which "$K/sums"; echo "DONE. Start macOS again. Undo: sudo sh $K/m undo";;
undo) [ -d "$K" ] || { echo "Nothing to take back."; exit 1; }
	back || { echo "NOT BACK. The copy is $K/old"; exit 1; }; which "$K/sums"; gone; echo "TAKEN BACK. It counts from the next start on.";;
guard) st=$(cat "$K/state" 2>/dev/null); say "start, state $st"
	away() { say "PUT BACK: $1"; back && { gone; say "the old one is in place"; } || say "NOT BACK"; [ -n "$2" ] && exit 0; say "macOS starts again"; shutdown -r now > /dev/null 2>&1 & sleep 45; reboot -q & sleep 20; reboot -nq; exit 0; }
	case "$st" in new) ;; good) drop "$J"; exit 0;; undone) gone; exit 0;; *) away "a change was cut off" stay;; esac
	[ -f "$K/run" ] && away "the last start was cut off"
	trap 'drop "$K/run"; say "macOS shuts down"; exit 0' TERM; : > "$K/run"; sync; t=0; ends=0; wm=; since=; dock=
	while :; do
		if pgrep -x Dock > /dev/null; then : "${dock:=$t}"; fi
		p=$(pgrep -x WindowManager | head -1); [ "$p" = "$wm" ] || { [ -z "$wm" ] || ends=$((ends + 1)); wm=$p; since=$t; }
		[ $ends -ge 3 ] && away "WindowManager ended $ends times"
		[ -n "$dock" ] && [ -n "$wm" ] && [ $((t - since)) -ge 60 ] && [ $((t - dock)) -ge 60 ] && break
		[ -n "$dock" ] && [ $((t - dock)) -ge 180 ] && away "no steady WindowManager 180 s after the Dock"
		[ $t -ge 150 ] && ! pgrep -x "Dock|loginwindow" > /dev/null && away "no desktop after $t s"
		sleep 3 & wait $!; t=$((t + 3)); done
	state good; drop "$K/run"; drop "$J"; say "all is well after $t s ($ends restarts of WindowManager); the guard goes, the copy stays";;
*) sed -n '2,12p' "$0"; exit 1;;
esac
