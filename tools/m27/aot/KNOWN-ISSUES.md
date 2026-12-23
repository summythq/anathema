# Known problems of m27aot

The one list of what the recompiler gets wrong or can't do. Started 2026-12-15 from PROGRESS.md, the handoffs, open pull
requests and the hub.

**Keeping it true**
- Found something? Add a row, even without a cause. Say what was seen and where.
- Fixed? Move the row to "Fixed" with the commit or pull request and the test, once it is on `main`.
- A crash of a recompiled program belongs here until its cause is known to be elsewhere.
- "Likely" means read from a crash report, not proven.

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
| A7 | Instructions translated as traps: 2 load/store forms, SVE and SME, `mrs`/`msr` | `afscexpand` (left out of the image), `DumpPanicRecoveryOS`, Rosetta's `runtime` | nobody; nothing needs them at boot |
| A8 | Arguments narrower than 8 bytes beyond the eighth register, in the arm64 packed layout, outside the calls in the tables | none known | open since #151 |
| A9 | C++ constructors and destructors return `this` in x0 on arm64 and callers rely on it; the x86_64 ones return nothing (was B4) | Finder crashes when it goes to Documents (libc++ `std::regex`). 63 programs import such functions, 27 of them more than the standard exception classes (`CoreLocationAgent`, `apsd`, `say`, Music, TV, Freeform) | fixed in #172, not merged. Seen with a rebuilt Finder on 26C62; the other programs need a rebuild |
| A10 | A compressed jump table whose base register is loaded outside the dispatch block is not resolved; the program aborts with "indirect branch ... is not a known function start" | found with a test program built with jump tables (2026-12-15); release Maccy (MIT, built from source) at start: `Sequence.first(where:)` in its Sauce library loads the table base before a loop and jumps inside it | the loop case fixed in #223: Maccy runs in a 26C62 guest (hotkey list, clipboard history), with a test of that shape |

### Likely cause

| Id | Seen | Likely |
|---|---|---|
| B1 | icdd, signal 11 in `_LSGetVersionFromString` | a struct returned by value without a bridge entry **fixed in #177, not merged: icdd crashed before, not after** |
| B2 | rapportd, signal 11 in CoreUtils' `NSErrorV` | a `va_list` that isn't converted (a private function) **fixed in #177, not merged: rapportd crashed before, not after** |
| B3 | storeuid, signal 11 in `-[SSLogManager logLevel:inFunction:inFile:atLine:withFormat:]` | a private variadic method missing from the table **fixed in #178, not merged: its test program passes; storeuid's own crash was not reproduced** |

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
| E3 | `long double`: an 8-byte double in d0 on arm64, an 80-bit x87 value in memory/st(0) on x86_64. libm's `*l` and `c*l` functions, `strtold`/`wcstold`(`_l`), `%Lf` in printf/scanf formats, `xdr_quadruple`, libc++'s `stold` and `to_string(long double)` (rt/aot_cxx.cpp defines them with x86 `long double`) | ports from Linux and C++ code more than Mac-native code; `scanf("%Lf")`, `modfl`, `istream >> long double` store 16 bytes into 8 | open: convert in the bridges (a signature pass keeping `long double`), `%L` in the format conversion, fix the aot_cxx shims |
| E4 | `MIDIPacketList`: arm64 aligns each `MIDIPacket` to 4 bytes, x86_64 packs them back to back (`MIDIPacketNext`) | MIDI apps on the packet-list API: every packet after the first misread when a length is not a multiple of 4 (3-byte note on/off) | open: repack at MIDIReadProc callbacks, MIDISend, MIDIReceived, MIDIPacketListAdd |
| E5 | signal contexts: `mcontext` is 816 bytes of arm registers vs 712 of x86 ones; SA_SIGINFO handlers get the x86 one | crash reporters (register dumps), runtimes that read or rewrite pc/sp in a handler (Go: not checked) | open: a sigaction wrapper that builds an arm64 mcontext from cpu_t and writes it back |
| E6 | thread-state flavors: 6 is ARM_THREAD_STATE64 on arm64, x86_EXCEPTION_STATE64 on x86_64; the kernel returns x86 registers either way | profilers, thread samplers, debuggers | open (with E5) |
| E7 | GSS-API and MIT krb5/CCAPI structs under `#pragma pack(2)` on x86_64 only: `gss_OID_desc` 16 vs 12 bytes, OID sets, channel bindings, iov arrays; about 45 krb5 structs | sshd-auth: signal 11 in `gss_test_oid_set_member` on every connection, so Remote Login refused everyone; other Kerberos clients (curl Negotiate) with OIDs they build themselves | `gss_OID` arguments: converting bridge (aot_gss_oid). Open: OID sets a program builds or walks itself (ssh with GSSAPIAuthentication on), OIDs the library returns, channel bindings, iov arrays, krb5 structs |
| E8 | `fenv.h`: different `FE_*` bit values and rounding modes, `fenv_t` contents | `fesetround` other than nearest silently fails, exception flags read wrong | open: remap and keep cpu_t's FPCR/FPSR in step with MXCSR |
| E9 | `setjmp`/`longjmp` (a different question: not a width): an x86 `setjmp` saves x86 registers, not the arm state in cpu_t | libpng/libjpeg error paths, Lua, Tcl, Ruby | open: not handled anywhere; not tried at run time |
| E10 | smaller ones: libffi's `FFI_DEFAULT_ABI` (1 vs 2) and closure sizes (only code calling /usr/lib/libffi directly); `task_power_info_v2` (104 vs 96 bytes) and `TASK_BASIC_INFO_64` = 18 on arm64; IOKit `IOByteCount` 8 vs 4 bytes in deprecated pointer APIs; `BOOL` is 1 byte on both but not normalized to 0/1 from x86 code; TEC plug-in structs; arm64-only Hypervisor/VZMac calls that bind to x86 functions of the same name | rare | notes only |

