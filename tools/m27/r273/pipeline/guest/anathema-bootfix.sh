#!/bin/sh
# anathema-bootfix: run by com.anathema.bootfix (root) at boot and when loginwindow's preferences change.
PATH=/usr/bin:/bin:/usr/sbin:/sbin
say() { echo "anathema-bootfix: $*" > /dev/console; }

# 1. Test builds with autologin only: never come up locked. loginwindow notes a locked screen in this key and locks
#    the auto-login session of every later boot ("loginUserIsAutoLoginUser ... screenWasLocked"). A machine without an
#    auto-login user (every shipped build) is left alone: its lock screen and login window stay as Apple has them.
P=/Library/Preferences/com.apple.loginwindow
defaults read $P autoLoginUser >/dev/null 2>&1 &&
[ "$(defaults read $P autoLoginUserScreenLocked 2>/dev/null)" = 1 ] && {
	defaults write $P autoLoginUserScreenLocked -bool false; say "cleared autoLoginUserScreenLocked"; }

# the rest once per boot
[ -e /var/run/anathema-bootfix.done ] && exit 0

# 2. No display, disk or system sleep by itself: the idle lock starts from them. Asked for (pmset sleepnow, the menu)
#    system sleep works where the drivers do. The kernel refuses it until it is told that the system has booted, which
#    loginwindow does; a headless machine has none.
pmset -a displaysleep 0 disksleep 0 sleep 0 >/dev/null 2>&1
launchctl print system/com.apple.loginwindow >/dev/null 2>&1 || pmset boot >/dev/null 2>&1

# 3. dyld looks for the x86_64 shared cache where a real 27 keeps it and prints "open() failed due to 2" at every
#    program start before it falls back to /System/Library/dyld.
L=/System/Cryptexes/Rosetta/System/Library
[ -e $L/dyld ] || { mkdir -p $L && ln -s /System/Library/dyld $L/dyld && say "linked $L/dyld"; }

# 4. A Data volume. 27's mds takes / as the boot volume only when /System/Volumes/Data is another filesystem, and
#    asserts otherwise (Finder then hangs in its Spotlight query). This adds a stand-in volume to the root
#    container once and mounts it. It is not the real System/Data volume group.
#
#    Only ever in the container / is in. Other drives can hold APFS containers (a Mac's) and AnxData volumes (another
#    Anathema), in any order, so neither a place in a list nor the name says which one is ours. When that is not
#    certain nothing is changed: no Spotlight is better than a change to somebody else's drive.
M=/System/Volumes/Data
vols() { # "disk1s5 UUID name", one line for each APFS volume of every drive
	ioreg -r -d 1 -c AppleAPFSVolume -l -w 0 | awk '
		function out() { if (d != "") print d, (u == "" ? "-" : u), n; d = u = "" }
		/^[ |]*\+-o / { out(); sub(/^[ |]*\+-o /, ""); sub(/(@[0-9A-Fa-f]+)? +<class .*/, ""); n = $0; next }
		/^[ |]*"BSD Name" = "/ { split($0, f, "\""); d = f[4] }
		/^[ |]*"UUID" = "/ { split($0, f, "\""); u = f[4] }
		END { out() }'
}
ours() { vols | awk -v c="$C" '$3 == "AnxData" && NF == 3 && $1 ~ ("^" c "s[0-9]+$") { print $1 }'; }
datavol() {
	# the container by the device mounted at /, and that volume must have the UUID the loader told the kernel to boot
	R=$(mount | sed -n 's|^/dev/\(disk[0-9]*s[0-9]*\) on / (apfs.*|\1|p')
	C=${R%s*}
	B=$(sysctl -n kern.bootuuid 2>/dev/null)
	[ -n "$R" ] && [ -n "$B" ] &&
		[ "$(vols | awk -v r="$R" -v b="$B" '$1 == r && toupper($2) == toupper(b) { n++ } END { print n+0 }')" = 1 ] || {
		say "not certain which container / is in (device '$R', boot volume '$B'): changed nothing, no Data stand-in volume"
		return 1; }
	for D in $(vols | awk -v c="$C" '$3 == "AnxData" && NF == 3 && $1 !~ ("^" c "s[0-9]+$") { print $1 }'); do
		say "left $D alone: an AnxData volume, but not in the container of / ($C)"
	done

	# older versions listed the volume in fstab. An install copied from a stick still names the stick's volume there, and
	# diskarbitrationd would mount that one here. Nothing needs the line: the mount below goes by device.
	if awk -v m=$M '$2 == m { f = 1 } END { exit !f }' /etc/fstab 2>/dev/null; then
		awk -v m=$M '$2 != m' /etc/fstab > /etc/fstab.new && mv -f /etc/fstab.new /etc/fstab && say "removed the fstab line for $M"
	fi
	at=$(mount | sed -n "s|^/dev/\(disk[0-9s]*\) on $M (.*|\1|p" | tail -1)
	case $at in
	'') ;;
	"${C}"s*) return 0 ;;
	*)	# only such an fstab line puts it there
		umount $M >/dev/null 2>&1 || { say "$at at $M is not in $C and is busy; gone after a restart"; return 1; }
		say "unmounted $at from $M: not in $C" ;;
	esac

	D=$(ours)
	if [ -z "$D" ]; then
		diskutil apfs addVolume "$C" APFS AnxData -nomount >/dev/null 2>&1
		n=0; while D=$(ours); [ -z "$D" ] && [ $n -lt 5 ]; do n=$((n+1)); sleep 1; done
		[ -n "$D" ] || { say "no Data stand-in volume (diskutil failed)"; return 1; }
		say "added Data stand-in volume $D"
	fi
	[ "$(echo "$D" | wc -l)" -eq 1 ] || { say "more than one AnxData volume in $C: mounted none"; return 1; }
	mount | grep -q "^/dev/$D on " && umount "/dev/$D" >/dev/null 2>&1
	mkdir -p $M
	mount_apfs "/dev/$D" $M
	mount | grep -q "^/dev/$D on $M (apfs" || { say "could not mount $D at $M"; return 1; }
	say "mounted $D at $M"
	launchctl kickstart -k system/com.apple.metadata.mds >/dev/null 2>&1
}
n=0; until diskutil list >/dev/null 2>&1 || [ $n -ge 60 ]; do n=$((n+1)); sleep 1; done
datavol
: > /var/run/anathema-bootfix.done
