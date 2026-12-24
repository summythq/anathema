# Known problems of m27aot

The one list of what the recompiler gets wrong or can't do. Started 2026-12-15 from PROGRESS.md, the handoffs, open pull
requests and the hub.

**Keeping it true**
- Found something? Add a row, even without a cause. Say what was seen and where.
- Fixed? Move the row to "Fixed" with the commit or pull request and the test, once it is on `main`.
- A crash of a recompiled program belongs here until its cause is known to be elsewhere.
- "Likely" means read from a crash report, not proven.

`difftest/run.py` runs a program natively and translated on an arm64 Mac and compares; a row with a case there says so.
`difftest/gen.py` does the same with random programs.

## Open

### Cause known

| Id | What goes wrong | Seen in | State |
|---|---|---|---|
| A1 | Functions of 4 bytes (a single `b`) in long runs get no jump to their translation. An address the code computes itself (`adr`, `adrp`+`add`, closures for Combine or SwiftUI) then runs the arm64 bytes: SIGILL | NotificationCenter, searchpartyuseragent at login. 97 of the 1,008 programs have such functions, 21,225 in all | fixed in #176, not merged. NotificationCenter ran 31 min without a crash; searchpartyuseragent crashed 4-5 times with main, none with the fix |
| A2 | `aot_enter` returned with `ret 8` to callers that were not async, so the caller's stack moved by 8 | SwiftUI `.confirmationDialog`, Anathema.app | fixed in #151, not merged. The rest (plain functions whose only exits are jumps through a register: Weather's stack) is decided at run time: only a return into libswift_Concurrency pops |
| A3 | By-value structs and `bool` results without a bridge entry, so every later argument is one register off: `CAColorMatrixConcat`, `SLSTransactionSet{SpaceTransform, WindowTransform, WindowTransform3D, WindowLockedBoundsAtPlace}`, `proc_signal_delegate`, `proc_terminate_delegate`, `sandbox_check_by_reference`, `sandbox_check_by_uniqueid`, `TCCCreateIndirectObjectIdentityFromAuditToken`, `CPCopyBundleIdentifierAndTeamFromAuditToken` | used by Dock, WindowManager, Control Center, NotificationCenter, launchd | fixes from #77 prepared on a branch, one entry with its arguments in the wrong order corrected; waiting for the author's OK |
| A4 | Function pointer caches in the runtime are published without release/acquire, so a second thread can see them half set | by reading only | prepared together with A3, waiting for the author's OK |
| A5 | Classic `LC_DYLD_INFO` binding: `__stub_helper`, lazy pointers, rebase and bind opcodes | Anathema's Rust helper, "Automator Application Stub" | fixed in #179, not merged; a test program linked with classic lazy binding runs |
| A6 | NEON `sqdmulh` by element is not translated. The rest of the "by element" group is to be checked | serde_json's float formatting. None of Apple's 1,008 programs reports an unsupported instruction | fixed in #180, not merged; all 17,881 by-element encodings checked against the real CPU, main trapped on 6,743. No Apple program among the 1,008 uses them |
| A7 | Instructions translated as traps: 2 load/store forms, SVE and SME, `mrs`/`msr`; also BF16, FRINT32/64 of a scalar, RMIF, SM3 and SM4, which programs ask the system for first. All other integer, load, store, SIMD and FP forms agree with an Apple M5 (`tests/neon_sweep.py`), but for FMAXNM/FMINNM of a signalling NaN: arm64 gives a NaN, we the other operand. Left on purpose, the check would slow every `fmin` and `fmax` for a value programs don't make | `afscexpand` (left out of the image), `DumpPanicRecoveryOS`, Rosetta's `runtime` | nobody; nothing needs them at boot |
| A8 | Arguments narrower than 8 bytes beyond the eighth register, in the arm64 packed layout, outside the calls in the tables | none known | open since #151 |
| A9 | C++ constructors and destructors return `this` in x0 on arm64 and callers rely on it; the x86_64 ones return nothing (was B4) | Finder crashes when it goes to Documents (libc++ `std::regex`). 63 programs import such functions, 27 of them more than the standard exception classes (`CoreLocationAgent`, `apsd`, `say`, Music, TV, Freeform) | fixed in #172, not merged. Seen with a rebuilt Finder on 26C62; the other programs need a rebuild |
| A10 | A compressed jump table whose base register is loaded outside the dispatch block is not resolved; the program aborts with "indirect branch ... is not a known function start" | found with a test program built with jump tables (2026-12-15); release Maccy (MIT, built from source) at start: `Sequence.first(where:)` in its Sauce library loads the table base before a loop and jumps inside it | a computed goto over label differences (`goto *(&&x + t[k])`, interpreters) fixed: `difftest/cases/goto_rel.c`; at -O0, where the target goes through the stack, still open. The loop case fixed in #223: Maccy runs in a 26C62 guest (hotkey list, clipboard history), with a test of that shape |
| A11 | Private C functions that take an `audit_token_t` (32 bytes) by value with other arguments before it had no bridge entry: arm64 passes the token's address in a register, x86_64 reads a copy from its stack, so the callee read stack garbage. `sandbox_proc_getprofilename(token, buffer, &size)` (secinitd asks it for every sandboxed app: call 51 reached the kernel with pid 1 version 0, ESRCH), `sandbox_extension_issue_{file,mach,iokit_registry_entry_class}_to_process` (the extension was bound to a pid that did not exist, 32764 from secinitd: AnathemaSandbox had to switch pid binding off), `sandbox_enable_state_flag`. Same class, packed: `audit_write_failure(_ex)` (pid and session id in one arm64 stack word) | secinitd, logd, mds, mediaremoted, parsec-fbf; biometrickitd | fixed in the "pass large structs by value" PR, not merged; `--dump-boundary-calls` lists calls that look like either shape |
| A12 | C functions of private frameworks that pass or return a rect, transform or time by value, still without an entry: `ACSHCreateRotatingAngleImage`, `CGImageCreateByScaling`, `CGSSetCursorFromData`, `GlueLayerToSuperLayer`, `MRMediaRemoteSetNowPlayingTintColor`, and functions with 32-byte vectors. 65 more have an entry that every call in the 27.3 programs agrees with, but that nobody could try against the function (it needs objects or windows); translating with `M27AOT_NO_UNPROVEN=1` leaves those out | Assistive Control, Preview, Calculator, Music, TV, QuickTime Player | open; `--dump-fp-calls` lists such calls |
| A13 | Books: private variadic methods got none of their arguments, and a message whose lookup ran a class's `+initialize` lost its selector | Books, a few seconds after its window opens, and on opening a book | fixed on agent/aot-zerofill (warm VM, 26C62: opens a public-domain EPUB and turns pages in 2 of 2 starts, no crash; without the first fix 2 of 2 crashed at start, without the second 1 of 2 on opening the book). Tests `objc_class_variadic_test.m`, `objc_initialize_test.m`; `--dump-variadic-sends` lists such methods |
| A14 | `lazy var x: (any P)?` is an Optional in an Optional. Optimized arm64 code writes 1 into the type word for "not made yet"; the type the program gets from the x86_64 runtime says 2 for that (extra inhabitant k is `k << 1` there). Its destroy takes the 1 for a type: SIGSEGV when such an object goes away without the property having been read | WeatherIntents (the settings of the Weather widget), about 20 census runs. A 9-line Swift program does the same with -O, not with -Onone | open; same kind as what #438 treats, but #438 and the layout hooks on top of it still crash: they don't cover the program's own calls of the value witnesses of a type the runtime made |
| A15 | Screenshots by key: the panel opens, but nothing is saved ("Unable to capture desktop image"). tccd refuses `kTCCServiceScreenCapture` to `screencapture`, whose responsible process is SystemUIServer. A genuine arm64 27.3 has the same two processes and allows it because SystemUIServer has `com.apple.private.tcc.allow`. Here the running SystemUIServer has that entitlement too and tccd honours it for programs that ask for themselves (Control Center, widgets), but not for SystemUIServer as the responsible process | screencapture | open; not the translator: signature and entitlements are kept |

