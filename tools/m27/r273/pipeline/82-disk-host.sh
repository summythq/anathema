#!/bin/bash
# Step 82 (host-only, after 81-install-host.sh): the raw APFS container becomes the target disk, a qcow2 of exactly
# 36507222016 bytes laid out like the one "diskutil eraseDisk APFS M27 GPT" made (p1 ESP 200 MiB at LBA 40, p2 APFS at LBA
# 409640 = byte 209735680, container of 8861686 blocks there). No raw disk is written: the pieces go straight into the
# qcow2 (qemu-img convert -n with a raw-offset target), so the peak is container + qcow2 (~57 GB); DELETE_CONTAINER=1
# removes the container afterwards.
#   inputs : $DEBDIR/$NAME.container.img      outputs: $DEBDIR/$NAME.target.qcow2 (FORCE=1 to replace)
set -euo pipefail
. "$(dirname "$0")/config.sh"
for t in qemu-img mkfs.vfat python3 truncate; do command -v $t >/dev/null || die "missing tool: $t"; done
CONT=$DEBDIR/$NAME.container.img; OUT=$DEBDIR/$NAME.target.qcow2
SECTORS=71303168; DISK=$((SECTORS * 512)); P2=$((409640 * 512)); ESP=$((40 * 512))
[ -f "$CONT" ] || die "no $CONT (run 81-install-host.sh)"
[ "$(stat -c %s "$CONT")" -le $((DISK - P2 - 33 * 512)) ] || die "container does not fit the partition"
[ -e "$OUT" ] && [ "${FORCE:-}" != 1 ] && die "$OUT exists (FORCE=1 to replace it)"
T=$(mktemp -d "$WORK/p82.XXXXXX"); trap 'rm -rf "$T"' EXIT
python3 "$P/gpt_wrap.py" --diskutil "$T/head.bin" "$T/tail.bin" --sectors $SECTORS
truncate -s 200M "$T/esp.img"; mkfs.vfat -F 32 -n EFI "$T/esp.img" >/dev/null
rm -f "$OUT"; qemu-img create -q -f qcow2 "$OUT" $DISK
put() { # src offset size
	qemu-img convert -n --image-opts --target-image-opts "driver=raw,file.driver=file,file.filename=$1" \
		"driver=raw,offset=$2,size=$3,file.driver=qcow2,file.file.driver=file,file.file.filename=$OUT"
}
put "$T/head.bin" 0 $((40 * 512)); put "$T/esp.img" $ESP $((200 << 20))
put "$T/tail.bin" $(((SECTORS - 33) * 512)) $((33 * 512))
log "container -> p2 (byte $P2)"; put "$CONT" $P2 "$(stat -c %s "$CONT")"
qemu-img check "$OUT" | tail -2
[ "${DELETE_CONTAINER:-}" = 1 ] && rm -f "$CONT"
log "done: $OUT (next: 70-stick-portable.sh --set-uuid $(cat "$WORK/target_uuid"))"
