#!/bin/bash
# write_stick.sh (Linux): DANGEROUS. Writes a stick image to a USB disk, destroying everything on it.
#   sudo write_stick.sh <image> /dev/sdX --model "<expected model substring>" --size-gb <expected size in GB>
# Device names SHIFT between reboots and replugs (the test stick has been /dev/sdd, 7.6G "USB 2.0 FD", but
# never trust that): that is why model and size must be given and are checked, and why there is no --yes flag.
# Refuses unless ALL hold:
#   root; device is a whole-disk block device /dev/sdX; not sda/sdb/sdc (hard deny list);
#   no partition of it is mounted or used as swap, and it does not back /, /boot or any mount;
#   transport is usb; model contains the substring; size is within +-10% of --size-gb; image fits.
# Then shows the device and makes you type its name (read from /dev/tty). After dd: sync, partprobe,
# and the first and last 64 MiB are compared by sha256.
set -euo pipefail
export PATH=$PATH:/usr/sbin:/sbin

die() { echo "write_stick: REFUSED: $*" >&2; exit 1; }
usage() { echo "usage: $0 <image> /dev/sdX --model \"<substring>\" --size-gb <N>" >&2; exit 2; }

IMG= DEV= MODEL= SIZE_GB=
while [ $# -gt 0 ]; do
  case $1 in
    --model) MODEL=${2:-}; shift 2 ;;
    --size-gb) SIZE_GB=${2:-}; shift 2 ;;
    -h|--help) usage ;;
    -*) die "unknown option $1 (there is no --yes)" ;;
    *) if [ -z "$IMG" ]; then IMG=$1; elif [ -z "$DEV" ]; then DEV=$1; else usage; fi; shift ;;
  esac
done
[ -n "$IMG" ] && [ -n "$DEV" ] && [ -n "$MODEL" ] && [ -n "$SIZE_GB" ] || usage
[[ $SIZE_GB =~ ^[0-9]+([.][0-9]+)?$ ]] || die "--size-gb must be a number"

[ "$(id -u)" = 0 ] || die "must run as root"
[ -f "$IMG" ] || die "image $IMG not found"
[[ $DEV =~ ^/dev/sd[a-z]+$ ]] || die "$DEV is not a whole-disk /dev/sdX name (partitions like sdd1 are not allowed)"
NAME=${DEV#/dev/}
case $NAME in sda|sdb|sdc) die "$NAME is on the hard-coded deny list (sda, sdb, sdc)" ;; esac
[ -b "$DEV" ] || die "$DEV is not a block device"
[ "$(lsblk -dno TYPE "$DEV")" = disk ] || die "$DEV is not a whole disk (lsblk TYPE != disk)"

# nothing on it may be mounted or swap, and it must not back / or /boot (also through LVM/dm/md stacking)
BAD=$(lsblk -nr -o NAME,MOUNTPOINTS "$DEV" | awk 'NF>1' || true)
[ -z "$BAD" ] || die "$DEV or a partition/child of it is mounted or used as swap: $BAD"
for mp in / /boot /boot/efi /home /var /usr; do
  src=$(findmnt -nro SOURCE --target "$mp" 2>/dev/null || true)
  [ -n "$src" ] || continue
  pk=$(lsblk -nro PKNAME "$src" 2>/dev/null | head -n1 || true)
  top=$(lsblk -nsro NAME "$src" 2>/dev/null | tail -n1 || true)
  for cand in "${src#/dev/}" "$pk" "$top"; do
    [ "$cand" != "$NAME" ] || die "$DEV backs $mp"
  done
done
if findmnt -rno SOURCE | grep -Eq "^/dev/${NAME}([0-9p]|$)"; then die "something from $DEV is mounted (findmnt)"; fi
if awk 'NR>1{print $1}' /proc/swaps | grep -Eq "^/dev/${NAME}([0-9p]|$)"; then die "swap on $DEV"; fi

TRAN=$(lsblk -dno TRAN "$DEV" | tr -d ' ')
[ "$TRAN" = usb ] || die "transport of $DEV is '${TRAN:-none}', not usb"
DMODEL=$(lsblk -dno MODEL "$DEV" | sed 's/[[:space:]]*$//')
case $DMODEL in *"$MODEL"*) ;; *) die "model of $DEV is '$DMODEL', does not contain '$MODEL'" ;; esac
DBYTES=$(lsblk -bdno SIZE "$DEV" | tr -d ' ')
WANT=$(awk -v g="$SIZE_GB" 'BEGIN{printf "%.0f", g*1000*1000*1000}')
WANT_GIB=$(awk -v g="$SIZE_GB" 'BEGIN{printf "%.0f", g*1024*1024*1024}')
# --size-gb may be decimal GB (vendor) or GiB (what lsblk prints as "7.6G"): accept either within 10%
ok=$(awk -v s="$DBYTES" -v a="$WANT" -v b="$WANT_GIB" 'BEGIN{ print ((s>=a*0.9 && s<=a*1.1) || (s>=b*0.9 && s<=b*1.1)) ? 1 : 0 }')
[ "$ok" = 1 ] || die "size of $DEV is $DBYTES bytes, not within 10% of ${SIZE_GB} GB"
IBYTES=$(stat -c %s "$IMG")
[ "$IBYTES" -le "$DBYTES" ] || die "image ($IBYTES bytes) does not fit on $DEV ($DBYTES bytes)"
[ "$IBYTES" -ge $((128 * 1024 * 1024)) ] || die "image is smaller than 128 MiB, is that really a stick image?"

echo "About to ERASE and overwrite:"
echo "  device    $DEV"
echo "  model     $DMODEL"
echo "  size      $DBYTES bytes ($(lsblk -dno SIZE "$DEV"))"
echo "  transport $TRAN"
echo "  current layout:"
lsblk -o NAME,SIZE,FSTYPE,LABEL,MOUNTPOINTS "$DEV" | sed 's/^/    /'
echo "  image     $IMG ($IBYTES bytes)"
echo
read -r -p "Type the device name (e.g. sdd) to proceed: " ANS </dev/tty || die "no tty to confirm on"
[ "$ANS" = "$NAME" ] || die "typed '$ANS', expected '$NAME'; nothing written"

dd if="$IMG" of="$DEV" bs=4M conv=fsync oflag=direct status=progress
sync
blockdev --rereadpt "$DEV" || echo "write_stick: warning: rereadpt failed (replug the stick)" >&2

# verify head and tail 64 MiB
CH=$((64 * 1024 * 1024)); [ "$IBYTES" -ge "$CH" ] || CH=$IBYTES
h1=$(head -c "$CH" "$IMG" | sha256sum | cut -d' ' -f1)
h2=$(head -c "$CH" "$DEV" | sha256sum | cut -d' ' -f1)
t1=$(tail -c "$CH" "$IMG" | sha256sum | cut -d' ' -f1)
t2=$(dd if="$DEV" bs=4M skip=$((IBYTES - CH)) count="$CH" iflag=skip_bytes,count_bytes status=none | sha256sum | cut -d' ' -f1)
[ "$h1" = "$h2" ] || { echo "write_stick: VERIFY FAILED: first 64 MiB differ" >&2; exit 1; }
[ "$t1" = "$t2" ] || { echo "write_stick: VERIFY FAILED: last 64 MiB differ" >&2; exit 1; }
echo "write_stick: verified head $h1"
echo "write_stick: verified tail $t1"
echo "write_stick: done. You can unplug $DEV."
