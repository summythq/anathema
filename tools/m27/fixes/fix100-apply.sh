#!/bin/sh
# fix100: since aot23 loginwindow's main thread blocks in _LSOpenApplicationURL -> _LSAgentGetConnection (sync xpc to lsd),
# so it never opens Dock or Finder. This m27diag samples loginwindow and every lsd at t8 and t20, logs top, lsd errors and the
# LaunchServices csstore files. The apply step lists files on the root changed since 2026-12-04 to spot disk drift.
# revert: fix99's m27diag.sh.
MP=$1; W=$(dirname $0)
/bin/cp $W/m27diag.sh $MP/usr/local/bin/m27diag.sh && echo "m27diag.sh installed"
echo "lsd: $(/bin/ls -l $MP/usr/libexec/lsd) $(/usr/bin/file -b $MP/usr/libexec/lsd | /usr/bin/cut -c1-60)"
/usr/bin/find $MP/System/Library $MP/usr $MP/Library $MP/private/var/db -xdev -type f -newermt "2026-12-04 12:00" 2>/dev/null | /usr/bin/grep -v "/private/var/db/\(diagnostics\|uuidtext\)" | /usr/bin/head -80 | /usr/bin/sed "s/^/new: /"
/bin/ls -la $MP/private/var/folders/*/*/0/com.apple.LaunchServices* 2>&1 | /usr/bin/head -10 | /usr/bin/sed "s/^/ls: /"
/bin/sync
