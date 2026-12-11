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
