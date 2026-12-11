#!/bin/sh
# Two more display-state format gates in 27's x86_64 SkyLight decoder (get_current_display_system_state), found
# by rift's agent (ff14): x86 CoreDisplay writes display modes up to version 4 and display records up to
# version 3, but the reader goes on to fields for later versions. Raise both gates so it stops where the
# writer does: cmp [rbp-0x290],5 (imm at 0x5b6c230) and cmp [rbp-0x1b0],4 (imm at 0x5b6c7a8) become 0x7f.
# Needs fix40/42/43; writes the re-signed signature covering all five patches.
# revert: write 05 and 04 back and fix43's main.sig.
MP=$1; W=$(dirname $0)
F="$MP/System/Library/dyld/dyld_shared_cache_x86_64"
b() { /bin/dd if="$F" bs=1 skip=$1 count=$2 2>/dev/null | /usr/bin/od -An -tx1 | /usr/bin/tr -d ' \n'; }
a=$(b 95861311 5); m=$(b 95863344 1); r=$(b 95864744 1)
echo "fix43 $a, mode gate $m, record gate $r"
if [ "$a" = "0f1f440000" ] && [ "$m" = "05" ] && [ "$r" = "04" ]; then
	/usr/bin/printf '\177' | /bin/dd of="$F" bs=1 seek=95863344 conv=notrunc 2>/dev/null
	/usr/bin/printf '\177' | /bin/dd of="$F" bs=1 seek=95864744 conv=notrunc 2>/dev/null
	/bin/dd if=$W/main.sig of="$F" bs=16384 seek=55800 conv=notrunc 2>/dev/null
	echo "patched: $(b 95863344 1) $(b 95864744 1)"
elif [ "$m" = "7f" ] && [ "$r" = "7f" ]; then echo "already patched"
else echo "UNEXPECTED bytes, not patching"; fi
/bin/cp $W/m27diag.sh $MP/usr/local/bin/m27diag.sh
/bin/rm -f $MP/Library/Logs/DiagnosticReports/winprobe* 2>/dev/null
/bin/sync
