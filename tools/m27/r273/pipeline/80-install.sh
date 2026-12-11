#!/bin/bash
# Step 80: boot the install helper on the QEMU host: it unpacks the root onto $NAME.target.qcow2 and runs the folded
# apply step (guest/apply.sh). ~20-30 min. The serial log is $DEBDIR/$NAME-inst.log.
set -euo pipefail
. "$(dirname "$0")/config.sh"
log "install: booting the helper on $DEB (waits for 'inst: DONE')"
ssh "$DEB" "cd $DEBDIR && HELPER=$DEBM27 ./vm.sh inst $NAME" | tee "$WORK/80-install.out"
grep -q '^inst: done' "$WORK/80-install.out" || die "install did not finish (see $DEBDIR/$NAME-inst.log on $DEB)"
ssh "$DEB" "grep -a '^apply: ' $DEBDIR/$NAME-inst.log | tr -d '\\r'" > "$WORK/80-apply.log"
grep -q '^apply: apply done' "$WORK/80-apply.log" || die "apply.sh did not finish (see $WORK/80-apply.log)"
if grep -i 'no space left\|cannot skip past end' "$WORK/80-apply.log"; then die "the target ran out of space"; fi
log "install: done"
