#!/bin/bash
# Step 50 without Apple tools: the same payload as 50-payload.sh, with the dyld caches and WindowServer's
# entitlements taken from the 27.3 tree of 05-src-portable.sh, and lipo/codesign from portable/bin (m27aot).
# Output: $WORK/payload/ and $WORK/payload.tar
set -euo pipefail
. "$(dirname "$0")/config.sh"
. "$P/portable/env.sh"
need_sign
[ -f "$WORK/tahoe/.done-portable" ] || [ -f "$WORK/tahoe/.done" ] || die "run 10-tahoe-portable.sh first"
[ -s "$WORK/aot/list.tsv" ] || die "run 40-aot-portable.sh first"
D=$WORK/payload; mkdir -p "$D"
if [ ! -s "$WORK/credentials/shd.b64" ] || [ "$(cat "$WORK/credentials/user" 2>/dev/null)" != "$M27_USER" ]; then
	python3 "$P/gen_credentials.py" "$WORK/credentials" --user "$M27_USER" >&2
fi
rm -rf "${D:?}/creds"; mkdir -p "$D/creds"
cp "$WORK/credentials/user" "$WORK/credentials/shd.b64" "$D/creds/"
# autologin is for test builds only (M27_AUTOLOGIN=1): only then does the payload carry kcpassword (the password XORed
# with a fixed key, so as good as the password) and the marker that guest/apply.sh reads
if [ "$M27_AUTOLOGIN" = 1 ]; then
	cp "$WORK/credentials/kcpassword" "$D/creds/"; : > "$D/creds/autologin"
	log "payload: AUTOLOGIN build (test only, the login window is skipped)"
fi
log "payload: dyld caches"
[ -f "$D/cache/.done" ] || { rm -rf "${D:?}/cache"; python3 "$P/gen_cache.py" "$D/cache" "$SRC_ROOT/System/Volumes/Preboot/Cryptexes/Rosetta" >&2; : > "$D/cache/.done"; }
rm -rf "${D:?}/bin"  # no Tahoe stand-ins any more: every binary comes from m27aot (../NO_TAHOE.md)
log "payload: aot builds"
rm -rf "${D:?}/aot"; mkdir -p "$D/aot"
cut -f2 "$WORK/aot/list.tsv" | while read -r f; do cp "$WORK/aot/$f" "$D/aot/"; done
cp "$WORK/aot/list.tsv" "$D/aot/"; cp -R "$WORK/aot/MenuBarAgent.app" "$D/aot/"
python3 "$P/gen_wallpaper_index.py" "$D/Index.plist" >&2
cp "$P/guest/apply.sh" "$D/apply.sh"
cp "$P/guest/anathema-bootfix.sh" "$P/guest/anathema-datavol.sh" "$P/guest/com.anathema.bootfix.plist" "$D/"
cp "$P/guest/anathema-started.sh" "$P/guest/com.anathema.started.plist" "$D/"
cp "$P/guest/anathema-btstub" "$P/guest/com.anathema.btstub.plist" "$D/"
cp "$P/guest/anathema-sustub" "$P/guest/com.anathema.sustub.plist" "$D/"
stage_bootlog "$D"
if [ "${M27_BOOTLOG:-0}" = 1 ]; then
	python3 -IB "$P/bootlog_tools.py" "${SRC_ROOT:-$WORK/root27}" --aot "$D/aot"
fi
( cd "$D" && tar --exclude .done -cf "$WORK/payload.tar.tmp" . ) && mv "$WORK/payload.tar.tmp" "$WORK/payload.tar"
log "payload: $(du -sh "$WORK/payload.tar" | cut -f1) in $WORK/payload.tar"
