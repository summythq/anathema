# macOS 27 userspace on the 27 kernel: handoff

## 2026-12-06: loader kernel patches ported to the 27.3 kernel (26C5056a)

Every fixed kernel address in the loader was for 27.2.1 (26B131). 27.3 grew `__TEXT` by 0xb000 and moved most code
and data, but the functions themselves are nearly the same (each patch site sits at the same offset inside the
same function, bytes identical except rip-relative and call fields). Ported by symbol + offset from the two KDK
kernels, then every site was checked by symbolized disassembly:

- `patches.rs`: all 52 patches apply on the 27.3 kernel (they all applied on 27.2.1 too), all PA constants, the
  `gIOPlatformUUIDAndSerialDone` byte in `main.rs` (0x10536e0) and `AMFI_GLOBAL_PA` (0x1180828).
- **The caves moved.** Nothing at 0xc42700-0xc43000 or 0xb2dc00 is padding in 27.3 any more (real code and data
  live there; loading the old stubs there would corrupt the kernel). The tail padding page moved up by 0xb000:
  early vm stub 0xc4d700, pv repair code 0xc4d800, AMFI constraint-match cave 0xc4d900, xcp 0xc4da00, amd cave
  0xc4dc00, xcp2 0xc4dc40 (free run 0xc4d19a-0xc4e000). The marker caves (old 0xb2d800-0xb2dc6c) sit in the same
  zero gaps between the `dis_op*` tables, now 0xb366e0-0xb36b4c. All checked zero in the 27.3 kernel.
- `xcp.bin`, `xcp2.bin`, `xcp3.bin` rebuilt with `tools/mkxcp.sh` from the ported `commpage_*.c` / `loadkexts.c`
  (the old source rebuilds byte for byte into the 27.2.1 stick copies; the committed xcp3.bin was an older 405 byte
  build, the new one is the full 1103 byte one with the sandbox stand-in).
- `tools/m27/debian/xmark-port.py OLD NEW IN OUT --drop 102550` moves an xmark.bin by symbol (sites, expected bytes,
  caves, the call copies and jumps back); `xmark-add-amficm.py` has the 27.3 numbers. `xmark-273.bin` is the 27.2.1
  stick blob run through both: 33 marker entries (the __HIB #GP one stays dropped) plus the AMFI cave = 34. Put it on
  a 27.3 stick as `/anathema/xmark.bin`. Do not leave a 27.2.1 xmark.bin on a 27.3 stick: every site but one fails the
  byte check and is skipped (so no AMFI cave and no libxpc fix), and the one that still matches is the __HIB #GP
  trampoline at 0x102550, whose cave would have been written over live kernel data at 0xb2dc00 (checked). The loader
  now also refuses to write a marker cave that is not all zero (`xmark: skipped site ... cave ... is not empty`), so
  that entry is skipped instead of corrupting the kernel. Run in QEMU with the stale 27.2.1 blob on the 27.3 stick:
  all 34 entries are skipped (33 "bytes differ", 0x102550 "cave 0xb2dc00 is not empty") and the kernel still boots
  to "Still waiting for root device". Before, any skipped marker site powered the VM off right after "loadkexts hook
  installed": the log line used `alloc::format!`, and allocating after ExitBootServices panics (uefi's panic handler
  then shuts down). The two skip lines now print through `com1_hex`, which does not allocate.
- Struct layouts were checked where the stubs depend on them: `vmmap_sealed` is still at bit 0x5d5 of struct vm_map
  (`m[0xba]`, read by vm_fault as `0xb8(map) & 0x600000`), mac_policy_conf/ops (`+0x3a8` syscall) and sysctl_oid
  are unchanged, and the callee signatures the stubs use are unchanged. Other vm_map fields below 0xb4 moved by +8.
- Also moved: `tools/xrun*.sh` and `crates/anathema-test/src/qemu.rs` read `debug_buf_base/ptr` (now
  0xffffff8000e9ab48/50). `debian/trip-xkernel.py` now reads the `__HIB` file offset from the kernel (it was
  hardcoded to the 27.2.1 one, 0xff3000 in 27.3). `tools/m27/kmap.py OLD NEW ADDR... [--bytes N]` maps any other
  address by symbol and offset and says when the mapping is not safe (static functions without a symbol, data
  addresses); mapping blindly gave the wrong cpuid family address and a wrong spot for the posix_spawn site.
- `debian/ebx.py` and `debian/lmstep.py` (gdb breakpoints in load_machfile and the exec EBADARCH exits) are ported
  too. The exec sites are in unnamed static functions (`kmap.py` flags them), so they were found by matching the
  instruction bytes around them in both kernels (each pattern matches exactly once) and the bytes at the new
  addresses are identical to the old ones.
- `tools/m27/kwin.py OLD NEW --patches OLD_patches.rs NEW_patches.rs` compares the code around every patch site in the
  two kernels (40 instructions each way, rip displacements and branch targets blanked): 48 of 52 are identical, the
  rest are two assert line numbers far from the site, padding after a function, and the mach header. The helper
  functions the stubs call (`mac_policy_register`, `sysctl_register_oid`, `sysctl_handle_string`, `vm_map_exec`,
  `mac_policy_unregister`) have identical bodies in both kernels, so the struct offsets the stubs write
  (mac_policy_conf, sysctl_oid) did not move.
