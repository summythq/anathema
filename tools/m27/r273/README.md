# 27.3 (26C5056a) root on debian

How the 27.3 root on debian was built (2026-12-06). Everything ran from the 27.3 host.

1. `exports273.sh OUT`: the export list (x86 cache + on-disk x86_64 Mach-O + Tahoe stand-ins + arm64e cache
   exports via `dyld_info -exports`, matching what the 27.2.1 list held). It became `m27/exports_all.txt`; the old
   one is `exports_all_26B131.txt`.
2. Cache: `../cache273.md` (patched main cache, 4 KiB sigs in `m27/fixpay273`).
3. `stream_root.sh`: `build_root.py` piped through zstd into debian `~/m27/r273/inst.img` at MiB 1, sha256 checked on
   both ends (28.2 GB raw; 574 stand-ins, 611 dropped, 465 weakened).
4. `build_overlay.py` + `build_signed.py` (154 re-signed stand-ins) + the patched cache + `private/var/m27fix/`
   (fixpay273) joined into `overlay2.tar`; `assemble.sh` places it and writes `inst_final.sh` (MAINMB=27445).
5. Target: `udif_disk.py m27blank_ro.dmg blank.raw 36507222016` then `qemu-img convert` to qcow2. Same blank, so
   the volume UUID stays EC448544-7214-4858-BDD5-5065010092B7 and the stick's boot-uuid is unchanged.
6. `INST=r273/inst.img ./run.sh inst i273 5400` (14 min untar), then `fix273-apply.sh` (replays fix2 5 7 21 37 39 56
   61 62 65 67 68 74 88 89 93 104 105; the 27.3 WindowServer and logind entitlements are identical to 27.2.1), then
   `fix273b-apply.sh` (merges dslocal users/groups from the recovery: the host can't read the template's dslocal).

Not booted yet: the stick needs the 27.3 kernel, kext collection and the ported loader/xmark patches.

## Stick parts (staged on debian `~/m27/r273/stick273/`)

