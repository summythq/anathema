#!/bin/sh
# install.sh: puts the Metal layer and NVK on the macOS disk, keeps what was there, and can take it all back. In the stick's folder it is "i":
#
#     sudo sh /Volumes/NAME/metal/i          install
#     sudo sh /Volumes/NAME/metal/i undo     take it back (also from the disk: sudo sh /private/var/db/anathema-metal/i undo)
#     sudo sh /Volumes/NAME/metal/i check    are all files there, and the right ones?
#     sudo sh /Volumes/NAME/metal/i update   these files in place of the ones of an older package; undo still brings back what was there before the first
#
# Nothing of it is used before macOS starts with a kernel collection that has AnathemaMetalNub in it and with anametal=1 on the boot line, and then
# only by programs that ask for it. No restart is needed. "sums" beside this file: SHA-256, the file here, where it goes. MIT licence.
D=$(cd "$(dirname "$0")" && pwd); K=/private/var/db/anathema-metal; LINK=/Library/Anathema/Vulkan/lib/libvulkan.1.dylib; WANT=${METAL_FOR:-26C5056a 26C62}
B=/System/Library/Extensions/AnathemaMetal.bundle
[ "$(id -u)" = 0 ] || { echo "This needs sudo:  sudo sh $0"; exit 1; }
# our own folder, at the end of an undo. "old" goes first and at once: without it, whatever a cut leaves of the folder counts as not installed
wipe() { [ ! -d $K/old ] || mv $K/old $K/part || return 1; sync; rm -rf $K; }
sum() { shasum -a 256 "$1" 2>/dev/null | cut -c1-64; }
writable() { mount -uw / 2>/dev/null; touch /System/Library/Extensions/.w 2>/dev/null && rm -f /System/Library/Extensions/.w && return; echo "The system volume cannot be written; nothing changed."; exit 1; }
# next to the old file, then over it: a library written in place keeps the signature the kernel remembers, and is refused
# three tries: once in about 40 installations in a VM one copy from the stick failed, and never again
put() { for k in 1 2 3; do cp -X "$1" "$2.new" && chown root:wheel "$2.new" && chmod "$3" "$2.new" && [ "$(sum "$2.new")" = "$(sum "$1")" ] && mv -f "$2.new" "$2" && return; rm -f "$2.new"; sleep 1; done; return 1; }
dirs() { # makes the folders above $1 and writes the new ones down
	p=$(dirname "$1"); new=; while [ ! -d "$p" ]; do new="$p $new"; p=$(dirname "$p"); done
	for d in $new; do mkdir "$d" && chown root:wheel "$d" && chmod 755 "$d" && echo "$d" >> $K/dirs || return 1; done; }
