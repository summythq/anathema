#!/bin/sh
# bring-up: keep the daemons that crash in QEMU, and the crash reporters, from loading
MP=$1
D=$MP/System/Library/LaunchDaemons
for j in com.apple.AirPlayXPCHelper com.apple.ReportCrash.Root com.apple.analyticsd com.apple.audioanalyticsd com.apple.ecosystemanalyticsd com.apple.icloud.searchpartyd com.apple.mobileassetd com.apple.osanalytics.osanalyticshelper com.apple.security.cryptexd com.apple.watchdogd com.apple.wifianalyticsd; do
	[ -f $D/$j.plist ] && /bin/mv $D/$j.plist $D/$j.plist.off && echo "off $j"
done
for f in $MP/System/Library/LaunchAgents/com.apple.ReportCrash*.plist; do [ -f "$f" ] && /bin/mv "$f" "$f.off" && echo "off $(basename $f)"; done
