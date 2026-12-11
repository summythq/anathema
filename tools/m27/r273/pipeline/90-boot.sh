#!/bin/bash
# Step 90: boot the new target from the new stick (snapshot=on, the target is not modified) and fetch the
# screenshots into $WORK/shots/. SECS (default 900) is how long it runs; a cold boot to the desktop takes 5-12 min.
set -euo pipefail
. "$(dirname "$0")/config.sh"
[ -f "$WORK/stick/stick.img" ] || die "run 70-stick.sh first"
scp -q "$WORK/stick/stick.img" "$DEB:$DEBDIR/$NAME.stick.img"
ssh "$DEB" "cd $DEBDIR && HELPER=$DEBM27 ./vm.sh boot $NAME ${SECS:-900}"
mkdir -p "$WORK/shots"; rm -rf "$WORK/shots/$NAME-boot"
scp -q -r "$DEB:$DEBDIR/shots/$NAME-boot" "$WORK/shots/"
log "boot: screenshots in $WORK/shots/$NAME-boot (end.png is the last frame)"
