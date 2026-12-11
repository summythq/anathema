#!/bin/sh
# Revert fix72 (autologin). Since fix74 logind accepts loginwindow's session owner, so autologin is no longer
# needed to get past logind, and it now hurts: the kcpassword credentials are rejected ("Credentials could not be
# verified"), loginwindow exits and WindowServer restarts the session about every 10 s (boot163). Without
# autoLoginUser loginwindow should ask SecurityAgent for the normal login panel instead.
# revert: run fix72 again.
MP=$1; W=$(dirname $0)
/usr/bin/defaults delete $MP/Library/Preferences/com.apple.loginwindow autoLoginUser 2>&1 && echo "autoLoginUser removed"
/usr/bin/defaults read $MP/Library/Preferences/com.apple.loginwindow 2>&1 | /usr/bin/head -8
/bin/rm -f $MP/private/etc/kcpassword && echo "kcpassword removed"
/bin/cp $W/m27diag.sh $MP/usr/local/bin/m27diag.sh
/bin/sync
