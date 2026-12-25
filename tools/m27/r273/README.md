# 27.3 (26C5056a) notes

Notes on the native-boot work for macOS 27.3 on real PCs and QEMU, newest areas last. The current build is `pipeline/` (see its README); git history has the older hand-run build log.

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
- The alert itself: fix273du (`guest/apply.sh`, `m27_apply.rs`, `anathema-rootapply`) sets
  `DADisableUnreadableNotification` in diskarbitrationd's preferences, so disks macOS can't read (Linux, Windows,
  unknown partition types) no longer raise it on installed systems. Eject and repair notices stay.
- SMP: with the 1baa6de loader (msr 0x35 patches skipped on Intel) and xmark-273.bin keeping cpuid HTT, the installed
  system boots to the desktop at 2 and 4 cores in QEMU/KVM on a Haswell host (every AP TSC-synced). The stick default
  stays cpus=1 until real hardware and AMD are tested.

## Full menu bar (2026-12-10)

Five layers kept the 27.3 menu bar blank or partial. All are in the pipeline and the stick fix pass:

- fix273cs (`gen_cache.py`): a UserNotificationCenter alert takes SkyLight's secure cursor assertion, and WindowServer
  then denies every app activation. `XSecureCursorPositionTakeAssertion` now always refuses.
- fix273mb (gone since 2026-12-22): with MenuBarQFA on, WindowServer waits for MenuBarAgent's bar, which did not draw, so
  a FeatureFlags override kept the agent off. The cause was in m27aot (calls to ObjC methods through their IMP, and packed
  stack arguments of SkyLight's MenuBar.init); MenuBarAgent draws the bar now.
- fix273ksa: Keyboard Setup Assistant comes up for any keyboard it can't identify (nearly all PC keyboards) and takes
  the front without activating. The app is renamed `.disabled-by-anathema`.
- fix273cc (`gen_standin_fixes.py`, `tools/m27/fixes/fix273cc-remap.py`): the Tahoe ControlCenter stand-in binds 5
  imports 27.3 dropped weakly to NULL and crash-loops. They are remapped to surviving symbols.
- fix273sa: siriactionsd exits 1 when its sandbox self-check fails (always, here) and ControlCenter's main thread
  blocks forever on a synchronous VoiceShortcutClient call to it while building its main menu, so no clock or Control
  Center item. Its launchd job is moved to `com.apple.siriactionsd.plist.off`, so it is off for every account.

If the right side of the bar is empty again, `sample` ControlCenter and look for a synchronous XPC wait.

fix273sb (`guest/apply.sh`, `m27_apply.rs` and `anathema-rootapply`): with FuseBoard/enable_skybridge on (27.3's
default), WindowServer asks runningboardd synchronously on its main thread for every new client. On a Lenovo 83JN
runningboardd took up to 6.8 s and the pointer and the Apple menu froze for that long. A FeatureFlags override turns
it off.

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
  - mobilerepaird (every account): it checks Apple parts and needs CoreRepairCore and CoreRepairKit, which no x86 cache
    has, so it called a NULL import at every login.
  - endpointsecurityd and xprotectd (system): both end without the EndpointSecurity kext, which the collection
    does not have, and launchd kept starting them. To be on again once it has.

Finder crashed on Cmd+N, Cmd+F and the Computer window. Both causes were m27aot bugs:

- NodeCreateNewNodeQuery and NodeCreateSemanticNodeQuery take a NodeClientContext by value, which needs a typed
  signature in `bridge.rs`.
- `aot_call_vaint` cut nil-terminated variadic lists after ~24 items.

Step 40 recompiles from the build Mac's own /System, now 26C60. Those builds run on the 26C5056a userspace.

## Spotlight, corespotlightd, `say` (26C62, 2026-12-16)

One QEMU boot of a clean 26C62 pipeline install (1 vCPU, about an hour to the desktop):

- The Spotlight panel opens on Cmd+Space. It is `Siri AI.app`, translated by step 40; the older "no UI" note predates that.
  Typing into it was not tested.
- corespotlightd aborted 6 times: `-[CSSearchQueryContext compiledRankingFactsConfiguration]: unrecognized selector`.
  The x86_64 CoreSpotlight does not implement it (the arm64 one does). The one sender,
  `-[SPCoreSpotlightTask _makeSIQueryWithQueryString:queryContext:]` in SpotlightDaemon, now gets nil (fix273sq,
  `gen_cache.py`). Not booted with the patch yet.
- `say -o` still hangs. dasd waits for `com.apple.OSIntelligence.charging`, which launchd holds for ospredictiond and
  the process never opens: its macOS build has the class for it, but main doesn't make one. The installers now drop the
  name from the job, so dasd's lookup fails at once. With ospredictiond off, `say -o` returns but writes no sound: the speech
  extension ends with "plugin has invalid sandbox or container: error 22".
- Finder Cmd+N: not verified. PR #171/#173 fix the Finder freeze after login.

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
