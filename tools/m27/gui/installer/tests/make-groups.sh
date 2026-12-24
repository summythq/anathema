#!/bin/sh
# Makes image files that are members of a RAID or a volume over several drives, and single ones, with the real tools:
#   sudo tests/make-groups.sh DIR
#   ANATHEMA_GROUPS=DIR cargo test --lib what_the_real_tools_make
# Only loop devices on files of its own are ever used. Needs mdadm, lvm2 and btrfs-progs.
set -eu
dir=$1
mkdir -p "$dir"
cd "$dir"
loops=
array=
clean() {
    for a in $array; do mdadm --stop "$a" >/dev/null 2>&1 || true; done
    for l in $loops; do losetup -d "$l" || true; done
}
trap clean EXIT
new() { # name: an image of 300 MB on a loop device, left in $dev
    [ ! -e "$1" ]
    truncate -s 300M "$1"
    dev=$(losetup -f --show "$PWD/$1")
    loops="$loops $dev"
}
pair() { new "member-$1-a"; a=$dev; new "member-$1-b"; b=$dev; }
for v in 0.90 1.0 1.1 1.2; do
    pair "md-$v"
    # the oldest format has no names, only numbers
    case $v in 0.90) md=/dev/md90 ;; *) md=/dev/md/ana$(echo "$v" | tr -d .) ;; esac
    mdadm --create "$md" --run --metadata=$v --level=1 --raid-devices=2 "$a" "$b"
    array="$array $md"
done
# the containers of Intel's and the industry's firmware RAID
for v in imsm ddf; do
    pair "$v"
    IMSM_NO_PLATFORM=1 IMSM_DEVNAME_AS_SERIAL=1 mdadm --create "/dev/md/ana$v" --run --metadata=$v --raid-devices=2 "$a" "$b"
    array="$array /dev/md/ana$v"
done
# LVM is told to see these devices only
pair lvm; new single-lvm; c=$dev; new single-lvm-no-group; d=$dev
only="devices{use_devicesfile=0 filter=[\"a|^$a\$|\",\"a|^$b\$|\",\"a|^$c\$|\",\"a|^$d\$|\",\"r|.*|\"]}"
pvcreate -q --config "$only" "$a" "$b" "$c" "$d" >/dev/null
vgcreate -q --config "$only" anatesttwo "$a" "$b" >/dev/null
vgcreate -q --config "$only" anatestone "$c" >/dev/null
vgchange -q --config "$only" -an anatesttwo anatestone >/dev/null
truncate -s 300M member-btrfs-a member-btrfs-b single-btrfs
mkfs.btrfs -q -f member-btrfs-a member-btrfs-b
mkfs.btrfs -q -f single-btrfs
sync
chmod a+r ./*
ls
