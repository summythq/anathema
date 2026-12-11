#!/bin/sh
# Revert fix64: crash reporting back off (ReportCrash/osanalytics jobs renamed .plist.off again); boots with it on
# hung 3 of 5 times (diag stalls, serial ends in ReportCrashService). Keeps fix67 (InstallerProgress off).
MP=$1; W=$(dirname $0)
for f in $MP/System/Library/LaunchDaemons/com.apple.ReportCrash.Root.plist $MP/System/Library/LaunchDaemons/com.apple.osanalytics.osanalyticshelper.plist $MP/System/Library/LaunchAgents/com.apple.ReportCrash.plist; do
	[ -f "$f" ] && /bin/mv "$f" "$f.off" && echo "disabled ${f##*/}"
done
/bin/ls $MP/System/Library/LaunchDaemons | /usr/bin/grep -i installerprogress
/bin/cp $W/m27diag.sh $MP/usr/local/bin/m27diag.sh
/bin/sync
