#!/bin/sh
# fix273wh: point the user's wallpaper at a static picture (Solid Colors/Electric Blue.png, image extension) instead
# of the default aerial video. fix273wh: full imageFile config (fix273wg had only "type": 4865 value not found).
MP=$1; W=$(dirname $0)
S="$MP/Users/anathema/Library/Application Support/com.apple.wallpaper/Store"
/bin/mkdir -p "$S"
[ -f "$S/Index.plist" ] && [ ! -f "$S/Index.plist.fix273wh-old" ] && [ ! -f "$S/Index.plist.fix273wg-old" ] && /bin/cp "$S/Index.plist" "$S/Index.plist.fix273wh-old"
/bin/cp $W/Index.plist "$S/Index.plist" && /usr/sbin/chown 501:20 "$S/Index.plist" "$S" "$(dirname "$S")" && /bin/chmod 644 "$S/Index.plist"
/bin/ls -la "$S"
echo "fix273wh done"
/bin/sync
