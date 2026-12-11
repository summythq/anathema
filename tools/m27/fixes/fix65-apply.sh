#!/bin/sh
# WindowServer environment (found by rift's agent, b62): with these QuartzCore switches the software/OGL render
# path skips the dirty-region ROI pass that crashes (fix63's assert, then SIGSEGV) and composites. Added as
# EnvironmentVariables in com.apple.WindowServer.plist (fix62 kept the original as .plist.orig62).
MP=$1; W=$(dirname $0)
P="$MP/System/Library/LaunchDaemons/com.apple.WindowServer.plist"
/usr/libexec/PlistBuddy -c "Delete :EnvironmentVariables" "$P" 2>/dev/null
/usr/libexec/PlistBuddy -c "Add :EnvironmentVariables dict" "$P"
for v in CA_DISABLE_DIRTY_REGIONS CA_DISABLE_BACKDROP_CACHE CA_DISABLE_WINDOW_FLATTENING CA_DISABLE_OCCLUSION_CULLING CA_ALWAYS_RENDER; do
	/usr/libexec/PlistBuddy -c "Add :EnvironmentVariables:$v string 1" "$P"
done
/usr/libexec/PlistBuddy -c "Print :EnvironmentVariables" "$P"
/bin/cp $W/m27diag.sh $MP/usr/local/bin/m27diag.sh
/bin/sync
