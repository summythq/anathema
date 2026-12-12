#!/bin/bash
# Step 60: a blank target disk with a fresh APFS volume "M27" (made here: erasing in the guest fails), shipped to the
# QEMU host as $NAME.target.qcow2, and the install image assembled there. The volume UUID goes to $WORK/target_uuid
# (the stick's boot-uuid). Refuses to overwrite an existing target of the same NAME unless FORCE=1.
set -euo pipefail
. "$(dirname "$0")/config.sh"
[ -s "$WORK/payload.tar" ] || die "run 50-payload.sh first"
SIZE=36507222016   # same as the hand-built target: room for the 28 GB root plus a few GB
B=$WORK/blank; mkdir -p "$B"
ssh -o BatchMode=yes -o ConnectTimeout=15 "$DEB" true || die "QEMU host $DEB is not reachable over ssh (set DEB)"
if ssh "$DEB" "test -e $DEBDIR/$NAME.target.qcow2" && [ "${FORCE:-}" != 1 ]; then
	die "$DEBDIR/$NAME.target.qcow2 exists on $DEB (FORCE=1 to replace it)"
fi
rm -f "$B/blank.sparseimage" "$B/blank_ro.dmg"
hdiutil create -quiet -sectors $((SIZE / 512)) -fs APFS -volname M27 -layout GPTSPUD -type SPARSE "$B/blank"   # sparse: a few MB here, not 36 GB
mkdir -p "$B/mnt"
hdiutil attach -quiet -nobrowse -mountpoint "$B/mnt" "$B/blank.sparseimage"
UUID=$(diskutil info -plist "$B/mnt" | plutil -extract VolumeUUID raw -)
hdiutil detach -quiet "$B/mnt"
echo "$UUID" > "$WORK/target_uuid"
log "target: blank APFS volume M27, UUID $UUID"
hdiutil convert -quiet "$B/blank.sparseimage" -format UDZO -o "$B/blank_z.dmg" -ov
hdiutil convert -quiet "$B/blank_z.dmg" -format UDRO -o "$B/blank_ro.dmg" -ov   # raw/zero chunks for udif_disk.py
rm -f "$B/blank.sparseimage" "$B/blank_z.dmg"
scp -q "$B/blank_ro.dmg" "$M27T/udif_disk.py" "$P/debian/assemble_inst.sh" "$P/debian/vm.sh" "$DEB:$DEBDIR/"
scp -q "$P/guest/inst.sh" "$DEB:$DEBDIR/inst.sh"
head -c 9 "$WORK/payload.tar" | grep -q "^streamed " || scp -q "$WORK/payload.tar" "$DEB:$DEBDIR/payload.tar"
ssh "$DEB" "cd $DEBDIR && python3 udif_disk.py blank_ro.dmg $NAME.blank.raw $SIZE >/dev/null && \
	qemu-img convert -O qcow2 $NAME.blank.raw $NAME.target.qcow2 && rm -f $NAME.blank.raw blank_ro.dmg && \
	chmod +x vm.sh assemble_inst.sh && ./assemble_inst.sh $NAME && qemu-img info $NAME.target.qcow2 | head -4"
