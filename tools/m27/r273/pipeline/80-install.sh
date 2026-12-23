#!/bin/bash
# Step 80: boot the install helper on the QEMU host: it unpacks the root onto $NAME.target.qcow2 and runs the folded
# apply step (guest/apply.sh). ~20-30 min. The serial log is $DEBDIR/$NAME-inst.log. Autologin (M27_AUTOLOGIN=1, test
# builds only) is decided by the payload that step 50 made: the guest cannot see this environment.
set -euo pipefail
. "$(dirname "$0")/config.sh"
rsh() { if [ "$DEB" = local ]; then bash -c "$*"; else ssh "$DEB" "$*"; fi; }   # DEB=local: QEMU on this machine
rm -f "$WORK/trustcache.bin" "$WORK/trustcache.tsv"   # a list belongs to the volume that is replaced now (step 83 makes the new one)
log "install: booting the helper on $DEB (waits for 'inst: DONE')"
rsh "cd $DEBDIR && HELPER=$DEBM27 ./vm.sh inst $NAME" | tee "$WORK/80-install.out"
grep -q '^inst: done' "$WORK/80-install.out" || die "install did not finish (see $DEBDIR/$NAME-inst.log on $DEB)"
rsh "grep -a '^apply: ' $DEBDIR/$NAME-inst.log | tr -d '\\r'" > "$WORK/80-apply.log"
grep -q '^apply: apply done' "$WORK/80-apply.log" || die "apply.sh did not finish (see $WORK/80-apply.log)"
if grep -i 'no space left\|cannot skip past end' "$WORK/80-apply.log"; then die "the target ran out of space"; fi
# the payload (step 50) decides, and apply.sh says what it did: the log must agree with M27_AUTOLOGIN
WANT=off; [ "$M27_AUTOLOGIN" = 1 ] && WANT=on
grep -q "^apply: autologin: $WANT\$" "$WORK/80-apply.log" || die "apply.sh did not run with autologin $WANT (M27_AUTOLOGIN=$M27_AUTOLOGIN here and when 50-payload.sh made the payload; see $WORK/80-apply.log)"
log "install: done (autologin $WANT)"