- `xkernel`: the 27.3 KDK kernel unchanged (= the host's `/System/Library/Kernels/kernel`, sha256 1ca826ab…).
- `xkc.bin`: `~/aiyansclaude-work/kdk/xkc_273p.bin`, the same kcbuild line as `mkkc_ana.sh` with the kernel and the
  second KDK switched to `k_26C5056a`, overrides from `kdk/ext_ovr273/`, plus the IONDRV timing patch (2 hits). Same 58
  kexts with code as before. lifs, AppleGPUWrangler and AppleGraphicsDeviceControl were regenerated from 27.3 with
  the entitlement-import rename; CoreAnalyticsFamily, IOHIDFamily, IOGraphicsFamily and IOAcceleratorFamily2 are the
  Tahoe (25G342) copies, unchanged. kcbuild reports 3 unresolved AppleMobileFileIntegrity symbols (AMFI is codeless).
- Still needed from the kernel-port work: BOOTX64.EFI, xcp*.bin, xklog.bin and xmark.bin for 27.3.

## First boots (2026-12-06, debian, `stick_m27_273.img`)

The stick is debian `~/m27/stick_m27_273.img`, built from the kernel-port session's staged files
(`~/aiyansclaude-work/r273-stick/`) with the same xargs as before plus `anxcsrint=1`. The old `stick_m27.img` (27.2.1) is
left alone.
- b273a: the 27.3 kernel, ported loader and KC boot, the root mounts and launchd starts, then a panic:
  `init_featureflags[16] exited -- exit reason namespace 2 subcode 0x6` (the Tahoe stand-in aborts).
- `fix273c-apply.sh` wraps it like the 27.2.1 root did (runs `init_featureflags.tahoe`, logs, exits 0).
- b273b: no panic. `init_featureflags exited 134 (ignored)`, loginwindow starts, LFSMRegisterSessionAgent result 0,
  WindowServer owns the 1280x800 display (black, `shots/b273b.png`). The root still has only Tahoe stand-ins: the aot
  session's recompiled 27 Dock/Finder/SystemUIServer/WallpaperAgent swaps are not applied to this root yet.
- b273c: no diag data (the root had an old m27diag that only prints to serial). fix106 (latest m27diag + winlist) applied.
- b273d (diag): autologin works on 27.3, console=anathema, ~50 user agents incl. ControlCenter, but no
  Dock/Finder/SystemUIServer: UserAccountUpdater never exits (the 27.2.1 wall from fix93, more plugins now).
- `fix273e-apply.sh` moves every UAU plugin to `UAUPlugins.off` (blunt; bisect later).
- b273e (diag): Finder and SystemUIServer (Tahoe stand-ins) start, the cursor shows on a black 1280x800 screen
  (`shots/b273e_end.png`). No Dock: the Tahoe Dock needs the arm-only DynamicDesktop. Next: the aot swaps
  (recompiled 27 Dock, WallpaperAgent and DynamicDesktop closure) against this root.
- Root cause of the UAU hang (b273d's sample): CalendarMigrationUserAccountUpdaterPlugin -> ReminderKit
  `_postMigrationLocalAccountCleanup` -> sync NSXPC to remindd that never replies.
- `fix273f-apply.sh` puts every plugin back except CalendarMigration and ScreenTimeUAU. b273f: UAU exits, but
  loginwindow then sees MiniBuddyLaunch set and runs Setup instead of the desktop.
- `fix273g-apply.sh` also moves MiniLauncherPlugin aside (it sets MiniBuddyLaunch during UAU) and writes false again.
  b273g: "MiniBuddyLaunch pref is NOT set", ControlCenter, SystemUIServer and Finder up. Off now: CalendarMigration,
  MiniLauncherPlugin, ScreenTimeUAU (34 of 37 plugins run).
- `fix273h-apply.sh` (made with the aot session's `aot/make_swap.py`, plus a `mkdir /usr/local/aot`): swaps in the
  27.3 recompiled 27 Dock, Finder, SystemUIServer and WallpaperAgent (+ its 2 appexes) from `aot/work/all`; stand-ins
  kept as `*.tahoe-standin`. b273h: the recompiled Dock, Finder and SystemUIServer run, and Dock now gets and commits
  kSLSCoordinatedLoginNotification (never happened on 27.2.1). Screen still black: com.apple.wallpaper.agent
  crash-loops with SIGILL (34 exits).
- The SIGILL comes before the aot runtime's constructors (M27AOT_LOADONLY also gives rc=132, nothing reaches
  `/tmp/m27aot.log`, checked with the read-only `fix273r-apply.sh`), so it is dyld or a library initializer. All 62
  of its dylibs are in the 27.3 x86 cache. 27.2.1's aot38 failed the same way (LOAD FAIL rc=132).
- b273i (`fix273i-wtest.sh`, one-shot LaunchDaemon `m27.wtest.plist`): DYLD_PRINT_* gives no output at all.
- b273j (`fix273j-wtest.sh`): dlopen each of the 62 libraries in its own perl process to find the one that traps.
- b273j: all 62 libraries dlopen fine one by one; the agent dies right after libsystem_secinit's AppSandbox setup
  (secinitd answers, then a corpse). It has `com.apple.security.app-sandbox`; Dock does not. Same SIGILL loop as
  photolibraryd: the sandbox traps on this VM.
- `fix273k-apply.sh` + `strip_sandbox.sh`: the 3 wallpaper builds re-signed ad hoc without app-sandbox (plutil can't
  remove a dotted key, so it's done with plistlib). b273k: WallpaperAgent stays up (no SIGILL exits), Dock, Finder,
  SystemUIServer up, but still black: no WallpaperAgent window, Dock's only window is 0x0, Menubar window off.
- b273l (`fix273l-wtest.sh`): sample of WallpaperAgent after 75 s, its log, and the aot runtime log.
- b273l (sample): WallpaperAgent blocks in `-[NSApplication init]` -> `TCCAccessLaunchDisclosurePromptIfNeeded`, a sync
  xpc to the user tccd, which crash-loops with SIGILL (it calls sandbox_init itself; "FAIL: sandbox_init" path).
- `fix273m-apply.sh`: sandbox no-op cache patches (table in `../cache273.md`). b273m: photolibraryd now stays up,
  but the user tccd still dies with SIGILL, so it has another trap; WallpaperAgent still blocked on it.
- b273n (`fix273n-wtest.sh`): the user tccd's log, a run by hand, its crash report.
- b273n: run by hand, the user tccd still dies with SIGILL (rc=132) before printing anything, so it isn't
  the sandbox. Not root-caused yet.
- `fix273o-apply.sh`: `TCCAccessLaunchDisclosurePromptIfNeeded` -> ret (table in `../cache273.md`). b273o: the first
  real 27 UI on screen: a Keychain dialog (SecurityAgent) and "The disk you attached was not readable" alerts
  (UserNotificationCenter; the raw diag disk). WallpaperAgent gets past init, then keeps relaunching
  `com.apple.wallpaper.extension.aerials` (6 exits). Dock's only window is still 0x0, Menubar off.
- b273p (`fix273p-wtest.sh`): aerials exit reason, the wallpaper subsystem log, crash reports, the wallpaper store.
- b273p: WallpaperAgent launches every wallpaper extension (aerials, dynamic, image, macintosh, sonoma, sequoia, legacy;
  27's own x86 slices) and each one dies with SIGILL right after "initializing domain XPCService". An XPC service
  can't be run by hand ("An XPC Service cannot be run directly"), so exccatch can't spawn them directly.
- b273q (`../exccatch.c`): the user tccd traps at its own `ud2` after `_os_crash("failed to get base directory.")`:
  `[[self directoryManager] baseDirectory]` is nil for a non-system tccd (TCCDDirectoryManager gets its path from the
  container manager). The user containermanagerd exits 0 after ~250 ms, 66-84 times per boot (b273h/m/q).
- b273s (`fix273s-wtest.sh`): containermanagerd's log.
- b273s: the user containermanagerd fails "creating working directories" with EACCES (`~/Library/Containers` missing),
  then "EXITING AFTER REPLYING ... error=91 (DURING_STARTUP)": every client (the user tccd's base dir included) gets an
  error. `fix273t-apply.sh` logs who owns the home, chowns it to 501:20 and pre-creates the container roots.
- b273t: before the fix only `~/Library` and `~/Library/Preferences` were root-owned (made by fix273g's `defaults`
  run as root). After: containermanagerd no longer loops, the Keychain dialog is gone. Still: user tccd 30 exits,
  no wallpaper, and the recompiled Finder now loops (54) on an uncaught
  `-[__NSCFConstantString nodeIs:error:]: unrecognized selector` (aot-side binding bug, it gets further now).
- b273u (`fix273u-wtest.sh`): tccd under exccatch + wallpaper/tccd/containermanagerd error log.
- b273u: the next wall is kernel-side. containermanagerd now answers the user tccd with error 98 `NOT_CODESIGNED`
  (`_container_query_get_result_at_index: error = 3->(98)`), and the system tccd logs
  `SecTaskCopySigningIdentifier(): no signing identifier` for live processes (WindowServer, pid 116) and
  `Failed csops_audittoken()`. So csops gives no code signing identity for any process on this kernel (AMFI is
  codeless in the KC). Containers, TCC (per-user tccd base dir) and the wallpaper extensions (still SIGILL; aerials
  `restoreSelectedChoices` 4099) all key off that identity. Fix belongs in the kernel/xmark patches: keep the cs blob
  and identity registration working (csops CS_OPS_IDENTITY / CS_OPS_BLOB) while AMFI stays permissive; patching
  each daemon's identity check in userspace would only move the failure.
- b273v (kernel patch try 1 on `stick_m27_273cs.img`, plus `cs.pl`, which reads csops STATUS/IDENTITY from perl): every
  process has csflags 0x1 (CS_VALID) and IDENTITY fails with ENOENT. The four CS_VALID gates I nopped were the wrong ones.
- `../kpatch_csvalid.py` now patches the real gate: in csops_internal IDENTITY/TEAMID need a blob AND CS_SIGNED
  (0x20000000), which nothing sets without AMFI. `andl $0x20000000; je ENOENT` -> nop6 at 0xffffff80007fdd16. b273w.
- b273w: IDENTITY works for every process ('com.apple.WindowServer', 'com.apple.dock', 'com.apple.containermanagerd'),
  "no signing identifier" is gone (0). But containermanagerd still answers NOT_CODESIGNED (20) and the user tccd still
  hits "failed to get base directory" (8, same `ud2`). Status still says 0x1, so the check is on CS_SIGNED in the
  status flags (or on one of the other ops behind the same gate).
- kpatch try 3 (`../kpatch_csvalid.py`, b273x): the status op ORs in CS_SIGNED (the `jne` over the enforcement check
  becomes `jmp`, its `orl $0x1000` becomes `orl $0x20000000`), and the CS_SIGNED gates of three more ops are nopped
  (0x...7fe192 amfi query, 0x...7fe2f4 DER entitlements, 0x...7fe5c7 field 0xe0).
- b273x was not a real try-3 run: I copied the kernel to the stick's root (`::/xkernel`) and the loader reads
  `::/anathema/xkernel`, so it booted try 2 again (same results: status 0x1, NOTCS 24, BASEDIR 9). b273y has the
  kernel in the right place (sha1 8492fba9...).
- b273y (try 3 for real): `cs.pl` shows every process with flags 0x20000001 (CS_SIGNED | CS_VALID), identity works.
  The user session draws 27's own "disk not readable" dialogs (the raw diag disk), but the screen is still black:
  aerials still relaunches 6 times, the recompiled Finder still loops on `nodeIs:error:` (19 runs, aot side). The probe
  hung right after `cs.pl` (no `wt === done`, no tccd or log lines), so b273y says nothing about tccd/containermanagerd.
- `fix273w-wtest.sh` / `fix273w-apply.sh` (b273z): the same log probe without the exccatch tccd step, every step under
  a perl alarm, plus the aerials launchctl exit reason and crash reports.
- b273z (fix273w probe, finished this time): the user tccd stays up (the base-dir `ud2` is gone), so CS_SIGNED in the
  status fixed containers/TCC. What's left in its log is noise about dead pids. Every wallpaper extension (aerials,
  gradient, dynamic, image, macintosh, sonoma, sequoia, legacy) still dies with SIGILL a second after launch;
  aerials `restoreSelectedChoices` 4099 follows from that. All 11 sandboxed wallpaper appexes carry
  `com.apple.security.app-sandbox`, the libsystem_secinit trap fix273k removed from WallpaperAgent.
- `fix273x-apply.sh` (b273za): those 11 extensions, thinned to x86_64 from the host's 27.3 and re-signed by
  `strip_sandbox.sh`; originals kept as `X.sandboxed`.
- b273y (try-3 kernel really on the stick): csops status now says 0x20000001 (CS_SIGNED|CS_VALID). NOT_CODESIGNED 0,
  "no signing identifier" 0, "failed to get base directory" 0. The user tccd stays up, containermanagerd serves
  containers. Still no wallpaper. The probe hung: the tccd exccatch step never returns now that tccd lives, so
  fix273v's log step never ran.
- b273z (run by the other 27.3 session with its fix273w probe): the wallpaper aerials extension still SIGILLs right
  after spawn, then WallpaperAgent logs `restoreSelectedChoices` 4099. tccd still can't resolve some audit tokens
  (`proc_pidpath_audittoken() failed from PID[0]`, garbage pids), which is a separate issue.
- `../excwatch.c` + `fix273z-wtest.sh` (img fix273za): catch the extension's SIGILL in place (task_for_pid +
  task_set_exception_ports on any process whose path contains `.appex/Contents/MacOS/Wallpaper`). Handed to the
  other session to run.
- b273za (fix273x): dead end. No wallpaper SIGILLs, but only because the extensions never launch: ExtensionKit
  discovery refuses each one ("Extension is not entitled to run in the App Sandbox"). The sandbox was already a no-op
  (fix273m patches libsystem_secinit/libsystem_sandbox in the cache), so app-sandbox was never the extensions' trap.
- `fix273xb-apply.sh` (b273zb): undo fix273x (`X.sandboxed` back), then the other session's fix273za excwatch probe
  (`../excwatch.c`), which catches the extensions' SIGILL in place: rip, cache slide, bytes, backtrace.
- b273zb (fix273xb, excwatch): every wallpaper extension traps at the same `ud2`, libxpc `_xpc_objc_main+0xf2`
  (0x7ff807f9840e), called from ExtensionFoundation `_EXRunningExtension.resume` -> `xpc_main`. The service plist has
  `_SandboxProfile` + `_OmitSandboxParameters`, so libxpc asks `sandbox_check(getpid())` whether it's sandboxed, gets 0
  (no Sandbox policy) and aborts "XPC service requested sandbox, but ...". fix273m doesn't cover this check.
- `fix273wm` (rebuild session): the recompiled 27.3 WindowManager (the Tahoe stand-in SIGSEGVs, 57 exits). b273zc.
- `fix273y-apply.sh` (b273zd, on top of fix273wm): libxpc `jne` -> `jmp` over that trap (table in `../cache273.md`).
- b273zc (fix273wm): the recompiled WindowManager still SIGSEGVs (57 runs, 968 ms each against 399 for the stand-in).
  aot-side; the rebuild session's fix273wa excwatch probe catches it (b273ze).
- b273zd (fix273y): the wallpaper extensions run: 0 SIGILL, they answer WallpaperAgent's `provideSettingsViewModels`,
  the legacy one loads the screen saver modules. Screen still black with one "disk not readable" dialog. WallpaperAgent
  still loses its WindowManager connection (WMClientWindowManager "Connection interrupted"), so WindowManager is next.
  (The VM has no `xxd`, so fix273y's before/after check printed nothing; the cache size is right, 920780800. The
  script uses `od` now.)
- b273ze (fix273wa, rebuild session's excwatch on WindowManager): the recompiled WindowManager faults in SkyLight
  `display_get_timing_common+0x53` (0x7ff805bf8981, `movupd %xmm0,(%rbx)` with rbx=0), called through
  `SLSDisplayGetTiming+0x10`. That function returns a >=0x40 byte struct by value: x86_64 passes the result buffer in
  rdi, arm64 in x8. The aot call bridge doesn't move x8 to rdi for this import, so the result pointer is NULL.
  aot-side sret bug (callers in the binary at 0x101bc8c06 / 0x101bc20f3, i.e. rip - load 0x100a65000 + 0x100000000);
  likely the same for every struct-returning SkyLight/CoreGraphics import the recompiled binaries call.
- aot sret fix (in the xboot-m27 checkout, branch m27-aot, NOT committed: that tree already has the recompiler
  owner's uncommitted work, sret_call included): `sret_call` in `tools/m27/aot/src/lift.rs` now also shifts x8 into
  the hidden first argument for plain C imports that `classify()` leaves `Kind::Generic` (new
  `bridge::is_generic`, Swift `$s`/`$S`/`swift_` names excluded since swiftcc keeps x8 -> rax). `M27AOT_SRET_LOG=1`
  lists the shifted sites. cargo test 6/6, cxx_sret_test matches. WindowManager: 5 sites (3 SLSDisplayGetTiming,
  SLEventGetLocalToDesktopTransform, CGSSpaceGetTransform). Rebuilt to `aot/work/sret/WindowManager.x86`.
- b273zf (fix273wb = that WindowManager, run by qb273a.sh): WindowManager.agent 0 exits (was 57), and it owns a new
  1280x800 desktop-layer window "WindowManager | Wallpaper". The screen goes from black to white: the wallpaper
  window exists, its content isn't drawn yet.
- Rebuilt with the sret fix into `aot/work/sret/` (WallpaperAgent, its 2 appexes, Dock, SystemUIServer; entitlements
  identical to `work/all`). Only Dock has C-import sret sites (18: SLSDisplayGetTiming 8, CAColorMatrixConcat 6,
  SLEventGetLocalToDesktopTransform 2, CGSSpaceGetTransform 2).
- b273zg (fix273wc: sret-fixed Dock + excwatch on WallpaperAgent, run by qb273b.sh): WindowManager still up with its
  Wallpaper window; Dock window still 0x0. The recompiled WallpaperAgent (work/all build, no sret sites) SIGSEGVs
  (15 runs) in a Swift concurrency job: `swift_unknownObjectRetain+0x22` (`and rax,[rdi]`, rdi = 0x155799fe garbage
  object) <- `swift_cvw_initWithCopy+0xbb` <- recompiled `_U_1001c879c+0x86` <- runtime <- `_U_1001b8398` <-
  `_U_1001b71ec+0x2ab0` <- ... <- `_U_1001c8760` <- `swift::runJobInEstablishedExecutorContext`. A value-witness copy
  of a garbage existential/object: aot Swift async ABI side (arm pcs are the `_U_` names), not a root fix.
- WallpaperAgent SIGSEGV root cause (diagnosis agent, reproduced): the WallpaperAgent on the root was a stale build
  (aot38r payload, Dec 6 03:29, frames resolve there, not against work/all). It predates the `SWIFT_BOOL` /
  `Kind::RetExt` bridge (uncommitted in the m27-aot tree, `src/bridge.rs` ~251-311): x86 `swift_dynamicCast` sets
  only `al`, the arm caller (`for case let url as URL in enumerator`) does `eor w1, w0, #1` and passes w1 as
  `storeEnumTagSinglePayload`'s whichCase, so garbage upper bits become an enum tag; x86 stores empty case i as 2*i,
  hence the "object" 2*(0x0AABCD00-1) = 0x155799fe that `swift_cvw_initWithCopy` retains. Every aot payload under
  ~/aiyansclaude-work/m27 built before ~10:00 Dec 6 is stale the same way.
- fix273wd (b273zh, qb273c.sh): the fresh work/sret builds (sret + RetExt) of WallpaperAgent + its 2 appexes,
  SystemUIServer and Finder, plus the WallpaperAgent excwatch probe. Note these builds keep app-sandbox in
  WallpaperAgent's entitlements (fix273k had stripped it from the old one); the fix273m/fix273y cache patches should
  cover that now.
- b273zh (fix273wd): the fresh WallpaperAgent stays up (0 exits, excwatch caught nothing), so the stale-build
  diagnosis holds. WindowManager up with its Wallpaper window, screen white again. WallpaperAgent now gets
  `WallpaperExtensionError (3)` from makeWallpaper / view model queries and NSCocoaErrorDomain 4099 (XPC connection
  invalid) from the aerials extension (restoreSelectedChoices, Acquire Wallpaper, snapshot), and no wallpaper
  extension shows up in launchd's exit counts. Finder still loops (57). b273zi (fix273we) logs all wallpaper +
  extensionkit messages to see whether the extensions launch at all with this WallpaperAgent (it keeps app-sandbox).
- b273zi/zj (fix273we/wf probes): with the fresh WallpaperAgent the extensions do launch; aerials builds its
  AVPlayer for `/System/Library/Wallpapers/.default/Golden Gate.mov` and answers `acquire`, but 1 frame enqueued /
  0 displayed (timebase rate 0; no GPU) and every aerial asset download times out (no network). The VM's
  Store/Index.plist has `Provider "default"` (empty config) = that aerial.
- fix273wg (b273zk): Index.plist -> `com.apple.wallpaper.extension.image` + Files [{relative: Solid Colors/Electric
  Blue.png}] with config {type: imageFile}: WallpaperAgent picks the image extension but its decode fails, 4865
  (value not found). Also my mkdir left `com.apple.wallpaper` root-owned (it didn't exist on disk).
- fix273wh (b273zl): the full imageFile config, made with PropertyListEncoder (`wallpaper/imagefile_cfg.swift`):
  type, dateAdded, originalURL, originalURLBookmarkData, copyURL, cloneURL, originatingBundle{Identifier,Name}
  (keys from WallpaperTypes' strings), plus chown of `com.apple.wallpaper`.
- b273zm/zn (fix273wi/wj): the image extension doesn't crash; its `acquire` throws NSCocoaErrorDomain 4865 "The
  data couldn't be read because it is missing" (Enable-Private-Data on gives no key). Cause: with a non-empty
  `Files`, WallpaperImageExtension decodes `Configuration` as `WallpaperImageCore.ImageWallpaperConfiguration`
  {placement: Int32 (FillScreen 4, Centered 3, Tile 2), backgroundColor: {components: [Double], colorSpace: Data
  (bplist of CGColorSpaceCopyPropertyList)}}, no `type` key -> keyNotFound 'placement'. With `Files = []` it decodes
  WallpaperTypes `ImageChoiceConfiguration` {type, url:{relative}} instead. Solid color, no file: provider
  `com.apple.wallpaper.extension.gradient`, `{type: systemColor, systemColor: {electricBlue: {}}}`. fix273wn uses
  the ImageWallpaperConfiguration blob (decodes with Apple's own types on the host).
- Finder `-[__NSCFConstantString nodeIs:error:]` root cause (aot runtime, rt/aot_abi.c): a lifted->lifted objc send
  of a method returning a small C++ class by value (TFENode, TString, shared_ptr: non-trivial copy ctor, so arm
  returns it through x8 even at 8 bytes) went P_TYPED through x86 objc_msgSend; aot_enter_typed_c gave the callee a
  scratch x8 and read x0, so the caller's [sp] slot stayed stale (an empty constant CFString). Fix: in
  aot_msgsend P_TYPED, if class_getMethodImplementation gives this image's own typed stub (`lea r11,[rip+TE]; jmp
  aot_enter_typed`), call the lifted function directly with the arm state. Second bug in the same path: an HFA
  return > 16 bytes (CGRect) from a lifted method called by x86 code was never copied into the sret buffer.
  Also tightened sret_call (lift.rs): stop at Bcond/Cbz/Tbz, never shift operator new/delete, __tlv_bootstrap or
  strlen, and accept `mov x8, reg` only for C++ imports. (Uncommitted in the xboot-m27 m27-aot tree.)
- b273zo (fix273wk, Finder + WindowManager rebuilt): nodeIs exception gone; one Finder reaches SignalReady, later
  ones still exit (54/boot) after `assertion failed: libxpc.dylib + 97151` (in launch_extension_check_in_live_4UIKit).
- b273zp (fix273wl, Dock + SystemUIServer + WallpaperAgent rebuilt with the runtime fixes): first 27 desktop.
  The Dock bar draws (window 0x0 -> 1280x800, the CGRect fix), and the Golden Gate wallpaper shows. Menubar window
  still offscreen (y=-30). Dock icon requests each block 50-70 s (iconservices store missing).
- b273zq (fix273wn): with the ImageWallpaperConfiguration blob the image extension's acquire succeeds and the
  Electric Blue wallpaper draws under the Dock. Finder's remaining exit (excwatch): SIGABRT in libdyld
  `__tlv_bootstrap_error`, on the Apple Event thread. Lifted code did `ldr x8,[desc]; blraaz x8` on a TLV
  descriptor and the bridge called the static bind target `__tlv_bootstrap` (which only aborts on dyld4) instead
  of the thunk dyld wrote into the descriptor. aot fix: bridge Kind::Tlv -> rt `aot_tlv` calls `*desc(desc)`
  (arm `__thread` test under rosetta matches native). Uncommitted in the m27-aot tree.
- b273zr (fix273wo, Finder with the TLV fix): Finder stays up (1 pid, 0 exits vs 54), owns its desktop window and
  menu windows. b273zs (fix273wp): Finder becomes frontmost and ControlCenter creates its .menuBar client, but the
  WindowServer Menubar window stays at y=-30 (y=0 on a host Mac). b273zt (fix273wq) checks menubar autohide via
  SLSGetMenuBarAutohideEnabled as the console user and turns it off.
- b273zu..b273zz (fix273wt..ww): the menubar stays hidden because 27.x turns on the MenuBarQFA feature, so
  WindowServer reveals the Menubar window only once MenuBarAgent registers (entitlement
  com.apple.private.skylight.menubaragent) and publishes bars. MenuBarAgent is arm64e-only on the host and was
  among the dropped executables (fix273wu found no binary to swap); fix273wv adds it recompiled. It then
  SIGSEGVs at startup. excwatch (fix273ww) traced it to an indirect `blr` to an x86 C function that returns a
  struct through `add x8, sp, #..`. aot fix: lift.rs `sret_indirect` (x8 set from sp/fp just before the blr) calls
  rt `aot_icall_sret`, which shifts x0..x6 up and passes x8 as the x86 hidden result pointer, except for Swift
  callees (dladdr name), which keep the indirect result in rax.
- b2740a (fix273wx): MenuBarAgent gets past that and dies in QuartzCore `CAContentIntersectorGetTopLevelRect`,
  which it gets by dlsym and calls through a pointer. On arm a CGRect comes back in d0..d3; on x86 the caller
  passes a hidden sret pointer in rdi. aot fix: the bridge emits a table of every known C signature (CSIGS +
  csig_db, `aot_icsig_names`/`aot_icsig_cc`), and `aot_icall`/`aot_icall_sret` look an external target up by its
  dladdr name (one dladdr per target, cached) and marshal it with `aot_call_csig`. Added
  CAContentIntersectorGetTopLevelRect `R^v` and CAContentIntersectorIntersectsLayer `C^vR^vf`.
- b2740b..f, hi-res and lock screen. `run.sh` takes `VGA=...`, and with `-device VGA,xres=2560,yres=1600,vgamem_mb=64,
  edid=on` OVMF 2025.02 sets a 2560x1600 GOP mode, which macOS keeps. fix273wy restores the Golden Gate Index.plist
  and turns autologin off. Typing the password into loginwindow (monitor sendkey) hangs the login, so desktop
  shots need autologin (fix273xa/xc turn it back on). The lock screen wallpaper is LoginUIKit reading
  `/var/db/Wallpapers/<user GeneratedUID>/Wallpaper.png` + `Metadata.plist`. In a real install wallpaperexportd
  writes these; in the VM nothing does, so the login screen falls back to a grey gradient. fix273xb copies the
  Golden Gate default still with a Metadata.plist carrying `BuildVersion` 26C5056a and `ImageFormatVersion` 1,
  and the lock screen draws it. fix273wz's copy from a 26A5388g cache had neither and was ignored; which of the
  two keys matters is untested. The debian host hard-rebooted once during b2740b, with nothing in the journal.
- b2740e (fix273xa, MenuBarAgent with the csig lookup): next crash is in its own Swift `@objc setTransform:` thunk.
  A lifted->lifted objc send of an untyped-stub IMP went through call_typed and aot_enter, so the CATransform3D
  that arm passes by reference in x2 arrived as NULL. aot fix: aot_msgsend calls any IMP of this image
  (arm entry, typed stub or plain stub) directly with the arm state, for every plan kind. It also saves
  x0..x8/v0..v7 across class_getMethodImplementation, which can run +initialize/+resolveInstanceMethod: lifted
  code on the same cpu_t. fix273xc carries that build. The aot changes are uncommitted in the m27-aot tree.

## Native-boot prep, partition installs, activation (2026-12-09)

- SATA in RAID mode: many PC firmwares leave the Intel SATA controller in RAID mode (class 0x0104, e.g. 8086:2822 on
  the debian box). AppleAHCIPort matches only class 0x0106, so no disk appears. `pipeline/gen_ahci_override.py` adds an
  `IntelRAIDModeAHCI` personality (GenericAHCI matched by 0x2822/0x2826/0x282a); 70-stick.sh and 70-stick-portable.sh
  build it in. Checked in QEMU with the stick on an AHCI disk.
- Partition installs: `install-to-disk.sh diskNsM` erases only that partition; the EFI partition right before it
  (not the stick's ESP, at least as big) becomes the target ESP. The stick and the install can share one disk.
  Target partitions should have a plain data type (0700): the APFS driver claims an empty Apple_APFS-typed partition
  and diskutil refuses to erase or reuse it. A container from an earlier install is deleted first (deleteContainer
  with a name, which keeps the partition). The copy drops M27Installer.app and its saved state, since loginwindow
  reopened it. Checked in QEMU on an overlay of a real disk layout: 51 min, boots to the desktop from its own ESP.
- Blank menu bar, first layer: a UserNotificationCenter alert ("disk not readable", from the diag disk or a Linux
  partition) takes an SLSecureCursorAssertion while front. WindowServer then denies every self-activation ("CPS:
  Denying X the right to be in front because cursor securing is active", never seen on a real Mac), and only a front
  change clears it. fix273cs (gen_cache.py, SkyLight XSecureCursorPositionTakeAssertion always refused) removes the
  denials: apps become frontmost with keyboard focus. Second layer, open: the front app idles in its event loop and
  never gets the activation event or input, so the bar still doesn't draw.
- SMP: with the 1baa6de loader (msr 0x35 patches skipped on Intel) and xmark-273.bin keeping cpuid HTT, the installed
  system boots to the desktop at 2 and 4 cores in QEMU/KVM on a Haswell host (every AP TSC-synced). The stick default
  stays cpus=1 until real hardware and AMD are tested.

## Full menu bar (2026-12-10)

Five layers kept the 27.3 menu bar blank or partial. All are in the pipeline and the stick fix pass:

- fix273cs (`gen_cache.py`): a UserNotificationCenter alert takes SkyLight's secure cursor assertion, and WindowServer
  then denies every app activation. `XSecureCursorPositionTakeAssertion` now always refuses.
- fix273mb (`guest/apply.sh`): with MenuBarQFA on, WindowServer waits for MenuBarAgent's bar, which never draws. The
  FeatureFlags override turns MenuBarQFA and LiveActivitiesQFA off, so apps' own menu bars draw.
- fix273ksa: Keyboard Setup Assistant comes up for any keyboard it can't identify (nearly all PC keyboards) and takes
  the front without activating. The app is renamed `.disabled-by-anathema`.
- fix273cc (`gen_standin_fixes.py`, `tools/m27/fixes/fix273cc-remap.py`): the Tahoe ControlCenter stand-in binds 5
  imports 27.3 dropped weakly to NULL and crash-loops. They are remapped to surviving symbols.
- fix273sa: siriactionsd exits 1 when its sandbox self-check fails (always, here) and ControlCenter's main thread
  blocks forever on a synchronous VoiceShortcutClient call to it while building its main menu, so no clock or Control
  Center item. It is disabled for uid 501 in `disabled.501.plist`.

If the right side of the bar is empty again, `sample` ControlCenter and look for a synchronous XPC wait.

## Crash-looping daemons and Finder windows (2026-12-10)

A sweep of `launchctl print system` and `gui/501` for jobs with a bad last exit found Tahoe stand-ins that call API
27.3 removed. Exit 78 (EX_CONFIG, missing hardware) is expected and left alone.

- Patched in `gen_standin_fixes.py` (scripts in `tools/m27/fixes/`):
  - nsurlsessiond: 5 removed NSURLSessionConfiguration selectors become nil sends (`fix273sel.py nil`).
  - parsecd: `DeviceContextUtil.deviceCountryCode()` remapped to the `countryCode` getter (`fix273remap.py`).
  - rapportd: its `companionLinkActivateClient:completion:` reply has 27.3's 3-argument shape (`fix273rp.py`).
- Disabled, since they need an Apple Account, push or iCloud, or only follow up on blocked updates:
  - identityservicesd, imagent, findmylocateagent, searchpartyuseragent, SoftwareUpdateNotificationManager,
    AirPlayUIAgent and sirittsd (uid 501).
  - modelmanagerd (system).
- Left alone: endpointsecurityd restarts every 31 s because there is no EndpointSecurity kext. Nothing depends on it.

Finder crashed on Cmd+N, Cmd+F and the Computer window. Both causes were m27aot bugs:

- NodeCreateNewNodeQuery and NodeCreateSemanticNodeQuery take a NodeClientContext by value, which needs a typed
  signature in `bridge.rs`.
- `aot_call_vaint` cut nil-terminated variadic lists after ~24 items.

Step 40 recompiles from the build Mac's own /System, now 26C60. Those builds run on the 26C5056a userspace.

Still open:
- Spotlight has no UI. The 27.3 panel lives in the arm64e-only `Siri AI.app`.
- `say` writes silence. dasd blocks on `com.apple.OSIntelligence.charging`, and the speech AUSP plugins fail their
  PlugInKit sandbox check.

## First native boots (2026-12-10, Dell OptiPlex 9020, i5-4570, 16 GB, AMI UEFI)

Booted from the internal-disk stick partition with `BootNext`. What the loader report and the kernel log
(`\anathema\report.txt`, `kernel-prev.log` on the ESP) showed:

- xboot froze after "command line:" because it read AMD-only MSRs on Intel. Fixed in ba6ea55.
- The kernel then ran for 32 s and panicked with `pmap_recycle_page: page 0x3f5b79000 is referenced`, from
  `vm_free_delayed_pages`. Pages above pnum 0x200000 (8 GB) are freed late, and one near the top of RAM was
  already mapped. Cause: xboot passed the whole exit_boot_services buffer, and AMI firmware leaves stale descriptors in its unused tail
  (41 GB seen on a 16 GB machine). Fixed in 6abb674.
- **Native try 4 reached the desktop (2026-12-10).** Fixes in play: the memory map fix (6abb674), the USB handoff (8e4d532) and
  the watchdog loader (2753362). The OptiPlex 9020 shows the 27.3 desktop with the menu bar, the Dock and the installer app's
  checklist warning. The first real PC to boot 27.3 to the desktop. The watchdog (600 s) did not reset the machine: the firmware
  probably locks the TCO. Check boot.log for the "watchdog:" lines.
- `xpatch-amd` must stay on this Intel CPU. Without it the kernel stopped before the first CMOS marker.
- Hardware, as seen by that boot:
  - SATA in RAID mode (8086:2822): the AppleAHCIPort override works. All ports came up and the stick volume mounted.
  - xHCI (8086:8c31): IOConfigThread spun for ~25 s at boot (scheduler fail-safe), and "ports limit reached, not
    creating the remaining 6 ports".
  - Ethernet I217-LM (8086:153a): no Apple driver, so no network.
  - HD 4600 (8086:0412): no Haswell graphics driver in 27.x. The boot framebuffer is used (console drew at 1.48 s).
  - HDA (8086:8c20): published as HDEF, no codec driver expected.
- The CMOS trail only covers the first hooks. After a reset, read the ESP's report.txt: the loader saves the
  previous kernel log, which survives a warm reset and was intact even after Debian had booted in between.
