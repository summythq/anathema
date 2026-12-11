#!/bin/sh
# 27.3 root: narrow fix273e. UserAccountUpdater hung in CalendarMigrationUserAccountUpdaterPlugin: CalendarMigration ->
# ReminderKit -[REMDatabaseMigrationContext _postMigrationLocalAccountCleanup] -> sync NSXPC to remindd, no reply
# (b273d sample). Put every plugin back except it and ScreenTimeUAU (fix93).
MP=$1
S="$MP/System/Library/CoreServices/UAUPlugins"; D="$MP/System/Library/CoreServices/UAUPlugins.off"
for b in "$D"/*.bundle; do
	n=$(/usr/bin/basename "$b")
	case "$n" in CalendarMigrationUserAccountUpdaterPlugin.bundle|ScreenTimeUAU.bundle) echo "keep off $n"; continue;; esac
	[ -e "$b" ] && /bin/mv "$b" "$S/" && echo "back $n"
done
echo "off: $(/bin/ls "$D" | /usr/bin/tr '\n' ' ')"
echo "fix273f done"
