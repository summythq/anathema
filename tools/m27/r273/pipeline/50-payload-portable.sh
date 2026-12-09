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
cp "$WORK/credentials/user" "$WORK/credentials/shd.b64" "$WORK/credentials/kcpassword" "$D/creds/"
log "payload: dyld caches"
[ -f "$D/cache/.done" ] || { rm -rf "${D:?}/cache"; python3 "$P/gen_cache.py" "$D/cache" "$SRC_ROOT/System/Volumes/Preboot/Cryptexes/Rosetta" >&2; : > "$D/cache/.done"; }
log "payload: stand-in fixes"
rm -rf "${D:?}/bin"; python3 "$P/gen_standin_fixes.py" "$WORK/tahoe_x86" "$D/bin" >&2
rm -f "$D/bin/WindowServer.ents"
log "payload: aot builds"
rm -rf "${D:?}/aot"; mkdir -p "$D/aot"
cut -f2 "$WORK/aot/list.tsv" | while read -r f; do cp "$WORK/aot/$f" "$D/aot/"; done
cp "$WORK/aot/list.tsv" "$D/aot/"; cp -R "$WORK/aot/MenuBarAgent.app" "$D/aot/"
python3 "$P/gen_wallpaper_index.py" "$D/Index.plist" >&2
cp "$P/guest/apply.sh" "$D/apply.sh"
( cd "$D" && tar --exclude .done -cf "$WORK/payload.tar.tmp" . ) && mv "$WORK/payload.tar.tmp" "$WORK/payload.tar"
log "payload: $(du -sh "$WORK/payload.tar" | cut -f1) in $WORK/payload.tar"