- **Booted in QEMU (macOS host, TCG): the ported loader and the 27.3 kernel get to "Still waiting for root device".**
  `tools/m27/mkesp_mac.sh OUT.img BOOTX64.EFI KERNEL XKC XCP XCP2 XCP3 XMARK [XARGS]` builds the stick image with
  hdiutil, `WAIT=150 tools/xrun_esp.sh OUT.img` boots it (q35, Haswell, 1 cpu, 2 GB, no root disk). Inputs: the loader
  built for x86_64-unknown-uefi from this tree, the KDK 27.3 `kernel` as xkernel, `kdk/xkc_273p.bin` as xkc.bin,
  the xcp*.bin assets and `xmark-273.bin` as xmark.bin. The loader log shows every stub installed (kext block, tsc
  ratio, both commpage map stubs, commpage enter + fixed locator hooks, loadkexts hook, 34 early markers) and 23
  "patched" lines, no "skipped", "differ" or "not installed". The kernel prints its 27.3 banner, starts the kexts
  (apfs, the fs compression kexts, IOSurface, AnathemaAccel, which attaches to IONDRVFramebuffer) and waits for a
  root. With `QCPU=EPYC-Rome` and `anxcsrint=1` in xargs.txt the AMD and csr internal sets apply too ("amd cpuid
  spoofed to haswell", every `amd_vanilla` patch) and it gets to the same place. The one skip there,
  "cpuid_set_cpufamily: force PENRYN", is expected: the spoof has already rewritten that site (same as on 27.2.1).
  The ported `debug_buf` addresses work: a panic read them back.
  Not covered: a root disk, userland, real hardware.
  Booting with an empty xkc.bin panics in `generatePlatformUUID` (null deref at `g_crypto_funcs`+0x28, nothing has
  started corecrypto yet): the patch that calls it before IOKit matching needs a kext collection that has corecrypto.
  The 27.3 stick files are staged in `~/aiyansclaude-work/r273-stick/` (BOOTX64.EFI, xkernel, xkc.bin, xcp*.bin,
  xmark.bin). `xklog.bin` is not read by this loader, nothing needs it.
- `crates/anathema-xboot/tests/patches_vs_kernel.rs` runs the patch tables the way the loader does (loader order,
  csr internal after the AMFI stand-in, AMD set, no-kext set), checks the hook sites and the stub and marker caves
  against a kernel: `ANATHEMA_KERNEL=<kdk kernel> ANATHEMA_XMARK=tools/m27/debian/xmark-273.bin cargo test -p
  anathema-xboot --test patches_vs_kernel`. Without the variables it skips, so plain `cargo test` stays offline.
  It passes on 27.3 and fails on 27.2.1 (the tables are 27.3's now). Start a kernel bump by running it.
- **The setup tool's pin moved to 27.3.** `crates/anathema-media/src/kdk/pin.rs`: `KDK_27` is 26C5056a (dortania
  release, 1_258_924_518 bytes, the url answers 200 with that length, sha256 4eabf294... from the local dmg) and the
  pinned kernel is the 27.3 one (sha256 1ca826ab..., UUID 25A80498-96C2-3F44-993F-060B5B3734D6). Before, setup would
  have built a 27.2.1 stick that the 27.3 patch tables skip entirely. The tests that assert the pin follow it, and
  `kexts_xcp3_starts_are_linked` now expects lifs too: the committed xcp3.bin was a stale 405 byte build, the
  rebuilt one (from `tools/loadkexts.c`, which loads lifs) is 1103 bytes. Checked end to end: setup's own
  `prepare_with` run on the local KDKs (kernel sha + UUID verified, 69 kexts linked, 3 unresolved AMFI symbols as
  the stand-in expects) gives a 21147608 byte xkernel and a 9822272 byte xkc.bin, and a stick of just those, the
  loader and xcp1-3 (no xmark) boots in QEMU to "Still waiting for root device" with every hook installed.
- Not ported: `debian/fbtrace*.py` (kext block addresses, not kernel), and the historical diag scripts
  (`diagboot*.sh`, `q171.sh`, `gdbtrace.py`, `fix94-apply.sh`: dblmap+0xa2dc00 and the 0xc42900 cave are 27.2.1 boot
  history, nothing to run on 27.3). Nothing was booted: this is static
  verification only (52 of 52 loader patches apply in a byte level simulation of the loader on the 27.3 kernel,
  caves and hook sites checked, xmark and xcp stubs disassembled and compared symbol by symbol).

## 2026-12-05: after login, and the user #GP hang (read this first)

Login works with autologin (fix89, kcpassword; test password not committed). launchd, loginwindow, logind,
diskarbitrationd and the other arm-only executables are still Tahoe stand-ins. Boots boot175-185 plus the aot
session's aot7-aot8c on debian.

1. **First wall after login: loginwindow waits on UserAccountUpdater (workaround, fix93).** loginwindow only demands
   Dock/Finder/SystemUIServer after UAU exits, and UAU hung in the ScreenTimeUAU plugin (ScreenTimeUAUTool).
   fix93 moves `ScreenTimeUAU.bundle` to `/System/Library/CoreServices/UAUPlugins.off/`. Dock then starts; the
   arm-only 27 Dock is the aot session's recompiled one (branch m27-aot), and it now crashes in a Swift/MobileGestalt
   call (see 3).
2. **Every user #GP hung the VM (fixed: stick `xmark.bin`).** Not a kernel bug. `/anathema/xmark.bin` (early-boot
   marker hooks from the real-hardware bring-up; no generator in the repo) had an entry patching the #GP trampoline
   at __HIB 0x102550 with `jmp rel32` to a marker cave at 0xb2dc00. Trampolines run from the dblmap alias, so the
   jump landed at dblmap+0xa2dc00 (unmapped): #PF on IST1 with user GS, recursive fault, hang. Found with the tripwire
   kernel (`debian/trip-xkernel.py`, halts when a trampoline is entered with user GS) and a gdbstub single-step
   (`debian/diagboot3.sh` + `debian/gdbtrace.py`), which showed runtime bytes `e9 ab b6 a2 00` at the trampoline.
   `debian/xmark-drop.py IN OUT 102550` removes it; the debian sticks carried the 33-entry blob until item 5 added one entry (original kept
   as `~/m27/xmark-orig.bin` on debian). aot8c confirms: Dock gets SIGSEGV and the system keeps running. The same
   blob would hang rift's PC on the first user #GP, so use the fixed one there too.
