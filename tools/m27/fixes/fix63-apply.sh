#!/bin/sh
# WindowServer aborts on the first composite in QuartzCore's OpenGL renderer: "Assertion failed:
# (r.update ()->_backdrop_invalidations_finalized), function prepare_layers_roi, file ogl-layer.cpp, line 7140"
# (CA::OGL::prepare_layers_roi). The x86_64 server render path is never run by Apple. Skip the assert: the je at
# 0x7ff811026c50 (0f 84 7b 0f 00 00, cache file 0x11026c50) becomes a 6-byte nop; the code after it already
# skips the block when the update has no backdrop invalidations (count at +0x218 is 0).
# Needs fix40/42/43/45; writes the re-signed signature covering all six patches.
# revert: write 0f847b0f0000 back and fix45's main.sig.
MP=$1; W=$(dirname $0)
F="$MP/System/Library/dyld/dyld_shared_cache_x86_64"
b() { /bin/dd if="$F" bs=1 skip=$1 count=$2 2>/dev/null | /usr/bin/od -An -tx1 | /usr/bin/tr -d ' \n'; }
g=$(b 95863344 1); cur=$(b 285371472 6)
echo "fix45 gate $g, ogl assert $cur"
if [ "$g" = "7f" ] && [ "$cur" = "0f847b0f0000" ]; then
	/usr/bin/printf '\146\017\037\104\000\000' | /bin/dd of="$F" bs=1 seek=285371472 conv=notrunc 2>/dev/null
	/bin/dd if=$W/main.sig of="$F" bs=16384 seek=55800 conv=notrunc 2>/dev/null
	echo "patched: $(b 285371472 6)"
elif [ "$cur" = "660f1f440000" ]; then echo "already patched"
else echo "UNEXPECTED bytes, not patching"; fi
/bin/cp $W/m27diag.sh $MP/usr/local/bin/m27diag.sh
/bin/sync
