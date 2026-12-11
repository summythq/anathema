#!/bin/sh
#INST-M27
# Runs as root inside the Tahoe recovery guest (started by the /usr/local/bin/diag.sh hook).
# Disk layout of the INST disk: this script in the first MiB, then a tar of the macOS 27 x86_64 root.
# It erases the blank TARGET disk as APFS, unpacks the root with ownership on, adds a user and prints the
# new volume's UUID for the loader's boot-uuid.
exec > /dev/console 2>&1
say() { echo "inst: $*"; }
say "start $(date)"
INST="$1"
say "inst disk $INST"
# diag: why does cfprefsd exit 254, and what does diskutil wait on
/usr/sbin/cfprefsd daemon 2>&1 | /usr/bin/head -20 &
/bin/sleep 5
say "cfprefsd manual run started"
/usr/sbin/diskutil list > /tmp/dl.txt 2>&1 &
/bin/sleep 20
for p in diskutil cfprefsd diskarbitrationd; do
	say "sample $p"
	/usr/bin/sample "$p" 2 -mayDie -file /tmp/s.txt >/dev/null 2>&1
	/usr/bin/sed -n '/^Call graph/,/^Total number/p' /tmp/s.txt | /usr/bin/head -60 | /usr/bin/cut -c1-170
	/bin/rm -f /tmp/s.txt
done
/bin/cat /tmp/dl.txt | /usr/bin/head -20
/usr/sbin/diskutil list 2>&1 | /usr/bin/head -60

# TARGET: the whole disk that starts with zeros and is at least 40 GB
TARGET=""
for d in /dev/disk[0-9] /dev/disk[0-9][0-9]; do
	[ -e "$d" ] || continue
	[ "$d" = "$INST" ] && continue
	sz=$(/usr/sbin/diskutil info "$d" 2>/dev/null | /usr/bin/sed -n 's/.*Disk Size:.*(\([0-9]*\) Bytes).*/\1/p')
	[ -n "$sz" ] || continue
	[ "$sz" -ge 40000000000 ] || continue
	z=$(/bin/dd if="$d" bs=512 count=64 2>/dev/null | /usr/bin/tr -d '\000' | /usr/bin/wc -c | /usr/bin/tr -d ' ')
	say "candidate $d size $sz nonzero $z"
	[ "$z" = 0 ] && TARGET="$d" && break
done
[ -n "$TARGET" ] || { say "FAIL no blank target"; exit 1; }
say "target $TARGET"

/usr/sbin/diskutil eraseDisk APFS M27 GPT "$TARGET" 2>&1 | /usr/bin/tail -20
MP=/Volumes/M27
if [ ! -d "$MP" ]; then
	say "eraseDisk did not mount, trying newfs_apfs"
	/sbin/newfs_apfs -v M27 "$TARGET" 2>&1
	/bin/mkdir -p "$MP"
	/sbin/mount_apfs "${TARGET}s1" "$MP" 2>&1 || /sbin/mount_apfs "$TARGET" "$MP" 2>&1
fi
/sbin/mount | /usr/bin/grep M27
/usr/sbin/diskutil enableOwnership "$MP" 2>&1
/sbin/mount | /usr/bin/grep M27

say "untar $(date)"
MAINMB=@MAINMB@
RINST=$(echo "$INST" | /usr/bin/sed "s#/dev/disk#/dev/rdisk#")
/bin/dd if="$RINST" bs=1m skip=1 count=$MAINMB 2>/dev/null | /usr/bin/tar -xpf - -C "$MP" 2>&1 | /usr/bin/tail -30
say "untar main done $(date)"
/bin/dd if="$RINST" bs=1m skip=$((MAINMB + 1)) 2>/dev/null | /usr/bin/tar -xpvf - -C "$MP" 2>&1 | /usr/bin/tail -8
say "untar overlay done $(date)"
# x86_64 kernel: re-signed (4 KiB page) code signatures for the Rosetta dyld caches
F="$MP/private/var/m27fix"
while read rel n off; do
	f="$MP/$rel"
	[ -f "$f" ] || { say "MISSING $f"; continue; }
	/bin/dd if="$F/$n.sig" of="$f" bs=16384 seek=$((off / 16384)) conv=notrunc 2>/dev/null
	/bin/dd if="$F/$n.hdr" of="$f" bs=1 seek=48 conv=notrunc 2>/dev/null
	say "signed $rel"
done < "$F/list.txt"
# QEMU: no Bluetooth controller; bluetoothd hangs the session (see Tahoe notes)
/bin/mv "$MP/System/Library/LaunchDaemons/com.apple.bluetoothd.plist" "$MP/System/Library/LaunchDaemons/com.apple.bluetoothd.plist.off" 2>&1
/bin/df -h "$MP"

# first-boot state: skip Setup Assistant, one admin user
/usr/bin/touch "$MP/private/var/db/.AppleSetupDone"
N="$MP/private/var/db/dslocal/nodes/Default"
DS="/usr/bin/dscl -f $N localonly"
U=/Local/Target/Users/anathema
$DS -create $U 2>&1
$DS -create $U UniqueID 501
$DS -create $U PrimaryGroupID 20
$DS -create $U UserShell /bin/zsh
$DS -create $U RealName "anathema"
$DS -create $U NFSHomeDirectory /Users/anathema
$DS -passwd $U anathema 2>&1
$DS -append /Local/Target/Groups/admin GroupMembership anathema 2>&1
$DS -list /Local/Target/Users 2>&1 | /usr/bin/tail -5
/bin/mkdir -p "$MP/Users/anathema"
/usr/sbin/chown 501:20 "$MP/Users/anathema"
/usr/bin/defaults write "$MP/Library/Preferences/com.apple.loginwindow" autoLoginUser anathema 2>&1
# kcpassword for "anathema" (xor with the standard key, padded to 12)
/usr/bin/printf '\034\347\063\127\272\331\260\213\243\271\037\175' > "$MP/private/etc/kcpassword"
/bin/chmod 600 "$MP/private/etc/kcpassword"

# checks
for f in sbin/launchd usr/lib/dyld usr/libexec/xpcproxy System/Library/dyld/dyld_shared_cache_x86_64 \
	System/Library/PrivateFrameworks/SkyLight.framework/Versions/A/Resources/WindowServer \
	System/Library/CoreServices/loginwindow.app/Contents/MacOS/loginwindow; do
	/bin/ls -lan "$MP/$f" 2>&1
done
/usr/bin/sed -n '/ProductBuildVersion/,+1p;/ProductVersion/,+1p' "$MP/System/Library/CoreServices/SystemVersion.plist"
/bin/sync
say "UUID $(/usr/sbin/diskutil info "$MP" | /usr/bin/sed -n 's/.*Volume UUID: *//p')"
say "DONE $(date)"
exit 0
