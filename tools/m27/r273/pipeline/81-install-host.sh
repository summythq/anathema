#!/bin/bash
# Step 81 (host-only variant of 80-install.sh, see docs/apfs-writer.md): no install guest. The root tars
# are unpacked as an ordinary user into a tree (m27-untar keeps owners/modes in meta.json), guest/apply.sh is replaced
# by m27-apply, and the tree becomes the APFS container with apfs-mkfs --from-dir --meta. Linux default of run.sh
# (INSTALL=host). Space: the tree is ~28 GB and the container ~28 GB (btrfs with zstd: ~41 GB together on disk). With
# less room put the tree in RAM: TREE=/dev/shm/tree273 (tmpfs, needs a 32 GB /dev/shm). The tree is deleted after mkfs
# unless KEEP_TREE=1.
# M27_AUTOLOGIN=1 (default 0) passes --autologin to m27-apply: test builds only, the payload (step 50) needs it too.
#   inputs : $DEBDIR/$NAME.inst.img (main tar at MiB 1), $DEBDIR/$NAME.{overlay,signed}.tar, $WORK/payload (50-payload)
#   outputs: $WORK/tree273 (+ .meta.json), $DEBDIR/$NAME.container.img (sparse raw APFS container), $WORK/target_uuid,
#            $WORK/trustcache.bin (+ trustcache.tsv, the per-slice report): the cdhashes of the m27aot builds, of the
#            Apple x86_64 binaries shipped unchanged and of the Apple binaries the build patched and re-signed (compared
#            with their originals in SRC_ROOT, default $WORK/root27), for AnathemaAMFI (step 70 compiles it in). It
#            RELAXES A SECURITY CHECK: those binaries pass `anchor apple` (tools/m27/kext/README.md). M27_TRUST_CACHE=0
#            writes none.
# The GPT wrap and the qcow2 conversion are step 82.
set -euo pipefail
. "$(dirname "$0")/config.sh"
[ "$DEB" = local ] || die "81-install-host.sh runs on this machine only (DEB=local)"
AM=$(media_bin)
TREE=${TREE:-$WORK/tree273}; META=$TREE.meta.json
[ -d "$WORK/payload" ] || die "run 50-payload.sh first ($WORK/payload)"
[ -e "$TREE" ] && [ "${FORCE:-}" != 1 ] && die "$TREE exists (FORCE=1 to replace it)"
rm -rf "$TREE" "$META"; mkdir -p "$TREE"
rm -f "$WORK/trustcache.bin" "$WORK/trustcache.tsv"   # a list always belongs to the volume made below
# $NAME.main.mb exists once assemble_inst.sh (60) ran; without it read to the end of the image (m27-untar stops at the tar end)
MAIN_MB=$(cat "$DEBDIR/$NAME.main.mb" 2>/dev/null || true)
log "untar main (${MAIN_MB:-all} MiB), overlay, signed"
# m27-untar stops at the tar end marker, so dd may get SIGPIPE (141) with pipefail: only the untar status counts
dd if="$DEBDIR/$NAME.inst.img" bs=1M skip=1 ${MAIN_MB:+count="$MAIN_MB"} status=none | "$AM" m27-untar - --out "$TREE" --meta "$META" || [ "${PIPESTATUS[0]}:${PIPESTATUS[1]}" = 141:0 ]
for t in overlay signed; do "$AM" m27-untar "$DEBDIR/$NAME.$t.tar" --out "$TREE" --meta "$META"; done
# Anathema.app and its updater (45-companion.sh); absent when the app was not built
[ ! -f "$DEBDIR/$NAME.companion.tar" ] || "$AM" m27-untar "$DEBDIR/$NAME.companion.tar" --out "$TREE" --meta "$META"
AUTOLOGIN=; [ "$M27_AUTOLOGIN" = 1 ] && AUTOLOGIN=1
if [ -n "$AUTOLOGIN" ]; then log "apply (replaces guest/apply.sh), AUTOLOGIN on: test build"; else log "apply (replaces guest/apply.sh), autologin off: the login window"; fi
"$AM" m27-apply "$TREE" --payload "$WORK/payload" --meta "$META" ${AUTOLOGIN:+--autologin} ${DONOR_DSLOCAL:+--donor-dslocal "$DONOR_DSLOCAL"}
UUID=$(python3 -c 'import uuid; print(str(uuid.uuid4()).upper())')
# the trust cache: from the finished tree, so it lists exactly what the volume holds, and stamped with its UUID
if [ "$M27_TRUST_CACHE" = 1 ]; then
	SRC_ROOT=${SRC_ROOT:-$WORK/root27}
	[ -d "$SRC_ROOT/System/Library/CoreServices" ] || die "the trust cache compares patched Apple binaries with SRC_ROOT=$SRC_ROOT, which is not an extracted 27.3 system (or M27_TRUST_CACHE=0)"
	log "trust cache (m27aot builds, Apple x86_64 binaries unchanged or patched by this build)"
	nice -n 10 "$AM" m27-trust-cache "$TREE" --uuid "$UUID" --aot-list "$WORK/payload/aot/list.tsv" --orig-root "$SRC_ROOT" \
		--out "$WORK/trustcache.bin" --report "$WORK/trustcache.tsv" --jobs 4 >&2 || die "trust cache failed"
else log "no trust cache (M27_TRUST_CACHE=0): anchor apple fails for every m27aot build"; fi
log "mkfs: volume UUID $UUID"
"$AM" apfs-mkfs "$DEBDIR/$NAME.container.img" --name M27 --uuid "$UUID" --from-dir "$TREE" --meta "$META"
echo "$UUID" > "$WORK/target_uuid"
[ "${KEEP_TREE:-}" = 1 ] || rm -rf "$TREE" "$META"
log "done: $DEBDIR/$NAME.container.img (next: 70-stick-portable.sh --set-uuid $UUID)"
