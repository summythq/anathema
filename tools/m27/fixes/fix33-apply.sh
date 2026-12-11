#!/bin/sh
# replace the DSMOS-protected stand-ins with decrypted, re-signed builds. cp onto the existing file keeps its
# owner and mode; the originals are kept next to them as *.dsmos-orig
MP=$1; W=$(dirname $0)
while read name rel; do
	f="$MP/$rel"
	[ -f "$f" ] || { echo "MISSING $rel"; continue; }
	[ -f "$f.dsmos-orig" ] || /bin/cp -p "$f" "$f.dsmos-orig"
	/bin/cp "$W/$name" "$f" && echo "decrypted $rel size $(/usr/bin/stat -f %z "$f")"
done < $W/list.txt
/bin/cp $W/m27diag.sh $MP/usr/local/bin/m27diag.sh && echo "m27diag updated"
/bin/sync
