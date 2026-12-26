#!/bin/sh
# install.sh: lets WindowServer draw the desktop on the card (macOS 26C5056a and 26C62), keeps what was there, and can take it all back. 
# In the stick's folder "card" it is desktop/i; card/i (all.sh) starts it after the Metal layer.
#
#     sudo sh /Volumes/NAME/card/desktop/i          install
#     sudo sh /Volumes/NAME/card/desktop/i undo     take it back (also from the disk: sudo sh /private/var/db/anathema-desktop/i undo)
#     sudo sh /Volumes/NAME/card/desktop/i check    what is installed, and is it right?
#     sudo sh /Volumes/NAME/card/desktop/i update   installed by an older package: this package's guard and this file, the changed shared cache stays
#     sudo sh /Volumes/NAME/card/desktop/i ok       "I can see the desktop": the guard stops waiting (the test command says it, too)
#
# It changes two things, both only read when macOS starts: two places in the main file of Apple's shared cache (cachefix.c says which), and Apple's
# preference file that keeps CoreDisplay off the display pipe, which goes away. The Metal layer and NVK have to be installed already (metal/i).
# A small program, "g", looks at every start from then on, and takes both back by itself when no desktop comes. MIT licence.
D=$(cd "$(dirname "$0")" && pwd); K=/private/var/db/anathema-desktop; C=/System/Library/dyld/dyld_shared_cache_x86_64; P=/Library/Preferences/com.apple.CoreDisplay.plist
J=/Library/LaunchDaemons/net.summyt.anathema.desktopguard.plist; M=/private/var/db/anathema-metal
# the whole file before and after, as tested in QEMU, byte for byte: what a file "as installed" becomes. Each version of Anathema makes its own changes to the
# cache, so one macOS can have several. Another file is refused, even with the right bytes in the right places, unless its sum is given: i install SUM
card_of() { case "$1" in
	591498963a495da8cced87dc1304d954f084492909ebe607006679a54e73dcbc) echo 6e5950aee485b3f47bbd58d04fb7757f20689f3e1499bb8a57c2440707c00c94;;     # 26C5056a
	5a2afcf80305dfb0b525aed2cbb0ff4b4e047ca65adf8ba4821dadd25e111db6) echo 9a2b32f0935c98cfd106bd7c55cc4a6271ddadc2f9552a9bd86a5113084fd4b5;;     # 26C62, main of 24 December (6ee4424a)
	42994079bace46db78d41a7f5017af7f3ad032fe4b632816597aeeb6982d27a2) echo 80ae0348daa452c1ecd37e123cc46f43f86f6ab2b6abdde51d7682dda58a08da;;     # 26C62, public installer 0.1.2: computed, not seen on such a disk
	19256b544a43a57cfdc84dfefad935fa4dba23f442fca5bf83ae788133f2570c) echo 064d0c9c583686c173e974536cbc0f183acdc1e79bdf40d46f7c35f17a48f037;;     # 26C62, 0.1.3 test images
	*) cat "$K/old/card.sum" 2>/dev/null;; esac; }
[ "$(id -u)" = 0 ] || { echo "This needs sudo:  sudo sh $0"; exit 1; }
sum() { shasum -a 256 "$1" 2>/dev/null | cut -c1-64; }
state() { echo "$1" > "${K:?}/state.new" && mv -f "${K:?}/state.new" "${K:?}/state" && sync; }
writable() { mount -uw / 2>/dev/null; touch /System/Library/dyld/.w 2>/dev/null && unlink /System/Library/dyld/.w; }
drop() { [ ! -e "${1:?}" ] || unlink "${1:?}"; }        # one file, by its name
cache_back() { # the old file over the new one, in one step; the backup stays until everything is back
	drop "$C.new"; drop "$C.back"; [ "$(sum "$C")" = "$(cat "$K/old/cache.sum")" ] && return 0
	ln "$K/old/cache" "$C.new" 2>/dev/null || cp -p "$K/old/cache" "$C.new" || return 1
	[ "$(sum "$C.new")" = "$(cat "$K/old/cache.sum")" ] && mv -f "$C.new" "$C" && sync && return 0
	# the backup is damaged: the old file can also be made from the new one
	drop "$C.new"; "$K/cachefix" back "$C" "$C.new" > /dev/null && [ "$(sum "$C.new")" = "$(cat "$K/old/cache.sum")" ] && mv -f "$C.new" "$C" && sync; }
