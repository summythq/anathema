#!/bin/bash
# Step 10: the Tahoe 26.7.3 (25G342) x86_64 stand-ins, from the user's own Tahoe installer.
# 27 ships about 1,100 executables arm64e-only; the target runs the Tahoe build of the same path instead (it is
# universal, the x86_64 slice is used). Which paths, and the expected sha256 of each file, are in manifests/
# (tahoe_x86 = stand-ins of the main root, tahoe_x86b = the overlay batch; no Apple bytes in the repo).
# Input: TAHOE = "Install macOS Tahoe.app", InstallAssistant.pkg, its SharedSupport.dmg, or an https URL of
# InstallAssistant.pkg (only SharedSupport.dmg's byte range is fetched), or "apple": fetch_apple.py finds it in
# Apple's catalog, shows Apple's license and downloads only after the user types AGREE. Output: $WORK/tahoe_x86, $WORK/tahoe_x86b.
set -euo pipefail
. "$(dirname "$0")/config.sh"
T=$WORK/tahoe; mkdir -p "$T"
MAN=$P/manifests
done_ok() { [ -f "$T/.done" ] && [ "$T/.done" -nt "$MAN/tahoe_x86.sha256" ]; }
if done_ok; then log "tahoe: up to date"; exit 0; fi
[ -n "$TAHOE" ] || die "set TAHOE to the Tahoe 26.7.3 installer (.app, InstallAssistant.pkg, SharedSupport.dmg or URL)"
case "$TAHOE" in
	apple) DMG=$WORK/dl/SharedSupport.dmg   # from Apple's catalog, after the license is shown and accepted
		[ -f "$DMG.ok" ] || { python3 -I "$P/fetch_apple.py" 25G342 --dest "$WORK/dl" ${ACCEPT_APPLE_LICENSE:+--accept-license} && : > "$DMG.ok"; } ;;
	http://*|https://*) DMG=$T/SharedSupport.dmg; [ -f "$DMG.ok" ] || { python3 "$P/xar_member.py" "$TAHOE" SharedSupport.dmg --out "$DMG" && : > "$DMG.ok"; } ;;
	*.app|*.app/) DMG=${TAHOE%/}/Contents/SharedSupport/SharedSupport.dmg ;;
	*.pkg) DMG=$T/SharedSupport.dmg; [ -f "$DMG.ok" ] || { python3 "$P/xar_member.py" "$TAHOE" SharedSupport.dmg --out "$DMG" && : > "$DMG.ok"; } ;;
	*.dmg) DMG=$TAHOE ;;
	*) die "don't know what TAHOE=$TAHOE is" ;;
esac
[ -f "$DMG" ] || die "no SharedSupport.dmg at $DMG"
MNT=$T/mnt; mkdir -p "$MNT"
hdiutil attach -nobrowse -readonly -noverify -mountpoint "$MNT" "$DMG" > /dev/null
trap 'hdiutil detach -quiet "$MNT" 2>/dev/null || true' EXIT
X=$MNT/com_apple_MobileAsset_MacSoftwareUpdate/com_apple_MobileAsset_MacSoftwareUpdate.xml
BUILD=$(python3 -c "import plistlib,sys; a=plistlib.load(open(sys.argv[1],'rb'))['Assets']; print(' '.join(sorted({x.get('Build','?') for x in a})))" "$X")
log "tahoe installer build(s): $BUILD"
case " $BUILD " in *" 25G342 "*) ;; *) die "this is not Tahoe 26.7.3 (25G342); the stand-in manifests are for 25G342" ;; esac
ZIP=$(ls -S "$MNT"/com_apple_MobileAsset_MacSoftwareUpdate/*.zip | head -1)
# the system payload: pbzx-compressed Apple Archive chunks, streamed straight into aa (nothing big lands on disk)
cut -f2 "$MAN/tahoe_x86.sha256" "$MAN/tahoe_x86b.sha256" | LC_ALL=C sort -u > "$T/paths.txt"
rm -rf "$T/root"; mkdir -p "$T/root"
log "tahoe: extracting $(wc -l < "$T/paths.txt") files from $(basename "$ZIP") (reads the whole system payload, ~15 min)"
python3 -I "$P/pbzx_stream.py" "$ZIP" | aa extract -d "$T/root" -include-path-list "$T/paths.txt"
for t in tahoe_x86 tahoe_x86b; do
	rm -rf "$WORK/$t"; mkdir -p "$WORK/$t"
	( cd "$T/root" && cut -f2 "$MAN/$t.sha256" | tr '\n' '\0' | xargs -0 -I{} rsync -a --relative {} "$WORK/$t/" )
	( cd "$WORK/$t" && shasum -a 256 -c <(sed 's/\t/  /' "$MAN/$t.sha256") --quiet ) \
		|| die "$t: extracted files differ from the manifest (see above)"
	log "$t: $(wc -l < "$MAN/$t.sha256") files, sha256 verified"
done
rm -rf "$T/root"
: > "$T/.done"