### Likely cause

| Id | Seen | Likely |
|---|---|---|
| B1 | icdd, signal 11 in `_LSGetVersionFromString` | a struct returned by value without a bridge entry **fixed in #177, not merged: icdd crashed before, not after** |
| B2 | rapportd, signal 11 in CoreUtils' `NSErrorV` | a `va_list` that isn't converted (a private function) **fixed in #177, not merged: rapportd crashed before, not after** |
| B3 | storeuid, signal 11 in `-[SSLogManager logLevel:inFunction:inFile:atLine:withFormat:]` | a private variadic method missing from the table **fixed in #178, not merged: its test program passes; storeuid's own crash was not reproduced** |
| B4 | Untyped imports that `--dump-boundary-calls` lists over the 27.3 arm64 system (2026-12-22); no failure seen, none checked at run time. By their names a struct over 16 bytes by value: DriverKit's `OSMetaClassBase::Dispatch(IORPC)` and the `*_Invoke(IORPC, ...)` family (24 bytes, in the dexts), `AVCFPlayerItemSeekToTime*` and `AVCFAssetImageGenerator*` (CMTime; Music, TV) | the same as A11. Only candidates, could be pointers: `LSVersionNumberCompare` (Photos, ControlCenter), `MDPlistContainerCopyObject` and `SIDeserialize` (mds), `DBLoggingStartWithController`; packed words: `IOHIDEventCreateDigitizerEvent` (UniversalControl) |

