#!/bin/sh
# diag only (fix84): SecurityAgent's login panel blocks in -[LUIUser isPSSOUser], a synchronous XPC call to
# com.apple.PlatformSSO.daemon-xpc (AppSSODaemon). m27diag records the daemon's state, then boots it out at run
# time to see whether the panel draws. Nothing on the root changes besides the diag script.
MP=$1; W=$(dirname $0)
/bin/cp $W/m27diag.sh $MP/usr/local/bin/m27diag.sh
/bin/sync
