#!/bin/sh
# fix89: autologin again (= fix72). Since fix74/82/88 logind, SecurityAgent/authd and DiskArbitration no longer stop
# loginwindow, so see whether autologin now gets a user session. Ships a login-focused m27diag.sh.
# revert: fix80 (deletes autoLoginUser and /etc/kcpassword).
MP=$1; W=$(dirname $0)
/usr/bin/defaults write $MP/Library/Preferences/com.apple.loginwindow autoLoginUser anathema && echo "autoLoginUser set"
/usr/bin/defaults read $MP/Library/Preferences/com.apple.loginwindow 2>&1 | /usr/bin/head -8
/bin/cp $W/kcpassword $MP/private/etc/kcpassword && /bin/chmod 600 $MP/private/etc/kcpassword && /usr/sbin/chown root:wheel $MP/private/etc/kcpassword && echo "kcpassword written"
/bin/ls -ld $MP/Users/anathema 2>&1
/bin/cp $W/m27diag.sh $MP/usr/local/bin/m27diag.sh && echo "m27diag.sh installed"
/bin/sync