plist_back() { drop "$P.new"; [ -f "$K/old/plist" ] || return 0; cmp -s "$K/old/plist" "$P" || { cp -p "$K/old/plist" "$P.new" && mv -f "$P.new" "$P"; }; }
back() { # everything as it was. Can be cut off anywhere and started again
	writable || { echo "The system volume cannot be written."; return 1; }
	state undoing
	if [ -d "$K/old" ]; then
		plist_back && cache_back || return 1; sync
		[ "$(sum "$C")" = "$(cat "$K/old/cache.sum")" ] || return 1
		[ ! -f "$K/old/plist" ] || cmp -s "$K/old/plist" "$P" || return 1
	fi
	state undone; }
gone() { # our own files, each by its name; a folder with anything else in it stays
	drop "$J"; drop "$J.new"; sync
	for f in part/cache part/cache.sum part/plist old/cache old/cache.sum old/card.sum old/plist cachefix i g seen.new seen noted run twice num why log state.new state; do drop "${K:?}/${f:?}"; done
	[ ! -d /private/var/db/anathema-desktop/part ] || rmdir /private/var/db/anathema-desktop/part
	[ ! -d /private/var/db/anathema-desktop/old ] || rmdir /private/var/db/anathema-desktop/old
	rmdir /private/var/db/anathema-desktop; sync; }
stop() { echo "$1 Nothing changed."; [ -z "$MADE" ] || gone; exit 1; }
MADE=
case "${1:-install}" in
install|ready)      # ready: only the checks (all.sh)
	[ -d "$K" ] && { sh "$0" check; echo "To install it again: sudo sh $0 undo, then this."; exit 1; }
	v=$(sw_vers -buildVersion); case "$v" in 26C5056a|26C62) ;; *) stop "This is macOS $v; this was made for 26C5056a and 26C62.";; esac
	(cd "$D" && shasum -a 256 -c -s SUMS) || stop "A file on the stick is missing or damaged."
	[ "$1" = ready ] || { [ -f "$M/i" ] && sh "$M/i" check > /dev/null; } || stop "The Metal layer is not installed, or not complete: sudo sh $(dirname "$D")/metal/i first."
	f=$(df -m / | awk 'NR == 2 { print $4 }'); [ "${f:-0}" -ge 6000 ] || stop "Only $f MB are free on the disk; 6000 are needed."
	writable || stop "The system volume cannot be written."
	echo "Checking the shared cache ..."; b=$("$D/bin/cachefix" build "$C") || stop "The shared cache is not one this was made for."
	[ "$b" = "$v" ] || stop "macOS says it is $v, but its shared cache is from $b."
	s=$("$D/bin/cachefix" state "$C") || stop "The shared cache is not the one this was made for."
	h=${s#* }; [ "${s%% *}" = software ] || stop "The shared cache is changed already, but not by this program."
	CARD=$(card_of "$h"); [ -n "$CARD" ] || [ "$2" = "$h" ] || { echo "The shared cache has the right bytes in the right places, but is not a file that was tested: another version of Anathema made it."
		echo "If that is so, and you want to try it: the same command with  install $h"; stop "The guard and undo work the same with it."; }
	[ "$1" != ready ] || { echo "This disk is right for it. Nothing changed so far."; exit 0; }
	mkdir "$K" && MADE=1 && chmod 700 "$K" && mkdir "$K/part" && cp -X "$D/bin/cachefix" "$D/i" "$D/g" "$K/" && chmod 755 "$K/cachefix" &&
		cmp -s "$D/bin/cachefix" "$K/cachefix" && cmp -s "$D/i" "$K/i" && cmp -s "$D/g" "$K/g" || stop "The program could not be copied to the disk."
	echo "Backup, 921 MB ..."; cp -p "$C" "$K/part/cache" && sync && [ "$(sum "$K/part/cache")" = "$h" ] && echo "$h" > "$K/part/cache.sum" || stop "No backup of the shared cache."
	if [ -e "$P" ]; then cp -p "$P" "$K/part/plist" && cmp -s "$P" "$K/part/plist" || stop "No backup of $P."; fi
	sync; mv "$K/part" "$K/old" && state installing || stop "No backup."
	fail() { echo "$1 Taking everything back."; back && gone && echo "Nothing is left of it."; exit 1; }
	echo "Making the new one ..."; drop "$C.new"; "$K/cachefix" make "$C" "$C.new" > /dev/null || fail "The new shared cache could not be made."
	if [ -n "$CARD" ]; then [ "$(sum "$C.new")" = "$CARD" ] || fail "It is not the file that was tested."
	else # not a known one: it must at least give the old file again
		drop "$C.back"; "$K/cachefix" back "$C.new" "$C.back" > /dev/null && [ "$(sum "$C.back")" = "$h" ] || { drop "$C.back"; fail "The way back from it does not work."; }
		drop "$C.back"; CARD=$(sum "$C.new"); echo "$CARD" > "$K/old/card.sum" && sync || fail "Its checksum could not be kept."; fi
	"$K/cachefix" try "$C.new" || fail "The kernel does not take it."
	# the guard first: from the moment something is changed, it is there
	cp -X "$D/guard.plist" "$J.new" && chown root:wheel "$J.new" && chmod 644 "$J.new" && mv -f "$J.new" "$J" && sync || fail "The guard could not be installed."
	drop "$P" && mv -f "$C.new" "$C" && sync || fail "The files could not be put in place."
	[ "$(sum "$C")" = "$CARD" ] || fail "The new file is not right."
	state new
	echo "INSTALLED. It counts from the next start of macOS on: use the collection and boot line of the test plan."
	echo "The first time, say within 10 minutes that you see the desktop:  sudo sh $D/t  (the test), or  sudo sh $D/i ok"
	echo "If nobody does, or no desktop comes, everything is taken back and macOS starts again by itself."
	echo "Take it back yourself with: sudo sh $K/i undo";;
update) [ -d "$K" ] || { echo "Not installed."; exit 1; }
	(cd "$D" && shasum -a 256 -c -s SUMS) || { echo "A file on the stick is missing or damaged. Nothing changed."; exit 1; }
	sh "$0" check > /dev/null || { sh "$0" check; echo "Nothing changed."; exit 1; }
	c=0; for f in g i; do cmp -s "$D/$f" "$K/$f" && continue; cp -X "$D/$f" "$K/state.new" && cmp -s "$D/$f" "$K/state.new" && mv -f "$K/state.new" "$K/$f" || { echo "$K/$f could not be written. Start this again."; exit 1; }; c=$((c + 1)); done; sync
	echo "The desktop's part is this package's now ($c files changed). The shared cache was not touched.";;
