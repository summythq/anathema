#!/bin/sh
# fix93: workaround. boot178: UserAccountUpdater (first login) runs its plugins in order; ScreenTimeUAU starts
# ScreenTimeUAUTool and waits for it forever (NSTask waitUntilExit), so UAU never returns, loginwindow stays in
# wait4 and never demands Dock/Finder/SystemUIServer. In gui/501 ScreenTimeAgent, tccd, familycircled and
# photolibraryd all last exited with -4 (SIGILL), which is probably what the tool waits on (not root-caused).
# Move the plugin bundle aside so UAU can finish.
# revert: mv $MP/System/Library/CoreServices/UAUPlugins.off/ScreenTimeUAU.bundle back into UAUPlugins.
MP=$1; W=$(dirname $0)
S=$MP/System/Library/CoreServices
/bin/mkdir -p $S/UAUPlugins.off
[ -d $S/UAUPlugins/ScreenTimeUAU.bundle ] && /bin/mv $S/UAUPlugins/ScreenTimeUAU.bundle $S/UAUPlugins.off/ && echo "ScreenTimeUAU moved aside"
/bin/ls $S/UAUPlugins.off $S/UAUPlugins | /usr/bin/tr '\n' ' '; echo
/bin/cp $W/m27diag.sh $MP/usr/local/bin/m27diag.sh && echo "m27diag.sh installed"
/bin/sync
