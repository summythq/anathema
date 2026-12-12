# No Tahoe: every Tahoe binary in the 27.3 root, and how each one goes

Goal: the 27.3 root and stick contain zero Tahoe (26.x) code. Every x86_64 executable, dylib, bundle, appex and kext
must be either 27.3's own x86_64 code (the Rosetta x86 shared cache, the 26C5056a KDK kernel and kexts, the few
universal binaries 27.3 still ships) or 27.3's own arm64e code recompiled to x86_64 by m27aot (`tools/m27/aot`).

Audit made 2026-12-10 on the 27.3 (26C5056a) arm64e Mac, from the pipeline work dir of the last full run
(`build_root.log`, `tahoe_x86`, `tahoe_x86b`) and a fresh m27aot batch over every stand-in
(`tools/m27/aot/batch_standins.py`, `ORDER=size`). The per-file table is `no_tahoe_inventory.tsv`, made by
`no_tahoe_inventory.py` (rerun it after a pipeline or m27aot change). Nothing here has been booted since the audit:
debian-lan was off the network, so every conversion below is build-verified only.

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

## 3. Conversions done (build-verified, not booted)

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

1. Boot what is committed (r273 QEMU flow on debian, `pipeline/debian/vm.sh`), one VM at a time: the KC flip and the 8
   conversions. If the desktop breaks, bisect by commit; each conversion is its own.
2. Tier 1 in batches of about 100 paths by directory (`usr/bin`, `usr/sbin`, `usr/libexec`, bundles), each batch a
   commit after a boot plus a `launchctl print system` / `gui/501` sweep for jobs with bad last exits.
3. `40-aot.sh` builds one binary at a time; with hundreds of targets it needs the batch script's parallelism
   (`PAR` processes), and the payload grows (the 1,064 builds are 2.8 GB of x86_64 code before compression).
4. Tiers 2 to 6, then launchd with a fallback boot, then the setuid four from the 27.3 payload.
5. Fix whatever the boot needs without the 9 Intel platform kexts (2b); drop the Tahoe input (`10-tahoe*.sh`, `TAHOE=`, the 25G342 KDK) from
   the pipeline entirely, and the 13 Tahoe template data files with them (they come from the 27.3 payload instead).
