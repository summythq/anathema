#!/bin/bash
# Step 60 (portable): a blank target disk on the QEMU host and the install image laid out there. Runs on Linux (or
# macOS) with no Apple tools: the target is a plain blank qcow2. The APFS volume "M27" is made INSIDE the install
# guest by guest/prep_target.sh (see README-portable.md); its UUID comes back in the guest's serial log and 70-stick-
# portable.sh --set-uuid turns it into the stick's boot-uuid after step 80.
# Same contract as 60-target.sh otherwise: refuses to overwrite an existing $NAME.target.qcow2 unless FORCE=1.
# DEB=local runs everything on this machine (build host == QEMU host, e.g. WSL2); DEBDIR is then a local path.
set -euo pipefail
. "$(dirname "$0")/config.sh"
[ -s "$WORK/payload.tar" ] || die "run 50-payload.sh first ($WORK/payload.tar)"
SIZE=36507222016   # same as the hand-built target: room for the 28 GB root plus a few GB; prep_target.sh matches on it
PREP_KB=512        # prep_target.sh sits in MiB 0 of the install image at this KiB offset (inst.sh hook reads it there)
PREP_MAX_KB=256

rsh() { if [ "$DEB" = local ]; then bash -c "$*"; else ssh "$DEB" "$*"; fi; }
rput() { # files... destdir (on the QEMU host)
	local dst=${*: -1}
	if [ "$DEB" = local ]; then cp -- "${@:1:$#-1}" "$dst"; else scp -q "${@:1:$#-1}" "$DEB:$dst"; fi
}

rsh "mkdir -p $DEBDIR"
if rsh "test -e $DEBDIR/$NAME.target.qcow2" && [ "${FORCE:-}" != 1 ]; then
	die "$DEBDIR/$NAME.target.qcow2 exists on $DEB (FORCE=1 to replace it)"
fi
rput "$P/debian/assemble_inst.sh" "$P/debian/vm.sh" "$P/guest/inst.sh" "$P/guest/prep_target.sh" "$WORK/payload.tar" "$DEBDIR/"
# a new blank disk means a new volume UUID: drop the old one so a stale boot-uuid can't be used by mistake
rm -f "$WORK/target_uuid" "$WORK/trustcache.bin" "$WORK/trustcache.tsv"   # both belong to the old disk
rsh "cd $DEBDIR && rm -f $NAME.target.qcow2 && qemu-img create -q -f qcow2 $NAME.target.qcow2 $SIZE && \
	chmod +x vm.sh assemble_inst.sh && ./assemble_inst.sh $NAME"
# prep_target.sh rides in MiB 0 of the install image, behind inst.sh (assemble_inst.sh leaves the rest of MiB 0 zero)
rsh "cd $DEBDIR && [ \$(stat -c %s $NAME.inst.sh) -lt $((PREP_KB * 1024)) ] && \
	[ \$(stat -c %s prep_target.sh) -lt $((PREP_MAX_KB * 1024)) ] && \
	dd if=prep_target.sh of=$NAME.inst.img bs=1024 seek=$PREP_KB conv=notrunc status=none && \
	dd if=$NAME.inst.img bs=1024 skip=$PREP_KB count=$PREP_MAX_KB status=none | tr -d '\\000' | cmp - prep_target.sh && \
	echo 'prep_target.sh: in $NAME.inst.img at '$PREP_KB' KiB, read back ok' && qemu-img info $NAME.target.qcow2 | head -4"
log "target: blank qcow2 $DEBDIR/$NAME.target.qcow2 on $DEB; the M27 volume (and its UUID) is made by the install guest in step 80"
