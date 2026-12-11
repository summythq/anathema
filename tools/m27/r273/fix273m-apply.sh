#!/bin/sh
# fix273m: the VM kernel has no Sandbox MAC policy, so sandbox setup fails and the caller traps (SIGILL).
#  .06  libsystem_secinit _libsecinit_initializer: je -> jmp past the AppSandbox block (no app sandbox, any process)
#  main libsystem_sandbox sandbox_init_with_parameters (sandbox_init tail-jumps here) and sandbox_apply_bytecode:
#       xor eax,eax; ret (success, no profile applied)
# Both files re-signed with 4 KiB pages: .sig at codeSignatureOffset, new size at header 0x30.
MP=$1; W=$(dirname $0); D=$MP/System/Library/dyld; C=$D/dyld_shared_cache_x86_64
chk() { /usr/bin/xxd -s $2 -l $3 -p $1; }
echo "before: .06 $(chk $C.06 545962601 2) main $(chk $C 355387396 4) $(chk $C 355398258 4)"
/bin/dd if=$W/p_eb1c of=$C.06 bs=1 seek=545962601 conv=notrunc 2>/dev/null
/bin/dd if=$W/p_ret of=$C bs=1 seek=355387396 conv=notrunc 2>/dev/null
/bin/dd if=$W/p_ret of=$C bs=1 seek=355398258 conv=notrunc 2>/dev/null
/bin/dd if=$W/main.sig of=$C bs=16384 seek=55764 conv=notrunc 2>/dev/null
/bin/dd if=$W/c06.sig of=$C.06 bs=16384 seek=69534 conv=notrunc 2>/dev/null
/bin/dd if=$W/main.hdr of=$C bs=1 seek=48 conv=notrunc 2>/dev/null
/bin/dd if=$W/c06.hdr of=$C.06 bs=1 seek=48 conv=notrunc 2>/dev/null
echo "after: .06 $(chk $C.06 545962601 2) main $(chk $C 355387396 4) $(chk $C 355398258 4) hdr $(chk $C 48 8) $(chk $C.06 48 8)"
/bin/ls -l $C $C.06
/bin/sync
echo "fix273m done"
