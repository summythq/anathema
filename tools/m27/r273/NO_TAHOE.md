# No Tahoe: every Tahoe binary in the 27.3 root, and how each one goes

Goal: the 27.3 root and stick contain zero Tahoe (26.x) code. Every x86_64 executable, dylib, bundle, appex and kext
must be either 27.3's own x86_64 code (the Rosetta x86 shared cache, the 26C5056a KDK kernel and kexts, the few
universal binaries 27.3 still ships) or 27.3's own arm64e code recompiled to x86_64 by m27aot (`tools/m27/aot`).

Audit made 2026-12-10 on the 27.3 (26C5056a) arm64e Mac, from the pipeline work dir of the last full run
(`build_root.log`, `tahoe_x86`, `tahoe_x86b`) and a fresh m27aot batch over every stand-in
(`tools/m27/aot/batch_standins.py`, `ORDER=size`). The per-file table is `no_tahoe_inventory.tsv`, made by
`no_tahoe_inventory.py` (rerun it after a pipeline or m27aot change). Sections 3 to 5 are the state of that audit,
when debian-lan was off the network and every conversion was build-verified only. Since then all 1,008 targets
(sbin/launchd included) have been built and booted together: see the full3 boot in section 2c.

## 1. Where Tahoe came in

| Source | What | Count |
|---|---|---|
| `build_root.py` (step 30, main tar) | every arm64e-only Mach-O on this Mac replaced by the Tahoe x86_64 build of the same path (`tahoe_x86/`), missing imports weakened | 574 binaries (436 imports weakened) |
| `build_overlay.py` (step 30, overlay tar) | the second stand-in batch (`tahoe_x86b/`): 497 Mach-O, 437 of them paths the main tar doesn't have, plus 13 Tahoe copies of template config files this Mac can't read (`private/etc/sudoers`, `master.passwd`, `aliases.db`, `SystemPolicy` ...) | 437 binaries, 13 data files |
| `build_signed.py` (step 30, signed tar) | 154 of the above re-signed ad hoc after weakening or DSMOS decryption (loginwindow, SystemUIServer, mds) | (subset) |
| `gen_standin_fixes.py` (step 50, payload `bin/`) | 7 stand-ins patched beyond weak imports: WindowServer (fix21+fix61), logind (fix74), diskarbitrationd (fix88), ControlCenter (fix273cc), nsurlsessiond (fix273ns), parsecd (fix273pc), rapportd (fix273rp) | 7 (subset) |
| `guest/apply.sh` | the 7 above installed from `$W/bin`; init_featureflags wrapped (fix273c); modelmanagerd and 7 fix273dd agents disabled because their Tahoe stand-ins crash-loop | (subset) |
| `70-stick.sh`, `70-stick-portable.sh`, `anathema-setup` (kernel collection) | `kcbuild` takes a bundle id from the first `--ext` dir that has it, and the Tahoe KDK 25G342 was listed before 26C5056a: 70 of the 78 kexts were Tahoe's, including every `com.apple.kpi.*` pseudo-kext, apfs, IOPCIFamily, IOHIDFamily, USB, NVMe and AHCI; 5 of the 8 entitlement-shim overrides were made from Tahoe kexts too | 70 kexts |
| `usb/fix-usb/pay/apply.sh` | installer scripts and plists only | 0 |
| `mk_helper_stick.sh` | the install helper is a Tahoe recovery boot (26B131 kernel, 25G342 kexts). It never lands in the root; it goes away when the pipeline writes the root without a helper guest (the apfs-writer session) | helper only |

Total in the root before this work: 1,011 Tahoe x86_64 binaries, 13 Tahoe data files, 70 Tahoe kexts. On this branch:
996 binaries (16 converted, counting mdmclient) and 0 kexts (see 2b). A notahoe root build (2026-12-10 22:06) has 560 main-tar stand-ins and 16 `aot`
skips (was 574 / 0).

