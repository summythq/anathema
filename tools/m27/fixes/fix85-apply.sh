#!/bin/sh
# diag only (fix85): the loader now sets /chosen/boot-uuid, so kern.bootuuid exists and AppSSODaemon should stop
# crashing on launch. m27diag records both; if the daemon still is not running it boots it out as a fallback.
MP=$1; W=$(dirname $0)
/bin/cp $W/m27diag.sh $MP/usr/local/bin/m27diag.sh
/bin/sync
