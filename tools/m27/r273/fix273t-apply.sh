#!/bin/sh
# fix273t: the user containermanagerd can't create its working directories (EACCES, ~/Library/Containers missing),
# so it exits during startup, the user tccd gets no base dir and _os_crash()es, and AppKit/extension clients fail.
# Log who owns the home, give the whole home to anathema (501:20) and pre-create the container roots.
MP=$1; H=$MP/Users/anathema
/bin/ls -ld $MP/Users $H $H/Library $H/Library/* 2>&1 | /usr/bin/head -40 | /usr/bin/sed 's/^/before: /'
echo "root-owned under home: $(/usr/bin/find $H ! -user 501 2>/dev/null | /usr/bin/wc -l)"
/usr/bin/find $H ! -user 501 2>/dev/null | /usr/bin/head -15 | /usr/bin/sed 's/^/  /'
/usr/sbin/chown -R 501:20 $H
for d in Containers "Group Containers" "Daemon Containers" "Application Support" Caches Preferences; do /bin/mkdir -p "$H/Library/$d"; /usr/sbin/chown 501:20 "$H/Library/$d"; done
/bin/chmod 755 $H; /bin/chmod 700 $H/Library/Containers "$H/Library/Group Containers" "$H/Library/Daemon Containers"
/bin/ls -ld $H $H/Library $H/Library/Containers "$H/Library/Daemon Containers" | /usr/bin/sed 's/^/after: /'
/bin/sync
echo "fix273t done"
