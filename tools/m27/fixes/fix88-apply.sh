#!/bin/sh
# fix88: let Tahoe's diskarbitrationd serve macOS 27 DiskArbitration clients. 27 inserted two routines into the
# DiskArbitration MIG subsystem (ids 1 and 18), so a 27 DASessionCreate (id 9) reached a different Tahoe routine
# and failed; storagekitd then retried forever while the login panel waited on it. The patched copy hands
# libdispatch a 27-ordered routine table (built by tools/m27/fixes/fix88-patch-da.py from the Tahoe binary).
# Replaces fix87, which patched MIG lookup functions libdispatch never calls.
# revert: cp -p /usr/libexec/diskarbitrationd.tahoe /usr/libexec/diskarbitrationd
MP=$1; W=$(dirname $0)
D=$MP/usr/libexec/diskarbitrationd
echo "md5 before $(/sbin/md5 -q "$D")"
[ -f "$D.tahoe" ] || /bin/cp -p "$D" "$D.tahoe"
echo "md5 original $(/sbin/md5 -q "$D.tahoe")"
/bin/cp "$W/diskarbitrationd.fix88" "$D" && /usr/sbin/chown root:wheel "$D" && /bin/chmod 755 "$D" && echo "installed patched diskarbitrationd $(/sbin/md5 -q "$D")"
/bin/cp $W/m27diag.sh $MP/usr/local/bin/m27diag.sh
/bin/sync