undo) [ -d "$K" ] || { echo "Nothing to take back."; exit 1; }
	back || { echo "NOT ALL OF IT IS BACK. The backup stays in $K/old; try again, or see the test plan."; exit 1; }
	gone; echo "TAKEN BACK. The disk is as before; it counts from the next start on.";;
back) [ -d "$K" ] && back;;    # these two are for the guard
gone) [ "$(cat "$K/state" 2>/dev/null)" = undone ] && gone;;
ok) [ -d "$K" ] || { echo "Not installed."; exit 1; }
	case " $(sysctl -n kern.bootargs) " in *" nvc_pipe=1 "*) ;; *) echo "This start does not use the card for the desktop (no nvc_pipe=1 on the boot line), so there is nothing to confirm."; exit 1;; esac
	# the guard is asked, not only told: it may be taking everything back at this moment. It looks every 3 seconds
	b=$(sysctl -n kern.bootsessionuuid) && [ -n "$b" ] && echo "$b" > "$K/seen.new" && mv -f "$K/seen.new" "$K/seen" && sync || { echo "That could not be written to the disk."; exit 1; }
	n=0; ok=; while [ $n -lt 40 ]; do
		st=$(cat "$K/state" 2>/dev/null); case "$st" in new|good) ;; *) break;; esac
		[ "$(cat "$K/noted" 2>/dev/null)" = "$b" ] && { ok=1; break; }
		[ -f "$K/run" ] || { [ "$st" = good ] || state good; ok=1; break; }      # the guard is through with this start already
		sleep 0.5; n=$((n + 1)); done
	[ -n "$ok" ] || { echo "Too late, or the guard does not answer (state: ${st:-gone}). See /private/var/db/anathema-desktop.log."; exit 1; }
	echo "Good. The guard has noted it: this desktop stays, and it is not taken back for want of a picture in this start."
	echo "It still takes it back if WindowServer keeps ending, or if two starts in a row are cut off.";;
check) [ -d "$K" ] || { echo "Not installed."; exit 1; }
	st=$(cat "$K/state" 2>/dev/null); cs=$("$K/cachefix" state "$C" 2>/dev/null); bad=
	CARD=$(card_of "$(cat "$K/old/cache.sum" 2>/dev/null)"); echo "state: $st"; echo "shared cache: ${cs:-not one this program knows}"
	case "$st" in new|good) ;; *) bad=1;; esac
	case "$cs" in "card ${CARD:-?}") ;; *) bad=1;; esac
	[ "$(sum "$K/old/cache")" = "$(cat "$K/old/cache.sum" 2>/dev/null)" ] || { echo "the backup of the shared cache is damaged"; bad=1; }
	[ ! -e "$P" ] || { echo "$P is there: the display pipe stays unused"; bad=1; }
	[ -f "$J" ] || { echo "the guard is not installed"; bad=1; }
	[ -z "$bad" ] && echo "INSTALLED, all of it is right." || { echo "NOT RIGHT: sudo sh $K/i undo takes it back."; exit 1; };;
*) sed -n '3,9p' "$0"; exit 1;;
esac