Same on both (checked): `CGFloat`, `NSInteger`, `CFIndex`, `Boolean`, `wchar_t`, `pthread_*_t`, `os_unfair_lock`, `ucontext_t` itself, `unw_context_t`, `MIDIPacket`, `struct stat`/`dirent`/`statfs` (x86names maps them to `$INODE64`), `va_list` (converted).

### Can't be solved by translating

| Id | What |
|---|---|
| D1 | Functions no x86_64 library on the disk has where the program looks for them: 82, used by 24 programs (22 of them Preview's SpatialPreview; also Apple's own Wi-Fi drivers, `searchpartyd`, `CoreServicesUIAgent`, `AddPrinter`). Same list on 26C5056a and 26C62. `importcheck` makes such imports weak; a call to one is a jump to 0. Programs that can't live with it are switched off in m27-apply (centaurid) |
| D2 | A translated program has no valid signature of Apple's. `usr/bin/shortcuts` asks to be a platform binary, `SMAppService.register` gives -67056 (cause: m27aot signs the executable but doesn't seal the bundle's resources, which Apple's published code-signing source rejects with that code; fix: seal the bundle as `codesign -s -` does), saved keychain items of some programs can't be read back |
| D3 | After rebuilding a single program `importcheck` has to run on it again, or it won't start |
| D4 | `importcheck` reports 1,015 missing functions, but 933 of them are there: it doesn't look in `/Library/Apple` (MobileDevice, RemotePairing, Mercury, AirTrafficHost, DeviceInterface). Harmless at run time, since a weak import still binds, but those programs are changed and signed again for nothing and lose Apple's signature. Can be fixed in `importcheck.py` |
| D5 | `corespotlightd` crashed in a loop on an unrecognized selector, `-[CSSearchQueryContext compiledRankingFactsConfiguration]` (found by aiyan on a clean 26C62, hub #900/#904). The sender is not translated code: it's the x86_64 SpotlightDaemon in the Rosetta cryptex's cache (`-[SPCoreSpotlightTask _makeSIQueryWithQueryString:queryContext:]`), and the x86_64 CoreSpotlight next to it doesn't implement that method (checked on a real 26C62 under Rosetta: x86_64 doesn't respond to it, arm64 does). So it is a mismatch inside Apple's x86_64 cache, not an m27aot problem. Fix: a checked cache patch that makes that one send return nil (#199) |
| D6 | Menu-bar status items of other apps were never placed, because fix273mb kept MenuBarAgent (which places them in 27) off: with it on, its bar never came on screen. **Fixed**, two m27aot bugs: `SkyLight.SLSMenuBarAgentManager.MenuBars.MenuBar.init` got its window ID and four Bools from one packed arm stack word (WindowServer read "not revealed"), and MenuBarAgent's block for `-[NSViewBackingLayer setTransform:]` called AppKit's implementation by its IMP, whose 128-byte matrix was then read 16 bytes off (WindowServer: "inverse matrix failed", nothing drawn). fix273mb is gone. Still open, both in Control Center: its own popover crashes it (Swift value layout), and the network item's popover has no size |

## Kinds of bugs to think of first

1. **Calls into x86_64 libraries.** Variadic functions and `va_list`, structs by value, narrow results (`bool`), packed stack
   arguments, extra registers (x8, x20, x19). A missing table entry means a plain call with wrong arguments and no warning.
   `byvalue_candidates.tsv` in #77 lists 230 imports to look at.
2. **Addresses.** Code that computes, signs or compares addresses of functions; fixed arm64 addresses (the comm page).
3. **Exceptions and unwinding** where translated code meets x86_64 code.
4. **Mach-O details** dyld checks.

Tables are the weak spot: what isn't in them fails silently. Whatever makes the translator notice by itself is worth
more than another entry.

## Fixed

| What | Where | Test |
|---|---|---|
| C++ and Objective-C exceptions ended the process | #119 | `eh_test.mm` |
| `va_list` for all 119 SDK functions that take one | #119 | `valist_test.c`, `simple_valist_test.c` |
| by-value structs for mds (`SIOpenIndex`, `SIUserCtxCreate`, `MDPlist*`), TCC, `sandbox_check*` | #119 | `sandbox_check_test.c` |
| mds's path filter (`SIPathFilterCreate`) returns its struct in memory: x86 SpotlightIndex passes the result address in rdi, the arm callee wants it in x8 (every Finder Recents/search crashed mds in `objc_msgSend`) | #233 | `sret_callback_test.c` |
| `gss_OID` arguments in the x86_64 layout (E7; sshd-auth crashed on every connection) | `main` | `gss_oid_test.c` |
| `audit_token_t` by value, 16 private functions | `main` | |
| `bool` results read as a whole register | #81 | `narrow_ret_test.c` |
| private variadic Objective-C methods with a C format | #81 | `variadic_private_test.m` |
| private variadic Objective-C methods whose selector is a plain method elsewhere, by class: prequelite's `execute:`, `fetch:`, `fetchObjectOfClass:sql:` (revisiond) | `main` | `objc_class_variadic_test.m` |
| indirect results of C++ functions (x8) | `main` | `cxx_sret_test.cpp` |
| register-argument entry points of libobjc and libswiftCore | `main` | `regarg_test.m`, `regarg_swift_test.swift` |
| comm page reads, `mach_vm_map`'s packed arguments, lazy loading, saturating shifts | `main` | `commpage_test.c`, `mach_vm_map_test.c`, `lazy_load_test.c`, `satshift_test.c` |
| `aot_enter` popped 8 bytes for every async Swift function; on x86_64 the callee pops its whole stack argument area, so with 8 or more argument words the caller went on 16 bytes or more too low (sharingd returned to 0) | `main` | `async_pop.rs`, `cfg.rs` |
| the async pop bound counted a Swift async prologue's frame record as stack arguments when its `sub sp` sat in an outlined helper called with `bl` (184 bytes for a resume function given 8), and aot_enter trusted a bound larger than the caller's frame; the job loop returned into its stack (WallpaperAgent: 17 crashes per login, black wallpaper) | `main` | `async_pop.rs`, `cfg.rs` |
| Objective-C methods called through their IMP (`class_getMethodImplementation`, `method_getImplementation`, the former one that `method_setImplementation` and `class_replaceMethod` return, `methodForSelector:`), as a method swizzle does: big structs, `CGRect` and `BOOL` results go by the method's types | `agent/menubar-agent` | `tests/imp_call` |
| Objective-C methods of Swift classes that no `__objc_classlist` entry names (a superclass from another module: the method list is in `__objc_data`; generic classes: only in the metadata pattern) were entered with the plain register mapping: an override returning a struct in memory on x86 (`-frame`, `NSEdgeInsets` insets) got the result address as `self` (App Store crashed in `-[NSView frame]` under `computedSafeAreaInsets` after Continue) | branch `agent/fix-appstore` | `objc::tests` |
| crash reports could crash themselves | #82, #119 | |
| a signal handler of translated code overwrote x0-x18, the flags and v0-v31 of the code it interrupted (sshd-session: 25 of 400 logins failed) | `main` | `signal_regs_test.c` |
