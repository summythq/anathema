#!/bin/sh
# fix273o: TCC TCCAccessLaunchDisclosurePromptIfNeeded -> ret. AppKit calls it from -[NSApplication init] as a sync
# xpc to the user tccd; with that tccd crash-looping every AppKit agent (WallpaperAgent) blocks there forever.
# On top of fix273m's main file; main re-signed again (4 KiB pages).
MP=$1; W=$(dirname $0); C=$MP/System/Library/dyld/dyld_shared_cache_x86_64
/bin/dd if=$W/p_c3 of=$C bs=1 seek=239446580 conv=notrunc 2>/dev/null
/bin/dd if=$W/main.sig of=$C bs=16384 seek=55764 conv=notrunc 2>/dev/null
/bin/dd if=$W/main.hdr of=$C bs=1 seek=48 conv=notrunc 2>/dev/null
/usr/bin/od -A d -t x1 -j 239446580 -N 4 $C | /usr/bin/head -1
/bin/ls -l $C; /bin/sync
echo "fix273o done"
