#!/bin/sh
# fix273y: libxpc _xpc_objc_main traps (ud2 "XPC service requested sandbox, but ...") when an XPC service's plist has
# _SandboxProfile + _OmitSandboxParameters and sandbox_check(getpid()) says it is not sandboxed. The VM kernel has no
# Sandbox policy, so every such service (all the wallpaper extensions) dies with SIGILL right after start.
#  main libxpc 0x7ff807f983fe: jne -> jmp past the trap (75 10 -> eb 10)
# main re-signed with 4 KiB pages on top of fix273m + fix273o (same .sig offset and size).
MP=$1; W=$(dirname $0); C=$MP/System/Library/dyld/dyld_shared_cache_x86_64
chk() { /usr/bin/od -An -tx1 -j $2 -N $3 $1 | /usr/bin/tr -d " \n"; }
echo "before: xpc $(chk $C 133792766 2) m $(chk $C 355387396 4) $(chk $C 355398258 4) o $(chk $C 239446580 1)"
/bin/dd if=$W/p_eb of=$C bs=1 seek=133792766 conv=notrunc 2>/dev/null
/bin/dd if=$W/main.sig of=$C bs=16384 seek=55764 conv=notrunc 2>/dev/null
/bin/dd if=$W/main.hdr of=$C bs=1 seek=48 conv=notrunc 2>/dev/null
echo "after: xpc $(chk $C 133792766 2) hdr $(chk $C 48 8)"
/bin/ls -l $C
/bin/sync
echo "fix273y done"
