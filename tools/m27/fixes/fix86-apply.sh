#!/bin/sh
# diag only (fix86): with kern.bootuuid fixed, SecurityAgent now blocks in -[SKManager syncAllDisks], a synchronous
# call to storagekitd. m27diag records crash-looping jobs and storagekitd's state and stack, then boots storagekitd
# out at run time to see what the panel waits on next.
MP=$1; W=$(dirname $0)
/bin/cp $W/m27diag.sh $MP/usr/local/bin/m27diag.sh
/bin/sync