Already 27.3's own x86 code (universal on 27.3, thinned, never Tahoe): dyld, configd, opendirectoryd, notifyd,
cfprefsd, trustd, syslogd and the other 4,228 universal Mach-O. Boot-path Tahoe stand-ins left: launchd, logd,
loginwindow, kernelmanagerd.
Not Tahoe but missing: 611 arm64e-only Mach-O with no Tahoe build are dropped (`dropped_all.txt`); 27.3 has them, so
they are m27aot candidates too, after this list.

## 2. Findings that change the plan

- **WindowServer is easy, not the hardest.** The stand-in was only the 208 KB launcher (`main()` calls `SLXServer`).
  SkyLight, the compositor itself, already comes from 27.3's own Rosetta x86 shared cache. 27.3's arm64e launcher
  recompiles in 0.5 s, and its own `__info_plist` already lists the BKTouch services fix21 patched into Tahoe's.
- **m27aot builds almost all of it.** Of the 1,072 stand-in paths in both trees, 1,064 build with no instruction lifted
  as a trap, 3 build with traps and 5 are skipped (below): 2.8 GB of x86_64 output, about an hour on this Mac with 3
  builds in parallel. Compile coverage is not the problem; runtime
  behaviour is: before today only 8 m27aot builds had ever run on the 27.3 root.
- **Most patches exist only because Tahoe is not 27.3.** fix21/61, fix74, fix88, fix273cc/ns/pc/rp, the fix273dd job
  disables and the 436+ weakened imports all paper over Tahoe-vs-27.3 API drift. 27.3's own code has none of that drift,
  so each conversion deletes its patch instead of porting it.
- **9 kexts have no 27.3 x86 build at all** (the Intel platform layer). Dropped, see 2b.
- **5 stand-ins have no readable 27.3 original on this Mac**: `usr/bin/sudo`, `usr/sbin/visudo`,
  `usr/libexec/security_authtrampoline`, `usr/sbin/cupsd` (setuid or root-only, not readable as a user) and
  `usr/lib/dyld`. The first four need the 27.3 inputs extractor (they are in the 27.3 installer payload). dyld is not a
  stand-in in practice: 27.3's x86_64 dyld comes from the Rosetta cryptex.
- **DSMOS decryption goes away with conversion.** build_signed.py decrypts the Tahoe loginwindow, SystemUIServer and mds
  ("Dont Steal Mac OS X" segments). 27.3's arm64e builds of those have no protected segments.

## 2b. The 9 Intel platform kexts

Checked 2026-12-10: no kext in the 26C5056a KDK has any of their IOClasses, under any bundle id, and the 27.3 x86_64
kernel has none of them built in. All 9 are roots in `tools/kc-roots.txt` (AppleACPIPlatform also in anathema-setup's
`ROOTS`); no 27.3 kext lists them in OSBundleLibraries.

| Kext (Tahoe 25G342) | x86 code | What it provides | Matches on |
|---|---|---|---|
| AppleACPIPlatform 6.1 | 956 KB | the platform expert (AppleACPIPlatformExpert), ACPI CPU objects (AppleACPICPU), PCI root bridges (AppleACPIPCI), interrupt links: without it nothing above the device tree root publishes | IOPlatformExpertDevice `ACPI`, PNP0A03, PNP0C0F, `processor` |
| AppleAPIC 1.7 | 65 KB | AppleAPICInterruptController: the IOAPIC interrupt controller every legacy and PCI INTx interrupt goes through | `io-apic` |
| AppleHPET 1.8 | 203 KB | HPET timer driver | PNP0103 |
| AppleRTC 2.0.1 | 271 KB | the CMOS RTC: wall-clock time at boot, wake alarms | PNP0B00 |
| AppleSMBIOS 2.1 | 70 KB | publishes SMBIOS tables (model, serial, board-id) to the registry | `bios` |
| AppleEFIRuntime 2.1 | 63 KB | EFI runtime services (GetVariable/SetVariable, ResetSystem) | provider AppleACPIPlatformExpert |
| AppleEFINVRAM 2.1 | 121 KB | the IODTNVRAM backend over EFI variables (boot-args, csr, startup disk) | provider AppleEFIRuntime |
| AppleBusPowerController 1.0 | 75 KB | Type-C/SMC bus power; anathema-setup already drops its personality (it waits for an SMC no PC has) | IOResources |
| hfs.encodings 1 | 208 KB | legacy HFS+ text encodings for volume and file names; 27.3's HFS.kext no longer depends on it | IOResources |

