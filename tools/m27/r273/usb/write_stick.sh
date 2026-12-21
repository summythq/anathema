#!/bin/bash
# write_stick.sh (Linux): DANGEROUS. Writes a stick image to a USB disk, destroying everything on it.
#   sudo write_stick.sh <image> /dev/sdX --model "<expected model substring>" --size-gb <expected size in GB>
# Device names SHIFT between reboots and replugs (the test stick has been /dev/sdd, 7.6G "USB 2.0 FD", but
# never trust that): that is why model and size must be given and are checked, and why there is no --yes flag.
# Refuses unless ALL hold:
#   root; device is a whole-disk block device /dev/sdX; not sda/sdb/sdc (hard deny list);
#   no partition of it is mounted or used as swap, and it does not back /, /boot or any mount;
#   transport is usb; model contains the substring; size is within +-10% of --size-gb; image fits;
#   its serial number is its own (without one it must be the only USB disk attached).
# Then shows the device and makes you type its name (read from /dev/tty). While you read and type, the stick can be
# pulled and another disk can get its name, so it is then opened by a path of its own, and the open disk must have the
# same serial, size, model and diskseq (a number the kernel gives a disk when it is attached, never twice).
# The open disk is what gets written. After dd: sync, partprobe, and the first and last 64 MiB are compared by sha256.
set -euo pipefail
export PATH=$PATH:/usr/sbin:/sbin

die() { echo "write_stick: REFUSED: $*" >&2; exit 1; }
# The USB serial number of the disk at sysfs folder $1: that of the nearest USB device above it.
usb_serial() {
  local d s
  d=$(readlink -f "$1/device") || return 0
  while [ "$d" != / ] && [ ! -e "$d/idVendor" ]; do d=$(dirname "$d"); done
  s=$(tr -d '[:space:]' 2>/dev/null <"$d/serial") || return 0
  # one character over and over is filler, not a number
  [ -z "${s//"${s:0:1}"/}" ] || echo "$s"
}

# What tells the disk at sysfs folder $1 from every other one.
identity() {
  echo "serial=$(usb_serial "$1") size=$(cat "$1/size") model=$(cat "$1/device/model") diskseq=$(cat "$1/diskseq")"
}

# Refuses when the disk $2 in the sysfs folder $1 (/sys/block) cannot be told from another USB disk.
check_alone() {
  local mine other o
  mine=$(usb_serial "$1/$2")
  for o in "$1"/sd*; do
    [ "${o##*/}" != "$2" ] && [ -e "$o/size" ] || continue
    case $(readlink -f "$o") in */usb*) ;; *) continue ;; esac
    [ "$(cat "$o/size")" != 0 ] || continue
    [ -n "$mine" ] || die "$2 has no serial number, so it cannot be told from ${o##*/}. Leave only the stick plugged in"
    other=$(usb_serial "$o")
    [ "${mine,,}" != "${other,,}" ] || die "$2 and ${o##*/} report the same serial number. Leave only the stick plugged in"
  done
}

# A path under $1 (/dev/disk) that belongs to the disk and not to its name: $2 = device, $3 = diskseq, $4 = serial.
own_path() {
  local l
  l=$1/by-diskseq/$3
  if [ -n "$3" ] && [ "$(readlink -f "$l")" = "$2" ]; then echo "$l"; return; fi
  if [ -n "$4" ]; then
    for l in "$1"/by-id/usb-*"$4"*; do
      if [ -e "$l" ] && [ "$(readlink -f "$l")" = "$2" ]; then echo "$l"; return; fi
    done
  fi
  die "udev has no path of its own for $2, so it cannot be opened safely"
}

# The sysfs folder of the disk that is open as file descriptor $1.
open_disk() {
  local t maj min
  read -r t maj min < <(stat -L -c '%F|%t|%T' "/proc/$$/fd/$1" | sed 's/ /_/g; s/|/ /g')
  [ "$t" = block_special_file ] || die "what was opened is not a disk"
  echo "/sys/dev/block/$((16#$maj)):$((16#$min))"
}

# the test reads the functions only
[ "${BASH_SOURCE[0]}" = "$0" ] || return 0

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

check_alone /sys/block "$NAME"
PICKED=$(identity "/sys/block/$NAME") || die "$DEV does not say which disk it is"
SEQ=$(cat "/sys/block/$NAME/diskseq")
SERIAL=$(usb_serial "/sys/block/$NAME")

echo "About to ERASE and overwrite:"
echo "  device    $DEV"
echo "  model     $DMODEL"
echo "  size      $DBYTES bytes ($(lsblk -dno SIZE "$DEV"))"
echo "  serial    ${SERIAL:-none}"
echo "  transport $TRAN"
echo "  current layout:"
lsblk -o NAME,SIZE,FSTYPE,LABEL,MOUNTPOINTS "$DEV" | sed 's/^/    /'
echo "  image     $IMG ($IBYTES bytes)"
echo
read -r -p "Type the device name (e.g. sdd) to proceed: " ANS </dev/tty || die "no tty to confirm on"
[ "$ANS" = "$NAME" ] || die "typed '$ANS', expected '$NAME'; nothing written"

# Minutes may have passed. From here on the disk is the open one, whatever its name means by now.
OWN=$(own_path /dev/disk "$DEV" "$SEQ" "$SERIAL")
exec 9<>"$OWN" || die "cannot open $OWN"
SYS=$(open_disk 9)
[ "$(identity "$SYS")" = "$PICKED" ] || die "another disk has the name $NAME now. Nothing was written. Plug in only the stick you want to erase"
check_alone /sys/block "$NAME"
BAD=$(lsblk -nr -o NAME,MOUNTPOINTS "$DEV" | awk 'NF>1' || true)
[ -z "$BAD" ] || die "$DEV was mounted in the meantime: $BAD"

dd if="$IMG" bs=4M conv=fsync oflag=direct status=progress >&9
sync
# opened afresh to read from the start; its device number stays taken while 9 is open, so this is the same disk
OPEN=/proc/$$/fd/9
blockdev --rereadpt "$OPEN" || echo "write_stick: warning: rereadpt failed (replug the stick)" >&2

# verify head and tail 64 MiB
CH=$((64 * 1024 * 1024)); [ "$IBYTES" -ge "$CH" ] || CH=$IBYTES
h1=$(head -c "$CH" "$IMG" | sha256sum | cut -d' ' -f1)
h2=$(head -c "$CH" "$OPEN" | sha256sum | cut -d' ' -f1)
t1=$(tail -c "$CH" "$IMG" | sha256sum | cut -d' ' -f1)
t2=$(dd if="$OPEN" bs=4M skip=$((IBYTES - CH)) count="$CH" iflag=skip_bytes,count_bytes status=none | sha256sum | cut -d' ' -f1)
[ "$h1" = "$h2" ] || { echo "write_stick: VERIFY FAILED: first 64 MiB differ" >&2; exit 1; }
[ "$t1" = "$t2" ] || { echo "write_stick: VERIFY FAILED: last 64 MiB differ" >&2; exit 1; }
echo "write_stick: verified head $h1"
echo "write_stick: verified tail $t1"
echo "write_stick: done. You can unplug $DEV."
