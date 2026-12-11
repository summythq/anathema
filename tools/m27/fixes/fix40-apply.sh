#!/bin/sh
# CoreDisplay::UseIOPresentment() -> false: 27's IOPresentment path cannot map the IONDRV boot framebuffer
# ("Unable to acquire map"), so frames never reach the screen. Patch its first 3 bytes (cmpb $1, useIOP(%rip))
# to xor eax,eax; ret in the x86_64 dyld cache and write the cache's re-signed 4 KiB-page code signature.
# revert: write 803d16 at the same offset and the previous signature.
MP=$1; W=$(dirname $0)
F="$MP/System/Library/dyld/dyld_shared_cache_x86_64"
OFF=126525280   # 0x78a9f60
cur=$(/bin/dd if="$F" bs=1 skip=$OFF count=3 2>/dev/null | /usr/bin/od -An -tx1 | /usr/bin/tr -d ' \n')
echo "bytes at UseIOPresentment: $cur"
if [ "$cur" = "803d16" ]; then
	/usr/bin/printf '\061\300\303' | /bin/dd of="$F" bs=1 seek=$OFF conv=notrunc 2>/dev/null
	/bin/dd if=$W/main.sig of="$F" bs=16384 seek=55800 conv=notrunc 2>/dev/null
	echo "patched: $(/bin/dd if="$F" bs=1 skip=$OFF count=3 2>/dev/null | /usr/bin/od -An -tx1 | /usr/bin/tr -d ' \n')"
elif [ "$cur" = "31c0c3" ]; then echo "already patched"
else echo "UNEXPECTED bytes, not patching"; fi
/bin/cp $W/m27diag.sh $MP/usr/local/bin/m27diag.sh
/bin/sync
