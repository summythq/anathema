#!/bin/sh
# re-signed (ad hoc) Tahoe stand-ins whose imports were patched weak
MP=$1
/usr/bin/tar -xpf "$(dirname $0)/signed.tar" -C $MP 2>&1 | /usr/bin/tail -3
echo "signed stand-ins in place: $(/usr/bin/tar -tf $(dirname $0)/signed.tar | /usr/bin/wc -l)"
/usr/bin/codesign -dv $MP/System/Library/CoreServices/loginwindow.app/Contents/MacOS/loginwindow 2>&1 | /usr/bin/grep -E "Signature|CDHash" | /usr/bin/head -2
