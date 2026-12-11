#!/bin/sh
# CoreDisplay::Display::Display asserts when a display that has an IOAccelDisplayPipe gets no MetalDevice
# ("Failed to create MetalDevice (null)"). Our software accelerator has no Metal driver, so skip that assert:
# turn the je at 0x7ff8078e1657 (74 0a) into two nops, keeping fix40's UseIOPresentment patch, and write the
# cache's re-signed 4 KiB-page code signature covering both patches.
# revert: write 740a at the same offset and fix40's main.sig.
MP=$1; W=$(dirname $0)
F="$MP/System/Library/dyld/dyld_shared_cache_x86_64"
OFF=126752343   # 0x78e1657
u=$(/bin/dd if="$F" bs=1 skip=126525280 count=3 2>/dev/null | /usr/bin/od -An -tx1 | /usr/bin/tr -d ' \n')
cur=$(/bin/dd if="$F" bs=1 skip=$OFF count=2 2>/dev/null | /usr/bin/od -An -tx1 | /usr/bin/tr -d ' \n')
echo "UseIOPresentment bytes $u, metal assert bytes $cur"
if [ "$u" = "31c0c3" ] && [ "$cur" = "740a" ]; then
	/usr/bin/printf '\220\220' | /bin/dd of="$F" bs=1 seek=$OFF conv=notrunc 2>/dev/null
	/bin/dd if=$W/main.sig of="$F" bs=16384 seek=55800 conv=notrunc 2>/dev/null
	echo "patched: $(/bin/dd if="$F" bs=1 skip=$OFF count=2 2>/dev/null | /usr/bin/od -An -tx1 | /usr/bin/tr -d ' \n')"
elif [ "$cur" = "9090" ]; then echo "already patched"
else echo "UNEXPECTED bytes, not patching"; fi
/bin/cp $W/m27diag.sh $MP/usr/local/bin/m27diag.sh
/bin/sync
