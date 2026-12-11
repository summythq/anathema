#!/bin/bash
# Builds the install-helper disk (ws_inst.img) from the user's own Tahoe 26.7.3 (25G342) installer, on Linux.
#   mk_helper.sh OUT.img
# The root partition is Apple's x86_64 recovery BaseSystem, taken unmodified from the installer's update zip
# (AssetData/payloadv2/basesystem_patches/x86_64BaseSystem.dmg: BXDIFF50 > pbzx > UDIF > Apple_APFS) by
# `anathema-media basesystem-extract`. The GPT is the layout of the original helper: p1 "ESP" (FAT32, 200 MiB at
# sector 2048), p2 "anathema-root" (type AF0A, the APFS container, to the end of the disk).
#
# NOT included: the edits the original helper carries inside its APFS root (written by tools/patchroot.sh and
# patchroot2.sh): /usr/local/bin/diag.sh (the hook that runs the INST disk's inst.sh) and its launchd job
# /System/Library/LaunchDaemons/com.anathema.diag.plist, com.anathema.payload.plist + mountpayload.sh, the pmset
# stub, /usr/share/nvfw, and _Conclave stripped from com.apple.WindowServer.plist and com.apple.audiomxd.plist.
# Linux cannot write APFS, so until they are delivered some other way this disk boots the stock recovery
# environment, which does not run inst.sh.
#
# Env: TAHOE        installer: SharedSupport.dmg, InstallAssistant.pkg or Install macOS.app (as config.sh)
#      BASE_APFS    an already extracted raw APFS container; skips the extraction (TAHOE not needed)
#      MEDIA        the anathema-media binary (default: target/release/anathema-media in this repo)
#      EFI, FILES, XARGS  optional, as tools/mkdisk.sh: loader, folder with xkernel xkc.bin xcp*.bin, boot-args.
#                   The original helper's ESP is not used to boot (stick_inst.img is); without EFI it stays empty.
#      WORK         scratch dir for base.apfs (default: next to OUT.img)
# Needs: sgdisk, mkfs.fat, mtools (mmd, mcopy).
set -euo pipefail
OUT=${1:?usage: mk_helper.sh OUT.img}
D=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
REPO=$(cd "$D/../../../../.." && pwd)
MEDIA=${MEDIA:-$REPO/target/release/anathema-media}
WORK=${WORK:-$(cd "$(dirname "$OUT")" && pwd)}
export PATH=$PATH:/usr/sbin:/sbin
for t in sgdisk mkfs.fat mmd mcopy; do command -v $t >/dev/null || { echo "mk_helper: $t is needed"; exit 1; }; done
ESP_MB=200

APFS=${BASE_APFS:-$WORK/base.apfs}
if [ -z "${BASE_APFS:-}" ] && [ ! -f "$APFS" ]; then
	[ -n "${TAHOE:-}" ] || { echo "mk_helper: set TAHOE to the Tahoe 26.7.3 installer (or BASE_APFS to the extracted container)"; exit 1; }
	[ -x "$MEDIA" ] || { echo "mk_helper: $MEDIA missing: cargo build --release -p anathema-media"; exit 1; }
	rm -f "$APFS.part"
	"$MEDIA" basesystem-extract --dmg "$TAHOE" --out "$APFS.part" --build 25G342
	mv "$APFS.part" "$APFS"
fi
[ "$(dd if="$APFS" bs=1 skip=32 count=4 2>/dev/null)" = NXSB ] || { echo "mk_helper: $APFS is not an APFS container"; exit 1; }
RSIZE=$(stat -c %s "$APFS")

TOTAL=$(( ESP_MB * 1024 * 1024 + RSIZE + 4 * 1024 * 1024 ))
rm -f "$OUT"
truncate -s $TOTAL "$OUT"
sgdisk -o "$OUT" >/dev/null
sgdisk -n 1:2048:+${ESP_MB}M -t 1:EF00 -c 1:ESP "$OUT" >/dev/null
sgdisk -n 2:0:0 -t 2:AF0A -c 2:anathema-root "$OUT" >/dev/null
P1S=$(sgdisk -i 1 "$OUT" | awk '/First sector/{print $3}')
P2S=$(sgdisk -i 2 "$OUT" | awk '/First sector/{print $3}')
P2E=$(sgdisk -i 2 "$OUT" | awk '/Last sector/{print $3}')

ESPIMG=$(mktemp); trap 'rm -f "$ESPIMG" "$ESPIMG.xargs"' EXIT
truncate -s $((ESP_MB * 1024 * 1024)) "$ESPIMG"
mkfs.fat -F32 "$ESPIMG" >/dev/null
mmd -i "$ESPIMG" ::/EFI ::/EFI/BOOT ::/anathema
if [ -n "${EFI:-}" ]; then
	mcopy -i "$ESPIMG" "$EFI" ::/EFI/BOOT/BOOTX64.EFI
	for f in xkernel xkc.bin xcp.bin xcp2.bin xcp3.bin; do
		[ -f "${FILES:-/nonexistent}/$f" ] && mcopy -i "$ESPIMG" "$FILES/$f" ::/anathema/$f
	done
	printf '%s' "${XARGS:-}" > "$ESPIMG.xargs"
	mcopy -i "$ESPIMG" "$ESPIMG.xargs" ::/anathema/xargs.txt
fi
dd if="$ESPIMG" of="$OUT" bs=4M seek=$((P1S * 512)) oflag=seek_bytes conv=notrunc status=none
dd if="$APFS" of="$OUT" bs=4M seek=$((P2S * 512)) oflag=seek_bytes conv=notrunc status=none
echo "mk_helper: $OUT ($(stat -c %s "$OUT") bytes): p1 start $P1S, p2 start $P2S end $P2E, APFS $RSIZE bytes"
echo "mk_helper: the in-APFS helper edits (diag.sh hook etc.) are NOT applied, see the header of this script"
