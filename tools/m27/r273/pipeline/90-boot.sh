#!/bin/bash
# Step 90: boot the new target from the new stick (snapshot=on, the target is not modified) and fetch the
# screenshots into $WORK/shots/. SECS (default 900) is how long it runs; a cold boot to the desktop takes 5-12 min.
set -euo pipefail
. "$(dirname "$0")/config.sh"
rsh() { if [ "$DEB" = local ]; then bash -c "$*"; else ssh "$DEB" "$*"; fi; }   # DEB=local: QEMU on this machine
[ -f "$WORK/stick/stick.img" ] || die "run 70-stick.sh first"
# vm.sh normally arrives with 60-target-portable.sh; the host path (81/82) has no step 60
if [ "$DEB" = local ]; then mkdir -p "$DEBDIR"; cp "$P/debian/vm.sh" "$DEBDIR/vm.sh"; else scp -q "$P/debian/vm.sh" "$DEB:$DEBDIR/vm.sh"; fi
rsh "chmod +x $DEBDIR/vm.sh"
if [ "$DEB" = local ]; then cp "$WORK/stick/stick.img" "$DEBDIR/$NAME.stick.img"; else scp -q "$WORK/stick/stick.img" "$DEB:$DEBDIR/$NAME.stick.img"; fi
rsh "cd $DEBDIR && HELPER=$DEBM27 ./vm.sh boot $NAME ${SECS:-900}"
mkdir -p "$WORK/shots"; rm -rf "$WORK/shots/$NAME-boot"
if [ "$DEB" = local ]; then cp -R "$DEBDIR/shots/$NAME-boot" "$WORK/shots/"; else scp -q -r "$DEB:$DEBDIR/shots/$NAME-boot" "$WORK/shots/"; fi
log "boot: screenshots in $WORK/shots/$NAME-boot (end.png is the last frame)"
