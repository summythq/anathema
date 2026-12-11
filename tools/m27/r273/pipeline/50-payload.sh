#!/bin/bash
# Step 50: the install payload: everything apply.sh needs, made on this Mac from the user's inputs.
#   cache/        the 9 x86_64 dyld cache files, 11 patches, re-signed with 4 KiB pages (gen_cache.py)
#   bin/          logind, diskarbitrationd, ...: patched/re-signed Tahoe stand-ins (gen_standin_fixes.py), going away (../NO_TAHOE.md)
#   aot/          the m27aot builds of aot_targets.txt + list.tsv + MenuBarAgent.app resources (step 40)
#   creds/        user name, ShadowHashData, kcpassword (gen_credentials.py; the password stays on this Mac)
#   Index.plist   the user's wallpaper store (gen_wallpaper_index.py)
#   apply.sh      guest/apply.sh, the folded fix passes
# Output: $WORK/payload/ and $WORK/payload.tar
set -euo pipefail
. "$(dirname "$0")/config.sh"
[ -f "$WORK/tahoe/.done" ] || die "run 10-tahoe.sh first"
[ -s "$WORK/aot/list.tsv" ] || die "run 40-aot.sh first"
D=$WORK/payload; mkdir -p "$D"
if [ ! -s "$WORK/credentials/shd.b64" ] || [ "$(cat "$WORK/credentials/user" 2>/dev/null)" != "$M27_USER" ]; then
	python3 "$P/gen_credentials.py" "$WORK/credentials" --user "$M27_USER" >&2
fi
rm -rf "${D:?}/creds"; mkdir -p "$D/creds"
cp "$WORK/credentials/user" "$WORK/credentials/shd.b64" "$WORK/credentials/kcpassword" "$D/creds/"
log "payload: dyld caches"
[ -f "$D/cache/.done" ] || { rm -rf "${D:?}/cache"; python3 "$P/gen_cache.py" "$D/cache" ${CACHE_SRC:+"$CACHE_SRC"} >&2; : > "$D/cache/.done"; }
log "payload: stand-in fixes"
rm -rf "${D:?}/bin"; python3 "$P/gen_standin_fixes.py" "$WORK/tahoe_x86" "$D/bin" >&2
log "payload: aot builds"
rm -rf "${D:?}/aot"; mkdir -p "$D/aot"
cut -f2 "$WORK/aot/list.tsv" | while read -r f; do cp "$WORK/aot/$f" "$D/aot/"; done
cp "$WORK/aot/list.tsv" "$D/aot/"; cp -R "$WORK/aot/MenuBarAgent.app" "$D/aot/"
python3 "$P/gen_wallpaper_index.py" "$D/Index.plist" >&2
cp "$P/guest/apply.sh" "$D/apply.sh"
( cd "$D" && COPYFILE_DISABLE=1 tar --exclude .done -cf "$WORK/payload.tar.tmp" . ) && mv "$WORK/payload.tar.tmp" "$WORK/payload.tar"
log "payload: $(du -sh "$WORK/payload.tar" | cut -f1) in $WORK/payload.tar"
