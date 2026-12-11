#!/bin/sh
# WindowServer on 27 presents through IOPresentment, which cannot map the IONDRV boot framebuffer ("Unable to
# acquire map"), so the software compositor never reaches the screen. Turn IOPresentment off for this GPU.
MP=$1; W=$(dirname $0)
P="$MP/Library/Preferences/com.apple.CoreDisplay"
/usr/bin/defaults write "$P" useIOP -bool NO
/usr/bin/defaults write "$P" useIOP_onIG -bool NO
/bin/chmod 644 "$P.plist"; /usr/sbin/chown root:wheel "$P.plist"
/usr/bin/defaults read "$P"
/bin/cp $W/m27diag.sh $MP/usr/local/bin/m27diag.sh
/bin/sync
