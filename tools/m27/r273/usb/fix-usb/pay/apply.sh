#!/bin/sh
# fix-usb: install the M27 USB installer pieces onto the target root (mounted at $1).
# Runs in the Tahoe-recovery fix VM. Payload files sit next to this script in the pay tar.
MP=$1
D=$(cd "$(dirname "$0")" && pwd)
M=$MP/usr/local/m27
/bin/mkdir -p "$M" "$MP/Library/LaunchDaemons" "$MP/private/var/log"
/bin/rm -rf "$M/M27Installer.app"
/bin/cp -R "$D/M27Installer.app" "$M/M27Installer.app"
/bin/cp "$D/install-to-disk.sh" "$D/m27-installer-agent.sh" "$M/"
/bin/cp "$D/m27.installer.plist" "$MP/Library/LaunchDaemons/m27.installer.plist"
: > "$M/installer-mode"
/usr/sbin/chown -R 0:0 "$M"
/bin/chmod 755 "$M" "$M/install-to-disk.sh" "$M/m27-installer-agent.sh"
/bin/chmod 644 "$M/installer-mode"
/usr/sbin/chown 0:0 "$MP/Library/LaunchDaemons/m27.installer.plist"
/bin/chmod 644 "$MP/Library/LaunchDaemons/m27.installer.plist"
# Block Apple software updates: they are arm64 and would overwrite the recompiled system (anathema ships its own).
SU=$MP/Library/Preferences/com.apple.SoftwareUpdate
for k in AutomaticCheckEnabled AutomaticDownload AutomaticallyInstallMacOSUpdates CriticalUpdateInstall ConfigDataInstall; do
  /usr/bin/defaults write "$SU" $k -bool false
done
/usr/bin/defaults write "$SU" CatalogURL "http://127.0.0.1:9/m27-updates-disabled"
/usr/bin/defaults write "$MP/Library/Preferences/com.apple.commerce" AutoUpdate -bool false
/bin/chmod 644 "$SU.plist" "$MP/Library/Preferences/com.apple.commerce.plist"
DP=$MP/private/var/db/com.apple.xpc.launchd/disabled.plist
/bin/mkdir -p "$(dirname "$DP")"
for j in com.apple.softwareupdated com.apple.mobile.softwareupdated com.apple.softwareupdate_firstrun_tasks; do
  /usr/bin/defaults write "${DP%.plist}" $j -bool true
done
/usr/sbin/chown 0:0 "$DP"; /bin/chmod 644 "$DP"
# installer stick only: the blank target disk must not raise "The disk you attached was not readable"
# (Initialize... would open Disk Utility behind the installer). DiskArbitrationAgent posts that dialog.
DU=$MP/private/var/db/com.apple.xpc.launchd/disabled.501.plist
/usr/bin/defaults write "${DU%.plist}" com.apple.DiskArbitrationAgent -bool true
# siriactionsd exits without a sandbox and ControlCenter hangs waiting on it (pipeline fix273sa); the others crash-loop
# and need an Apple Account, push or iCloud (pipeline fix273dd); mobilerepaird needs Apple's repair frameworks, which
# no x86 cache has. Off for every account, and kept on installs.
for j in com.apple.siriactionsd com.apple.identityservicesd com.apple.imagent com.apple.findmy.findmylocateagent \
	com.apple.icloud.searchpartyuseragent com.apple.SoftwareUpdateNotificationManager com.apple.AirPlayUIAgent \
	com.apple.sirittsd com.apple.mobilerepaird; do
	A=$MP/System/Library/LaunchAgents/$j.plist
	if [ -f "$A" ]; then /bin/mv "$A" "$A.off" && echo "off $j"; fi
done
/usr/sbin/chown 0:0 "$DU"; /bin/chmod 644 "$DU"
# loginwindow opens Keyboard Setup Assistant for every keyboard it can't identify, which on a PC is nearly all of
# them. Park the app so there is nothing to launch: the keyboard then stays ANSI, which is also the default.
# This lands on installed disks too, since install-to-disk.sh copies the stick root.
KSA=$MP/System/Library/CoreServices/KeyboardSetupAssistant.app
if [ -d "$KSA" ]; then
  /bin/mv "$KSA" "$KSA.disabled-by-anathema" && echo "keyboard setup assistant parked"
fi
echo "updates blocked:";/usr/bin/defaults read "$SU"; /usr/bin/plutil -p "$DP"
/bin/ls -laR "$M" | /usr/bin/head -20
/bin/ls -la "$MP/Library/LaunchDaemons/m27.installer.plist"
echo "fix-usb done"
/bin/sync
