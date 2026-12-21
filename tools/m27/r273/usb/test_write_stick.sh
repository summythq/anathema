#!/bin/bash
# Tests how write_stick.sh tells one disk from another, on made-up sysfs and /dev/disk folders. Opens no disk, needs no root.
set -euo pipefail
cd "$(dirname "$0")"
# shellcheck source=write_stick.sh
. ./write_stick.sh
T=$(mktemp -d)
trap 'rm -r -- "$T"' EXIT
fails=0
is() { if [ "$2" = "$3" ]; then echo "ok   $1"; else echo "FAIL $1: got '$2', want '$3'"; fails=1; fi; }
refuses() { local what=$1 want=$2 out; shift 2; if out=$( ("$@") 2>&1 ); then out="accepted: $out"; fi; case $out in *REFUSED*"$want"*) echo "ok   $what" ;; *) echo "FAIL $what: $out"; fails=1 ;; esac; }
accepts() { local what=$1 out; shift; if out=$( ("$@") 2>&1 ); then echo "ok   $what"; else echo "FAIL $what: $out"; fails=1; fi; }

# disk NAME PORT SERIAL DISKSEQ [SIZE]
disk() {
  local usb=$T/devices/usb1/1-$2 scsi
  scsi=$usb/1-$2:1.0/host$2/target/0:0:0:0
  mkdir -p "$scsi/block/$1" "$T/block"
  echo 0781 >"$usb/idVendor"
  if [ -n "$3" ]; then echo "$3" >"$usb/serial"; fi
  echo "Ultra" >"$scsi/model"
  echo "${5:-62500000}" >"$scsi/block/$1/size"
  echo "$4" >"$scsi/block/$1/diskseq"
  ln -sfn "$scsi" "$scsi/block/$1/device"
  ln -sfn "$scsi/block/$1" "$T/block/$1"
}

disk sdd 1 AAA1 17
is "serial from the USB device" "$(usb_serial "$T/block/sdd")" AAA1
is "identity" "$(identity "$T/block/sdd")" "serial=AAA1 size=62500000 model=Ultra diskseq=17"
accepts "alone" check_alone "$T/block" sdd
disk sde 2 BBB2 18
accepts "two sticks with numbers of their own" check_alone "$T/block" sdd
disk sde 2 aaa1 18
refuses "two sticks with the same number" "same serial number" check_alone "$T/block" sdd
disk sdf 3 "" 19
refuses "no number and not alone" "no serial number" check_alone "$T/block" sdf
disk sdg 4 00000000 20
is "filler is no number" "$(usb_serial "$T/block/sdg")" ""

# the name goes to another stick of the same make: every part of the identity but the serial or the diskseq is the same
picked=$(identity "$T/block/sdd")
disk sdd 5 CCC3 21
if [ "$(identity "$T/block/sdd")" != "$picked" ]; then echo "ok   a swap changes the identity"; else echo "FAIL a swap is not seen"; fails=1; fi

mkdir -p "$T/dev/by-diskseq" "$T/dev/by-id"
touch "$T/sdd" "$T/sde"
refuses "no path of its own" "no path of its own" own_path "$T/dev" "$T/sdd" 17 AAA1
ln -s "$T/sdd" "$T/dev/by-id/usb-SanDisk_Ultra_AAA1-0:0"
is "by-id when there is no by-diskseq" "$(own_path "$T/dev" "$T/sdd" 17 AAA1)" "$T/dev/by-id/usb-SanDisk_Ultra_AAA1-0:0"
ln -s "$T/sdd" "$T/dev/by-diskseq/17"
is "by-diskseq first" "$(own_path "$T/dev" "$T/sdd" 17 AAA1)" "$T/dev/by-diskseq/17"
refuses "a path that leads to another disk" "no path of its own" own_path "$T/dev" "$T/sde" 17 AAA1

exec 9<"$T/sdd"
refuses "a plain file is no disk" "not a disk" open_disk 9
exit $fails
