#!/bin/sh
# fix105: loginwindow sees MiniBuddyLaunch set, starts "minibuddy" and waits for minibuddy-ready instead of desktop-ready
# (aot35; same wall as on rift's root under WHPX), so it never launches Dock/Finder/SystemUIServer itself.
# Sets MiniBuddyLaunch = false in the user's and the system loginwindow prefs.
# revert: defaults delete <plist> MiniBuddyLaunch.
MP=$1; U=$MP/Users/anathema/Library/Preferences/com.apple.loginwindow.plist; S=$MP/Library/Preferences/com.apple.loginwindow.plist
for f in $U $S; do echo "before $f: $(/usr/bin/defaults read ${f%.plist} MiniBuddyLaunch 2>&1)"; done
/bin/mkdir -p $MP/Users/anathema/Library/Preferences
for f in $U $S; do /usr/bin/defaults write ${f%.plist} MiniBuddyLaunch -bool false && echo "after $f: $(/usr/bin/defaults read ${f%.plist} MiniBuddyLaunch 2>&1)"; done
/usr/sbin/chown 501:20 $U; /bin/chmod 600 $U; /bin/ls -l $U $S
/usr/bin/plutil -p $S | /usr/bin/grep -v -i password
/bin/sync
