# 27.3 (26C5056a) dyld cache patches

`cacheport.py` ports the 27.2.1 cache patch sites by symbol+offset (or surrounding bytes) between the two
extracted x86 caches. The SkyLight sites were re-found by hand: 27.3 decodes the header byte as
`decode<unsigned char>` instead of `decode<bool>` and the stack frame moved by 0x80, same structure.

| was | 27.3 file offset | bytes | becomes |
|---|---|---|---|
| fix40 UseIOPresentment | 127250272 (0x795af60) | 803d16 | 31c0c3 |
| fix42 MetalDevice assert | 127477335 (0x7992657) | 740a | 9090 |
| fix43 header byte decode call | 96363027 (0x5be6213) | e8c030faff | 0f1f440000 |
| fix45 mode gate imm | 96365144 (0x5be6a58) | 05 | 7f |
| fix45 record gate imm | 96366544 (0x5be6fd0) | 04 | 7f |
| fix63 ogl prepare_layers_roi assert | 287514501 (0x11231f85) | 0f847b0f0000 | 660f1f440000 |

All are in the main file `System/Library/dyld/dyld_shared_cache_x86_64`. The patched copy is
`~/aiyansclaude-work/m27/cache273/` and its 4 KiB re-signature is in `fixpay273/`. Not verified in a boot yet:
whether 27.3's x86 CoreDisplay still writes the older display-state format (if it does not, drop fix43/45).

## Sandbox no-op (fix273m, 2026-12-06)

The VM kernel has no Sandbox MAC policy, so sandbox setup fails and the callers trap (SIGILL before main). Found with
`dscaddr.py` (vmaddr -> subcache file + offset from the mapping tables).

| file | offset | vmaddr | what | old -> new |
|---|---|---|---|---|
| .06 | 545962601 | 0x7ffe208aba69 | libsystem_secinit `_libsecinit_initializer`: skip the AppSandbox block | 741c -> eb1c |
| main | 355387396 | 0x7ff8152ec804 | libsystem_sandbox `sandbox_init_with_parameters` (sandbox_init jumps here) | 554889e5 -> 31c0c390 |
| main | 355398258 | 0x7ff8152ef272 | libsystem_sandbox `sandbox_apply_bytecode` | 554889e5 -> 31c0c390 |

Re-signed: main .sig 7143424 bytes at 913637376, .06 .sig 8912896 bytes at 1139245056 (4 KiB pages).

2026-12-19: the two libsystem_sandbox rows are dropped. The kernel now registers a Sandbox stand-in (`tools/xcp/loadkexts.c`)
that answers calls 0 and 1 and records the caller for `sandbox_check(getpid())`. With the no-ops the call never reached it,
so a process that sandboxes itself through `sandbox_init_with_parameters` read as unsandboxed (Chrome 159's GPU and network
helpers trap on that, exit code 5). The secinit row stays.

## TCC launch disclosure (fix273o)

| file | offset | vmaddr | what | old -> new |
|---|---|---|---|---|
| main | 239446580 | 0x7ff80e45aa34 | TCC `TCCAccessLaunchDisclosurePromptIfNeeded` (void): sync xpc to the user tccd from `-[NSApplication init]` | 55 -> c3 |

Main re-signed again on top of fix273m (same .sig size and offset).

## XPC service sandbox check (fix273y)

| file | offset | vmaddr | what | old -> new |
|---|---|---|---|---|
| main | 133792766 | 0x7ff807f983fe | libxpc `_xpc_objc_main`: `sandbox_check(getpid())` == 0 -> ud2 "XPC service requested sandbox"; jump over it | 7510 -> eb10 |

Main re-signed on top of fix273m + fix273o (all four main patches applied to a pristine copy, same .sig size and offset).

## libdispatch personality (unwind273, 2026-12-09)

Apple's own bug, the same bytes are in Tahoe's x86_64h cache (26.7): the CIE that libdispatch's `__eh_frame` uses
for the `_dispatch_client_callout`, `...callout2`, `...callout3` and `...callout4` FDEs (augmentation `zPR`) encodes
its personality as `0x9b` (pcrel | indirect | sdata4) with value 4, so the slot is the CIE's own CFA instructions
right behind it (`10 0c 07 08 90 01 20 00`). libunwind reads `0x0020019008070c10` from there and calls it in phase 1
(`_Unwind_RaiseException`, libunwind+0x24b0 `callq *%rax`): #GP, SIGSEGV. So every ObjC or C++ exception whose
search reaches a dispatch frame (anything thrown on a queue or in an XPC handler) kills the process, even when an
`@try` above `dispatch_sync` would catch it, and uncaught ones die without a reason or `lastExceptionBacktrace`.
This is the non-canonical personality pointer behind mediaremoted's crash (HANDOFF.md, open problem 2; fix94).

| file | offset | vmaddr | what | old -> new |
|---|---|---|---|---|
| main | 144165337 | 0x7ff80897c9d9 | libdispatch CIE personality: pcrel sdata4 straight to `___objc_personality_v0` (0x7ff803537522) | 9b04000000 -> 1b48abbbfa |

The FDEs have no LSDA, so the personality just says "continue unwinding", as intended. `ehscan.py` checks every
personality CIE in a cache: 27.3 has 773, the libdispatch one is the only bad one (Tahoe 26.7: 358, same one), and
0 are bad after the patch. Main re-signed on top of all earlier patches (one page hash changes, page 35196).
`r273/uwtest` reproduces it: `uwtest b` (`@catch` above `dispatch_sync_f`) segfaults before, is caught after;
`uwtest a` (uncaught) goes from SIGSEGV to `Terminating app due to uncaught exception` and SIGABRT.
