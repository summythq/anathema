#!/bin/sh
# The WindowServer launcher on the root is the Tahoe x86 stand-in (fix21 patched its BKS plist) and is ad-hoc
# signed with no entitlements. 27's WindowServer has ~50 (runningboard process-state and assertions, iog, ...);
# without them WindowServer aborts right after "Acquiring assertion: AppDrawing" when the first window orders
# in. Re-sign the same binary with 27's entitlements (taken from the Mac's arm64e 27.2.1 WindowServer).
# Previous one kept as WindowServer.noent; revert: move it back.
MP=$1; W=$(dirname $0)
D="$MP/System/Library/PrivateFrameworks/SkyLight.framework/Versions/A/Resources"
[ -f "$D/WindowServer" ] || D="$MP/System/Library/PrivateFrameworks/SkyLight.framework/Resources"
echo "WindowServer in $D: $(/bin/ls -la $D/WindowServer 2>&1)"
[ -f "$D/WindowServer.noent" ] || /bin/cp -p "$D/WindowServer" "$D/WindowServer.noent"
/bin/cp $W/WindowServer "$D/WindowServer" && /bin/chmod 755 "$D/WindowServer" && echo "installed entitled WindowServer"
/bin/cp $W/m27diag.sh $MP/usr/local/bin/m27diag.sh
/bin/sync
