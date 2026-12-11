#!/bin/sh
# 27.3 root: with the UAU plugins back (fix273f), loginwindow reads MiniBuddyLaunch as set at login and runs Setup
# instead of the desktop (b273f), even though fix105 wrote false. With all plugins off (b273e) it did not. Suspect:
# MiniLauncherPlugin sets it during UAU. Move it aside too and write MiniBuddyLaunch=false again.
MP=$1
S="$MP/System/Library/CoreServices/UAUPlugins"; D="$MP/System/Library/CoreServices/UAUPlugins.off"
[ -e "$S/MiniLauncherPlugin.bundle" ] && /bin/mv "$S/MiniLauncherPlugin.bundle" "$D/" && echo "off MiniLauncherPlugin"
for p in "$MP/Users/anathema/Library/Preferences/com.apple.loginwindow" "$MP/Library/Preferences/com.apple.loginwindow"; do
	/usr/bin/defaults write "$p" MiniBuddyLaunch -bool false; echo "$p: $(/usr/bin/defaults read "$p" MiniBuddyLaunch 2>&1)"
done
/usr/sbin/chown 501:20 "$MP/Users/anathema/Library/Preferences/com.apple.loginwindow.plist"
echo "off: $(/bin/ls "$D" | /usr/bin/tr '\n' ' ')"
echo "fix273g done"
