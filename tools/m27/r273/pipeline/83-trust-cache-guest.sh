#!/bin/bash
# Step 83 (INSTALL=guest, after 80-install.sh and 70-stick-portable.sh --set-uuid): the trust cache of the volume the
# install guest wrote, by the rules of step 81 (read through qemu-nbd, read only), put into the AnathemaAMFI that is
# already linked into the stick's kernel collection. It RELAXES A SECURITY CHECK: the listed programs pass `anchor apple`
# and are platform programs to the kernel (tools/m27/kext/README.md). If it cannot be made the stick keeps an empty
# list, and the loader refuses to start it.
#   inputs : $DEBDIR/$NAME.target.qcow2 (on this machine: DEB=local), $WORK/target_uuid, $WORK/payload/aot, SRC_ROOT
#   outputs: $WORK/trustcache.bin, $WORK/trustcache.tsv, $WORK/stick/{xkc.bin,stick.img} changed in place
set -euo pipefail
. "$(dirname "$0")/config.sh"
S=$WORK/stick; TC=$WORK/trustcache.bin; SRC_ROOT=${SRC_ROOT:-$WORK/root27}; IMG=$DEBDIR/$NAME.target.qcow2
rm -f "$TC" "$WORK/trustcache.tsv"
if [ "$M27_TRUST_CACHE" != 1 ]; then log "no trust cache (M27_TRUST_CACHE=0): no program is marked as part of the system"; exit 0; fi
if [ "${M27_AMFI_POLICY:-1}" != 1 ]; then log "no trust cache: the stick has no AnathemaAMFI (M27_AMFI_POLICY=0)"; exit 0; fi
if [ "$DEB" != local ]; then die "the installed disk is on $DEB, not on this machine: no list of its system programs, and the loader refuses the stick without one (M27_TRUST_CACHE=0 builds without a list on purpose)"; fi
for t in qemu-nbd mcopy cmp; do command -v $t >/dev/null || die "missing tool: $t"; done
[ -f "$IMG" ] || die "no $IMG (run 80-install.sh)"
[ -s "$WORK/target_uuid" ] || die "no $WORK/target_uuid (run 70-stick-portable.sh --set-uuid)"
AM=$(media_bin); T=$(mktemp -d "$WORK/p83.XXXXXX"); NBD=
trap '[ -z "$NBD" ] || kill "$NBD" 2>/dev/null || true; rm -rf "$T"' EXIT
qemu-nbd --read-only --persistent --shared=8 --format=qcow2 --socket="$T/nbd" "$IMG" & NBD=$!
for _ in $(seq 50); do [ -S "$T/nbd" ] && break; sleep 0.1; done
log "trust cache from the installed volume"
nice -n 10 "$AM" m27-trust-cache --image "nbd:$T/nbd" --uuid "$(cat "$WORK/target_uuid")" --aot-list "$WORK/payload/aot/list.tsv" \
	--orig-root "$SRC_ROOT" --out "$TC" --report "$WORK/trustcache.tsv" --jobs 4 >&2 || die "trust cache failed"
"$AM" trust-cache-embed "$S/xkc.bin" "$TC" >&2 || die "the trust cache does not go into $S/xkc.bin (run 70-stick-portable.sh again)"
mcopy -o -i "$S/stick.img" "$S/xkc.bin" ::/anathema/xkc.bin
mcopy -n -i "$S/stick.img" ::/anathema/xkc.bin - | cmp - "$S/xkc.bin" || die "xkc.bin read-back mismatch"
log "the trust cache is in the stick's kernel collection"
