#!/bin/sh
#INST-M27
# fix pass: mount the installed 27 root and run apply.sh from the payload tar
exec > /dev/console 2>&1
say() { echo "fix: $*"; }
say "start $(date) on $1"
R=$(echo "$1" | /usr/bin/sed "s#/dev/disk#/dev/rdisk#")
MP=/Volumes/M27
i=0; while [ ! -d "$MP/System" ] && [ $i -lt 30 ]; do /usr/sbin/diskutil mount M27 2>&1; /bin/sleep 4; i=$((i+1)); done
/usr/sbin/diskutil enableOwnership "$MP" 2>&1
W=/tmp/fixpay; /bin/mkdir -p $W
/bin/dd if="$R" bs=1m skip=1 2>/dev/null | /usr/bin/tar -xf - -C $W 2>&1 | /usr/bin/tail -3
/bin/sh $W/apply.sh "$MP" 2>&1 | /usr/bin/sed 's/^/fix: /'
/bin/sync
say "DONE $(date)"
exit 0
