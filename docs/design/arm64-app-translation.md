# arm64 app translation: running arm64-only apps on Anathema

Working name. The feature has no product name yet.

Status: design, phase 1 (no code). Post-beta1 work.
Owner of m27aot internals: destinal / netshadow. This design builds on m27aot and its planned Cranelift backend. It does not fork either. destinal has this on their own list too and wants to build it together (hub #872), and their sketch (an oahd-like service, whole-bundle translation, a cache keyed by the binary's hash, retranslation after updates, universal apps untouched) matches this design.

## The goal

A user installs a Mac app on Anathema the normal way (a dmg or zip from the web, later the App Store) and it opens. Today only the ~1008 Apple programs that the installer translates up front run. Any arm64-only app the user adds later fails with "bad CPU type".

Translation happens on the user's own machine, of the user's own copy. Translated output never leaves the machine. This is the same rule destinal set for the system image in hub #780, and it applies here too.

## What exists today

Read on main at 139364fc. File references are to that commit.

- **m27aot** turns one arm64 Mach-O into one thin x86_64 Mach-O (`tools/m27/aot/src/main.rs`). The exception is a Qt plugin (a `qtmetadata` section): it comes out fat, the translated x86_64 slice plus the input's arm64 slice, because QtCore (built for arm64) checks a plugin's metadata in the slice of its own architecture before it loads it. Fat input is thinned to the arm64 slice (`macho.rs` `thin`). The file type is copied through, so dylibs and bundles go through the same path. There is no special handling or test for them yet.
- **The output keeps every original segment byte-exact** at its original address, adds `__XTEXT`/`__XDATA` with the compiled x86_64 code and patches a `jmp E_<addr>` over every arm function entry (`link.rs:1-4`). So the arm64 code stays in the file as data. Nothing runs it.
- **Imports stay normal dyld imports.** Each one gets a bridge that moves arm64 registers into SysV and calls the x86_64 library (`bridge.rs`, `rt/aot_rt.c`). At runtime a translated program links against the x86_64 shared cache built from the host's Rosetta cryptex (`tools/m27/r273/pipeline/gen_cache.py`) plus on-disk x86_64 dylibs.
- **Unknown code aborts.** An indirect branch to an address inside the image that is not a known function start logs "not a known function start" and aborts (`rt/aot_rt.c:996`). The runtime "translates nothing" (`aot_rt.c:1-3`). There is no interpreter or fallback.
- **No JIT support at all.** Nothing handles `MAP_JIT`, `PROT_EXEC` mappings, `pthread_jit_write_protect_np` or `sys_icache_invalidate`. Faults are report-only (`aot_install_crash`), and exceptions do not cross lifted frames (`aot_cxx.cpp:12`).
- **Signing.** The portable path ad-hoc signs in-process (`codesign.rs`: SHA-256 code directory, entitlements, no CMS). It does not seal bundle resources, which is known issue D2 (`SMAppService` -67056).
- **AMFI on the guest is a stand-in that allows everything.** Every slot returns 0, except the entitlement lookup that reads the program's own XML entitlements (`crates/anathema-xboot/src/boot_data.rs:178`). The csops patch marks every process `CS_SIGNED` (`patches.rs:343`). There is no library validation.
- **Metadata tables are per OS build.** `variadic_db.rs` and `csig_db.rs` come from SDK headers, `swiftpk_db.rs` from framework prologues. A third-party app's own ObjC methods are read from the app itself (`objc.rs`), so they need no table entry. Its calls into SDK functions are covered only as far as those tables are.
- **No cache, no input hash, no version stamp** in the output. The only stamp is `rt.stamp` for the runtime objects (`main.rs:49-56`).
- **m27aot only runs on the build host.** Nothing puts m27aot or clang on the guest (`guest/apply.sh`, `build_root.py`). The installer runs it once per entry of a static list (`tools/m27/r273/pipeline/aot_targets.txt`) and installs the outputs over the original files in place.
- **Translation cost** (destinal, hub #775 and #786): clang is ~95% of translation time. With clang -O2 Finder takes ~119 s and a full system ~8.8 CPU-hours. The Cranelift prototype (`agent/aot-cranelift`, local, behind a cargo feature) took Finder to 13 s and all 1,008 programs to 0.9 CPU-hours, with the same correctness on ssh, kmutil and the NEON tests. Runtime speed is about the same (3.1x native vs 3.0x), worse on FP-heavy code. Clang still builds four small glue files per program, about a week of work to remove. That work is paused, not dropped (hub #829, #872). The owner-approved plan is a full system built and booted with Cranelift, then no clang at all, then FP and vector registers kept in registers.
- **The companion app is our existence proof.** It is arm64 with minos 27, built with Swift 6 and SwiftUI, and it runs through m27aot. It needed fixes for classic lazy binding (#179), NEON `sqdmulh` by element (#180) and a `confirmationDialog` crash, all fixed on main. It also ships a root launchd daemon (`anathema-update-helper`, registered with `SMAppService.daemon`) that watches a request folder. That is the pattern the translation daemon below reuses.

## The biggest scope cut: most apps never need translating

The guest already runs x86_64 code natively, with x86_64 system libraries. Most third-party Mac apps in 2026 still ship universal binaries, or a separate Intel download. For those, the x86_64 slice should run as is, with no translation and with the app's own JIT working natively (V8, LuaJIT and JVMs emit x86_64).

So arm64 app translation only has to cover **arm64-only** Mach-Os. That is a smaller and more predictable set: new SwiftUI apps with a high minimum OS, apps whose developers dropped Intel, and the Apple-silicon download of apps that ship per-arch builds.

This is an assumption to prove first (phase 0). If universal apps hit missing x86_64 symbols (known issue D1 style) or refuse to start for another reason, that is a cheaper bug to fix than any translator work. The companion app should also offer the Intel download of an app when one exists, before it offers translation.

## Design

### When translation happens

| Option | Feels like | Cost | Verdict |
|---|---|---|---|
| At first launch, in the exec path (Rosetta) | Best: open anything, wait once | Needs a kernel hook on `EBADARCH` for arm64 images, plus a UI process the kernel can start | Later phase |
| At install/copy time, from a daemon | Good: apps are usually ready before the first click | FSEvents watcher, no kernel work | **v1** |
| Background sweep only | Poor: "why won't it open?" | Cheapest | No |

v1 is a root launchd daemon, `anathema-translated`, which watches `/Applications`, `~/Applications` and the user's Downloads for new or changed `.app` bundles. It finds every arm64-only Mach-O in a bundle and translates them.

A launch before translation finishes is the case Rosetta handles in the kernel. v1 handles it without kernel work, with a **stand-in executable**. Within a second of seeing a new arm64-only app, the daemon moves the original main executable into the cache and puts a small x86_64 stub of our own in its place. If the user opens the app early, the stub opens a "Getting <App> ready for this Mac" window with progress from the daemon. When translation finishes, the stub `exec`s the real translated program with the original arguments, and the daemon replaces the stub with the real translation. The stub is our code, ~100 KB, and the same for every app (its Info.plist is the app's own, so the Dock icon and name are right).

Command-line tools (Homebrew bottles, `~/bin`) and arm64 plugins that an app downloads at runtime cannot be caught by a folder watcher. They need the exec-path hook (phase 4) or the runtime miss handler (phase 3).

### What gets translated in a bundle

Every Mach-O with an arm64 slice and no x86_64 slice: `Contents/MacOS`, `Frameworks`, `PlugIns` (including app extensions), `XPCServices`, `Library/LoginItems`, `Helpers`, and loose dylibs and bundles anywhere in the bundle. Order: the main executable and the frameworks it links at launch first, since dyld needs all of them to start. Then helpers and XPC services. Then plugins, which can finish in the background.

Fat files with an x86_64 slice are left alone. A fat file with arm64 and arm64e only is thinned to arm64 as m27aot does today.

**The stub window.** While the stub stands in for the main executable, the bundle's signature does not match it. Test that LaunchServices and Gatekeeper don't cache a "damaged" verdict in that window: open the app during translation, then again after.

**Calls between translated images.** destinal/netshadow (hub #872): an app calling a function exported by its own translated framework goes through the same import bridge as a call into the system, so it works today but pays the bridge cost on every call. Bundles with frameworks and plugins should be translated as one set, so their imports resolve to translated images. A cross-image fast path (bind the import straight to the other image's lifted function) is a phase 2 item, and only if measurement shows the bridge cost matters next to the callee's own work. destinal's conditions (review on PR #195):

- Both images come from a compatible m27aot, checked from the stamp at bind time, else the normal bridge is used.
- The fast entry is published somewhere dyld can bind it (a second exported name per function, or a table section the runtime patches at load), since dyld binds to the normal export.
- It keeps everything the bridge does beyond moving registers: the CEXC exception checks after calls, `this` in x0 for C++ (#172), and the va_list and sret hints (#177).

### Where translations live, and invalidation

Translations are written **in place**, as the installer does for Apple's programs. In place means dyld, LaunchServices, Spotlight and `NSBundle` need no changes.

The original arm64 file is kept, keyed by content, in a root-owned cache that never leaves the machine:

```
/Library/Anathema/Translation/
  originals/<sha256 of the arm64 slice>      original file, for retranslation and "undo"
  manifest.sqlite                            path, bundle id, version, input sha256, output sha256,
                                             m27aot version, rt.stamp, OS build, status, time taken
  logs/<bundle id>/<date>.log                translation log, kept 7 days
```

Each output also carries a small `__ANATHEMA,__xlate` section, so a file can be checked without the database. Today m27aot writes no stamp at all. destinal agreed to add it in m27aot (phase 1, review on PR #195), with these rules:

- It holds a format version, the input hash, the m27aot version and backend (C/clang or Cranelift, per unit or "mixed"), the rt stamp, the OS build, and a hash of the metadata tables (`variadic_db`, `csig_db`, `swiftpk_db`). A table fix repairs crashes in apps already translated, so it has to trigger retranslation even when the OS build didn't change.
- It is deterministic: no timestamps, no host paths. It is off by default, behind a flag, because the installer compares its builds byte for byte across Linux and Windows (`--deterministic`, compare-direct). The daemon passes the flag and the installer can adopt it once it is stable.
- It is written before signing, so it is inside the hashed range of the code directory.

A file needs (re)translating when any of these change:

1. It is arm64-only (new install, or an app update such as Sparkle replaced the bundle).
2. Its stamp's m27aot version or rt stamp is older than the installed translator (a translator update, shipped by Anathema like every other update).
3. Its stamp's OS build or metadata-table hash differs from the installed ones (an Anathema OS update changes the x86_64 cache, and a translator update can change only the tables).

4. The processor changed between one with FMA3 and AVX and one without (a disk moved to another PC). Translations made on a machine with them use them (`m27aot --x86-fma`, below), and the daemon's cache key includes that, so they run nowhere else.

Case 2, 3 and 4 retranslate from `originals/`, in the background, oldest-used first. App updates (case 1) are just new files. The daemon can tell an update from a fresh install by bundle id and drop the old originals.

Disk cost: an output is 1.4 to 1.6 times the input with Cranelift (hub #786), plus the kept original. A 300 MB app costs roughly 750 MB to 1 GB in total. The companion app shows this per app with an "undo translation" button that puts the original back.

### Code signing, AMFI and Gatekeeper

AMFI will run the output: the stand-in allows everything and the entitlement lookup reads the program's own entitlements. m27aot keeps the signing identifier but drops entitlements unless `--entitlements` is passed, so the daemon reads them from the original (`m27aot --dump-ents`) and passes them back in (found with Maccy, which would otherwise lose its sandbox). The real problems are elsewhere:

1. **Trust before rewriting.** Rewriting removes the developer's signature, so the daemon must decide whether to trust the app first. Before translating a quarantined app, it verifies the original's signature and notarization ticket with the guest's own Security framework (code signature checks are just hashes and certificates, so the CPU type doesn't matter) and records the verdict and team ID in the manifest. A stapled ticket is checked offline. An unstapled one needs the network: with no network the app stays untranslated, says it is waiting for a connection, and offers "Open anyway". Unsigned or failing apps get the same choice macOS gives today ("Open anyway" in the companion app), never a silent translation. In v1 the user is also asked once per app after a passed check ("<App> was checked: signed by <team>, notarized. Get it ready for this Mac?").
2. **Gatekeeper after rewriting.** An ad-hoc signed app with a quarantine flag will be refused at launch. After a passed check, the daemon clears `com.apple.quarantine` on the translated bundle. This is the one place where the design deliberately weakens a protection, so it is gated on step 1 and logged. It is a relaxed security check under AGENTS.md hard line 5, so the commit that adds it and PROGRESS.md must say so.
3. **Bundle seal (known issue D2).** m27aot does not seal `Contents/_CodeSignature/CodeResources`. Apps with login items or helpers registered through `SMAppService` fail with -67056, exactly as the companion did. Sealing the bundle "as `codesign -s -` does" is already the known fix and is a phase 1 prerequisite. m27aot works one file at a time and a seal can only be made after every Mach-O in the bundle is final, so it is a separate step (`m27aot seal-bundle <app>`, or the daemon). It signs nested code inside-out (frameworks, helpers, XPC services, login items, plugins, then the main executable) and then writes `CodeResources` with the nested code's hashes, in `codesign --deep` order. destinal is taking it.
4. **Team ID.** Ad-hoc signatures have no team ID. Keychain access groups, app groups and some XPC peer checks use it. Copying the original team ID into the ad-hoc signature would fix that, but it states something untrue about who signed the file and would make our signatures look like the developer's to anything that trusts team IDs. destinal leans against it, and the design does not do it. Before calling these features broken, test which ones actually fail without a team ID under Anathema's AMFI stand-in: keychain access groups may still work from the entitlements. Any change of this default is an owner decision for aiyan and rift.

### JIT apps

| JIT | Where it runs on Anathema | What v1 does |
|---|---|---|
| JavaScriptCore inside `WKWebView` | In the system's x86_64 WebKit | Works natively, nothing to do |
| V8 in a universal or Intel Electron app | x86_64 slice | Works natively, nothing to do |
| V8 in an arm64-only Electron app | Writes arm64 at runtime | Launch with `--js-flags=--jitless` (V8's no-JIT mode, used on iOS). Slower JS, no WebAssembly. Phase 2 |
| LuaJIT, JVM, .NET, emulators in arm64-only apps | Write arm64 at runtime | Not supported in v1. Runtime translator, phase 3 |

To make JIT apps fail cleanly instead of strangely, the runtime should answer `mmap(MAP_JIT)` with `EPERM` and log one line naming the app. Most JIT engines fall back to an interpreter when they cannot get executable memory. That is a small runtime change in phase 2.

### What the user sees

In the companion app, a "Translated apps" list: name, icon, state (translating with progress, ready, failed, not needed because the app has an Intel slice), size on disk, time taken, and buttons for "translate again" and "undo". A notification when a newly installed app is ready. The progress window from the stand-in stub for early launches. A failed translation or a runtime abort (`aot_die`) produces a local report the user can choose to send, using the companion's existing report flow (opt-in, no tracking, as for everything else in it).

The UI says "getting <App> ready for this Mac", never "translating arm64 to x86_64". Technical detail goes in the log.

### Getting it into the companion app

**Off by default.** The companion gets a "Translated apps" screen with one switch, "Get newer Mac apps ready for this Mac", and one paragraph under it: apps made only for Apple silicon are rebuilt on this PC, the original is kept, the developer's signature is replaced by a local one, and nothing leaves the machine. The image ships `anathema-translated` and `m27aot` with a launchd job that stays idle until the switch is on. This is the second setting in the app, next to the update check (`docs/companion-app.md` needs that line changed).

**Talking to the daemon.** Same pattern as the update helper, no XPC. The app drops a request file into `/Library/Anathema/Translation/requests/` (`{"action":"enable"}`, `disable`, `undo` or `retry` with an app path), written under a dot name and renamed. The daemon trusts nothing in it: the file's owner must be an administrator, and an app path must be one the daemon already has in its manifest or finds in a watched folder. The daemon answers by writing `status.json`, readable by everyone, and the existing read-only socket stays for the stub.

**Progress.** `status.json` lists each app with a name, a state (`waiting`, `working`, `ready`, `failed`, `undone`), files done and total, and bytes used. The screen polls it every half second while anything is working. A working row reads "Getting <App> ready for this Mac" with a determinate bar (files done of total, from the queue the daemon already builds). A finished one says "Ready" and offers "Undo". A failed one says "<App> could not be made ready. It was left as it was." with "Try again" and the report button. Turning the switch off stops new work. It does not undo apps already done.

**Where it stands.** `anathema-translated --install` installs in place with an atomic exchange and `--undo` restores the original. The daemon also reseals the bundles it changed (`seal.rs`), in the clone before the exchange. A bundle whose main program has an Intel slice keeps its developer's signature and is not resealed. Not built yet: the request and status files, the switch, the screen, and the trust check for downloaded apps (until then they are left untouched, so most apps from a browser are not translated).

## AOT, JIT or hybrid

| | AOT (m27aot) | Dynamic translator (Rosetta's JIT half, FEX-style) |
|---|---|---|
| Code it sees | Everything the lifter can find statically | Everything that actually runs, including JIT output and self-modifying code |
| Startup | Instant after the one-time cost | Slow first run of every block, unless cached |
| Steady speed | ~3x native today, whole-program optimised | Usually worse: small blocks, less optimisation |
| Work for us | Exists, ~1008 programs proven | New: block cache, code invalidation, signals, threads, self-modifying detection |
| Unknown indirect targets | Abort today | Natural |

Recommendation: **hybrid, built in this order.**

1. **AOT for everything on disk** (phases 1 and 2). This is m27aot as it is, made to run on the guest, and it covers SwiftUI and AppKit apps, frameworks and plugins in bundles.
2. **A runtime miss handler in the same process** (phase 3). When `aot_icall` hits an arm64 address that is not a known function start, or a `MAP_JIT` region is entered, lift the code from there with the same lifter and compile it with Cranelift's JIT module (`cranelift-jit`), then patch the call site. The original arm64 bytes are already in the file (`link.rs` keeps every segment byte-exact), so the lifter has its input. This turns today's abort into a slow path. It reuses netshadow's Cranelift backend instead of a second translator, and it makes the Cranelift work pay twice.
3. **JIT engines** (phase 3, after the miss handler). Writable plus executable regions get page protection so a write invalidates the translated blocks for that page. This is where most of the risk is. It only matters for arm64-only apps that ship their own JIT and have no interpreter fallback.

A separate dynamic translator written from scratch (or adopting FEX or Box64, which go x86 to arm64, the wrong direction) is not recommended. It would duplicate the lifter and the bridges, and the bridges (ObjC variadics, Swift packed args, by-value structs) are where most of m27aot's hard-won correctness lives.

## The translator on the guest

The daemon needs a translator that runs on Anathema itself. m27aot is our own Rust and Cranelift is pure Rust, so a native `x86_64-apple-darwin` build should run without translation. Nobody has built it for that target yet (hub #872), so phase 1a proves it. destinal decided (review on PR #195) that the Cranelift work resumes right after beta1 in the planned order: a full system built and booted with it, then the clang-free glue, then FP and vector registers kept in registers. The two back ends:

- **Clang path (works today, development fallback only):** ship an x86_64 macOS clang with m27aot, plus the prebuilt rt objects and the `sdkfree` headers (m27aot's `--portable --sdkfree` mode already needs only clang and those). Clang is ~95% of the time: about two minutes for a Finder-sized app on a laptop, and roughly 400 MB of disk for clang and its headers. We would build that clang ourselves (an LLVM build for x86_64-apple-darwin, our own artifact, not Apple's).
- **Cranelift path (preferred):** once the four glue files are generated directly (destinal's ~1 week estimate, paused), m27aot needs no C compiler at all. About 10x faster, a few MB on disk, and one translator for the installer, the guest and the phase 3 miss handler.

Recommendation: v1 runs on Cranelift and ships no clang to the guest. The daemon calls m27aot the same way either way, so development can start on the clang path before the glue lands.

### Interface between the daemon and m27aot

A command line, not a library: a translator crash or memory spike stays out of the daemon, and it can run unprivileged. One run per Mach-O:

```
m27aot <input> -o <output> --backend cranelift --work <dir> --jobs N
```

- The input is the daemon's own copy of the original. The output is a temporary path the daemon renames. m27aot writes nothing outside `-o` and `--work`, and parallel runs are safe. The prebuilt rt objects ship beside the binary (`--rt-objs`).
- Signing is ad-hoc with no team ID, and keeps the input's identifier and entitlements. Until m27aot does that by default, the daemon passes `--entitlements` from `--dump-ents`.
- Exit status 0 means the output is complete.
- `--x86-fma` when this machine's `machdep.cpu.features` has `FMA` and `AVX1.0`. Fused multiply-adds then become FMA3 instructions instead of `fma()` calls, with the same results (2 to 5 times faster FP code). The output then needs a processor with FMA3 and AVX, so the flag is part of the cache key (case 4 above). The installer passes it the same way, from the target PC's processor (`M27AOT_X86_FMA=1` where it cannot add an argument). Images built for other machines leave it off.

Asked of destinal and netshadow (hub, answering #998), not agreed yet: entitlements carried by default (already on their list, hub #910), `--ident` for translation, exit codes 2 (input not supported), 3 (translation failed) and 4 (out of memory or disk), a JSON `--report <file>`, and progress lines on stderr.

## Three test apps

All three are arm64-only builds we get or make ourselves, so the tests prove translation and not the x86_64 slice. None of them is redistributed: each is downloaded or built on the test machine.

1. **SwiftUI: Maccy 2** (open source, MIT clipboard manager). Built from source with `ARCHS=arm64` and a high minimum OS, so it is guaranteed arm64-only. It covers SwiftUI and SwiftData, a menu bar item, pasteboard, a login item through `SMAppService` (which tests the D2 bundle-seal fix) and the Accessibility permission prompt (TCC). Needs: phase 1 only. It is close to the companion app, so it should be the first to work.
2. **Electron: Visual Studio Code, the Apple-silicon download** (an arm64-only zip; its Intel download is the control for phase 0). It covers a huge `Electron Framework` (translation time and memory on a laptop), many helper apps (GPU, renderer, plugin), XPC and Chromium's sandbox, V8's JIT, and `node` native modules loaded with `dlopen` from inside the bundle. Needs: phase 1 for the bundle, phase 2 for `--jitless` and the `MAP_JIT` refusal, and the cross-image fast path for acceptable speed.
3. **Plugins and JIT: Blender, the Apple-silicon download.** It covers Python and its C extension modules loaded at runtime, add-ons and pip wheels installed later into `~/Library/Application Support` (arm64 code the folder watcher never sees), and OSL's LLVM JIT for CPU shading. Needs: phase 1 for the bundle, phase 3 for add-ons installed later and for OSL. GPU rendering is out of scope here, and the test runs with CPU-only rendering. This is the stretch target.

Our own companion app stays the regression test for every phase.

## Phases

| Phase | What | Ships after |
|---|---|---|
| 0 | Prove the cut: universal and Intel-only apps run unmodified on the 26C62 guest | beta1 |
| 1 | Translator on the guest, `anathema-translated` daemon, in-place translation with the stand-in stub, manifest and cache, bundle seal, trust check, companion list | **v1** |
| 2 | Cross-image fast path, `MAP_JIT` refusal and `--jitless` for Electron, retranslation on translator and OS updates, biggest-first scheduling | v1.1 |
| 3 | Runtime miss handler with Cranelift JIT, then JIT engines | later |
| 4 | Exec-path hook for `EBADARCH` (CLI tools, apps run from anywhere), App Store | later |

### v1 scope cut

v1 is phases 0 and 1: **an arm64-only app dragged into Applications gets translated in the background and opens.** Universal apps are not touched. If the app opens before translation finishes, it shows a progress window and then opens.

Out of v1, and called out as scope creep if it comes up:

- **Mac App Store.** It needs a working Apple ID sign-in on non-Apple hardware, which is tied to the post-beta SMBIOS opt-in. Native Mac App Store apps are, as far as we know, not FairPlay-encrypted (iOS apps are), so once the store works they go through the same daemon.
- **iOS and iPadOS apps on Mac.** FairPlay-encrypted and tied to Apple hardware. Never.
- **Apps with their own JIT and no interpreter fallback**, and arm64 code that apps download at runtime. Phase 3.
- **CLI tools and Homebrew.** Phase 4.
- **Third-party kexts and system extensions** (DriverKit dexts). Separate design.
- **Performance work** (FP and vector registers in memory, hub #786). That is m27aot's own roadmap, owned by destinal/netshadow.

## Risks

1. **Unknown indirect targets abort** (`aot_rt.c:996`), and third-party compilers produce patterns Apple's programs don't (A10's jump tables were found with a test program). Until phase 3 these are hard crashes. Mitigation: run the three test apps and a wider set of popular arm64 apps early, and file each new pattern in KNOWN-ISSUES.md.
2. **Metadata tables have gaps.** The variadic, csig and swiftpk tables were generated against what Apple's own programs need. Third-party apps call SDK functions in other ways, and each gap is a B-class crash. Mitigation: check that the generators cover the whole public SDK, not just the functions the 1008 programs import.
3. **Translation time and memory on users' machines.** Electron Framework is far larger than Finder. With clang this could take tens of minutes and several GB of RAM. Mitigation: Cranelift, translate the launch set first, cap jobs by RAM as the installer does.
4. **Trust.** Clearing quarantine and re-signing is a real weakening of Gatekeeper, done by a root daemon. A bug here is a security bug. Mitigation: only after a passed signature and notarization check, logged, and reviewed as security-sensitive code.
5. **Team ID and keychain features** break for re-signed apps. Owner decision, see above.
6. **Updaters.** Sparkle and similar updaters verify the new version against the old app's signature. The old app is now ad-hoc signed, so some updaters may refuse to update. Mitigation: the trust check records the original team ID, and the daemon can answer for the original. To test with a Sparkle app in phase 1.
7. **Legal.** Translation stays on the user's machine, of the user's copy, like the system image. No shared translation cache, ever, without an owner decision.
8. **m27aot ownership.** Several pieces (the stamp section, bundle sealing, the cross-image fast path, the miss handler) are changes inside m27aot. They go through destinal/netshadow as PRs or requests, and are never done next to their work. destinal accepted this and offered to do the stamp, the seal step and the `MAP_JIT` refusal in phases 1 and 2.

## Builder prompts

Each prompt is self-contained and ready to paste into a fresh builder session. Each says what done means. None of them changes m27aot without destinal/netshadow agreeing first: those steps say so.

### Phase 0: prove universal and Intel apps run

> Anathema boots macOS 27.3 (26C62) on x86_64 PCs. Its system libraries are x86_64, from the x86_64 shared cache built in `tools/m27/r273/pipeline/gen_cache.py`. Goal: show whether third-party apps with an x86_64 slice run unmodified on the guest. On a 26C62 guest booted from main (QEMU is fine, see `tools/m27/r273/README.md`), install and open: Visual Studio Code (Intel download), Firefox (universal), VLC (universal), Rectangle (universal), one Sparkle-updated app, one app that uses Metal (the Metal device is hidden from UI processes for now, so note whether it falls back or fails) and one that uses a network extension or the sandbox. Copy them in with the guest's own tools, do not modify them. For each, record: opens yes or no, crash reports (`~/Library/Logs/DiagnosticReports`), missing-symbol errors from dyld, and whether the JIT works (VS Code: open the developer tools console). Also record what LaunchServices says when you open an arm64-only app (the VS Code Apple-silicon download). Write the results to `docs/design/arm64-app-translation-phase0.md` and open a PR. Do not change any code. Do not commit any app binaries.

### Phase 1a: m27aot on the guest (with destinal/netshadow)

> Read `docs/design/arm64-app-translation.md`. Goal: m27aot runs on the Anathema guest itself and translates one arm64-only app. destinal scheduled the Cranelift backend and its clang-free glue for right after beta1: use it if it has landed (check hub #builds). Only if it has not, and development cannot wait, build an x86_64-apple-darwin clang from LLVM 23.1.5 (our own build, same version the installer bundles) and use `m27aot --portable --sdkfree` as a development fallback that is not shipped. Build m27aot for `x86_64-apple-darwin`. Ship m27aot, the rt objects and (if needed) clang under `/Library/Anathema/Translation/bin` through the normal image build (`build_root.py`), never as Apple binaries. Done when, on a 26C62 guest, `m27aot` translates the Maccy 2 executable (built from source with `ARCHS=arm64` on a Mac) and its frameworks, and Maccy opens. Record translation time and peak memory. PR into main, test on QEMU.

### Phase 1b: m27aot stamp and bundle seal (destinal/netshadow's call)

> Read `docs/design/arm64-app-translation.md` and `tools/m27/aot/KNOWN-ISSUES.md` (D2). destinal/netshadow own m27aot and offered to do both of these, so ask in hub #builds first. (1) Behind a flag, write a deterministic `__ANATHEMA,__xlate` section before signing, with the fields listed under "Where translations live". Add `m27aot --stamp <file>` that prints it. (2) Add a separate seal step (`m27aot seal-bundle <app>`) that signs nested code inside-out and then writes `CodeResources`, so `SMAppService.register` stops returning -67056. Test: the companion app's `SMAppService.daemon` registration and Maccy's login item both succeed on a 26C62 guest. Existing m27aot tests must pass unchanged.

### Phase 1c: the translation daemon and stub

> Read `docs/design/arm64-app-translation.md`, sections "When translation happens", "What gets translated" and "Where translations live". Build `anathema-translated` in Rust as a root launchd daemon, plus the stand-in stub (x86_64, Swift or Rust, under 200 KB). The daemon watches `/Applications`, `/Users/*/Applications` and `/Users/*/Downloads` with FSEvents, finds arm64-only Mach-Os in new or changed `.app` bundles, swaps in the stub for the main executable within a second, moves originals to `/Library/Anathema/Translation/originals/<sha256>`, translates the launch set first and the rest after, records everything in `manifest.sqlite`, and replaces the stub when done. The stub talks to the daemon over a Unix socket, shows a native progress window ("Getting <App> ready for this Mac"), and `exec`s the translation with the original argv when ready. Before translating a quarantined app, verify the original's signature and notarization with the Security framework, record the result and team ID, and clear quarantine only after a pass. Unsigned or failing apps wait for the user. Retranslate when the stamp's m27aot version, rt stamp or OS build differs. Done: dragging Maccy 2 (arm64-only) into Applications on a 26C62 guest makes it open, both when opened right away (progress window) and after waiting. Undo restores the original byte for byte. Unit tests for the scanner and the manifest. PR into main.

### Phase 1d: companion app list

> Read `docs/design/arm64-app-translation.md`, section "What the user sees", and `docs/companion-app.md`. Add a "Translated apps" screen to the companion app that reads the daemon's manifest over its socket: icon, name, state with progress, size on disk, time taken, "translate again" and "undo". Post a notification when a new app is ready. Use the companion's existing report flow for failures (opt-in only). Words for users only, nothing like "arm64" or "x86_64" on screen. Follow Apple's HIG and the companion's existing style. Done when the screen works against the phase 1c daemon on a 26C62 guest, with screenshots in the PR.

### Phase 2: Electron and JIT refusal

> Read `docs/design/arm64-app-translation.md`, sections "JIT apps" and "Three test apps". With destinal/netshadow's agreement (ask in hub #builds), add to the m27aot runtime: `mmap` with `MAP_JIT` and `mprotect` adding `PROT_EXEC` to anonymous memory return `EPERM`, with one log line naming the program. Add a cross-image fast path so a translated image calling an export of another translated image binds straight to its lifted function. In `anathema-translated`, detect Electron apps (an `Electron Framework.framework`) and launch them with `--js-flags=--jitless`. Done when the arm64-only VS Code opens a folder, edits a file and runs its integrated terminal on a 26C62 guest, with startup time recorded against the Intel download.

### Phase 3: runtime miss handler (design first, destinal/netshadow lead)

> Read `docs/design/arm64-app-translation.md`, section "AOT, JIT or hybrid". Write a design (not code) for an in-process miss handler: when `aot_icall` reaches an arm64 address that is not a known function start, or code in a writable and executable region runs, lift it with m27aot's lifter and compile it with `cranelift-jit`, then patch the call site. Cover thread safety, write-invalidation of JIT pages, signals inside JIT code, and how much of m27aot's lifter must be linked into every translated program. This is destinal/netshadow's area: write it with them, in `docs/design/aot-miss-handler.md`.

## Credits and sources

The m27aot facts, measurements and the Cranelift prototype numbers are destinal and netshadow's (hub #775, #786, #829, and KNOWN-ISSUES.md from #170). The no-redistribution rule for translated output is theirs (hub #780).
