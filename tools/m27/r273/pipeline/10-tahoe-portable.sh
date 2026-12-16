#!/bin/bash
# Step 10 without Apple tools (no hdiutil, aa, rsync or shasum): the same outputs as 10-tahoe.sh ($WORK/tahoe_x86 and
# $WORK/tahoe_x86b, the manifests/ stand-ins of Tahoe 26.7.3 25G342), made by `anathema-media tahoe-extract`, which reads
# SharedSupport.dmg (UDIF > HFS+ > update zip > pbzx > Apple Archive) in one pass, writes only the manifest paths and
# checks every sha256. Runs on macOS and Linux.
# Input: TAHOE = "Install macOS Tahoe.app", InstallAssistant.pkg, its SharedSupport.dmg, an https URL of
# InstallAssistant.pkg, or "apple" (as in 10-tahoe.sh; those last two fetch with python3 only).
# ANATHEMA_MEDIA = path of a built anathema-media binary (default: cargo build --release of crates/anathema-media).
set -euo pipefail
. "$(dirname "$0")/config.sh"
T=$WORK/tahoe; mkdir -p "$T"
MAN=$P/manifests
# TAHOE=none: a build from 27 alone. No installer is read and the stand-in folders stay empty: every arm-only program
# is either in aot_targets.txt (m27aot builds it) or dropped by build_root.py (../NO_TAHOE.md). The marker says this
# step ran; 20, 30 and 50 then find nothing to stand in.
if [ "$TAHOE" = none ]; then
	mkdir -p "$WORK/tahoe_x86" "$WORK/tahoe_x86b"
	[ -z "$(find "$WORK/tahoe_x86" "$WORK/tahoe_x86b" -type f -print -quit)" ] || die "TAHOE=none, but $WORK/tahoe_x86* hold stand-ins from an earlier run: remove them"
	: > "$T/.done-portable"; log "tahoe: none (a build from 27 alone, no stand-ins)"; exit 0
fi
done_ok() { [ -f "$T/.done-portable" ] && [ "$T/.done-portable" -nt "$MAN/tahoe_x86.sha256" ] && [ -d "$WORK/tahoe_x86" ] && [ -d "$WORK/tahoe_x86b" ]; }
if done_ok; then log "tahoe: up to date"; exit 0; fi
[ -n "$TAHOE" ] || die "set TAHOE to the Tahoe 26.7.3 installer (.app, InstallAssistant.pkg, SharedSupport.dmg or URL)"
case "$TAHOE" in
	apple) SRC=$WORK/dl/SharedSupport.dmg
		[ -f "$SRC.ok" ] || { python3 -I "$P/fetch_apple.py" 25G342 --dest "$WORK/dl" ${ACCEPT_APPLE_LICENSE:+--accept-license} && : > "$SRC.ok"; } ;;
	http://*|https://*) SRC=$T/SharedSupport.dmg; [ -f "$SRC.ok" ] || { python3 "$P/xar_member.py" "$TAHOE" SharedSupport.dmg --out "$SRC" && : > "$SRC.ok"; } ;;
	*.app|*.app/) SRC=${TAHOE%/} ;;
	*.pkg|*.dmg) SRC=$TAHOE ;;
	*) die "don't know what TAHOE=$TAHOE is" ;;
esac
[ -e "$SRC" ] || die "no installer at $SRC"
BIN=${ANATHEMA_MEDIA:-}
if [ -z "$BIN" ]; then
	command -v cargo > /dev/null || die "set ANATHEMA_MEDIA to a built anathema-media, or install cargo"
	( cd "$REPO" && cargo build --release -p anathema-media ) >&2
	BIN=$(cd "$REPO" && cargo metadata --format-version 1 --no-deps | python3 -c "import json,sys; print(json.load(sys.stdin)['target_directory'])")/release/anathema-media
fi
[ -x "$BIN" ] || die "no anathema-media at $BIN"
rm -rf "$T/out"
log "tahoe: extracting the manifest files from $SRC (reads the whole system payload, a few minutes)"
"$BIN" tahoe-extract --dmg "$SRC" --manifest-dir "$MAN" --out "$T/out" --build 25G342 || die "tahoe-extract failed (see above)"
for t in tahoe_x86 tahoe_x86b; do
	rm -rf "$WORK/$t"; mv "$T/out/$t" "$WORK/$t"
	log "$t: $(wc -l < "$MAN/$t.sha256") files, sha256 verified"
done
rm -rf "$T/out"
: > "$T/.done-portable"
