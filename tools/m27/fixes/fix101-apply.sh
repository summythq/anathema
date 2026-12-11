#!/bin/sh
# fix101 (read-only): what the inst passes wrote outside the payload paths. Lists files on the whole M27 volume changed
# during the aot21 inst (2026-12-05 13:10-13:16 UTC) and the aot22 inst (13:45-13:52 UTC), plus the hidden root dirs.
MP=$1
echo "date $(/bin/date -u)"
/bin/ls -la $MP | /usr/bin/sed "s/^/root: /"
for d in .Spotlight-V100 .fseventsd private/var/db/Spotlight-V100 private/var/folders; do
	echo "dir: $d $(/usr/bin/find $MP/$d -xdev 2>/dev/null | /usr/bin/wc -l) entries"
	/usr/bin/find $MP/$d -maxdepth 3 -xdev -exec /bin/ls -ld -D "%m-%d %H:%M" {} + 2>/dev/null | /usr/bin/head -30 | /usr/bin/sed "s/^/dir: /"
done
w() { /usr/bin/find $MP -xdev \( -type f -o -type d \) -newermt "$2" ! -newermt "$3" 2>/dev/null | /usr/bin/head -150 | /usr/bin/sed "s/^/$1: /"; }
w a21 "2026-12-05 13:10:00 UTC" "2026-12-05 13:16:00 UTC"
w a22 "2026-12-05 13:45:00 UTC" "2026-12-05 13:52:00 UTC"
