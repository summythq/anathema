#!/bin/bash
# make_stick.sh (Linux/debian): turn an installed m27 target disk image into a bootable stick image.
#   make_stick.sh --boot-uuid <APFS volume UUID> [--loader-dir DIR] [--out OUT.img] [--add-esp] <installed-target.(qcow2|raw)>
# The target image must already have had the fix-usb pass (installer app + marker on its root).
# Steps: qemu-img convert -> raw; find the GPT EFI System Partition (or create one with --add-esp when there is
# >= 200 MiB free); format it FAT32 if it has no filesystem; copy EFI/BOOT/BOOTX64.EFI and anathema/* into it
# with mtools (no root, no loop mount); write anathema/xargs.txt with boot-uuid=<UUID>.
# The volume UUID cannot be read from APFS on Linux: pass it (the pipeline records it in $WORK/target_uuid).
# Needs: qemu-img sfdisk sgdisk python3 mkfs.vfat mtools (mmd mcopy mdir) md5sum
# M27_BOOTLOG=1 adds the diagnostic partition to the new image. Enable it at payload step 50 too.
set -euo pipefail

ESP_GUID=C12A7328-F81F-11D2-BA4B-00A0C93EC93B
ESP_MIN_MIB=200
DEFAULT_ARGS='-v keepsyms=1 debug=0x14e npci=0x3000 dart=0 cpus=1 kt_fixed_zones=200 kt_var_heaps=6 rd=uuid boot-uuid=@UUID@ ipc_control_port_options=0 serial=3 anxlog=1 dk=0x8001 anxcsrint=1'
export PATH=$PATH:/usr/sbin:/sbin

die() { echo "make_stick: ERROR: $*" >&2; exit 1; }
say() { echo "make_stick: $*"; }
usage() { sed -n '2,10p' "$0" | sed 's/^# \{0,1\}//'; exit 2; }

BOOT_UUID= LOADER_DIR=${M27_STICK_DIR:-./stick} OUT= ADD_ESP=0 IN=
while [ $# -gt 0 ]; do
  case $1 in
    --boot-uuid) BOOT_UUID=${2:-}; shift 2 ;;
    --loader-dir) LOADER_DIR=${2:-}; shift 2 ;;
    --out) OUT=${2:-}; shift 2 ;;
    --add-esp) ADD_ESP=1; shift ;;
    -h|--help) usage ;;
    -*) die "unknown option $1" ;;
    *) [ -z "$IN" ] || die "only one input image"; IN=$1; shift ;;
  esac
done
[ -n "$IN" ] || usage
[ -f "$IN" ] || die "no such image: $IN"
[[ $BOOT_UUID =~ ^[0-9A-Fa-f]{8}-[0-9A-Fa-f]{4}-[0-9A-Fa-f]{4}-[0-9A-Fa-f]{4}-[0-9A-Fa-f]{12}$ ]] \
  || die "--boot-uuid must look like 11111111-2222-3333-4444-555555555555 (got '${BOOT_UUID}')"
for t in qemu-img sfdisk sgdisk python3 mkfs.vfat mmd mcopy mdir md5sum; do command -v "$t" >/dev/null || die "missing tool: $t"; done
LOADER_FILES=(BOOTX64.EFI xkernel xkc.bin xcp.bin xcp2.bin xcp3.bin xmark.bin xpatch-amd)
for f in "${LOADER_FILES[@]}"; do [ -f "$LOADER_DIR/$f" ] || die "loader dir $LOADER_DIR is missing $f"; done
[ -n "$OUT" ] || OUT=${IN%.*}.stick.img
[ ! -e "$OUT" ] || die "$OUT already exists (remove it or pass --out)"

say "convert $IN -> $OUT (raw)"
qemu-img convert -O raw "$IN" "$OUT" || { rm -f "$OUT"; die "qemu-img convert failed"; }
trap 'rc=$?; [ $rc -eq 0 ] || { rm -f "$OUT"; echo "make_stick: failed (rc=$rc), removed partial $OUT" >&2; }' EXIT

# print "<sector size> <start sector> <size in sectors>" of the first EFI System Partition, or nothing
find_esp() {
  sfdisk --json "$OUT" | python3 -I -c '
import json, sys
t = json.load(sys.stdin)["partitiontable"]
if t.get("label") != "gpt": sys.exit(3)
ss = t.get("sectorsize", 512)
for p in t.get("partitions", []):
    if p.get("type", "").upper() == "'$ESP_GUID'":
        print(ss, p["start"], p["size"]); break
'
}
LABEL=$(sfdisk --json "$OUT" | python3 -I -c 'import json,sys; print(json.load(sys.stdin)["partitiontable"].get("label",""))') \
  || die "$OUT has no readable partition table"
[ "$LABEL" = gpt ] || die "partition table is '$LABEL', need gpt"

