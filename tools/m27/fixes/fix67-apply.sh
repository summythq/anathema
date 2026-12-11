#!/bin/sh
# com.apple.InstallerProgress is RunAtLoad; on this root "Installer Progress" stays up with no progress set, holds
# the borrowed boot windows frontmost and beachballs. We are not in an install phase: disable it
# (renamed to .plist.off; revert: rename back).
MP=$1; W=$(dirname $0)
P=$MP/System/Library/LaunchDaemons/com.apple.InstallerProgress.plist
[ -f "$P" ] && /bin/mv "$P" "$P.off" && echo "InstallerProgress disabled"
/bin/cp $W/m27diag.sh $MP/usr/local/bin/m27diag.sh
/bin/sync