# a file of the version that an update was bringing in when it was cut off
ours() { [ -f $K/sums.new ] && [ "$(awk -v t="$1" '$3 == t { print $1 }' $K/sums.new)" = "$(sum "$1")" ]; }
right() { [ "$(sum "$2")" = "$1" ] || ours "$2"; }
back() { # everything as it was; says what it leaves alone
	bad=0; exec 3< $K/sums
	rm -f $LINK.new; while read -r s f t <&3; do n=$(echo "$t" | tr / _); rm -f "$t.new" # of an installation that was cut off
		if [ -f "$K/old/$n" ]; then m=755; case "$t" in *.dylib|*/MacOS/*) ;; *) m=644;; esac; put "$K/old/$n" "$t" $m || { echo "NOT put back: $t"; bad=1; }
		elif [ ! -e "$t" ]; then :
		elif [ "$(sum "$t")" = "$s" ] || ours "$t"; then rm -f "$t" || bad=1
		else echo "changed since, left alone: $t"; fi; done; exec 3<&-
	if [ -f $K/link ]; then rm -f $LINK; [ -s $K/link ] && ln -s "$(cat $K/link)" $LINK; fi
	[ -f $K/dirs ] && for d in $(sort -r $K/dirs); do rmdir "$d" 2>/dev/null; done
	sync; return $bad; }
check() { bad=0; exec 3< "$1"; while read -r s f t <&3; do [ "$(sum "$t")" = "$s" ] || { echo "missing or different: $t"; bad=1; }; done; exec 3<&-; [ -e $LINK ] || { echo "missing: $LINK"; bad=1; }; return $bad; }
case "${1:-install}" in
install)
	[ -d $K/old ] && { check $K/sums && echo "ALREADY INSTALLED, all files are right." || echo "Installed before, but not complete: undo it first (sudo sh $0 undo)."; exit 1; }
	v=$(sw_vers -buildVersion); case " $WANT " in *" $v "*) ;; *) false;; esac || { echo "This is macOS $v; the files were tested on $WANT. Nothing changed."; exit 1; }
	n=0; exec 3< "$D/sums"; while read -r s f t <&3; do n=$((n + 1)); [ "$(sum "$D/$f")" = "$s" ] || { echo "$f on the stick is missing or damaged. Nothing changed."; exit 1; }; done; exec 3<&-
	[ $n -gt 5 ] || { echo "The list of files is damaged. Nothing changed."; exit 1; }
	writable; rm -rf $K; mkdir -p $K/part && chmod 700 $K && cp -X "$D/sums" $K/sums && cp -X "$0" $K/i || { echo "No room for the backup. Nothing changed."; exit 1; }
	exec 3< $K/sums; while read -r s f t <&3; do [ -e "$t" ] || continue; b="$K/part/$(echo "$t" | tr / _)"
		cp -p "$t" "$b" && [ "$(sum "$t")" = "$(sum "$b")" ] || { echo "No backup of $t. Nothing changed."; rm -rf $K; exit 1; }; done; exec 3<&-
	[ -e $LINK ] && [ ! -L $LINK ] && { echo "$LINK is a file of its own, not ours. Nothing changed."; rm -rf $K; exit 1; }
	readlink $LINK > $K/link 2>/dev/null || : > $K/link
	mv $K/part $K/old && sync
	exec 3< $K/sums; while read -r s f t <&3; do m=644; case "$t" in *.dylib|*/MacOS/*) m=755;; esac
		dirs "$t" && put "$D/$f" "$t" $m || { echo "$t could not be written, three times; taking everything back."; exec 3<&-; back && wipe && echo "Nothing is left of it."; exit 1; }; done; exec 3<&-
	ln -s libvulkan.1.4.363.dylib $LINK.new && mv -f $LINK.new $LINK; sync
	check $K/sums || { echo "The files on the disk are not right; taking everything back."; back && wipe; exit 1; }
	echo "INSTALLED, $n files. What was there before: $(ls $K/old | wc -l | tr -d ' ') files, kept in $K/old."
	echo "Take it back with: sudo sh $K/i undo";;
update)
	[ -d $K/old ] || { echo "Not installed: sudo sh $0"; exit 1; }
	v=$(sw_vers -buildVersion); case " $WANT " in *" $v "*) ;; *) false;; esac || { echo "This is macOS $v; the files were tested on $WANT. Nothing changed."; exit 1; }
	n=0; exec 3< "$D/sums"; while read -r s f t <&3; do n=$((n + 1)); [ "$(sum "$D/$f")" = "$s" ] || { echo "$f on the stick is missing or damaged. Nothing changed."; exit 1; }; done; exec 3<&-
	[ $n -gt 5 ] || { echo "The list of files is damaged. Nothing changed."; exit 1; }
	# undo works with one list of places. A package with other places is a new installation
	[ "$(awk '{ print $3 }' "$D/sums" | sort)" = "$(awk '{ print $3 }' $K/sums | sort)" ] || { echo "This package has other files than the installed one: undo it and install this. Nothing changed."; exit 1; }
	exec 3< $K/sums; while read -r s f t <&3; do right "$s" "$t" || { echo "The installed $t is not the one that was installed: undo it and install again. Nothing changed."; exit 1; }; done; exec 3<&-
	cmp -s "$D/sums" $K/sums && [ ! -f $K/sums.new ] && cmp -s "$0" $K/i && { echo "The Metal layer is this one already. Nothing changed."; exit 0; }
	writable; cp -X "$0" $K/i.new && mv -f $K/i.new $K/i && cp -X "$D/sums" $K/sums.part && cmp -s "$D/sums" $K/sums.part && mv -f $K/sums.part $K/sums.new && sync || { echo "No room for the list. Nothing changed."; exit 1; }
	c=0; exec 3< $K/sums.new; while read -r s f t <&3; do [ "$(sum "$t")" = "$s" ] && continue; m=644; case "$t" in *.dylib|*/MacOS/*) m=755;; esac
		put "$D/$f" "$t" $m || { echo "$t could not be written. Start this again, or: sudo sh $K/i undo"; exit 1; }; c=$((c + 1)); done; exec 3<&-; sync
	check $K/sums.new && mv -f $K/sums.new $K/sums && sync || { echo "The files on the disk are not right. Start this again, or: sudo sh $K/i undo"; exit 1; }
	echo "UPDATED, $c files. Programs that run already keep the old ones until they start again; WindowServer until macOS does.";;
undo) [ -d $K/old ] || { echo "Nothing to take back."; exit 1; }; writable
	back || { echo "NOT ALL OF IT IS BACK; the backup stays in $K/old."; exit 1; }
	[ -e $B ] && [ -z "$(ls $K/old | grep AnathemaMetal.bundle)" ] && echo "left alone: $B"
	wipe; echo "TAKEN BACK. The disk is as before.";;
check) [ -d $K/old ] || { echo "Not installed."; exit 1; }; check $K/sums && echo "INSTALLED, all files are right.";;
*) sed -n '2,7p' "$0"; exit 1;;
esac