ESP=$(find_esp)
if [ -z "$ESP" ]; then
  [ "$ADD_ESP" = 1 ] || die "the image has no EFI System Partition (type $ESP_GUID). Re-run with --add-esp to create one in free space (needs >= $ESP_MIN_MIB MiB free)."
  SS=$(sfdisk --json "$OUT" | python3 -I -c 'import json,sys; print(json.load(sys.stdin)["partitiontable"].get("sectorsize",512))')
  F=$(sgdisk -F "$OUT" | tail -n1); E=$(sgdisk -E "$OUT" | tail -n1)
  FREE_MIB=$(( (E - F + 1) * SS / 1048576 ))
  say "largest free block: sectors $F..$E ($FREE_MIB MiB)"
  [ "$FREE_MIB" -ge "$ESP_MIN_MIB" ] || die "no ESP and only $FREE_MIB MiB free (< $ESP_MIN_MIB MiB); grow the image first (truncate -s +300M $OUT; sgdisk -e $OUT) or shrink a partition"
  sgdisk -n "0:0:+${ESP_MIN_MIB}M" -t 0:EF00 -c 0:EFI "$OUT" >/dev/null || die "sgdisk could not create the ESP"
  ESP=$(find_esp); [ -n "$ESP" ] || die "ESP creation did not show up in the table"
  say "created a ${ESP_MIN_MIB} MiB ESP"
fi
read -r SS START SECS <<<"$ESP"
if [ "${M27_BOOTLOG:-0}" = 1 ]; then
  say "adding the 64 MiB diagnostic partition to the output image"
  python3 -I "$(dirname "$0")/add_bootlog.py" "$OUT"
fi
OFF=$((START * SS)); BYTES=$((SECS * SS))
say "ESP: start sector $START, $SECS sectors ($((BYTES / 1048576)) MiB), byte offset $OFF"
[ "$BYTES" -ge $((100 * 1048576)) ] || die "ESP is only $((BYTES / 1048576)) MiB, need >= 100 MiB"

# filesystem state: FAT32 (keep), blank (format), anything else (refuse: do not clobber unknown data)
STATE=$(python3 -I - "$OUT" "$OFF" <<'PY'
import sys
f = open(sys.argv[1], 'rb'); f.seek(int(sys.argv[2])); b = f.read(4096)
if b[82:87] == b'FAT32': print('fat32')
elif not any(b): print('blank')
else: print('other')
PY
)
case $STATE in
  fat32) say "ESP already FAT32, keeping it" ;;
  blank)
    say "ESP is blank, formatting FAT32"
    args=(-F 32 -n EFI --offset "$START")
    [ "$SS" = 512 ] || args+=(-S "$SS")
    mkfs.vfat "${args[@]}" "$OUT" $((BYTES / 1024)) >/dev/null || die "mkfs.vfat failed"
    ;;
  *) die "ESP partition holds something that is not FAT32 and not blank; refusing to format it" ;;
esac

IMG="$OUT@@$OFF"
export MTOOLS_SKIP_CHECK=1
for d in ::/EFI ::/EFI/BOOT ::/anathema; do mmd -i "$IMG" "$d" 2>/dev/null || true; done
mcopy -o -i "$IMG" "$LOADER_DIR/BOOTX64.EFI" ::/EFI/BOOT/BOOTX64.EFI
for f in xkernel xkc.bin xcp.bin xcp2.bin xcp3.bin xmark.bin xpatch-amd; do mcopy -o -i "$IMG" "$LOADER_DIR/$f" "::/anathema/$f"; done

# xargs.txt: template's boot-uuid token replaced (or appended), no trailing newline (like 70-stick.sh)
if [ -f "$LOADER_DIR/xargs.txt" ]; then TPL=$(cat "$LOADER_DIR/xargs.txt"); else TPL=$DEFAULT_ARGS; say "no xargs.txt in loader dir, using the default args"; fi
if [[ $TPL == *boot-uuid=* ]]; then
  ARGS=$(printf '%s' "$TPL" | sed -E "s/boot-uuid=[^ ]*/boot-uuid=$BOOT_UUID/")
else
  ARGS="$TPL boot-uuid=$BOOT_UUID"
fi
TMPX=$(mktemp); trap 'rc=$?; rm -f "$TMPX"; [ $rc -eq 0 ] || { rm -f "$OUT"; echo "make_stick: failed (rc=$rc), removed partial $OUT" >&2; }' EXIT
printf '%s' "$ARGS" >"$TMPX"
mcopy -o -i "$IMG" "$TMPX" ::/anathema/xargs.txt
if [ "${M27_BOOTLOG:-0}" = 1 ]; then
  for marker in xbootlog xreport; do
    printf '1\n' | mcopy -o -i "$IMG" - "::/anathema/$marker"
    mdir -i "$IMG" "::/anathema/$marker" >/dev/null
  done
fi

# summary + read-back verification
echo
say "image: $OUT ($(stat -c %s "$OUT") bytes)"
sfdisk -l "$OUT" | sed 's/^/  /'
echo
say "ESP contents:"
mdir -/ -i "$IMG" :: | sed 's/^/  /'
echo
bad=0
chk() { # name srcfile imagepath
  local a b; a=$(md5sum <"$2" | cut -d' ' -f1); b=$(mcopy -n -i "$IMG" "$3" - | md5sum | cut -d' ' -f1)
  if [ "$a" = "$b" ]; then printf '  %-24s %s ok\n' "$1" "$a"; else printf '  %-24s MISMATCH %s vs %s\n' "$1" "$a" "$b"; bad=1; fi
}
chk EFI/BOOT/BOOTX64.EFI "$LOADER_DIR/BOOTX64.EFI" ::/EFI/BOOT/BOOTX64.EFI
for f in xkernel xkc.bin xcp.bin xcp2.bin xcp3.bin xmark.bin xpatch-amd; do chk "anathema/$f" "$LOADER_DIR/$f" "::/anathema/$f"; done
chk anathema/xargs.txt "$TMPX" ::/anathema/xargs.txt
say "xargs.txt: $ARGS"
[ "$bad" = 0 ] || die "read-back mismatch"
say "OK: $OUT"
