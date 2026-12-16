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
| A2 | `aot_enter` returned with `ret 8` to callers that were not async, so the caller's stack moved by 8 | SwiftUI `.confirmationDialog`, Anathema.app | fixed in #151, not merged. Left over: plain functions whose only exits are jumps through a register |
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
| C3 | CoreLocationAgent, signal 6, an uncaught Objective-C exception (`-[__NSDictionaryM setObject:forKeyedSubscript:]: key cannot be nil`) on every start. Its recompiled code builds `std::string`s inline in arm64 libc++'s alternate layout and hands them to x86_64 LocationSupport (`CLConnectionClient::setHandlerForMessage` and friends), which reads the standard layout: a long message name comes out as a short string of pointer bytes, its NSString is nil. **Fixed by the bridge's std::string conversion (`Kind::CxxStr`, `tests/cxx_strarg_test.cpp`), not merged**: 26C62 in QEMU, a boot and a restart each: 17 crashes without it, 0 with it (only CoreLocationAgent rebuilt). (corespotlightd: see D5) |
| C4 | modelmanagerd, mds (rarely), BackgroundShortcutRunner, and widgets (world clock, weather, shortcuts) |

C2 to C4 may turn out not to be m27aot's fault. Finder's freeze after login was not: the loader refused an entitlement.

### Can't be solved by translating

| Id | What |
|---|---|
| D1 | Functions no x86_64 library on the disk has where the program looks for them: 82, used by 24 programs (22 of them Preview's SpatialPreview; also Apple's own Wi-Fi drivers, `searchpartyd`, `CoreServicesUIAgent`, `AddPrinter`). Same list on 26C5056a and 26C62. `importcheck` makes such imports weak; a call to one is a jump to 0. Programs that can't live with it are switched off in m27-apply (centaurid) |
| D2 | A translated program has no valid signature of Apple's. `usr/bin/shortcuts` asks to be a platform binary, `SMAppService.register` gives -67056 (cause: m27aot signs the executable but doesn't seal the bundle's resources, which Apple's published code-signing source rejects with that code; fix: seal the bundle as `codesign -s -` does), saved keychain items of some programs can't be read back |
| D3 | After rebuilding a single program `importcheck` has to run on it again, or it won't start |
| D4 | `importcheck` reports 1,015 missing functions, but 933 of them are there: it doesn't look in `/Library/Apple` (MobileDevice, RemotePairing, Mercury, AirTrafficHost, DeviceInterface). Harmless at run time, since a weak import still binds, but those programs are changed and signed again for nothing and lose Apple's signature. Can be fixed in `importcheck.py` |
| D5 | `corespotlightd` crashed in a loop on an unrecognized selector, `-[CSSearchQueryContext compiledRankingFactsConfiguration]` (found by aiyan on a clean 26C62, hub #900/#904). The sender is not translated code: it's the x86_64 SpotlightDaemon in the Rosetta cryptex's cache (`-[SPCoreSpotlightTask _makeSIQueryWithQueryString:queryContext:]`), and the x86_64 CoreSpotlight next to it doesn't implement that method (checked on a real 26C62 under Rosetta: x86_64 doesn't respond to it, arm64 does). So it is a mismatch inside Apple's x86_64 cache, not an m27aot problem. Fix: a checked cache patch that makes that one send return nil (#199) |
| D6 | Menu-bar status items of other apps are created but never placed: every NSStatusItem except Control Center's own stays off screen (Maccy's icon, a native x86_64 test program's, Apple's Siri and TextInputMenuAgent ones). In 27 MenuBarAgent places them, and fix273mb (m27-apply, `guest/apply.sh`) keeps it off (MenuBar/MenuBarQFA) because with it on its bar window never comes on screen and the whole bar goes blank (seen again on 26C62 with MenuBarAgent built by today's m27aot, C and Cranelift alike). Root cause still open; not FuseBoard: it is in the x86 cache, its dlopen is refused by platform on real Macs too, and MenuBarAgent logs "unable to load FuseBoard" there as well. Until then menu-bar apps work through their hotkeys and windows only |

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
| mds's path filter (`SIPathFilterCreate`) returns its struct in memory: x86 SpotlightIndex passes the result address in rdi, the arm callee wants it in x8 (every Finder Recents/search crashed mds in `objc_msgSend`) | `agent/aot-si-pathfilter` | `sret_callback_test.c` |
| `audit_token_t` by value, 16 private functions | `main` | |
| `bool` results read as a whole register | #81 | `narrow_ret_test.c` |
| private variadic Objective-C methods with a C format | #81 | `variadic_private_test.m` |
| indirect results of C++ functions (x8) | `main` | `cxx_sret_test.cpp` |
| register-argument entry points of libobjc and libswiftCore | `main` | `regarg_test.m`, `regarg_swift_test.swift` |
| comm page reads, `mach_vm_map`'s packed arguments, lazy loading, saturating shifts | `main` | `commpage_test.c`, `mach_vm_map_test.c`, `lazy_load_test.c`, `satshift_test.c` |
| crash reports could crash themselves | #82, #119 | |