3. **Dock crash (aot side).** SIGSEGV in libMobileGestalt `MGIsDeviceOneOfType` (`movdqu (%rbx)` with
   rbx=0x7ffffffffff8), called from the recompiled Dock's "simulated control accent color" path. MGIsDeviceOneOfType
   is variadic, so the likely cause is arm64 (stack) vs x86_64 (register) vararg marshalling in the aot import thunk.
4. **Zero-fill is fine.** bsstest/bsstest2 (fix95/fix98: exe and dylib, 256 KiB bss, with __LINKEDIT or a 1 MiB r-x
   segment after __DATA) read 0 nonzero bss bytes. The kernel's load_segment maps round(fileoff+filesize) from the
   file and zero-fills the rest. Dock6's bss junk came from its own layout; the aot linker now pads (Dock7+).

5. **libxpc LWCR assert (fixed: stick `xmark.bin` cave).** 27's libxpc (`amfi_launch_constraint_matches_process`,
   behind `XPCPeerRequirement` / `xpc_peer_requirement_*`) calls `__mac_syscall("AMFI", 0x66)` and asserts that the
   return value agrees with `result.error_code`. There is no AMFI MAC policy (stand-in; m1guelkx's nub also skips
   it), so the syscall returned ENOPOLICY and left the zeroed result (= match): the assert killed the aot Dock and
   would kill anything that builds a peer requirement. `debian/xmark-add-amficm.py` (source `amfi-cm-cave.s`) adds
   a cave at 0xc42900 hooked at `__mac_syscall`'s exit: for ENOPOLICY + "AMFI" + call 0x66 it writes
   error_code 0 and returns 0, so every launch constraint matches (nothing is enforced, like the rest of the
   stand-in). Do not put caves at 0xc42700/0xc42800: the loader's own early vm stubs live there (boot186 panicked
   at 0.1 s). boot188: `fixes/fix99-lwcrtest.c` gives matches=1, error_code 0 and a peer requirement. Both debian
   sticks carry the 34-entry blob.
6. **Post-login stall from aot22 on (fixed, fix104).** loginwindow's main thread sat in `_LSOpenApplicationURL` ->
   `_LSAgentGetConnection` (sync xpc to lsd), so Dock and Finder were never opened (`runs = 0`), even with every
   Tahoe stand-in restored. lsd rebuilds its database each boot (diag boots are snapshot=on, so there is never a
   csstore) and was waiting on a Spotlight query. The guest was starved: coreaudiod (~25% cpu) spun in
   `BTAudioHALPlugin`'s xpc event handler re-looking-up a bluetooth service (there is no bluetoothd process), and
   launchd (~50%) served those lookups. Crash-looping jobs (xprotectd, sharingd, axassetsd) were noise. fix104 moves
   `/System/Library/Audio/Plug-Ins/HAL/BTAudioHALPlugin.driver` to `/usr/local/disabled`; boot192: launchd 10 s
   of cpu in 6 min (was ~5 min in 12), Finder runs. The Dock stand-in still does not start (as in boot188). Why it
   began at aot22 is not pinned down: the root differed from aot21 only in the recompiled Dock/Finder bytes.
   Diags: fix100 (samples every lsd), fix102 (ps by cpu, mds, launchd exit counts), fix103 (short 16-round diag,
   top exiting services, coreaudiod sample).