### No cause yet

| Id | Seen |
|---|---|
| C1 | Control Center crashes when one of its menus opens, Sound included |
| C2 | sharingd, signal 11, a jump to address 0 |
| C3 | CoreLocationAgent, signal 6, an uncaught Objective-C exception (`-[__NSDictionaryM setObject:forKeyedSubscript:]: key cannot be nil`) on every start. Its recompiled code builds `std::string`s inline in arm64 libc++'s alternate layout and hands them to x86_64 LocationSupport (`CLConnectionClient::setHandlerForMessage` and friends), which reads the standard layout: a long message name comes out as a short string of pointer bytes, its NSString is nil. **Fixed by the bridge's std::string conversion (`Kind::CxxStr`, `tests/cxx_strarg_test.cpp`), not merged**: 26C62 in QEMU, a boot and a restart each: 17 crashes without it, 0 with it (only CoreLocationAgent rebuilt). (corespotlightd: see D5) The same layout in x86_64 libc++'s own exports that take or return a `std::filesystem::path` (tev: SIGSEGV in the dylib's `filesystem_error` constructor from `__create_directories`), `system_error`/`random_device`/`locale` from a string, and `wstring`: `rt/aot_cxx.cpp`, `tests/cxx_fspath_test.cpp`; not yet run. |
| C4 | modelmanagerd, mds (rarely), BackgroundShortcutRunner, and widgets (world clock, weather, shortcuts). modelmanagerd: SIGSEGV in x86_64 ModelManagerServices called from its translated code, on every start (26C62, 25 reports over three boots); switched off in m27-apply as in guest/apply.sh and root-apply |

C2 to C4 may turn out not to be m27aot's fault. Finder's freeze after login was not: the loader refused an entitlement.

### Types that differ between arm64 and x86_64

