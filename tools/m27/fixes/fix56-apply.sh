#!/bin/sh
# Undo fix55 (rmdir /System/Installation; it alone does not make SLSRunningOnInstallerDisk() true, which also
# needs /etc/rc.cdrom). Then take the setup-assistant route instead: with /var/db/.AppleSetupDone missing,
# WSRunningMacBuddy() makes the session allow windows to order in before login. The file is kept as
# /var/db/.AppleSetupDone.anathema-off; revert: move it back.
MP=$1; W=$(dirname $0)
/bin/rmdir $MP/System/Installation 2>&1 && echo "removed System/Installation"
if [ -e $MP/var/db/.AppleSetupDone ]; then /bin/mv $MP/var/db/.AppleSetupDone $MP/var/db/.AppleSetupDone.anathema-off && echo "AppleSetupDone moved aside"; else echo "no AppleSetupDone ($(/bin/ls -a $MP/var/db | /usr/bin/grep -i setup))"; fi
/bin/cp $W/m27diag.sh $MP/usr/local/bin/m27diag.sh
/bin/cp $W/winprobe_pl $MP/usr/local/bin/winprobe_pl && /bin/chmod 755 $MP/usr/local/bin/winprobe_pl
/bin/ls -d "$MP/System/Library/CoreServices/Setup Assistant.app" 2>&1
/bin/sync
