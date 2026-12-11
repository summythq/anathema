#!/bin/sh
# Autologin the test user (anathema/anathema, made by fix37) so loginwindow skips the login panel it never opens
# (logind refuses its session owner registration with 22). autoLoginUser in com.apple.loginwindow plus
# /etc/kcpassword (the password XORed with Apple's kcpassword key, padded to 12 bytes).
# revert: delete autoLoginUser and /etc/kcpassword.
MP=$1; W=$(dirname $0)
/usr/bin/defaults write $MP/Library/Preferences/com.apple.loginwindow autoLoginUser anathema && echo "autoLoginUser set"
/usr/bin/defaults read $MP/Library/Preferences/com.apple.loginwindow 2>&1 | /usr/bin/head -8
/bin/cp $W/kcpassword $MP/private/etc/kcpassword && /bin/chmod 600 $MP/private/etc/kcpassword && /usr/sbin/chown root:wheel $MP/private/etc/kcpassword && echo "kcpassword written"
/bin/cp $W/m27diag.sh $MP/usr/local/bin/m27diag.sh
/bin/sync