8. **MiniBuddy wait (fixed, fix105).** loginwindow logged "MiniBuddyLaunch pref is set", started minibuddy and
   waited for minibuddy-ready instead of desktop-ready, so it never launched Dock/Finder/SUIS (same wall as on
   rift's root under WHPX). The key was in neither loginwindow plist; fix105 writes `MiniBuddyLaunch = false` to
   the user's and the system's (the system one is now mode 600 root). aot36: no minibuddy lines, the recompiled
   27 Dock, Finder and SystemUIServer all stay up. Still: SkyLight never delivers kSLSCoordinatedLoginNotification
   (Dock times out after ~100 s and commits the transition itself), and the screen stays black. That is the next wall.
9. **Black screen after login (root-caused, fix pending on the aot side).** boot193 (fix106 diag: `winlist` +
   WindowServer log): session login done, display active and awake, but only WindowServer's own desktop-level
   1280x800 window is on screen; the Menubar window and the cursor are off, Dock has a single 0x0 window, and
   `screencapture` fails ("could not create image from display"). gui/501/com.apple.wallpaper.agent crash-loops in
   dyld: `DynamicDesktop.framework` exists only in the arm64e shared cache (not on disk, not in the Rosetta
   cryptex). 27's Dock leaves the wallpaper to WallpaperAgent ("Bypassing wallpaper window creation in the Dock"),
   so nothing draws it, and the coordinated login (kSLSCoordinatedLoginNotification) never completes. Fix: an
   x86_64 DynamicDesktop (and the rest of WallpaperAgent's closure) from m27aot.
7. **SMP=2 panics.** `-smp 2` dies early in `_cpu_thread_alloc` (`cpu_threads.c:200`, zero divisor
   `topoParms.nPThreadsPerCore`). Not tried: `-smp 2,sockets=1,cores=2,threads=1`. Stay on SMP=1.

Queue notes: my chains on debian are named `q1NN.sh` so the aot session's `chainaot*` scripts (which wait while any
`chain1[5-9][0-9].sh` runs) do not deadlock with them. `/usr/local/bin/gptest` on the root is renamed to
`gptest.off` (it deliberately raises a user #GP).

## 2026-12-04: loginwindow and the login panel

**The login panel draws (boot174):** clock, user `anathema`, password field. Up about 5 min after power-on; loginwindow
and SecurityAgent keep the same pids (`shots/boot174_login_panel.png` on debian). The panel is 27's own SecurityAgent
and loginwindow plugin on 27's WindowServer; launchd, loginwindow, logind, diskarbitrationd and the other arm-only
executables are still Tahoe stand-ins. **Next:** log in (nobody has typed the password yet) and see how far the user
session gets; Dock is expected to need work (it died in dyld on the arm-only `DynamicDesktop.framework`).

Boots boot157-174 on debian (fix73-fix88, diag boots use `diag.img`). Apply scripts are in `fixes/`.

1. **logind refused loginwindow (fixed, fix74).** `LFSMRegisterSessionOwner` answered 22 because the Tahoe logind
   stand-in lacked 27's `com.apple.private.sessionowner.spi` / `sessionagent.spi` entitlements. Re-signing it with
   27's logind entitlements (`fixes/fix74-logind.ent`) gives result 0. fix80 then removed the fix72 autologin,
   which only made loginwindow restart ("Credentials could not be verified").
2. **SecurityAgent vs authd (fixed, fix82 + loader).** Apple's SecurityAgent refuses our ad-hoc loginwindow
   ("Unapproved caller"). Patching it (fix75) made authd reject it instead: for `system.login.console` authd wants
   `identifier "com.apple.SecurityAgent" and anchor apple` (-60008), and loginwindow restarted every 30 s. fix82
   puts Apple's SecurityAgent back, and the loader's opt-in `anxcsrint=1` boot-arg (set in debian's `xargs.txt`)
   makes `csrctl` also report CSR_ALLOW_APPLE_INTERNAL, which SecurityAgent accepts as a trusted caller. loginwindow
   now stays up. Trade-off: every program in the VM sees apple-internal as allowed.
3. **AppSSODaemon crash loop (fixed, loader).** The panel's main thread blocked in `-[LUIUser isPSSOUser]` (sync
   XPC to AppSSODaemon), which died with "Unable to get system volume len: -1" because `kern.bootuuid` was missing.
   The loader now publishes `/chosen/boot-uuid` from the `boot-uuid=` boot-arg.
4. **DiskArbitration message ids (fix88).** Next the panel blocked in `-[SKManager syncAllDisks]` (desktop picture)
   while storagekitd logged "DASessionCreate failed, retrying" every second. diskarbitrationd is the Tahoe stand-in
   (27's is arm64e-only) and 27 inserted two routines into the MIG subsystem: id 1 (CopyAllDiskDescriptions) and
   id 18 (mkdirWithAuditToken). 27 id 0 = Tahoe 0, 2..17 = Tahoe id-1, 19..21 = Tahoe id-2 (checked against each
   stub's request-size tests and the ids in 27's client). The daemon dispatches with `dispatch_mach_mig_demux`,
   which indexes the routine table by msgh_id itself and never calls the subsystem's lookup function, so a first
   patch of the lookup functions (fix87) did nothing. `fixes/fix88-patch-da.py` redirects the daemon's one call of
   `dispatch_mach_mig_demux` into `fix88-demux27.S` (in `__TEXT` padding), which builds a 27-ordered 22-entry
   table on the stack, and re-signs with Apple's identifier and entitlements. `fix88-demux27-test.c` tests it.
   Original kept as `diskarbitrationd.tahoe`. The two new routines answer MIG_BAD_ID. After it, storagekitd,
   SecurityAgent, loginwindow and others get sessions and `diskutil info /` works.

Other jobs with a bad last exit in the boot171 census (not investigated): ValidUpdater, appleh13camerad,
PreloginSystemBannerRenderer, iomfb_fdr_loader, corerepaird, MenuBarAgent, centaurid, XProtect, Kerberos
digest-service, xprotectd, mds, AmbientDisplayAgent, apfsd, endpointsecurityd, peakpowermanagerd, appstored.

Diag tooling: since fix81 `m27diag.sh` logs to `/var/tmp/m27diag.log` and copies it 1 MiB into a raw 16 MiB
`diag.img` whose first bytes are `M27DIAGDISK` (console writes stop reaching serial once loginwindow starts). Read
it with `tail -c +1048577 diag.img | tr -d '\000'`. Diag boot: `debian/diagboot.sh TAG` (ran as
`chain155.sh` for boot173-174); it saves CPU registers to `TAG.stall` if the guest freezes (boot172 froze once about
5 min in, no panic). `sample` takes 5-14 min to
symbolicate on the single-CPU VM. The stick before the loader changes is `stick_m27.pre-csr.img`.

## 2026-12-03 night: display walls

Boots boot126-140 on debian. In order:

1. **Display-state format drift (fixed, fix43 + fix45).** The Rosetta cryptex's x86_64 CoreDisplay encodes the
   GetDisplaySystemState reply in an older format than 27's x86_64 SkyLight decodes
   (`get_current_display_system_state`): an extra bool (+UUID) after the header, mode fields past version 4 and
   record fields past version 3. Clients logged "Error deserializing display system state" and saw no displays.
   fix43 nops the decode<bool> (cache file 0x5b6ba3f), fix45 raises both version gates to 0x7f (found by rift's
   agent). Now 1 display, 1280x800, NSScreen works. Mode refresh reads 0.0 Hz (normal for such modes; a 60 Hz
   wrapper in the kext, `fb_install60Hz`, changed nothing visible).
2. **Pre-login window gate.** WindowServer refuses windows from ordinary apps before login (SkyLight debug log:
   "App <private> cannot order in untagged windows before login", CGXOrderWindowListSpaceSwitchOptions). They
   pass if: a user session is up, or the window has the pre-login tag (flags+0x80 bit 30), or the session is in
   setup-assistant config (WSRunningMacBuddy: /var/db/.AppleSetupDone missing), or SLSRunningOnInstallerDisk()
   (/System/Installation is a dir AND /etc/rc.cdrom is a regular file). `__CGPreLoginApp` only gates connecting.
   fix56 moved .AppleSetupDone to `.AppleSetupDone.anathema-off` (revert: move it back). Then a test window
   really orders in and WindowServer animates a beachball cursor: first pixels it draws (shots/boot139).
3. **Composite works (boot149).** The first window order-in made WindowServer abort. With stderr captured
   (fix62: StandardErrorPath=/var/log/ws.err in com.apple.WindowServer.plist) the message was QuartzCore's
   "Assertion failed: (r.update ()->_backdrop_invalidations_finalized), function prepare_layers_roi, file
   ogl-layer.cpp, line 7140". fix63 nops that je (cache file 0x11026c50); then it segfaulted further in. Rift's
   agent found the fix: WindowServer env CA_DISABLE_DIRTY_REGIONS, CA_DISABLE_BACKDROP_CACHE,
   CA_DISABLE_WINDOW_FLATTENING, CA_DISABLE_OCCLUSION_CULLING, CA_ALWAYS_RENDER = 1 (fix65 puts them in the
   plist's EnvironmentVariables). boot149: a full-screen red NSWindow is composited and scanned out, WindowServer
   stays up. Not yet bisected which variables are needed. fix61 (27's entitlements on the WindowServer stand-in)
   did not fix the abort but stays. Next: setup assistant only beachballs; get real UI up.
4. **Open: no login UI (boots 150-155).** State of debian's root now: .AppleSetupDone moved aside (fix56),
   com.apple.InstallerProgress disabled (fix67: "Installer Progress" ran with no progress set, held the boot
   windows frontmost and beachballed), crash reporting off again (fix68; with ReportCrash on, 3 of 5 boots stalled).
   Only loginwindow + logind + WindowServer run. loginwindow (Tahoe stand-in, like logind) gets through MacBuddy
   ("Found local users ignore missing setup done", so no Setup Assistant), finishLaunching and the user list
   (sees `anathema`), but -[SessionOwnerCom startSOServer] logs "LFSMRegisterSessionOwner: exit: result = 22" and
   it never opens the login panel ("No windows open yet" even after 6 min). An SCSession/coreservicesd call takes
   ~62 s. Next: why logind answers 22 (logind is Apple-signed Tahoe; check its log/entitlement checks and what
   27 frameworks it talks to). Autologin (fix72: autoLoginUser=anathema + /etc/kcpassword) did not help either
   (boot156: console stays _windowserver, no user session), so logind is the wall. logind (Tahoe x86, stripped)
   handles it in -[SessionManagement SM_RegisterSessionOwner:reply:]; strings show entitlementSetForConnection:
   and com.apple.private.logind.sessionswitch. Check what loginwindow's connection is missing (its entitlements
   come from fix33's DSMOS-decrypted re-sign) and whether 27's LoginFramework client sends a different message. Rift's agent has 27's
   Installer.app window drawing on his PC (b74, launched by hand after a WindowServer restart).
5. **Earlier dead ends for the missing composite.** Even with a window ordered in, the display pipe never sees a transaction and the screen
   keeps the boot text. Not vblank (software VBL timer in the kext: nobody ever enables VBL), not page flip
   (turned off at runtime with SLSSetDebugOptions(0x80000048), needs the com.apple.private.CoreGraphics.debugging
   entitlement), not SLSInitialEnableOfDisplayUpdates, not a leaked disable-update. All WindowServer threads idle
   in mach_msg. Rift's agent (installer disk, gate forced open by a cache patch) sees WindowServer crash when the
   first window orders in. boot140 dumps the full WindowServer debug log after an order-in.

Probes in `~/aiyansclaude-work/m27`: dstate.c, pfoff.c (+pfoff.ent), enupd.c, winprobe_pl (winprobe with an
empty __CGPreLoginApp section). Diag passes fix46-57 there; boot chains on debian `chain108-122.sh`.


## Where it stands

- A real macOS 27.2.1 (26B131) x86_64 root boots to multi-user on the macOS 27 x86_64 kernel (`xnu-13432.41.4~25`) in QEMU/KVM on the debian server.
- 27's own WindowServer (SkyLight) runs, opens the IONDRV framebuffer and takes over the display: a black screen with the cursor block (`shots/boot35.png`).
- As of 2026-11-30: the WindowServer crash loop is fixed (fix21) and it stays up. **Next:** loginwindow is killed during exec (`OS_REASON_EXEC`). See "2026-11-30 overnight" below.
- Tahoe stand-ins still replace ~600 arm-only 27 executables (launchd, loginwindow, Finder, Dock…). Say so in any demo.

## Machines

- **Test box:** `ssh debian-lan` (192.168.1.239, user trotter, Haswell i5-4570 + KVM). Work dir `~/m27`.
  - `./run.sh boot TAG [secs]` boots the 27 root (target.qcow2, snapshot on, so the disk is never changed).
  - `./run.sh inst TAG` boots the Tahoe installer. With `INST=fix.img` it runs a fix pass that writes into the 27 root.
  - `./run.sh tahoe TAG` is the Tahoe control. `TSTICK=` picks the stick for it.
  - Optional env: `EXTRA="-S -gdb tcp:127.0.0.1:1234"` for the gdb stub, `CPU=`, `SMP=`.
  - Serial goes to `TAG.log`. Monitor socket: `~/m27/mon.sock` (screendump → `pnmtopng`).
  - Kill VMs with `for p in $(pgrep -f "^qemu-system-x86_64 ") $(pgrep -f "^timeout [0-9]+ qemu"); do kill $p; done`. Never use `pkill -f qemu-system`: the pattern matches your own ssh shell.
  - Sticks: `./mkstick.sh stick_m27.img EC448544-7214-4858-BDD5-5065010092B7` (27 root) and `stick_inst.img 799A9BDF-BE67-493C-9EA5-BF73A6EC3A0D` (Tahoe installer). After each, run `mcopy -o -i <stick> /tmp/xp ::/anathema/xpatch-amd`. Stick contents come from `~/m27/stick/`.
- **Rift's PC** is back online (2026-11-30). See the memory note for the ssh pair. Its 27 root (`E:\stickcopy\m27\target.qcow2`, UUID 2312A4A9…) is now synced to the same state as debian's: `sync.img` replays fixpay plus fix2/3/5/7/12/15/19, then ff2 (featureflags wrapper), ff3 (dslocal merged from recovery: the root had 1 user and 0 groups, so opendirectoryd panicked) and ff4 (= fix21, the WindowServer patch). It boots on the Ryzen 5 5500 under WHPX to the same state as debian. The boot stick is `m27\stick_rift27.img`. Launch it visibly on his desktop with `run_fix.ps1` through `schtasks /it` (ssh runs in session 0, which is invisible).

## Fix pass (editing the installed 27 root)

The layout is `fixN/fix.sh` (#INST-M27 header, mounts M27) plus `fixN/pay/{apply.sh,…}`, built into `fix.img` as: script, padding to 1 MiB, then the pay tar. Copy any recent `fixN` dir and change `apply.sh`. `m27diag.sh` (installed at `/usr/local/bin`, run by `com.anathema.m27diag`) prints to serial. Edit it in the m27 dir and ship it in the pay tar with `fix4/pay/apply.sh`.

## Pieces (all uncommitted)

### Loader: `~/aiyansclaude-work/xboot-m27` (worktree of origin/main)

- `AMFI_STANDIN_PATCHES`: rift's 7 patches recovered from his binary, plus the SF_RESTRICTED shared-cache patch.
- Stub blobs are fixed-size `Blob`s. The `Vec` they used before ran after ExitBootServices and crashed under KVM.
- On Intel, only the MSR-related AMD patches are applied. The cpuid, topology and 0x8000001d patches broke `cpu_topology_sort`.
- `dt.rs`: `/efi/device-properties` with `AAPL,boot-display` for `PciRoot(0)/Pci(0x1,0x0)`. It's hardcoded to the QEMU VGA slot, so derive it from the GOP device path before rift's hardware.
- `tools/loadkexts.c`: Quarantine stand-in plus the `security.mac.sandbox.sentinel` sysctl, ported from rift's blob. The AMFI stand-in policy was dropped. A volatile base pointer stops the compiler from folding the placeholder.

### Kext collection: `~/aiyansclaude-work/kdk`

- Built with `kcbuild.py`. Current file: `xkc_wr2.bin`. Roots are `kc-roots.txt` plus IOSurface, IOAcceleratorFamily2, AppleGPUWrangler and AppleGraphicsDeviceControl.
- Entitlement shim: rename the import `copyClientEntitlement` to `OSBoolean::withBoolean` in `ext_ovr/` copies of lifs, CoreAnalyticsFamily, IOHIDFamily, IOGraphicsFamily, AppleGPUWrangler and AppleGraphicsDeviceControl. The amfi stand-in answers NULL to every entitlement lookup.
- The full kcbuild command line is in this session's history. It's the same as `tools/mkkc.sh` plus the `--override` flags.
- KDKs (25G342, 26B131) are extracted in `kdk/k_*`. The dmgs are there and on debian `~/kdk`.

### Root: `~/aiyansclaude-work/m27`

- Built by `build_root.py`, `build_overlay.py` and `build_signed.py`, plus the Tahoe stand-ins in `tahoe_x86*`.
- Cache signatures are re-signed with 4 KiB pages (`resign_cache.py`, `sigs/`).
- Disabled for bring-up: mediaremoted (its exception path crashes and locked the kernel), watchdogd, cryptexd, the analytics daemons, ReportCrash*, mobileassetd, searchpartyd, AirPlayXPCHelper and bluetoothd. `_PanicOnCrash` was stripped. `init_featureflags` is wrapped.

## Open problems

1. loginwindow not launching (next step).
2. Why the mediaremoted exception path jumps through a non-canonical personality pointer (0x0020019008070c10). Unresolved.
3. Intel `sysret` / return-to-user fault loop: not seen since mediaremoted was disabled.

## 2026-12-01 late: software GPU reaches IOPresentment (commit 83b6472)

`tools/m27/kext/README.md` explains the kext. On debian: IOPresentment "Successfully created presentment object
type: 1024", WindowServer clears the screen to black, then SIGABRT in a loop: CoreDisplay "Attempting to get
capabilities from capabilities with no devices". IOPresentment now asks AGDC attribute 0x711 (6508 bytes in/out,
first input qword 0x1000000000 = stream address): display pipeline capabilities. Find its layout from
`IOPresentmentCapabilities::__GatherAGDCDisplayPipelineCapabilities` and `IOPresentmentCapabilitiesDisplayPipe::
IOPresentmentCreatePlaneArray` etc. (arm64e: `xcrun dyld_info -disassemble` on the Mac's IOPresentment).
After that: scanout in an IOAccelDisplayPipe subclass (copy the transaction's surface into VGA memory).
Gotchas: the collection's IOAcceleratorFamily2 is Tahoe's (25G342; same layouts as 27's). Each boot is ~12 min;
an intermittent hang still eats ~1 in 7 boots.

## 2026-12-01 evening: our own display driver for QEMU (in progress)

`tools/m27/kext/AnathemaAccel` (also `~/aiyansclaude-work/m27/kext/AnathemaAccel`, build with `build.sh`, collection
with `~/aiyansclaude-work/kdk/mkkc_ana.sh TAG`, which keeps every existing kext at its address and deploys the stick):
- stage 1 `AnathemaAccel` (IOAccelerator on the VGA PCI device): GPUWrangler reports `acc`. Committed.
- stage 2 `AnathemaAGDC` (AppleGraphicsDeviceControl subclass, `AGDC.h`): answers 0x1 vendor info, 0x980 GPU
  capability (framebuffer IOService pointers at 0x3c), 0x2001. IOPresentment: "Valid ADGC node found". Committed.
- next wall: "Unable to create IOAccelDisplayPipe". Needs the accelerator to be an `IOGraphicsAccelerator2`
  subclass (IOAcceleratorFamily2; abstract, instance size 0xdd8, own virtuals from slot 266). 27's vtable is
  identical to Tahoe's; Tahoe's `IntelAccelerator` (AppleIntelICLGraphics, KDK 25G342) names the 17 pure hooks:
  271 getStampMemory, 273 newEventMachine, 307 createUserGPUTask, 310 populateAccelConfig, 312 configureDevice,
  313 teardownDevice, 314 createKernelGPUTask, 320 newDisplayMachine, 324 newGLContext, 325 newCLContext,
  326 newSurface, 327 new2DContext, 328 newVideoContext, 332 newSysMemory, 333 newVidMemory, 334 newResource,
  337 newMemoryMap. The display pipe classes (IOAccelDisplayPipe, IOAccelLegacyDisplayPipe) have no pure virtuals.
- Family bases and their vendor (pure) slots, named from Tahoe's Intel ICL subclasses (same layouts in 27):
  IOAccelEventMachineFast2 (96 slots): 84 writeStamp(int, vendevtCommandRec*, unsigned), 85 prepareBarrier,
  86 completeBarrier, 87 writeBarrierElement. IOAccelDisplayMachine (285): 269 displayModeWillChange, 270
  displayModeDidChange. IOAccelSurface (328): 300 copyFromBuffer, 301 copyToBuffer, 302 submitSwapCopy, 306
  shapeSurface, 307 getDirtyBufferBitsFromPrivateModeBits. IOAccelResource2 (80): 58 rebuildPagingBuffer, 60
  getLevelOffset, 61 getBackingLevelOffset, 62 calculateIOSurfaceDeviceCacheVRAMBytes, 63 addToAperture, 64
  removeFromAperture, 65 getApertureMemoryDescriptor. IOAccelMemoryMap (58): 46 commitIntoGPUPageTable, 47
  releaseFromGPUPageTable, 48 updateGPUPageTable. IOAccelSysMemory and IOAccelTask have no pure slots.
  Intel's accelerator hooks just allocate its IG* subclass of each (newSurface -> IGAccelSurface, ...);
  newVidMemory returns NULL; configureDevice returns bool.
- Approach chosen: runtime vtables. Each subclass copies the family vtable (`__ZTV...`, all exported), patches
  its own slots plus destructor/getMetaClass, and installs it in the constructor (OSDefineMetaClassAndStructorsWithInit),
  so inherited slots keep Apple's exact code without declaring 300-slot classes.
  Earlier plan: generate the class declaration from the vtable (scratch `vtdump.py`), implement the hooks with the
  family's base classes where they are concrete, and do scanout by copying the transaction's surface into VGA
  memory in a display pipe subclass. Use Intel's implementations as the reference for what each hook returns.

## 2026-12-01 day: login fixed, display blocked on IOPresentment (read this first)

State on debian's root: loginwindow runs (DSMOS fix), the test user `anathema`/`anathema` is valid (fix37 wrote a
real SALTED-SHA512-PBKDF2 ShadowHashData + admin; the installer's `dscl -passwd` never worked). WindowServer runs,
CoreDisplay brings the display online (`Display 0x5b81c5c0 ... online enabled`) and activates the software
compositor, but nothing ever reaches the screen and loginwindow idles ("No windows open yet").

Cause: 27's WindowServer presents only through IOPresentment. `CGXMappedDisplayStart` always builds a
CoreDisplay `DisplayPipe`; IOPresentment's `ioPresentmentCreateAssociationMap` opens, per GPU from GPUWrangler,
the accelerator, AGDC and framebuffer services by registry ID. GPUWrangler reports the QEMU VGA GPU with
`acc=0 agdp=0 gpuc=0` (IONDRVFramebuffer only), so it logs "Error: Unable to acquire map" and there is no
scanout. There is no framebuffer-only path in 27 (patching `CoreDisplay::UseIOPresentment()` to return false,
fix40, changed nothing). Tahoe's userland composites on the same IONDRV framebuffer, so the kernel side is fine.

Ruled out on the way (all benign): the "Setting offline display 0x0" lines (virtual-display placeholders), the
"mode 0x0" in IOFramebufferFinishOpen (means "keep current mode"), the IONDRV timing ID 0xAAAAAAAA (patched to 0
in `xkc_wr3.bin`, now on debian's stick, harmless either way). `cgprobe` reports 0 displays only because a root
daemon outside the console session gets an empty list.

Chosen next step (Aiyan, 2026-12-01): stay on debian/QEMU and write our own minimal display driver: a kext that
publishes an `IOAccelerator` (IOAcceleratorFamily2) and an AGDC entry for the VGA PCI device so GPUWrangler
reports `acc`/`agdp`, and implements the display-pipe swap by copying the composited IOSurface into VGA memory.
Classes and vtables come from KDK 26B131 symbols. Start by reading what GPUWrangler (kext) needs to report an
accelerator, and which IOAccelDisplayPipe user-client methods IOPresentment calls (`dyld_info -disassemble` on
the arm64e IOPresentment in the Mac's cache gives real symbol names; the extracted x86 copy has broken stubs).
Alternative path: rift's PC has an RTX 3050; NullMoth's NVAccel/NVRMAGDC would satisfy the map, but it needs
someone at the PC to boot a stick.

Also open: an intermittent hang (3 of ~20 boots: crashes, `smd` bootout, then silence) and `mds` SIGILL.
Tools: x86 cache extracted at `~/aiyansclaude-work/x86dsc` (6 GB). Diag pattern: `fix38/` pass with m27diag.sh,
chain scripts on debian (`chainNN.sh`, use `killqemu.sh` inside them).

## 2026-12-01: loginwindow cause found (DSMOS)

- loginwindow, SystemUIServer and mds (Tahoe x86_64 stand-ins) have __TEXT flagged SG_PROTECTED_VERSION_1
  ("Dont Steal Mac OS X"). With no DSMOS kext there is no text crypter, `load_segment` (0xffffff80008826a0)
  fails in its unprotect step (0xffffff8000884120), load_machfile returns LOAD_FAILURE and exec fails with
  EBADEXEC (shell: SIGKILL, launchd: OS_REASON_EXEC). Found by single-stepping through the gdb stub.
- Cipher, read from the 25G342 KDK's DSMOS kext: Blowfish-CBC, zero IV, per 4 KiB page after the first 3,
  key = the 64-byte "ourhardwork...AppleComputerInc". `dsmos.c` decrypts offline; build_signed.py now does it.
- fix33 replaces the three on the debian root with decrypted, re-signed builds (originals kept as *.dsmos-orig).
- Commits: branch `m27-userspace` in `~/aiyansclaude-work/xboot-m27` (local only, not pushed). Copy changed
  scripts into `tools/m27/` and commit each fix.
- gdb stub notes (KVM): the kernel slide is 0, so KDK addresses work as-is. Software breakpoints hang the VM;
  use hardware ones (Z1, at most 4). After a Z1 stop, step off it with the breakpoint removed, or continuing
  re-fires it. `debian/lmstep.py` steps one function and runs callees to their return address.
- `killvm.sh` kills chains too; inside a chain script use `killqemu.sh`. Never `pkill -f` over ssh.
- Rift wants a screenshot of every step (`shotloop.sh TAG secs` to `shots/TAG/`), ending on About This Mac.

## 2026-11-30 overnight (boot37–49 on debian, rboot1–5 on rift)

**Fixed: the WindowServer crash loop (SIGTRAP, runs=12+).** The WindowServer launcher is a Tahoe stand-in (the 27 one is arm-only). Its embedded `__TEXT,__info_plist` `BSServiceDomains/BKSHIDServices` lacked three services that 27's SkyLight registers: `BKTouchStream`, `BKTouchEvents` and `BKTouchDeliveryObservation`. BoardServices asserted with "failed to find service 'BKTouchStream'". fix21 patches the plist in place (whitespace squeezed so it fits in the 859-byte section) and re-signs it ad hoc. The original is kept as `WindowServer.tahoe-orig`. WindowServer now stays up with last exit 0. The `CARenderServer 44f` error is still logged but is harmless.

**Open: loginwindow is SIGKILLed during exec.** launchd reports `last exit reason = OS_REASON_EXEC` and respawns it every 10 s. A direct exec from a root shell dies the same way: status 137 within 100 ms, nothing in the log or dmesg. The variant tests in `/usr/local/bin` on debian's root all died the same way:
- lwA: the untouched Apple-signed Tahoe x86 slice
- lwB: `__RESTRICT` renamed
- lwC: `__CGPreLoginApp` renamed too
- lwD: no entitlements
- lwE: both zero-size segments' load commands neutralized

So it isn't the signature, the entitlements or those segments. Finder (another stand-in) execs fine. Dock dies in dyld on the missing arm-only `DynamicDesktop.framework`.

**Next:** boot with `EXTRA="-S -gdb tcp:127.0.0.1:1234"` and KDK 26B131 symbols. Break on the exec failure path (`exec_mach_imgact` / `exit_with_reason` / `psignal_with_reason` for OS_REASON_EXEC) while running `/usr/local/bin/lwE` to read the subcode. The xboot commpage hook (`tools/commpage_enter.c`, the `anx enter 1: 0 0` lines) succeeds for the killed pid, as do all 743 other calls. So the failure comes after `vm_map_exec` / the commpage mapping: look at load_dylinker, the copyout of strings or apple strings, or the activate/thread setup.

**Bug in `build_signed.py`:** it weakens the imports first, then re-signs with `--preserve-metadata=entitlements`. By then the slice's signature is gone, so all 169 stand-ins lost their identifier (they show up as `bin-<hash>`) and their entitlements. It didn't cause the loginwindow kill, but it will bite later. Fix: read the entitlements and identifier from the original before weakening, and pass `-i` and `--entitlements` explicitly.

**Gotchas:** the diag starts about 6 min into a KVM boot, so use `run.sh boot TAG 560` or more. Recovery has no `/usr/bin/file`. A `pgrep -f 'qemu-system-x86_64 '` loop over ssh matches its own command line.

## boot36 result (arrived after the handoff was written)

- `launchctl list`: `com.apple.WindowServer` last exit **-5** (SIGTRAP, so in this run it crashed at least once; boot35 showed it stable). `com.apple.loginwindow.<uuid>` last exit **-9**.
- launchd logs "service inactive" for the loginwindow instance every 10 s. So loginwindow is spawned and killed in a loop. It's probably killed when WindowServer dies, or by RunningBoard.
- Next: capture the WindowServer SIGTRAP (a Swift/ObjC trap; its log lines just before exit) and the loginwindow stand-in's own log. Note that the loginwindow stand-in is Tahoe x86 with 3 imports weakened (`_LSForceQuitApplication…`).
