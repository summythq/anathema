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
#    container once, lists it in fstab and mounts it. It is not the real System/Data volume group.
n=0; until diskutil list >/dev/null 2>&1 || [ $n -ge 60 ]; do n=$((n+1)); sleep 1; done
if ! mount | grep -q " on /System/Volumes/Data (apfs"; then
	D=$(diskutil list | awk '/ AnxData /{print $NF}' | head -1)
	if [ -z "$D" ]; then
		C=$(diskutil list | awk '/synthesized/{print $1}' | head -1 | sed 's|/dev/||')
		[ -n "$C" ] && diskutil apfs addVolume "$C" APFS AnxData -nomount >/dev/null 2>&1
		D=$(diskutil list | awk '/ AnxData /{print $NF}' | head -1)
		[ -n "$D" ] && say "added Data stand-in volume $D"
	fi
	if [ -n "$D" ]; then
		U=$(diskutil info "$D" | awk -F': *' '/Volume UUID/{print $2}')
		[ -n "$U" ] && ! grep -q "$U" /etc/fstab 2>/dev/null &&
			echo "UUID=$U /System/Volumes/Data apfs rw,nobrowse" >> /etc/fstab
		mkdir -p /System/Volumes/Data
		mount_apfs "/dev/$D" /System/Volumes/Data && say "mounted $D at /System/Volumes/Data" &&
			launchctl kickstart -k system/com.apple.metadata.mds >/dev/null 2>&1
	else
		say "no Data stand-in volume (diskutil failed)"
	fi
fi
: > /var/run/anathema-bootfix.done