**Decision (aiyan, 2026-12-10): drop all 9. No Tahoe, kexts included.** They are out of `tools/kc-roots.txt`,
anathema-setup's `ROOTS` and the python stick builds, and the Tahoe KDK is no longer an `--ext` dir anywhere in the
27.3 build, so **the 27.3 kernel collection has 0 Tahoe kexts** (70 kexts: 27.3's plus AnathemaAccel; it links with
the same 3 expected AMFI unresolved symbols). Not booted: without AppleACPIPlatform there is no platform expert, so
expect the boot to stop early. Whatever breaks gets fixed with a 27 kext, a loader or kernel patch, or our own driver,
never with the Tahoe kext.

Removing them is not enough by itself: 27.3's apfs lists AppleEFINVRAM and IOUSBHostFamily lists
AppleBusPowerController in OSBundleLibraries, and kcbuild skipped a missing library silently. Both are now dropped
explicitly (`--drop-lib`, in `kcbuild.py`, `anathema-kc` and `anathema-setup`), so the collection states what is
left out. No 27.3 kext imports a symbol from any of the 9; the services they publish are what is missing
(side-session notes, `acpi-replacement-scope.md`).

`AppleVmxnet3Ethernet` (M27_NET=1) is Tahoe-only as well and is out of `NET_ROOTS`. QEMU networking uses an
e1000e (82574L), which the drivers session's AnathemaGbE covers.

**Boot results (2026-12-11, QEMU, fresh install with the 16 aot targets).** With the pre-drop KC and with the 0-Tahoe
KC (plus `AnathemaACPIPlatform` from the drivers branch): no panic, WindowServer allocates its surfaces, but
loginwindow never comes up (`IOConsoleUsers` stays at `lin 0, llk 1`; the screen keeps the boot console). Both KCs
stall the same way, so a converted userspace binary is the first suspect.

Cause: the converted logind segfaulted in loginsupport's variadic `DBLoggingLogWithFormat` (fixed in `8f91d67`).
Rebooted with the fix and the 0-Tahoe KC: logind runs once without crashing, loginwindow comes up and the autologin
completes (`lin 1`). The black screen after that was display sleep.

**Full desktop (2026-12-11, QEMU):** 0 Tahoe kexts and 20 aot targets (with mdmclient) draw the 27.3 desktop with menu
bar, Finder and Dock. It is slow on first boot: loginwindow waits several minutes on mdmclient, which is building the
MDS database in `Security` (`/private/var/db/mds` is empty on a fresh root), so Dock and Finder start late (about 25
minutes after power-on on this HDD-backed VM). Verified on an installed root with the rebuilt logind, rapportd and
mdmclient copied over it, display sleep off.

**Clean install (2026-12-11, QEMU):** `30-root` to `90-boot` from this branch into a blank target gives the same
desktop (Dock process up about 11 minutes after power-on; none of the binaries were copied in by hand). The boot needed a
test-only job running `pmset displaysleep 0` and `caffeinate -u`. Without it the screen is black from about 4 minutes
on, and a shift key sent from QEMU (`WAKE=1` in `vm.sh`) does not bring it back. Open: whether USB HID events do not
reach the guest or do not wake the display.

Leftover Tahoe inputs, not in the product: anathema-setup still downloads the Tahoe KDK (unused now; remove the
download), and the install helper (`mk_helper_stick.sh`) is a Tahoe recovery boot until the apfs-writer path replaces it.

## 2c. The host is newer than the cache the root ships (2026-12-12)

Thin slices of 27.3's universal binaries and every m27aot build come from this Mac, which is now 26C60. The x86
shared cache the root ships is still 26C5056a (made on an earlier host, `CACHE_SRC`), so a binary can import a symbol
or a whole dylib the guest's cache does not have, and dyld refuses to start it. The first full-set boot (full2) reached
the login window only after two such files were fixed by hand in an overlay: securityd (a thin slice) imports
`_SecCoreAnalyticsSendLegacyKeychainEntitlementRejectedEvent` from Security, and suhelperd (an aot build) hard-links
`OAHSoftwareUpdate.framework`, which no x86 cache has.

