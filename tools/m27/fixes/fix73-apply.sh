#!/bin/sh
# diag only: logind's own log around loginwindow's LFSMRegisterSessionOwner (answers 22). Keeps fix72 autologin.
MP=$1; W=$(dirname $0)
/bin/cp $W/m27diag.sh $MP/usr/local/bin/m27diag.sh
/bin/sync