A public type whose width or layout differs between the two (the SDK's `TARGET_CPU_ARM64` / `__arm64__` conditionals, `#pragma pack` on x86 only, `long double`) goes through a bridge unchanged unless the bridge converts it, and fails silently. From a read of the 27.3 SDK's headers and their struct layouts compiled for both (2026-12-16); none of these has been seen in a translated program yet unless it says so.

| Id | What differs | Who calls it | State |
|---|---|---|---|
| E1 | `SSLCipherSuite`: uint16_t on arm64, uint32_t on x86_64 (Security/CipherSuite.h). SSLGetEnabledCiphers/SSLGetSupportedCiphers write 4-byte entries into an array sized for 2-byte ones | KeyEcho (a damaged heap at TLS setup) | converting bridge (aot_ssl_cipher), with SSLSetEnabledCiphers and SSLGetNegotiatedCipher; by value it needs nothing |
| E2 | libapr's `apr_finfo_t` holds an `ino_t`: x86_64's plain `apr_stat`, `apr_dir_open/read/rewind`, `apr_file_info_get(_locked)` use the 32-bit one, their `$INODE64` exports the arm64 layout | anything using /usr/lib/libapr-1 (httpd) | x86names: the six bind their `$INODE64` exports |
| E3 | `long double`: an 8-byte double in d0 on arm64, an 80-bit x87 value in memory/st(0) on x86_64 | ports from Linux and C++ code | fixed on `main` (`long_double_test.cpp`, `difftest/cases/longdouble2.c`). Left over: `%La` prints the x87 form of the number |
| E4 | `MIDIPacketList`: arm64 aligns each `MIDIPacket` to 4 bytes, x86_64 packs them | MIDI apps on the packet-list API | fixed on `main` (`midi_packets_test.c`) |
| E5 | signal contexts: `mcontext` is 816 bytes of arm registers vs 712 of x86 ones | crash reporters, runtimes that read or rewrite pc/sp in a handler | a handler gets arm64's (`difftest/cases/sigcontext.c`): x0-x28 as last stored, sp/fp/lr of the arm stack, the x86 pc. Setting the pc to a function works; setting it into the middle of one (past the fault) can't, the program dies of the signal with a message |
| E6 | thread-state flavors: 6 is ARM_THREAD_STATE64 on arm64, x86_EXCEPTION_STATE64 on x86_64 | profilers, thread samplers, garbage collectors | `thread_get_state` answers arm64's flavors for threads of the process (`difftest/cases/threadstate.c`). Open: `thread_set_state`, exception ports |
| E7 | GSS-API and MIT krb5/CCAPI structs under `#pragma pack(2)` on x86_64 only: `gss_OID_desc` 16 vs 12 bytes, OID sets, channel bindings, iov arrays; about 45 krb5 structs | sshd-auth: signal 11 in `gss_test_oid_set_member` on every connection, so Remote Login refused everyone; other Kerberos clients (curl Negotiate) with OIDs they build themselves; `difftest/cases/gss_walk.c` | GSS-API done: OIDs, sets, channel bindings and iov arrays both ways (aot_gss), the exported OIDs with a name of their own in arm64's layout (`difftest/cases/gss_oids.c`; the other `__gss_*_x_oid_desc` only as arguments). Open: krb5 structs (`difftest/cases/krb5_structs.c`) |
| E8 | `fenv.h`: different `FE_*` bit values and rounding modes, `fenv_t` contents | `fesetround`, exception flags | fixed (`fenv_test.c`, `difftest/cases/fpcr_order.c`). `fcmpe` of a quiet NaN raises invalid in programs that import `fetestexcept` or the like or read FPSR. Open, the flags only: converting a NaN to an integer doesn't raise invalid; `frint*` other than `frintx` raise inexact, which arm64 doesn't, and `fcvtn*`, `fcvtp*`, `fcvtm*` of a fraction don't, which arm64 does; x86 finds a result too small after rounding, arm64 before (underflow) |
| E9 | `setjmp`/`longjmp`: an x86 `setjmp` saves x86 registers, not the arm state in cpu_t | libpng/libjpeg error paths, Lua, Tcl, Ruby | fixed on `main` (`setjmp_test.c`) |
| E10 | smaller ones: a libffi closure with structs called from translated code (`FFI_DEFAULT_ABI`, closure sizes and `ffi_call` into translated code are done: `difftest/cases/ffi.c`); `task_power_info_v2` (104 vs 96 bytes) and `TASK_BASIC_INFO_64` = 18 on arm64; IOKit `IOByteCount` 8 vs 4 bytes in deprecated pointer APIs; `BOOL` is 1 byte on both but not normalized to 0/1 from x86 code; TEC plug-in structs; arm64-only Hypervisor/VZMac calls that bind to x86 functions of the same name | rare | notes only |

Same on both (checked): `CGFloat`, `NSInteger`, `CFIndex`, `Boolean`, `wchar_t`, `pthread_*_t`, `os_unfair_lock`, `ucontext_t` itself, `unw_context_t`, `MIDIPacket`, `struct stat`/`dirent`/`statfs` (x86names maps them to `$INODE64`), `va_list` (converted).

### Can't be solved by translating

| Id | What |
|---|---|
| D1 | Functions no x86_64 library on the disk has where the program looks for them: 74 (22 of them Preview's SpatialPreview, whose types the runtime has since `rt/aot_spatial.s`: Preview called 0 while loading its window and opened no document; its CoreUSDEdit, loaded on first use, is missing too: such a library answers nil and 0, `aot_dyld_lazy_load`; also Apple's own Wi-Fi drivers, `CoreServicesUIAgent`, `AddPrinter`). Same list on 26C5056a and 26C62. `importcheck` makes such imports weak; a call to one is a jump to 0. Programs that can't live with it are switched off in m27-apply (centaurid). A framework that only the arm64e cache has can be translated too: listed in `aot_targets.txt`, step 40 cuts it out of the cache (`dsc_normalize.py`). Done for SPMirrorEntities, whose missing functions crashed `searchpartyuseragent` at every start; CPMS, OAHSoftwareUpdate, CoreRepairCore, CoreRepairKit and SpatialPreview come out and translate, but nobody ran them. The installers' core doesn't extract that cache yet |
| D2 | A translated program has no valid signature of Apple's. `usr/bin/shortcuts` asks to be a platform binary, `SMAppService.register` gives -67056 (cause: m27aot signs the executable but doesn't seal the bundle's resources, which Apple's published code-signing source rejects with that code; fix: seal the bundle as `codesign -s -` does), saved keychain items of some programs can't be read back |
| D3 | After rebuilding a single program `importcheck` has to run on it again, or it won't start |
| D4 | `importcheck` reports 1,015 missing functions, but 933 of them are there: it doesn't look in `/Library/Apple` (MobileDevice, RemotePairing, Mercury, AirTrafficHost, DeviceInterface). Harmless at run time, since a weak import still binds, but those programs are changed and signed again for nothing and lose Apple's signature. Can be fixed in `importcheck.py` |
| D5 | `corespotlightd` crashed in a loop on an unrecognized selector, `-[CSSearchQueryContext compiledRankingFactsConfiguration]` (found by aiyan on a clean 26C62, hub #900/#904). The sender is not translated code: it's the x86_64 SpotlightDaemon in the Rosetta cryptex's cache (`-[SPCoreSpotlightTask _makeSIQueryWithQueryString:queryContext:]`), and the x86_64 CoreSpotlight next to it doesn't implement that method (checked on a real 26C62 under Rosetta: x86_64 doesn't respond to it, arm64 does). So it is a mismatch inside Apple's x86_64 cache, not an m27aot problem. Fix: a checked cache patch that makes that one send return nil (#199) |
| D6 | Menu-bar status items of other apps were never placed, because fix273mb kept MenuBarAgent (which places them in 27) off: with it on, its bar never came on screen. **Fixed**, two m27aot bugs: `SkyLight.SLSMenuBarAgentManager.MenuBars.MenuBar.init` got its window ID and four Bools from one packed arm stack word (WindowServer read "not revealed"), and MenuBarAgent's block for `-[NSViewBackingLayer setTransform:]` called AppKit's implementation by its IMP, whose 128-byte matrix was then read 16 bytes off (WindowServer: "inverse matrix failed", nothing drawn). fix273mb is gone. Still open, both in Control Center: its own popover crashes it (Swift value layout), and the network item's popover has no size |
| D7 | The x86_64 libswiftCore has no `Float16` description (Swift has no `Float16` on x86_64 macOS): `print(Float16(1.1))` prints `Float16()` |

## Kinds of bugs to think of first

1. **Calls into x86_64 libraries.** Variadic functions and `va_list`, structs by value, narrow results (`bool`), packed stack
   arguments, extra registers (x8, x20, x19). A missing table entry means a plain call with wrong arguments and no warning.
   `byvalue_candidates.tsv` in #77 lists 230 imports to look at.
2. **Addresses.** Code that computes, signs or compares addresses of functions; fixed arm64 addresses (the comm page).
3. **Exceptions and unwinding** where translated code meets x86_64 code.
4. **Mach-O details** dyld checks.

Tables are the weak spot: what isn't in them fails silently. Whatever makes the translator notice by itself is worth
more than another entry. `m27aot --dump-boundary-calls BIN` lists the calls of untyped imports that pass a register pointing at a copy of
more than 16 bytes the caller just made (an aggregate by value on arm64) or packed narrow stack words. Candidates, not proof: a
pointer to a struct the caller filled in looks the same, and most hits are that. The callee's signature decides.

## Fixed

| What | Where | Test |
|---|---|---|
| A String (or other 16 bytes) that a Swift callee loads in one vector move filled only one stack slot in `gen_swiftpk.py`: the second word was copied from the wrong arm64 word. 19 functions in 16 programs (Reminders' window stayed blank) | branch `agent/reminders-phone` | `tests/gen_swiftpk_test.py`, `bridge::tests::swift_pk`, `tests/swift_pk_test.swift` |
| C++ and Objective-C exceptions ended the process | #119 | `eh_test.mm` |
| `va_list` for all 119 SDK functions that take one | #119 | `valist_test.c`, `simple_valist_test.c` |
| by-value structs for mds (`SIOpenIndex`, `SIUserCtxCreate`, `MDPlist*`), TCC, `sandbox_check*` | #119 | `sandbox_check_test.c` |
| mds's path filter (`SIPathFilterCreate`) returns its struct in memory: x86 SpotlightIndex passes the result address in rdi, the arm callee wants it in x8 (every Finder Recents/search crashed mds in `objc_msgSend`) | #233 | `sret_callback_test.c` |
| `gss_OID` arguments in the x86_64 layout (E7; sshd-auth crashed on every connection) | `main` | `gss_oid_test.c` |
| `audit_token_t` by value, 16 private functions | `main` | |
| `bool` results read as a whole register | #81 | `narrow_ret_test.c` |
| private variadic Objective-C methods with a C format | #81 | `variadic_private_test.m` |
| private variadic Objective-C methods that no table names. `@encode` does not say that a method is variadic, but its x86_64 code does: it saves xmm0-xmm7 behind `test al, al` at its start. The runtime looks for that (`variadic_code`), takes the fixed arguments from `@encode` and the others by the last fixed one if that is a format, else as a list of words. Seen as revisiond's crashes in prequelite (`execute:`, `fetch:`, then `+[PQLFormatInjection formatInjection:]` after each save in TextEdit). `find_objc_variadics.py` lists such methods in a shared cache: 983 in 26C62's, 125 of them with a selector that a translated program has and that nothing covered (some are plain methods of other classes) | branch `agent/aot-revisiond` | `tests/imp_call`, `objc_class_variadic_test.m` |
| indirect results of C++ functions (x8) | `main` | `cxx_sret_test.cpp` |
| register-argument entry points of libobjc and libswiftCore | `main` | `regarg_test.m`, `regarg_swift_test.swift` |
| comm page reads, `mach_vm_map`'s packed arguments, lazy loading, saturating shifts | `main` | `commpage_test.c`, `mach_vm_map_test.c`, `lazy_load_test.c`, `satshift_test.c` |
| `aot_enter` popped 8 bytes for every async Swift function; on x86_64 the callee pops its whole stack argument area, so with 8 or more argument words the caller went on 16 bytes or more too low (sharingd returned to 0) | `main` | `async_pop.rs`, `cfg.rs` |
| the async pop bound counted a Swift async prologue's frame record as stack arguments when its `sub sp` sat in an outlined helper called with `bl` (184 bytes for a resume function given 8), and aot_enter trusted a bound larger than the caller's frame; the job loop returned into its stack (WallpaperAgent: 17 crashes per login, black wallpaper) | `main` | `async_pop.rs`, `cfg.rs` |
| Objective-C methods called through their IMP (`class_getMethodImplementation`, `method_getImplementation`, the former one that `method_setImplementation` and `class_replaceMethod` return, `methodForSelector:`), as a method swizzle does: big structs, `CGRect` and `BOOL` results go by the method's types | `agent/menubar-agent` | `tests/imp_call` |
| Objective-C methods of Swift classes that no `__objc_classlist` entry names (a superclass from another module: the method list is in `__objc_data`; generic classes: only in the metadata pattern) were entered with the plain register mapping: an override returning a struct in memory on x86 (`-frame`, `NSEdgeInsets` insets) got the result address as `self` (App Store crashed in `-[NSView frame]` under `computedSafeAreaInsets` after Continue) | branch `agent/fix-appstore` | `objc::tests` |
| crash reports could crash themselves | #82, #119 | |
| a signal handler of translated code overwrote x0-x18, the flags and v0-v31 of the code it interrupted (sshd-session: 25 of 400 logins failed) | `main` | `signal_regs_test.c` |
| simd matrices: `simd_inverse` (`__invert_f3` ...) crashed, methods like `-[SCNNode simdTransform]` have a blank @encode and lost their arguments | `main` | `difftest/cases/`: simd_msg.m, accel.m |
| messages forwarded by a proxy (no method in its class) with struct arguments or results: typed by the receiver's methodSignatureForSelector: | `main` | `difftest/cases/`: objc_misc.m |
| `float _Complex` libm functions (`cpowf`, `cabsf`): two registers on arm64, one on x86_64 | `main` | `difftest/cases/`: libc_cb.c |
| `std::stoi` of a non-number, `string::at` past the end and the like aborted instead of throwing | `main` | `difftest/cases/`: cxx_exc.cpp |
| CLS was wrong in the C backend | `main` | `difftest/cases/`: intops.c |
| FJCVTZS (every JavaScript engine) was a trap | `main` | `difftest/cases/`: intops.c |
| `brk`, `udf` and a call through NULL raised SIGABRT: now SIGTRAP, SIGILL and SIGSEGV | `main` | `difftest/cases/`: traps.c |
| a program's own SIGILL handler got the traps of entries without room | `main` | `noroom_test.c` under difftest |
| a `__text` whose last function has at most 3 instructions was taken for the stub right after it; when it returns a struct, every call of that stub's import passed x8 as a hidden first argument | `main` | `short_last_test.c` |
| a function pointer variable that starts out as an import (`int (*op)(int) = toupper;`): calls through it always went to that import, whatever the program stored there later | `main` | `fnptr_var_test.c` |
| C functions whose arguments or results need converting, called through a pointer: a variadic one (`log = printf`), one with a `va_list`, a narrow result, `longjmp` (libpng), and what `dlsym` gave (`printf`, `open`, `stat`). A pointer handed to another recompiled library too, `longjmp` from there into the caller's `setjmp` included. Not found: a rarer function a library gets handed and doesn't name, a name the program puts together itself | `main` | `fnptr_call_test.c`, `fnptr_pass_test.c` |
| the machine outliner's fragments (`-Oz`, Swift `-Osize`) that set one of x19-x28 for their caller and end in a call: a call through that register after them went to the import whose address it held before | `main` | `outlined_kept_test.c` |