`tools/m27/importcheck.py` is the pipeline step that does this for everything, with the shipped cache as the source of
truth (the payload's `cache/` if step 50 made it, else `$CACHE_SRC`, else the host's Rosetta cryptex; `$M27_CACHE`
overrides; `M27_IMPORTCHECK=0` skips it):

- It reads the cache files directly (image table, per-image export trie, re-exports followed), the system cache and the
  DriverKit one (dexts link their own set).
- For each thin x86_64 slice `build_root.py` puts in the root (4,228 slices, the Rosetta cryptex's own files included)
  and each m27aot build (`40-aot.sh` runs it over `$WORK/aot/list.tsv`), an LC_LOAD_DYLIB whose install name is neither a
  cache image nor a file the root ships becomes LC_LOAD_WEAK_DYLIB, and a non-weak import that the dylib it comes
  from (per bind ordinal) does not export is bound weak. Dylibs on disk in the root are not checked symbol by symbol, and
  @rpath names, weak and re-exported ones are left alone (a missing re-exported dylib is logged as `unfixable`).
- A changed binary is re-signed ad hoc with its own identifier and entitlements (read from the original signature),
  like `build_signed.py` always did for stand-ins. Binaries that need nothing are not touched, so they keep Apple's
  signature. Each change is a line in `build_root.log` and `$WORK/aot/importcheck.log` (`weakdylib`, `weakimport`,
  `unfixable`).
- `test_importcheck.py` (`cd tools/m27 && python3 -m unittest test_importcheck`) builds Mach-O files and a one-file dyld
  cache in memory and covers the trie lookup, re-exports, bind ordinals (chained fixups and opcodes), the weakening, the
  re-sign call and the file lookup.

What it found (full3, 26C60 host, 26C5056a cache):

| | Binaries changed | Dylibs made weak | Imports made weak |
|---|---|---|---|
| thin slices in the root | 9 of 4,228 | 9 | 36 |
| m27aot builds | 111 of 1,008 | 8 | 3,605 |

The thin slices are securityd, wallpaperexportd (two `NSFileManager` Swift extension symbols from WallpaperFoundation)
and seven files that link a dylib neither the cache nor the root has: `/AppleInternal` frameworks
(SearchToolDiagnosticExtension, MLCompilerOSXPC, PeriodicSystemMetricsCore), `libimg4` (CryptexKitHost), `libgcc_s`
(`usr/local/bin/sdb`, which build_root takes from this Mac's `/usr/local`), `/usr/local/lib/libIOACIPCBB` (ApplePDPHelper)
and `UHASHelloExtensionPoint-macOS` (HelloWorldMacHelper).

Most of the m27aot imports (3,518 of 3,605, in 90 builds) are not version skew: the arm64 libobjc and libswiftCore export
register-specific entry points (`_objc_release_x20`, `_objc_retain_x8`, `_swift_release_x19` ...: 41 + 39 names) that no
x86_64 cache has, and the translated Swift and ObjC apps (Books, Maps, FindMy, Journal, Clock, Home ...) import them as
strong binds. Weak, those apps get past dyld, but the first call through such an entry would fault (not booted). Fixed in
m27aot after this run (bridge.rs `reg_arg`, section 5): a rebuilt binary no longer has these imports. The other 87 imports
are arm-only API (SpatialPreview, SPMirrorEntities, SPOwner, FMIPCore and ScreenSharingKit Swift symbols), IO80211DriverKit
C++ symbols and the OAHSoftwareUpdate framework (4 builds link it, among them suhelperd). The 8 dylibs are OAHSoftwareUpdate
(4), SPMirrorEntities (2), CPMS and SpatialPreview.

**The alternative (not done): refresh the guest cache to the host's 26C60.** The same check against the host's own Rosetta
cache still changes 7 of the 9 thin slices (only securityd and wallpaperexportd go away) and 109 of the 111 aot builds
with 3,591 imports (the `_xN` entry points, SpatialPreview and OAHSoftwareUpdate are not in the 26C60 x86 cache either),
so a refresh would not remove the need for this step. It would also mean porting the 13 build specific cache patches
(`gen_cache.py`, `cacheport.py`) and running a 26C60 userspace cache on the 26C5056a kernel and KDK kexts, the same skew
the other way round. Keep the cache at 26C5056a until a 26C60 KDK is in use, then move both together.

**Boot of the whole set (full3, 2026-12-12, QEMU on debian-lan):** `30-root` to `80-install` with the current m27aot and all 1,008
aot targets (sbin/launchd and xpcproxy included) into a blank target, then `vm.sh boot` with the stick from `70-stick`
(it has the lockdown-mode patch, a03a40e). Nothing was added to the root by hand: no overlay file, no hand-made
weak-import or re-sign fix (only `importcheck`'s), no test job. The steps took 6 min (30), 38 (40, all 1,008 rebuilt),
4 (50), 3.5 (60), 15 s (70) and 42 (80). The boot sent a shift key every 20 s (`WAKE=1`, the display wake from section
2b) and nothing else.

- `IOConsoleUsers`: `lin 0, llk 1` in the first minutes, then `lin 1, llk 0`, which stays to the end of the 40 minute run.
- The Dock is up at about 7 minutes. The full desktop (menu bar with Finder menus, wifi, Control Center and the clock,
  the Golden Gate wallpaper, the Dock) is there at about 10 minutes and unchanged at 40 (screenshots
  `full3-dock-7min.png`, `full3-desktop-10min.png`, `full3-desktop-end.png` in `nt-evidence` on debian-lan). No panic.
- Serial: the only m27aot fault report is `init_featureflags` (signal 6, CarbonCore `FSNode_VolumeMounted`, the known one
  that is ignored). No securityd, suhelperd, logind or launchd fault, and no dyld "symbol" or "library not found".
- A second boot of the same target with a read-only test job that dumped `launchctl list` over the console (a throwaway
  overlay, not part of the root) lists the jobs that exit badly at about 15 minutes. System domain: `mds` (-11),
  `endpointsecurityd` (35), `msrpc.netlogon` (-13, SIGPIPE) and a few that never start on a PC (`appleh13camerad`,
  `iomfb_*`, `corerepaird`, `centaurid`, exit 78). User domain: `photolibraryd`, `AXVisualSupportAgent`,
  `CoreLocationAgent`, `rapportd`, `icdd` and `corespotlightd` (all -11), `Siri.agent` (-6), `sharingd` (1). The first
  `mds` fault is the known one: objc_msgSend on a bad object under `TCCAccessCheckAuditToken`, address 0x100000010.
  Finder, Dock, SystemUIServer, NotificationCenter, iconservicesd and iconservicesagent stay up.
- The Dock tiles are empty outlines (a `?` and blank squares; the folder and the Trash do draw) the whole time. The
  earlier desktop of the 20-target build drew the app icons. `iconservicesd`, `iconservicesagent`, `Dock` and `Finder`
  are all running and sit idle in their run loops (sampled), so it is not a hang. A third boot with a diagnostic job
  (`osascript -l JavaScript`, `NSWorkspace iconForFile:`) gives the same image for Calculator.app, Safari.app, Finder.app
  and `/Users` (one 32x32 image with 32 representations: the generic placeholder), and the icon store is empty
  (`/Library/Caches/com.apple.iconservices.store` holds only `store-info.plist`, the user cache only `__cache_info__`), so
  no icon has ever been rendered and stored. The bundles have their art (Calculator and Notes carry `AppIcon.icns` and
  `Assets.car`). Likely cause, not proven: `iconservicesd` and `iconservicesagent` became aot targets in 196e425 (before that the
  desktop ran Tahoe's x86 builds), and the agent links Metal, RenderBox and IconRendering while QEMU has no GPU. `log show` and `lsregister -dump` did not finish inside 150
  and 60 s in the guest, so there is no log line for it yet. Next probe: read the agent's own stderr and `m27aot.log`
  lines while a JXA icon request is in flight, then try the same root on hardware with a GPU.

## 3. Conversions done at the time of the audit (build-verified, not booted)

Each is one commit; m27aot carries the original's identifier and entitlements.

| # | What | Patch removed | Verified |
|---|---|---|---|
| KC | 27.3 KDK only (first made 27.3-first, then the 9 dropped, see 2b) (python stick scripts and `anathema-setup`), all overrides from 27.3, apfs AKS-wait patch moved to 27.3's apfs (same bytes at `AKS_service+0xbd`) | `--prefer-last` list | kcbuild links 70 kexts (51 with code), same 3 expected AMFI unresolved symbols; no Tahoe kext; `cargo test -p anathema-setup --test kernel_files` passes |
| 1 | WindowServer launcher | fix21 + fix61 | 0.5 s, BKTouch services present, entitlements equal |
| 2 | logind | fix74 | 2 s, sessionowner/sessionagent SPI entitlements carried |
| 3 | diskarbitrationd | fix88 (MIG table graft) | 3 s |
| 4 | nsurlsessiond | fix273ns (5 removed selectors) | 3 s |
| 5 | rapportd | fix273rp (reply-block arity cave) | 13 s |
| 6 | parsecd | fix273pc (Swift import remap) | 15 s |
| 7 | init_featureflags | fix273c kept as an exit-0 wrapper around the 27.3 build | 1 s |
| 8 | ControlCenter | fix273cc (5 imports remapped); `gen_standin_fixes.py` deleted, payload has no `bin/` | 21.8 MB in, 43.5 MB out, no traps |

Mechanism: `pipeline/aot_targets.txt` is the one list of converted paths. `40-aot.sh` and `40-aot-portable.sh` build
it; `build_root.py`, `build_overlay.py` and `build_signed.py` put no Tahoe stand-in at those paths, so the root never
holds the Tahoe file even briefly. Converting a stand-in is adding its path there (and deleting its stand-in-only
patches). aot outputs are named by the flattened path, since basenames collide (four `Dock`, two `loginwindow` ...).

## 4. What is left, easiest first

Difficulty 1 to 9 is computed by `no_tahoe_inventory.py`: arm64e size, linked SwiftUI / Swift concurrency / Metal /
QuartzCore / SkyLight, m27aot status (traps, failure, no original), and a floor for known-critical daemons (launchd,
loginwindow, mds, configd ...). Counts are for the 996 binaries not yet converted. 15 are done: the 8 in section 3 and
the 7 desktop binaries that were already m27aot builds but were still laid down as Tahoe stand-ins first.

| Tier | Count | What | Blockers to expect |
|---|---|---|---|
| 1 | 691 | small (< 2 MB) executables, bundles, appexes and dylibs with no SwiftUI/concurrency/GPU: most of `usr/bin`, `usr/sbin`, `usr/libexec`, Certificate Assistant bundles, mdimporters, Automator actions | none known; batch convert, boot, sweep `launchctl print` for bad exits |
| 2 | 113 | small with Swift concurrency or SwiftUI or QuartzCore (KeyboardAccessAgent, Batteries, UIKitSystem, many appexes) | Swift async: task-local and executor paths have only run in the 8 desktop builds |
| 3 | 88 | appexes and agents with SwiftUI + concurrency, some SkyLight (DockControls, WindowManagerControlsExtension, iconservicesagent (Metal), SystemIntents) | iconservicesagent is the only Metal user here; no GPU in QEMU |
| 4 | 46 | mid-size daemons and agents (UniversalAccessControl, PreviewShellMac, Siri, DisplayControls, identityservicesd, searchpartyd) | SkyLight private API from x86; identityservicesd and searchpartyd need an Apple Account anyway (their jobs are off, fix273dd) |
| 5 | 28 | 1.4 to 4 MB SkyLight/SwiftUI agents, big daemons and TV (PIPAgent, ControlCenterHelper, SidecarDisplayAgent, kernelmanagerd) | kernelmanagerd talks to the kext collection; must match the KC change |
| 6 | 24 | loginwindow, mds, Spotlight, NotificationCenter, screencaptureui, Setup Assistant, sharingd and the big apps (Mail, Notes, Photos, Books, App Store, Weather, Maps, Freeform) | loginwindow and mds: DSMOS on Tahoe only (goes away), but they sit on the login path; one bad build and there is no desktop. Freeform uses RealityKit and Metal (no GPU in QEMU) |
| 7 | 2 | launchd (pid 1: a crash is a panic, test with a fallback boot entry first), Music | launchd uses Swift; m27aot's runtime has never been pid 1 |
| 9 | 4 | the 4 unreadable setuid binaries (sudo, visudo, security_authtrampoline, cupsd) | need the 27.3 installer payload (inputs session) |

Traps (instructions m27aot lifts as runtime traps, so the build runs until it hits one): `usr/bin/afscexpand`
(2 ldst forms) is the only stand-in among them. `usr/libexec/rosetta/runtime` (mrs/msr) and `DumpPanicRecoveryOS`
(SVE/SME) are in the batch but not stand-ins in the root.

Known exceptions to decide: `usr/bin/shortcuts` (ActionKit asserts it is a platform binary, which an ad hoc m27aot
build is not: `aot/standin_keep.tsv`). The 9 Intel platform kexts are dropped (2b).

## 5. Next steps

Done since the audit (2026-12-12): every stand-in is an m27aot build (1,008 targets), the root goes through
`importcheck` (2c), and a blank-target install of the whole set boots to the desktop (full3, 2c). What is open:

1. ~~m27aot should provide the register-argument entry points~~ Done in m27aot (not booted yet, the next full pipeline run
   carries it). The arm64 libobjc and libswiftCore export `objc_retain_xN`, `objc_release_xN` (x0-x15, x19-x28) and
   `swift_retain_xN`, `swift_release_xN`, `swift_bridgeObjectRetain_xN`, `swift_bridgeObjectRelease_xN` (the same without
   x0): the plain function with the object in xN, the usual registers clobbered, a retain returning the object in x0
   (disassembled from this Mac's 27.3 libobjc and libswiftCore). `bridge.rs` maps a call to one onto the plain x86_64
   function with `c->x[N]` as its argument (`Kind::RegArg`), defines every such name an image imports in the runtime so the
   GOT binds of its stubs become rebases (a strong bind would stop dyld, a weak one is NULL), and `aot_regarg_call` makes
   a call through a pointer taken from such a slot work (`aot_icall`). A rebuilt build binds only the plain functions, so
   importcheck finds nothing to weaken there (no exemption in importcheck: a build that still had the bind must stay weak
   or dyld refuses it). Tests: `tests/regarg_test.m`, `tests/regarg_swift_test.swift`, `bridge::regarg_tests`.
2. Dock icons: see the Dock paragraph in 2c. The cause is not proven yet.
3. Crashes on the desktop that remain (2c): mds (`TCCAccessCheckAuditToken`, objc_msgSend on a bad object) and a few
   agents that depend on it or on iCloud, plus the ignored `init_featureflags` abort.
4. Fix whatever the boot needs without the 9 Intel platform kexts (2b); drop the Tahoe input (`10-tahoe*.sh`, `TAHOE=`,
   the 25G342 KDK) from the pipeline entirely, and the 13 Tahoe template data files with them (they come from the 27.3
   payload instead).
5. The four unreadable setuid binaries (sudo, visudo, security_authtrampoline, cupsd) still need the 27.3 installer
   payload (inputs session).
6. `build_root.py` copies this Mac's `/usr/local` (for example `usr/local/bin/sdb`, `cleanly`) into the root. The
   importcheck run counts `usr/local/bin/sdb` among the nine thin slices it had to fix. It is a pre-existing leak of the
   build machine's files, not part of the 27.3 root. Fixed: `build_root.py` now takes only `bin lib libexec sbin share standalone` from `/usr` (`USR_ALLOW`), so `/usr/local` and the `X11` links are no longer copied. The full3 root predates this fix and still has them until it is rebuilt.
