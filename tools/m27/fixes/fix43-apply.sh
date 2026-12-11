#!/bin/sh
# The x86_64 CoreDisplay in the Rosetta cryptex encodes the display system state without the bool (and
# optional UUID) that 27's SkyLight decoder reads after the header, so every client reads the display count
# one byte late, runs off the end and logs "Error deserializing display system state" (no displays, so
# loginwindow never opens a window). Skip that read: the call to CGSDecoder::decode<bool> at 0x7ff805b6ba3f
# (e8 2c 34 fa ff) becomes a 5-byte nop. The field it would fill is zeroed, so the UUID read is skipped too.
# Keeps fix40 and fix42 and writes the re-signed signature covering all three patches.
# revert: write e82c34faff at the same offset and fix42's main.sig.
MP=$1; W=$(dirname $0)
F="$MP/System/Library/dyld/dyld_shared_cache_x86_64"
OFF=95861311   # 0x5b6ba3f
b() { /bin/dd if="$F" bs=1 skip=$1 count=$2 2>/dev/null | /usr/bin/od -An -tx1 | /usr/bin/tr -d ' \n'; }
u=$(b 126525280 3); m=$(b 126752343 2); cur=$(b $OFF 5)
echo "UseIOPresentment $u, metal assert $m, decode bool $cur"
if [ "$u" = "31c0c3" ] && [ "$m" = "9090" ] && [ "$cur" = "e82c34faff" ]; then
	/usr/bin/printf '\017\037\104\000\000' | /bin/dd of="$F" bs=1 seek=$OFF conv=notrunc 2>/dev/null
	/bin/dd if=$W/main.sig of="$F" bs=16384 seek=55800 conv=notrunc 2>/dev/null
	echo "patched: $(b $OFF 5)"
elif [ "$cur" = "0f1f440000" ]; then echo "already patched"
else echo "UNEXPECTED bytes, not patching"; fi
/bin/cp $W/m27diag.sh $MP/usr/local/bin/m27diag.sh
/bin/sync
