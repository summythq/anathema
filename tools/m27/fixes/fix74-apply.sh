#!/bin/sh
# logind is the Tahoe x86 stand-in (27's is arm-only) and lacks 27's com.apple.private.sessionowner.spi and
# com.apple.private.sessionagent.spi. logind's SOStartSessionWithOptions (27's login.framework) connects to
# loginwindow's com.apple.loginwindow service; it failed with NSCocoaError 4097, so no session 100001 exists and
# loginwindow's LFSMRegisterSessionOwner gets 22. Install the same Tahoe logind (x86 slice) ad-hoc signed with
# 27's logind entitlements. Old one kept as logind.tahoe-sig; revert: move it back.
MP=$1; W=$(dirname $0)
T=$MP/System/Library/CoreServices/logind
echo "current logind: $(/bin/ls -la $T | /usr/bin/awk '{print $5}') bytes"
[ -f $T.tahoe-sig ] || /bin/cp -p $T $T.tahoe-sig
/bin/cp $W/logind $T && /bin/chmod 755 $T && /usr/sbin/chown root:wheel $T && echo "installed entitled logind"
/bin/cp $W/m27diag.sh $MP/usr/local/bin/m27diag.sh
/bin/sync
