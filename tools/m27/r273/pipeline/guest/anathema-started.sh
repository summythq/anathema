#!/bin/sh
# The macOS side of the loader's xargs-safe.txt (docs/boot-report.md): the job com.anathema.started takes xstarted off
# the boot partition when macOS shuts down or restarts, so that only a start after a bad end finds it.
#   anathema-started run     the job; does nothing on a machine without xargs-safe.txt
#   anathema-started full    the next start takes xargs.txt again
#   anathema-started safe    starts take xargs-safe.txt until "full"
PATH=/usr/bin:/bin:/usr/sbin:/sbin
M=/private/var/run/anathema-esp D=$M/anathema
say() { echo "$(date '+%F %T') $*"; }

esp() { # the EFI partition on the drive that holds /
	store=$(diskutil info -plist / | plutil -extract APFSPhysicalStores.0.APFSPhysicalStore raw -)
	[ -n "$store" ] && diskutil list "${store%s*}" | awk '$2 == "EFI" { print $NF; exit }'
}
# read-only for the session: macOS unloads an unused msdosfs after a minute and loads no kext any more once it shuts down.
# The update helper opens the same partition, which a mount forbids: it unmounts this and sends USR1 when it is done.
hold() { umount $M 2>/dev/null; mkdir -p $M; mount_msdos -o rdonly,nobrowse -m 700 "/dev/$ESP" $M; }
mark() { # mark VALUE: writes xstarted, "" removes it
	umount $M 2>/dev/null
	mkdir -p $M && mount_msdos -o nobrowse -m 700 "/dev/$ESP" $M || return 1
	if [ ! -f $D/xargs-safe.txt ]; then say "no anathema/xargs-safe.txt on $ESP"
	elif [ -n "$1" ]; then printf %s "$1" > $D/xstarted && say "mark: $1"
	else rm -f $D/xstarted && say "mark removed"; fi
	sync; umount $M 2>/dev/null || umount -f $M
}
ended() {
	kill $! 2>/dev/null
	[ -d $D ] || hold
	# 2 and 4 are safe starts: their mark stays, the loader counts on
	case $(cat $D/xstarted 2>/dev/null) in [13]*) mark "" ;; esac
	exit 0
}

case $1 in run|full|safe) ;; *) sed -n 2,6p "$0"; exit 2 ;; esac
# at boot diskutil may have no answer yet, or the update helper has the partition open
trap hold USR1
i=0; until ESP=$(esp) && [ -n "$ESP" ] && { [ "$1" != run ] || hold; }; do
	i=$((i + 1)); [ $i -lt 12 ] || { say "EFI partition not found or not mounted: $ESP"; exit 1; }; sleep 5
done
case $1 in
full) mark "" && hold ;;
safe) mark 4 && hold ;;
run)
	[ -f $D/xargs-safe.txt ] || { umount $M; exit 0; }
	trap ended TERM
	while :; do sleep 86400 & wait $!; kill $! 2>/dev/null; done ;;
esac
