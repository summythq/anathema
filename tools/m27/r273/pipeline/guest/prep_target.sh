#!/bin/sh
# prep_target.sh: runs in the install helper guest (macOS, has diskutil), BEFORE inst.sh mounts /Volumes/M27.
#   usage: prep_target.sh INST_DISK [TARGET_BYTES]       INST_DISK e.g. /dev/disk3 (the disk inst.sh was started from)
# 60-target-portable.sh leaves the target as a blank qcow2 (no APFS writer exists off macOS). This script finds that
# blank disk, makes the APFS volume M27 on it (GPT, enableOwnership), and prints
#     M27_TARGET_UUID=<volume uuid>
# on the console (the serial log). 70-stick-portable.sh --set-uuid reads it from there.
# It is piped to `sh -s` from inst.sh, so all work is in main() and the last line is the only statement after it;
# every command gets </dev/null so none can eat the rest of the script from stdin.
# Safety: it only ever writes to ONE disk, and only if that disk has the expected size, no partitions, and its
# first and last MiB are all zero. Anything else (two candidates, a used disk, a missing disk) is a FAIL, nothing
# is touched. If a volume named M27 already exists (target made the old way, or a re-run) it is left alone and its
# UUID is reported.
main() {
	DU=/usr/sbin/diskutil
	say() { echo "inst: prep: $*"; }
	INST=${1:-}
	SIZE=${2:-36507222016}
	[ -n "$INST" ] || { say "FAIL no INST disk argument"; return 1; }
	INSTN=$(echo "${INST##*/}" | /usr/bin/sed 's/s[0-9]*$//')   # disk3s1 -> disk3, disk3 -> disk3

	if $DU info M27 >/dev/null 2>&1; then
		say "volume M27 already exists, not touching it"
		report_uuid; return $?
	fi

	# ---- find the blank target: exactly one whole disk of the expected size, no partitions, zero head and tail
	CAND=
	for n in $(/bin/ls /dev | /usr/bin/grep -E '^disk[0-9]+$'); do
		[ "$n" = "$INSTN" ] && continue
		sz=$($DU info "/dev/$n" 2>/dev/null | /usr/bin/sed -En 's/^ *(Disk|Total) Size:.*\(([0-9]+) Bytes\).*/\2/p' | /usr/bin/head -1)
		[ "$sz" = "$SIZE" ] || { say "skip $n (size '${sz:-?}', want $SIZE)"; continue; }
		np=$($DU list "/dev/$n" 2>/dev/null | /usr/bin/grep -Ec '^ +[1-9][0-9]*:')
		[ "$np" = 0 ] || { say "skip $n ($np partitions)"; continue; }
		last=$((SIZE / 1048576 - 1))
		zero_mib "$n" 0 && zero_mib "$n" "$last" || { say "skip $n (head or tail MiB is not all zero)"; continue; }
		say "candidate $n"
		CAND="$CAND $n"
	done
	set -- $CAND
	[ $# = 1 ] || { say "FAIL need exactly one blank target disk of $SIZE bytes, found $#:$CAND"; return 1; }
	T=/dev/$1
	say "target disk $T"

	# ---- make APFS volume M27. Earlier notes say erasing in the helper failed once with 'device busy': try
	# eraseDisk, then unmount and partitionDisk, with pauses, and show diskutil's own output each time.
	ok=0
	for attempt in 1 2 3; do
		$DU unmountDisk force "$T" </dev/null 2>&1
		/bin/sleep 3
		if [ $attempt = 2 ]; then
			say "attempt $attempt: partitionDisk"
			$DU partitionDisk "$T" 1 GPT APFS M27 R </dev/null 2>&1
		else
			say "attempt $attempt: eraseDisk"
			$DU eraseDisk APFS M27 GPT "$T" </dev/null 2>&1
		fi
		/bin/sleep 3
		if $DU info M27 >/dev/null 2>&1; then ok=1; break; fi
		say "attempt $attempt did not produce volume M27"
	done
	[ $ok = 1 ] || { say "FAIL could not create M27 on $T"; return 1; }
	i=0
	while [ ! -d /Volumes/M27/. ] && [ $i -lt 15 ]; do $DU mount M27 </dev/null 2>&1; /bin/sleep 2; i=$((i + 1)); done
	[ -d /Volumes/M27/. ] || { say "FAIL M27 created but does not mount"; return 1; }
	$DU enableOwnership /Volumes/M27 </dev/null 2>&1
	report_uuid
}

# all of MiB $2 of /dev/r$1 reads back as zeros (and a full MiB was read)
zero_mib() {
	got=$(/bin/dd if="/dev/r$1" bs=1048576 skip="$2" count=1 2>/dev/null </dev/null | /usr/bin/wc -c | /usr/bin/tr -d ' ')
	[ "$got" = 1048576 ] || return 1
	nz=$(/bin/dd if="/dev/r$1" bs=1048576 skip="$2" count=1 2>/dev/null </dev/null | /usr/bin/tr -d '\000' | /usr/bin/wc -c | /usr/bin/tr -d ' ')
	[ "$nz" = 0 ]
}

report_uuid() {
	u=$(/usr/sbin/diskutil info M27 </dev/null 2>/dev/null | /usr/bin/sed -n 's/.*Volume UUID: *//p' | /usr/bin/head -1 | /usr/bin/tr -d ' \r')
	case $u in
		????????-????-????-????-????????????) echo "M27_TARGET_UUID=$u"; return 0 ;;
		*) echo "inst: prep: FAIL no volume UUID for M27 (got '$u')"; return 1 ;;
	esac
}

main "$@" </dev/null
