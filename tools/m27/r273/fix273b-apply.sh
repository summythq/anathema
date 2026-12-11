#!/bin/sh
# 27.3 root: the Data template's dslocal is unreadable on the host, so the root has only the user made by
# inst.sh and no system users or groups (opendirectoryd panics without them). Copy every user, group and
# other record the recovery environment has and the root lacks, then redo fix37 (password + admin).
MP=$1; W=$(dirname $0)
S=/private/var/db/dslocal/nodes/Default
T="$MP/private/var/db/dslocal/nodes/Default"
/bin/mkdir -p "$T"
for d in $(/bin/ls "$S"); do
	[ -d "$S/$d" ] || continue
	/bin/mkdir -p "$T/$d"
	n=0
	for f in "$S/$d"/*.plist; do
		[ -f "$f" ] || continue
		b=$(/usr/bin/basename "$f")
		[ -f "$T/$d/$b" ] && continue
		/bin/cp -p "$f" "$T/$d/$b" && n=$((n + 1))
	done
	echo "dslocal $d: +$n, now $(/bin/ls "$T/$d" | /usr/bin/wc -l | /usr/bin/tr -d ' ')"
done
/usr/sbin/chown -R root:wheel "$T" && /bin/chmod -R go-rwx "$T"
/usr/bin/plutil -p "$T/groups/admin.plist" 2>&1 | /usr/bin/grep -A3 groupmembers
/bin/sh $W/f37/apply.sh "$MP" 2>&1 | /usr/bin/tail -6
/usr/bin/plutil -p "$T/groups/admin.plist" 2>&1 | /usr/bin/grep -A4 users
echo "fix273b done"
