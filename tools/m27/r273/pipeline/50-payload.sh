#!/bin/bash
# Step 50: the install payload: everything apply.sh needs, made on this Mac from the user's inputs.
#   cache/        the 9 x86_64 dyld cache files, 13 patches, re-signed with 4 KiB pages (gen_cache.py)
#   aot/          the m27aot builds of aot_targets.txt + list.tsv + MenuBarAgent.app resources (step 40)
#   creds/        user name, ShadowHashData (gen_credentials.py; the password stays on this Mac); kcpassword and an
#                 autologin marker only with M27_AUTOLOGIN=1 (test builds)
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
cp "$WORK/credentials/user" "$WORK/credentials/shd.b64" "$D/creds/"
# autologin is for test builds only (M27_AUTOLOGIN=1): only then does the payload carry kcpassword (the password XORed
# with a fixed key, so as good as the password) and the marker that guest/apply.sh reads
if [ "$M27_AUTOLOGIN" = 1 ]; then
	cp "$WORK/credentials/kcpassword" "$D/creds/"; : > "$D/creds/autologin"
	log "payload: AUTOLOGIN build (test only, the login window is skipped)"
fi
log "payload: dyld caches"
[ -f "$D/cache/.done" ] || { rm -rf "${D:?}/cache"; python3 "$P/gen_cache.py" "$D/cache" ${CACHE_SRC:+"$CACHE_SRC"} >&2; : > "$D/cache/.done"; }
rm -rf "${D:?}/bin"  # the patched Tahoe stand-ins of gen_standin_fixes.py, all converted (../NO_TAHOE.md)
log "payload: aot builds"
rm -rf "${D:?}/aot"; mkdir -p "$D/aot"
cut -f2 "$WORK/aot/list.tsv" | while read -r f; do cp -c "$WORK/aot/$f" "$D/aot/"; done  # APFS clone: no extra disk
cp "$WORK/aot/list.tsv" "$D/aot/"; cp -R "$WORK/aot/MenuBarAgent.app" "$D/aot/"
python3 "$P/gen_wallpaper_index.py" "$D/Index.plist" >&2
cp "$P/guest/apply.sh" "$D/apply.sh"
cp "$P/guest/anathema-bootfix.sh" "$P/guest/anathema-datavol.sh" "$P/guest/com.anathema.bootfix.plist" "$D/"
cp "$P/guest/anathema-started.sh" "$P/guest/com.anathema.started.plist" "$D/"
cp "$P/guest/anathema-btstub" "$P/guest/com.anathema.btstub.plist" "$D/"
cp "$P/guest/anathema-sustub" "$P/guest/com.anathema.sustub.plist" "$D/"
stage_bootlog "$D"
if [ "${M27_BOOTLOG:-0}" = 1 ]; then
	python3 -IB "$P/bootlog_tools.py" / --aot "$D/aot"
fi
if [ -n "${PAYLOAD_STREAM:-}" ]; then
	# PAYLOAD_STREAM=1: no local copy of the tar (short of disk); it goes straight to the QEMU host, and
	# payload.tar here is only a marker that 60-target.sh does not copy
	( cd "$D" && COPYFILE_DISABLE=1 tar --exclude .done -cf - . ) | ssh "$DEB" "cat > '$DEBDIR/payload.tar.tmp' && mv '$DEBDIR/payload.tar.tmp' '$DEBDIR/payload.tar'"
	echo "streamed to $DEB:$DEBDIR/payload.tar" > "$WORK/payload.tar"
	log "payload: $(du -sh "$D" | cut -f1) streamed to $DEB:$DEBDIR/payload.tar"
else
	( cd "$D" && COPYFILE_DISABLE=1 tar --exclude .done -cf "$WORK/payload.tar.tmp" . ) && mv "$WORK/payload.tar.tmp" "$WORK/payload.tar"
	log "payload: $(du -sh "$WORK/payload.tar" | cut -f1) in $WORK/payload.tar"
fi
