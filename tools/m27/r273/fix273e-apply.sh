#!/bin/sh
# 27.3 root: UserAccountUpdater still never exits after login (fix93 only moved ScreenTimeUAU), so loginwindow never
# asks for Dock/Finder/SystemUIServer. Test: move every UAU plugin aside (revert: move them back from UAUPlugins.off).
MP=$1
S="$MP/System/Library/CoreServices/UAUPlugins"; D="$MP/System/Library/CoreServices/UAUPlugins.off"
/bin/mkdir -p "$D"
for b in "$S"/*.bundle; do [ -e "$b" ] && /bin/mv "$b" "$D/" && echo "off $(/usr/bin/basename "$b")"; done
echo "left: $(/bin/ls "$S" | /usr/bin/tr '\n' ' ')"
echo "fix273e done"
