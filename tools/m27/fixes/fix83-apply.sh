#!/bin/sh
# diag only (fix83): loginwindow stays up now but no panel draws. m27diag samples SecurityAgent and loginwindow,
# and dumps their log history (the stream attaches after the login authorization has already started).
MP=$1; W=$(dirname $0)
/bin/cp $W/m27diag.sh $MP/usr/local/bin/m27diag.sh
/bin/sync
