#!/bin/sh
#INST-M27
# fix pass: write 4 KiB-page signatures into the x86_64 dyld caches of the installed 27 root
exec > /dev/console 2>&1
say() { echo "fix: $*"; }
say "start $(date) on $1"
R=$(echo "$1" | /usr/bin/sed "s#/dev/disk#/dev/rdisk#")
MP=/Volumes/M27
i=0; while [ ! -d "$MP/System" ] && [ $i -lt 20 ]; do /usr/sbin/diskutil mount M27 2>&1; /bin/sleep 3; i=$((i+1)); done
/sbin/mount | /usr/bin/grep M27
/usr/sbin/diskutil enableOwnership "$MP" 2>&1
W=/tmp/fixpay; /bin/mkdir -p $W
/bin/dd if="$R" bs=1m skip=1 2>/dev/null | /usr/bin/tar -xf - -C $W 2>&1 | /usr/bin/tail -3
while read rel n off; do
	f="$MP/$rel"
	[ -f "$f" ] || { say "MISSING $f"; continue; }
	/bin/dd if=$W/$n.sig of="$f" bs=16384 seek=$((off / 16384)) conv=notrunc 2>/dev/null
	/bin/dd if=$W/$n.hdr of="$f" bs=1 seek=48 conv=notrunc 2>/dev/null
	say "signed $rel size $(/usr/bin/stat -f %z "$f")"
done < $W/list.txt
/bin/cp $W/m27diag.sh "$MP/usr/local/bin/m27diag.sh" && say "m27diag updated"
/bin/sync
say "DONE $(date)"
exit 0
