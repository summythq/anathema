# m27 (macOS 27.3 x86_64 on QEMU) installer inventory

Read-only research, 2026-12-06. Scripts it names that are no longer in the tree (fix273*, exports273.sh, stream_root.sh, assemble.sh and others) are in git history. Sources: `~/aiyansclaude-work/m27/fix*/pay`, worktree `~/aiyansclaude-work/m27-273` (branch m27-273, `tools/m27/`, `tools/m27/r273/README.md`, `cache273.md`), `~/aiyansclaude-work/xboot-m27/tools/m27/aot` (branch m27-aot, uncommitted changes), debian `~/m27` (read-only ssh).
Helper lists in this directory: `dropped_all.txt` (611 arm-only Mach-O with no stand-in, missing from the target), `dropped_bundles.txt`, `dropped_toplevel_apps.txt`.

Two things first, because they change the whole shape of the installer:

1. **The target is not "27.3 plus a few patches". About 574 executables on it are macOS Tahoe 26.7 x86_64 binaries** (`~/aiyansclaude-work/m27/tahoe_x86`, `tahoe_x86b`, `tahoe_ext`, `tahoe_tpl`), standing in for 27's arm-only executables, with imports missing from 27 marked weak (`machox.py`) and 154 of them re-signed. That includes launchd, loginwindow, logind, diskarbitrationd, mds, the WindowServer launcher, and everything else not in the 8 m27aot builds below. A public installer that takes only a 27.3 installer cannot reproduce this. The options are a second user-supplied Apple input (a Tahoe 26.x x86_64 installer), or m27aot-recompiling every one of them (built OK for 976 of 1072, but only 8 have ever been booted on the 27.3 root). I found no document saying where `tahoe_x86*` came from (probably a Tahoe x86 install or recovery image); it is undetermined.
2. Everything was done by cumulative "fix passes" applied to `target.qcow2` by booting a Tahoe recovery guest. The target's state is the sum of about 45 images applied in order; there is no single script that produces it from scratch. Section 2 reconstructs the net effect.

---

## 1. Pipeline overview

```
 Apple inputs on the HOST (a 27.3 arm64e Mac today)           debian (QEMU/KVM, q35, 1 vCPU, 8G)
 ------------------------------------------------           ---------------------------------
 /System, /usr, /bin, /sbin  (arm64e + Rosetta cryptex)
 /System/Volumes/Preboot/Cryptexes/Rosetta  (x86_64 dyld cache, 27.3)
 Tahoe 26.7 x86_64 trees (tahoe_x86*, tahoe_ext)   [provenance unknown]
 KDK 26C5056a + KDK 25G342 (dortania dmgs)
```

| Step | What | Current script(s) | Output |
|---|---|---|---|
| A. export list | symbols exported by every x86 image, used to decide which stand-in imports to weaken | `tools/m27/r273/exports273.sh` (uses `nm -arch x86_64`, `file`) | `m27/exports_all.txt` |
| B. patched cache | take Rosetta x86 cache, apply 6 SkyLight/CoreDisplay/QuartzCore patches, re-sign each cache file with 4 KiB pages | `cacheport.py` (finds the 27.2.1 sites in 27.3), `resign_cache.py`, patched copy in `m27/cache273/`, signatures in `m27/fixpay273/` (+`list.txt`). Sites in `cache273.md` | cache + `.sig/.hdr` blobs |
| C. main root tar | stream 27 root as tar, every Mach-O thinned to x86_64, arm-only ones replaced by Tahoe stand-ins (or dropped) | `build_root.py` (via `r273/stream_root.sh`, zstd to debian `~/m27/r273/inst.img` at MiB 1) | 28.2 GB tar: 4259 thinned, 574 stand-ins, 611 dropped, 465 imports weakened |
| D. overlay tars | second stand-in batch, owner fix-ups, boot diag daemon; re-signed stand-ins (DSMOS-decrypted, weakened) with Apple identifier + entitlements | `build_overlay.py`, `build_signed.py` (154 re-signed; needs `codesign`, `dsmos` binary built from `dsmos.c`) -> `overlay2.tar` | placed after the main tar by `r273/assemble.sh` (writes `inst_final.sh`, MAINMB=27445) |
| E. blank target | APFS volume "M27" (UUID EC448544-7214-4858-BDD5-5065010092B7) from a blank UDIF made on the Mac | `udif_disk.py m27blank_ro.dmg blank.raw 36507222016` then `qemu-img convert -O qcow2` -> `target.qcow2` (~36.5 GB virtual) | blank target |
| F. unpack | boot Tahoe recovery (`stick_inst.img`) with inst disk; script untars onto M27, writes the cache 4 KiB signatures from `private/var/m27fix`, disables bluetoothd, creates user `anathema`; autologin + kcpassword only in test builds (`M27_AUTOLOGIN=1`) | `INST=r273/inst.img ./run.sh inst i273 5400` (14 min untar); script = `inst.sh` -> `inst_final.sh` | populated root |
| G. fix passes | ~45 numbered images, each `fix.sh` (#INST-M27 header, mounts M27) + tar of `pay/apply.sh` | `fixN/`, `m27/fix273*`, `r273/fix273*-apply.sh`; driven one at a time by debian `q273*.sh`, `qa273x*.sh`, `qb273*.sh` (`INST=r273/fixX.img ./run.sh inst ...`, wait for `fix: DONE`, then `chain155.sh` diag boot) | final target (last applied: fix273wv, 2026-12-06 20:23) |
| H. kernel files | `xkernel` = KDK 27.3 kernel patched by `kpatch_csvalid.py`; `xkc.bin` = kcbuild collection; `xmark.bin`, `xcp*.bin`, `BOOTX64.EFI`, `xargs.txt` | see section 4 | stick |
| I. stick | FAT image with `/EFI/BOOT/BOOTX64.EFI` and `/anathema/*` | `mkstick.sh` (mtools; sets `boot-uuid=` in xargs), `mkesp_mac.sh` (hdiutil), or the Windows `anathema-setup` crate. Current: debian `~/m27/stick_m27_273cs.img` | stick |
| J. boot | `MSTICK=stick_m27_273cs.img ./chain155.sh TAG` (diag boot) or `./run.sh boot TAG secs`. Disk is `snapshot=on` so boots never modify the target | `run.sh`: q35, KVM, `-cpu host`, 8G, `-smp 1`, vga std, qemu-xhci, OVMF, target on IDE | |

Existing Rust pieces that already do part of the "user supplies Apple media" job: `crates/anathema-media` (feed, ranged download, zip, plist, IM4P, AEA decrypt, APFS reader, dyld shared cache reader, KDK unpack) and `crates/anathema-setup` (Windows GUI; downloads pinned KDKs from dortania, builds `xkernel`+`xkc.bin` with `anathema-kc`, writes the ESP). The setup tool builds a stick **without** the csops kernel patch, `xmark.bin`, the display kext, or the entitlement-shim kext overrides, so it does not yet produce the stick the VM uses.

Test-user facts: user `anathema`, uid 501, password `anathema` (SALTED-SHA512-PBKDF2 blob in `fix273/pay/f37/shd.b64`), autologin via `kcpassword` (test builds only now). Public installer should generate its own and stops at the login window.

---

## 2. Target-disk modifications still in effect (ordered)

Notation: **KEEP** = needed for the current desktop; **REMOVE** = diagnostic/probe; **DECISION** = needs a call. Source column names the fix image.

### 2.0 Base build (not fix passes)

| # | What | Source | Status |
|---|---|---|---|
| 0.1 | Root = Data template + running system + Rosetta cryptex; every Mach-O thinned to x86_64; skip prefixes (System/Volumes, AssetsV2, Templates, Kernels, Assistant, kernelcaches, `.thumbnails`, `System/Library/dyld`, firmware, KernelCollections) | `build_root.py` | KEEP |
| 0.2 | 574 Tahoe stand-ins, 611 arm-only executables dropped (list: `dropped_all.txt`) | `build_root.py` | KEEP; see section 6 |
| 0.3 | 154 stand-ins re-signed ad hoc with original identifier + entitlements; imports weakened; DSMOS-protected segments (loginwindow, SystemUIServer, mds) decrypted offline (Blowfish-CBC key from the DSMOS kext, `dsmos.c`) because the kernel has no text crypter | `build_signed.py`, fix33 | KEEP |
| 0.4 | Patched Rosetta x86 cache (fix40/42/43/45/63 sites) + 4 KiB re-signature of all 7 cache files + DriverKit cache | `cache273.md`, `m27/fixpay273/list.txt` | KEEP |
| 0.5 | User `anathema` created, `.AppleSetupDone` touched, bluetoothd plist `.off` (autoLoginUser and kcpassword: test builds only, `M27_AUTOLOGIN=1`) | `inst.sh` | KEEP (regenerate credentials) |

### 2.1 Replay of 27.2.1 passes (`fix273`, payload `m27/fix273/pay/fN/apply.sh`)

| # | What | Source | Status |
|---|---|---|---|
| 1.1 | Strip `_PanicOnCrash` from all `/System/Library/LaunchDaemons/*.plist` | fix2 | KEEP (bring-up; daemon crashes become logs, not panics) |
| 1.2 | `.plist.off` (rename) for LaunchDaemons: AirPlayXPCHelper, ReportCrash.Root, analyticsd, audioanalyticsd, ecosystemanalyticsd, icloud.searchpartyd, mobileassetd, osanalytics.osanalyticshelper, security.cryptexd, watchdogd, wifianalyticsd; LaunchAgents `com.apple.ReportCrash*.plist` | fix5, fix68 | KEEP |
| 1.2b | `.plist.off` for LaunchDaemon PerfPowerServices: with no SMC it loops in PowerlogLiteOperators/libSMC and holds a whole CPU at the desktop | apply.sh, m27-apply | KEEP (loses the power and energy history in Settings) |
| 1.3 | `.plist.off` for mediaremoted and mediaremoteagent (daemons + agents) | fix7 | KEEP (exception path crashes the kernel) |
| 1.4 | WindowServer launcher (Tahoe stand-in): `BKTouchStream/BKTouchEvents/BKTouchDeliveryObservation` added to its embedded `__info_plist` BSServiceDomains; `.tahoe-orig` kept | fix21 | superseded by 1.9 binary |
| 1.5 | `/Library/Preferences/com.apple.CoreDisplay` `useIOP=NO`, `useIOP_onIG=NO` | fix39 | KEEP |
| 1.6 | `/var/db/.AppleSetupDone` moved to `.AppleSetupDone.anathema-off`; `/System/Installation` rmdir'd (so WindowServer lets windows order in pre-login) | fix56 | KEEP (note: contradicts inst.sh `touch`; fix56 wins) |
| 1.7 | WindowServer launcher re-signed with 27's ~50 entitlements (taken from the host's arm64e WindowServer); `.noent` kept | fix61 (binary `fix273/pay/f61/WindowServer`) | KEEP |
| 1.8 | `com.apple.WindowServer.plist`: StandardOut/ErrorPath -> `/var/log/ws.err` | fix62 | REMOVE (diag) |
| 1.9 | `com.apple.WindowServer.plist` EnvironmentVariables: `CA_DISABLE_OCCLUSION_CULLING` = 1 (bisected in #314: needed, the four others only forced full redraws) | fix65 | KEEP |
| 1.10 | `com.apple.InstallerProgress.plist` -> `.off` | fix67 | KEEP |
| 1.11 | logind (Tahoe stand-in) replaced by same binary re-signed with 27's logind entitlements (`com.apple.private.sessionowner.spi`, `sessionagent.spi`); `logind.tahoe-sig` kept | fix74 (`fixes/fix74-logind.ent`) | KEEP |
| 1.12 | diskarbitrationd (Tahoe) binary-patched: 22-entry 27-ordered MIG routine table built by an injected `dispatch_mach_mig_demux` redirect, re-signed; `.tahoe` kept | fix88 (`fixes/fix88-patch-da.py`, `fix88-demux27.S`; binary `f88/diskarbitrationd.fix88`) | KEEP (the .fix88 binary derives from the Tahoe binary; must be regenerated from user input) |
| 1.13 | `/Library/Preferences/com.apple.loginwindow` `autoLoginUser=anathema`, `/etc/kcpassword` | fix89 | TEST BUILDS ONLY (`M27_AUTOLOGIN=1`, `m27-apply --autologin`); shipped builds stop at the login window |
| 1.14 | User password hash + admin group membership (dslocal) | fix37 (re-run by fix273b) | KEEP |
| 1.15 | `UAUPlugins/ScreenTimeUAU.bundle` -> `UAUPlugins.off/` | fix93 | KEEP |
| 1.16 | `BTAudioHALPlugin.driver` moved to `/usr/local/disabled` (coreaudiod spin) | fix104 | KEEP |
| 1.17 | `MiniBuddyLaunch=false` in `/Library/Preferences/com.apple.loginwindow` (mode 600 root) and `~anathema/Library/Preferences/com.apple.loginwindow` (501:20, 600) | fix105 | KEEP |
| 1.18 | `/usr/local/bin/m27diag.sh` + `com.anathema.m27diag` LaunchDaemon (from `build_overlay.py`), `winprobe_pl` | every fN, fix106 | REMOVE (diag; fix106 also adds `winlist`) |

### 2.2 27.3-only passes (in application order, net effect)

| # | What | Source | Status |
|---|---|---|---|
| 2.1 | dslocal: copy every user/group/record the recovery environment has and the root lacks into the root's `nodes/Default`, chown root:wheel, chmod go-rwx, redo fix37. Needed because the template dslocal is unreadable on the host (opendirectoryd panics with no system users/groups) | fix273b | KEEP; on a real installer the data comes from the installer's own template, so this may vanish |
| 2.2 | `usr/libexec/init_featureflags` -> `.tahoe` and a shell wrapper that runs it, logs, `exit 0` (Tahoe stand-in aborts, launchd panics) | fix273c | KEEP |
| 2.3 | UAU plugins: all moved to `UAUPlugins.off` then (fix273f) all back except `CalendarMigrationUserAccountUpdaterPlugin.bundle` (sync NSXPC to remindd never replies) and `ScreenTimeUAU.bundle`; fix273g also moves `MiniLauncherPlugin.bundle` aside (sets MiniBuddyLaunch) and rewrites MiniBuddyLaunch=false. **Net: 3 plugins off (CalendarMigration, MiniLauncherPlugin, ScreenTimeUAU), 34 of 37 run. fix273e (all off) is superseded.** | fix273e, f, g | KEEP |
| 2.4 | aot swap #1: Dock, Finder, SystemUIServer, WallpaperAgent, WallpaperControlsExtension, WallpaperIntents (stand-ins kept as `X.tahoe-standin`, mkdir `/usr/local/aot`, `/usr/local/aot/list.*`) | fix273h | KEEP as a mechanism; binaries superseded (2.14-2.19) |
| 2.5 | WallpaperAgent builds re-signed without `com.apple.security.app-sandbox` (3 builds) | fix273k (+ `strip_sandbox.sh`) | superseded by 2.14 (the fresh builds keep app-sandbox and rely on 3.2-3.4) |
| 2.6 | Cache patch: libsystem_secinit AppSandbox skip, sandbox_init_with_parameters and sandbox_apply_bytecode -> return 0; re-sign `.06` and main | fix273m | KEEP (section 3) |
| 2.7 | Cache patch: `TCCAccessLaunchDisclosurePromptIfNeeded` -> ret; re-sign main | fix273o | KEEP |
| 2.8 | `~anathema` chown -R 501:20, create `Library/{Containers,Group Containers,Daemon Containers,Application Support,Caches,Preferences}`, modes 755 home / 700 container roots | fix273t | KEEP |
| 2.9 | Cache patch: libxpc `_xpc_objc_main` sandbox_check trap `75 10 -> eb 10`; re-sign main | fix273y (applied after fix273wm) | KEEP |
| 2.10 | WindowManager swap (recompiled) | fix273wm, wb (sret), wk | superseded: final is the fix273wk build |
| 2.11 | Wallpaper store: `~anathema/Library/Application Support/com.apple.wallpaper/Store/Index.plist` -> image extension, `Files` = `file:///System/Library/Wallpapers/.default/DefaultAerial.jpg` (was Electric Blue until 2026-12-10), Configuration = `ImageWallpaperConfiguration{placement:4, backgroundColor{components [0.2549,0.4118,0.6667,1], colorSpace bplist "kCGColorSpaceGenericRGB"}}`, EncodedOptionValues `{values:{placement:{picker:{_0:{id:FillScreen}}}}}`. Applied to AllSpacesAndDisplays and SystemDefault. chown 501:20 the `Store` dir, its parent `com.apple.wallpaper`. Old file kept as `.fix273wn-old` | fix273wg/wh (superseded), **fix273wn** (final; `fix273wn/pay/Index.plist`, generated on the host with Apple's own Codable types, `r273/wallpaper/imagefile_cfg.swift` was the earlier try) | KEEP. I decoded the final plist: **no host bookmark and no host path inside** (the bookmark was only in the fix273wh variant). Static data, portable as is; the generator for the configuration blob is not in the repo (the Swift file is the older attempt) |
| 2.12 | `Library/Preferences/Logging/com.apple.system.logging.plist` `Enable-Private-Data=YES` | fix273wj, wp, wq, wr, ws, wt | REMOVE (diag) |
| 2.13 | Probe daemon `m27.wtest` (`/Library/LaunchDaemons/m27.wtest.plist`, RunAtLoad) plus `/usr/local/aot/{wtest.sh,excwatch,exccatch,cs.pl,mbq,mbar,wt.libs}` | fix273i..fix273wv (every probe re-installs it; wv's is the last) | **REMOVE** (the daemon still exists on the target and runs every boot). fix273k removed it once, later probes put it back |
| 2.14 | aot builds of Dock, SystemUIServer, WallpaperAgent (runtime fixes: typed objc send, HFA return, sret; RetExt Swift bool) | fix273wl | KEEP (final) |
| 2.15 | aot builds of WallpaperControlsExtension, WallpaperIntents (fresh, sret + RetExt) | fix273wd | KEEP (final) |
| 2.16 | aot Finder with TLV thunk fix | fix273wo | KEEP (final) |
| 2.17 | aot WindowManager (typed send + sret) | fix273wk | KEEP (final) |
| 2.18 | aot MenuBarAgent binary **added** (no stand-in; `.aotadded` marker). The `.app` dir with Info.plist, PkgInfo, Assets.car, loctables, CodeResources was already on the target, only `Contents/MacOS/MenuBarAgent` was missing, so only the binary was really added (log: "exists, not added" for the 7 resource files) | fix273wu (swap, found "missing"), **fix273wv** | KEEP; result of the boot after this (b273zy) was not finished when I looked, so the effect is unverified |
| 2.19 | Reverted, not in effect: fix273x (sandbox stripped from the 11 wallpaper appexes; ExtensionKit refuses them), undone by fix273xb | fix273x/xb | n/a |

Final aot set on the target = 8 binaries: Dock, Finder, SystemUIServer, WallpaperAgent, WallpaperControlsExtension, WallpaperIntents, WindowManager (`System/Library/CoreServices/...`; the two appexes under `WallpaperAgent.app/Contents/PlugIns/*.appex/Contents/MacOS/`), MenuBarAgent. The earlier aot37r (53), aot38r, aot39r (112), aot40c, aot41c payloads exist (`m27/aot*r`) but were **not** applied to the 27.3 target (the debian log shows only the fixes above).

Pure probes (REMOVE or never needed, no persistent state beyond 2.12/2.13): fix273i, j, l, n, p, q, r, s, u, v, w, wa, wc, we, wf, wi, wj, wp, wq (the autohide probe only logs; I grep'd all `wtest.sh` for defaults write, plutil edits, mv, launchctl disable, none found), wr, ws, wt, z, za.

### 2.3 Edits the stand-in tree implies but nobody listed

- `X.tahoe-standin`, `X.tahoe`, `.noent`, `.tahoe-sig`, `.tahoe-orig`, `.dsmos-orig`, `.sandboxed`, `.orig62`, `Index.plist.*-old` backups are all left on the target (disk clutter, not needed).

---

## 3. x86 dyld shared cache patches

Files are `System/Library/dyld/dyld_shared_cache_x86_64` (main) and `.06`, from the **Rosetta cryptex** (`/System/Volumes/Preboot/Cryptexes/Rosetta/System/Library/dyld`), not from the arm cache. Offsets are 27.3 (26C5056a) specific.

**Patching** is raw byte writes: pre-patch on the host copy (`m27/cache273/`) for the first six; fix273m/o/y apply by `dd` on the target (`bs=1 seek=<off> conv=notrunc`). Offsets are in the main file unless noted.

| Patch | Offset (main) | Bytes | What |
|---|---|---|---|
| fix40 UseIOPresentment | 127250272 (0x795af60) | 803d16 -> 31c0c3 | CoreDisplay `UseIOPresentment()` returns false |
| fix42 MetalDevice assert | 127477335 | 740a -> 9090 | |
| fix43 display-state decode | 96363027 | e8c030faff -> 0f1f440000 | nop `decode<bool>` call (Rosetta CoreDisplay encodes an older state format) |
| fix45 mode gate | 96365144 | 05 -> 7f | version gate |
| fix45 record gate | 96366544 | 04 -> 7f | version gate |
| fix63 ogl prepare_layers_roi assert | 287514501 | 0f847b0f0000 -> 660f1f440000 | |
| fix273m secinit (`.06`) | 545962601 | 741c -> eb1c | `_libsecinit_initializer` skip AppSandbox block |
| fix273m sandbox_init_with_parameters | 355387396 | 554889e5 -> 31c0c390 | xor eax,eax; ret |
| fix273m sandbox_apply_bytecode | 355398258 | 554889e5 -> 31c0c390 | |
| fix273o TCC launch disclosure | 239446580 | 55 -> c3 | `TCCAccessLaunchDisclosurePromptIfNeeded` |
| fix273y libxpc `_xpc_objc_main` | 133792766 | 7510 -> eb10 | skip the `ud2` when `sandbox_check(getpid())==0` |
| unwind273 libdispatch CIE personality | 144165337 | 9b04000000 -> 1b48abbbfa | pcrel straight to `___objc_personality_v0` instead of through a slot that holds CFA bytes (Apple bug, `cache273.md`) |

Note the table in `cache273.md` says "Not verified in a boot yet: whether 27.3's x86 CoreDisplay still writes the older display-state format (if not, drop fix43/45)". Also fix273m patches are not covered by the `.01-.05` files.

**Re-signing** (needed because the x86_64 kernel rejects the 16 KiB-page signatures of the Rosetta caches): `resign_cache.py src out` rewrites the SHA-256 code directory with 4 KiB pages (page 0 hashed with the new header size), prints the new size, writes `<out>.sig`. The caller then writes: `.sig` at `codeSignatureOffset`, the new size (u64) at header offset 0x30 (`.hdr`, 8 bytes at offset 48). In fix passes: `dd if=main.sig of=$C bs=16384 seek=55764` (main, 913637376 / 16384) and `.06` `seek=69534`; `main.hdr` at `bs=1 seek=48`. Sizes: main sig 7143424, `.06` 8912896. The ad-hoc signature has no CMS and no team; the kernel only checks page hashes. `fixpay273/list.txt` has offsets for all 7 files plus the two DriverKit caches. After each cache edit the main signature must be recomputed from the whole patched file (fix273o and y rebuild main.sig on top of all earlier patches; "all four main patches applied to a pristine copy"). `m27fix` sigs live at `private/var/m27fix` on the target (kept; inst.sh uses them).

No arm cache patching is involved. The kernel-side companion is the loader's `AMFI_STANDIN` shared-cache patch (SF_RESTRICTED, section 4).

---

## 4. Kernel and loader patches

Stick files (`/anathema/` on the FAT ESP, `stick_m27_273cs.img`): `xkernel`, `xkc.bin`, `xmark.bin`, `xcp.bin`, `xcp2.bin`, `xcp3.bin`, `xargs.txt`, `xpatch-amd` (flag file), and `/EFI/BOOT/BOOTX64.EFI` (81408 B, built from `crates/anathema-xboot` for x86_64-unknown-uefi).

`xargs.txt`: `-v keepsyms=1 debug=0x14e npci=0x3000 dart=0 cpus=1 kt_fixed_zones=200 kt_var_heaps=6 rd=uuid boot-uuid=<root volume UUID> ipc_control_port_options=0 serial=3 anxlog=1 dk=0x8001 anxcsrint=1`.

1. **xkernel** = KDK 26C5056a kernel (sha256 1ca826ab..., UUID 25A80498-96C2-3F44-993F-060B5B3734D6) run through `tools/m27/kpatch_csvalid.py IN OUT`: four `je` -> nop at 0xffffff80007fdd16, 0x...7fe192, 0x...7fe2f4, 0x...7fe5c7 (CS_SIGNED gates in csops_internal) plus CS_OPS_STATUS: `750f -> eb0f` at 0x...7fe073 and `4181ce00100000 -> 4181ce00000020` at 0x...7fe084 so status reports CS_SIGNED. Result on debian: `r273/xkernel_cs3` (md5 745f8bbc...). Fixes containermanagerd NOT_CODESIGNED and the user tccd base dir.
2. **Loader patch tables** (`crates/anathema-xboot/src/patches.rs`, all verified to apply on the 27.3 kernel, run with `patches_vs_kernel` test): `AMD_PATCHES` (28, only MSR ones on Intel), `AMFI_STANDIN_PATCHES` (SF_RESTRICTED cache-map bypass, csrctl allow-unrestricted-fs, no taskgated upcall, csops self-entitlements, platform UUID publish/early make, mach_port_is_connection_for_service 46->20, skip sandbox JIT question), `NOKEXT_PATCHES`, `KEXTD_BUSY_PATCHES`, `WORK_INTERVAL_PATCHES`, `EARLY_VM_PATCHES` (skip commpage time updates, arcade_ast, x86_64_protect_data_const, trust_cache_runtime_init; early vm stub, pv repair, static-collection flags), `CSR_INTERNAL_PATCHES` (enabled by boot-arg `anxcsrint=1`: apple-internal allowed, needed by SecurityAgent). Caves: early vm stub 0xc4d700, pv repair 0xc4d800, AMFI constraint cave 0xc4d900, xcp 0xc4da00, amd cave 0xc4dc00, xcp2 0xc4dc40. The loader also publishes `/chosen/boot-uuid` from the boot-arg and builds a minimal device tree, framebuffer, EFI runtime stub. Just before the hand-over it shrinks an NVIDIA display card's BAR1 over 256 MiB to 256 MiB through its resizable BAR capability, at the same address (`rebar.rs`: IOPCIFamily cannot place a BAR over 1 GiB); boot-arg `anxrebar=0` turns that off.
3. **xcp.bin / xcp2.bin / xcp3.bin**: commpage creation and map hooks; `xcp3` registers the Sandbox stand-in MAC policy (syscall hook returns 0) and loads the personality-less kexts (lifs, tmpfs, compression). Built with `tools/mkxcp.sh` from `commpage_stub.c`, `commpage_enter.c`, `loadkexts.c`. The 27.3 copies are `crates/anathema-setup/assets/xcp*.bin` (modified, uncommitted).
4. **xmark.bin** (`tools/m27/debian/xmark-273.bin`, 1728 B, 34 entries): early marker hooks ported from the 27.2.1 blob with `xmark-port.py OLD NEW IN OUT --drop 102550`, which drops the `__HIB` #GP trampoline entry (it hung the VM on any user #GP) and adds the AMFI launch-constraint cave (`xmark-add-amficm.py`, `amfi-cm-cave.s`): `__mac_syscall("AMFI", 0x66)` returns ENOPOLICY -> cave writes error_code 0 so libxpc's LWCR assert passes. **No generator for the original 33-entry blob exists in the repo** (undetermined where it came from; it was recovered from the real-hardware bring-up). The bring-up stick's md5 was fa41b845...; the shipped blob now differs from it in one byte (md5 4037bf40...): entry 32 (site 0x3e6fed, the cpuid result masks) no longer clears CPUID.1:EDX bit 28 (HTT), because with HTT off the kernel gets 1 logical cpu per package against 2 cores and panics in `cpu_thread_alloc` (`nPThreadsPerCore` = 0, divide by zero) on any machine with 2 or more cores. The same cave still clears hypervisor, x2APIC and MONITOR in ECX. `r273/stick273/xmark.bin` is a different 1728 B build.
5. **xkc.bin** (kernel collection): `kdk/mkkc_ana.sh`-style `kcbuild.py` run: kernel = KDK 27.3, `--ext` = AnathemaAccel kext dir, KDK 25G342 (Tahoe) Extensions, KDK 26C5056a Extensions, `--prefer-last` for the 7 kec/security roots, `--override` entitlement-shim copies from `kdk/ext_ovr273/` (lifs, CoreAnalyticsFamily, IOHIDFamily, IOGraphicsFamily, IOAcceleratorFamily2, AppleGPUWrangler, AppleGraphicsDeviceControl; the import `copyClientEntitlement` renamed to `OSBoolean::withBoolean`), `--strip` AppleImage4/CoreTrust, `--codeless com.apple.driver.AppleMobileFileIntegrity`, base 0xffffff8002000000, roots `tools/kc-roots.txt` + IOSurface, IOAcceleratorFamily2, AppleGPUWrangler, AppleGraphicsDeviceControl, `net.summyt.anathema.accel`; then a byte patch of the IONDRV timing id (`48b86c636564aaaaaaaa` -> `...00000000`, 2 hits) -> `xkc_273p.bin`. 74 kexts (58 with code), 3 unresolved AMFI symbols (expected). **The exact 27.3 command was not saved as a script** (only `kc273.log` and the README describing it); the 27.2.1 script is `kdk/mkkc_ana.sh`. **AnathemaAccel** (own IOAccelerator/AGDC display kext for QEMU VGA, source `m27/kext/AnathemaAccel`, `build.sh`) is a source-built component that must be compiled with the kernel SDK headers.
6. Kernel inputs come from KDK 26C5056a (dortania) + Tahoe KDK 25G342, both pinned in `crates/anathema-media/src/kdk/pin.rs`.

---

## 5. AOT recompile set (m27aot)

**Tool**: Rust crate `xboot-m27/tools/m27/aot` (branch m27-aot, **uncommitted work in the tree** including the sret, RetExt, typed-send, HFA, TLV fixes the 27.3 builds depend on). No Cargo dependencies. Pipeline: parse arm64e Mach-O (own `macho.rs`), lift each function to C (`lift.rs`), compile with `clang -target x86_64-apple-macos14.0` (plus C runtime `rt/aot_rt.c`, `aot_abi.c`, `aot_x86.s`, optionally `aot_cxx.cpp`), `ld -r -arch x86_64`, own linker (`link.rs`) writes the output Mach-O with original segments byte-exact and an `__XTEXT/__XDATA` extra, then `codesign -s - -f -i <input identifier> [--entitlements ents.plist]`. Env: `AOT_MAPFILE`, `M27AOT_LOADONLY`, `M27AOT_SRET_LOG`. Run time diagnostics go to `/tmp/m27aot.log`; debug trace files `/usr/local/aot/trace.<name>`.

**Final binaries on the 27.3 target** (inputs: the arm64e Mach-O at the same path on the 27.3 host; entitlements are read from the original with `codesign -d --entitlements - --xml` and passed through, `batch_standins.py`; the aot output keeps the original's signing identifier):

| Binary | Path | Applied by |
|---|---|---|
| Dock | `System/Library/CoreServices/Dock.app/Contents/MacOS/Dock` | wl |
| Finder | `.../Finder.app/Contents/MacOS/Finder` | wo |
| SystemUIServer | `.../SystemUIServer.app/Contents/MacOS/SystemUIServer` | wl |
| WallpaperAgent | `.../WallpaperAgent.app/Contents/MacOS/WallpaperAgent` (keeps app-sandbox entitlement, relies on cache patches 2.6/2.9) | wl |
| WallpaperControlsExtension, WallpaperIntents | `.../WallpaperAgent.app/Contents/PlugIns/*.appex/Contents/MacOS/*` | wd |
| WindowManager | `.../WindowManager.app/Contents/MacOS/WindowManager` | wk |
| MenuBarAgent | `.../MenuBarAgent.app/Contents/MacOS/MenuBarAgent` (new file) | wv |

Older/other lists (for reference; not applied on 27.3): aot37r = 53 `/usr/bin` tools, aot38r = WallpaperAgent + 2 appexes (note: old 27.2.1 Tahoe WallpaperAgent linked arm-only DynamicDesktop; 27's does not, so there is **no DynamicDesktop closure to build on 27**), aot39r = 112 sbin/libexec, aot40c = ibv tools + rdma libs + CentauriController + usbcfwflasher, aot41c = corerepaird, mobilerepaird + CoreRepair libs. `standin_keep.tsv` keeps `shortcuts` and `rosetta`. Full-batch status for 27.3 (`work/all/results.tsv`): 976 ok, 91 built-with-traps, 5 skip, 0 fail of 1072; skipped because unreadable on a host: `sudo`, `security_authtrampoline`, `cupsd`, `visudo` (setuid; "need the 27 installer payload").

**Arm inputs**: the host's `/System` etc. (an actual running 27.3 arm64e Mac). I verified on this host that all 8 binaries are **arm64e-only** (`lipo -archs`: `arm64e arm64e`, i.e. two arm64e slices, no x86_64 slice), so they are not universal. The x86 install missed them because the Rosetta cryptex and the Tahoe tree have no x86 version (`MenuBarAgent` is new in 27; the others had Tahoe stand-ins). Installer payload: **not checked**. The local `ia27/Install macOS 27 Golden Gate.app` is only the 33 MB launcher; the OS image (SharedSupport) is not on disk, so I could not confirm the arm64e slices are present in it, though the host's sealed system volume is installed from the same payload, so they should be (APFS reader exists in `anathema-media`).

**Host tool requirements (hard macOS dependency today)**: `clang` with macOS headers (rt includes `mach/mach.h`, `mach-o/dyld.h`, `pthread/introspection.h`, `execinfo.h`, `sys/ucontext.h`, libc++ headers), Apple `ld` (`ld -r -arch x86_64`), `codesign` (ad-hoc, `-i`, `--entitlements`; also used to read identifiers/entitlements of the input), `chmod`; `batch_standins.py` also uses Python and `codesign -d`. The arm-cache un-caching scripts (`dsc_uncache.py`, `dsc_normalize.py`) need `dyld_info -arch arm64e -exports` and the host's own arm64e cache. `build_signed.py` uses `codesign`. Build-time host SDK is implicit (no `-isysroot`; relies on default SDK). Output runs only on the macOS x86 userland because it links against 27's own x86_64 dylibs and the cache.

**Portability**: lifter/linker/macho parser are pure Rust and could run anywhere. Blockers for Linux/Windows: (1) clang needs a macOS SDK (headers, tbd stubs; the SDK is Apple-licensed, redistributable only from Xcode) for the C runtime; (2) Apple `ld64` for `-r` merge (a Mach-O-capable relocatable linker, e.g. lld's `ld64.lld -r`, may work; untested); (3) `codesign`: need an ad-hoc signer that produces a valid CodeDirectory with identifier + entitlements (rcodesign/`apple-codesign` is a candidate; untested); (4) reading the entitlements from the input (Rust plist/CMS parse); (5) the un-cache scripts need `dyld_info`. The arm64e input must be extracted from the APFS sealed system image, then cache-resident images from the arm cache (`anathema-media/dsc.rs` exists). Nothing was tried on Linux or Windows; the status is undetermined.

**Entitlements handling**: always the input's own entitlements; the output is signed ad hoc with the input's identifier. Exception on host tests only: loadonly copies re-signed without entitlements. On the target, the kernel has no AMFI, so entitlements are not enforced, but xpc/launchd/TCC read them. fix273k's removal of app-sandbox was reverted (fresh builds keep it).

**Runtime fixes baked into the recompiler** (all uncommitted in the m27-aot tree, needed for the 8 builds): sret x8->rdi for generic C imports (SkyLight, CG, CA), `Kind::RetExt` (`swift_dynamicCast` returns only `al`), typed objc send P_TYPED direct-call and HFA >16 B returns, TLV thunk `aot_tlv` (arm `__thread` descriptors), chkstk, NZCV across calls, Swift async `ret 8`, sigaltstack, `$INODE64`/`$1050`/`$LEGACYMAC` binding, MIG-style variadics tables (`variadic_db.rs`, `csig_db.rs` generated from SDK headers by `gen_*.py`).

Known recompiler gaps affecting the desktop: Finder: one remaining abort `assertion failed: libxpc.dylib + 97151` (launch_extension_check_in_live_4UIKit) was reported at b273zo, later runs show Finder stable; Dock icon requests block 50-70 s (iconservices store missing); menubar window stays at y=-30 (MenuBarAgent added in wv to fix; result unknown); no C++/ObjC exception unwinding through lifted frames; no setjmp/longjmp.

---

## 6. Gaps and risks for a public installer

Inputs the installer cannot get from "a 27.3 installer" alone:

1. **Tahoe 26.7 x86_64 executables** (574 in the root: launchd, loginwindow, logind, diskarbitrationd, mds, init_featureflags, ~570 others, plus `tahoe_ext`/`tahoe_tpl`, plus stand-in sources for the cache-less tools). Either require a second Apple installer, or replace each with an m27aot build. Only 8 aot builds have been booted on 27.3; critical daemons (launchd, loginwindow, logind, diskarbitrationd, WindowServer launcher) have never been run recompiled, and `aot39r` excluded "critical ones". Their patched versions (fix61, fix74, fix88, DSMOS decrypt) are binary edits of the Tahoe files.
2. **Missing executables.** 611 arm-only executables were dropped (no Tahoe build), so their bundles exist on the target without a binary. `dropped_toplevel_apps.txt` (145 app bundles) / `dropped_all.txt`. Because `build_root.py` copies the bundle directories and resources as plain files, these are bundles with a missing `CFBundleExecutable`, exactly like MenuBarAgent. Evidence is the build log, not a scan of the disk (I did not boot or mount it). Notable:
   - CoreServices (14): AirDropUI, AirPlay Receiver, AuthorizationPromptService, ClockAngel, MacInCallService, MediaRemoteUI, MediaRemoteUIService, Medical Imaging Calibrator, **MenuBarAgent** (now fixed by wv), PreloginSystemBannerRenderer, Rosetta 2 Updater, ServicesPaymentAngel, SettingsPlaceholder, WidgetRenderer_Activities, plus `Dock.app/Contents/XPCServices/com.apple.dock.external.extra.arm64.xpc`.
   - Essentially every app in `/System/Applications` (about 70 incl. Utilities: App Store, Calendar, Mail, Messages, Photos, Preview, Safari-adjacent apps, System Settings, Terminal, TextEdit, Activity Monitor, Disk Utility, Console, Screenshot, ...). **There are no user apps on the desktop** apart from what runs as the 8 aot builds and Tahoe stand-ins.
   - 41 Input Methods, 82 PrivateFrameworks bundle executables, 21 ExtensionKit, 15 DriverExtensions, Library/Apple (XProtect, MobileDevice helpers), 17 PowerShell files, 14 `usr/libexec`, 9 `usr/bin`, 3 `usr/libexec/rosetta`.
   - The installer should list bundles whose `CFBundleExecutable` is missing after unpack, and offer them to m27aot as a generic pass (a verified, boot-tested list does not exist).
3. **Hand-made, non-reproducible items:** 574-stand-in provenance (above); xmark.bin's original 33 entries (no generator); the 27.3 kcbuild command line (not saved); `shd.b64`/`kcpassword` blobs; `fix88-patch-da.py` output binary built from Tahoe diskarbitrationd; WindowServer `.ent`/entitlement plists taken from the host's WindowServer; `fix273b` copies dslocal from a recovery guest; the blank APFS volume with a fixed UUID made on a Mac (`m27blank_ro.dmg`, UUID baked into `xargs.txt boot-uuid`); `Index.plist` Configuration blob made once on the host (reusable as a static file).
4. **Process dependencies on macOS:** step F boots a Tahoe recovery guest (`stick_inst.img`, `ws_inst.img`) just to untar onto APFS and run `chown`, `plutil`, `defaults`, `dscl`, `diskutil enableOwnership`. A cross-platform installer needs an APFS writer (`anathema-media` has a reader only) or another way to populate the volume; this uses Tahoe recovery (more Apple binaries). Steps B/C/D also use host `codesign`, `file`, `nm`, `dyld_info`, `lipo`-style tools.
5. **Host-specific data:** `exports_all.txt` is generated from the host's x86 cache + on-disk x86_64 files + the Tahoe trees (so it is tied to the exact build set); `build_root.py` reads the **running** host (`/System`, `/usr`, `/bin`, `/sbin`, `/etc`, `/var`) rather than the installer image; `Index.plist` has no host data (checked); the aot builds were made by the host's own `codesign` identifiers; `owner_of()` takes ownership from host files; the Mac must be 27.3 exactly (26C5056a): cache offsets and all patch sites are build-specific, any other build needs `cacheport.py`/`kmap.py`/`kwin.py` re-porting.
6. **Only verified in QEMU/KVM on debian (Haswell i5-4570, `-smp 1`)**: nothing has been booted on real hardware under 27.3. SMP=2 panics early. A cold boot to desktop takes about 5-12 minutes; intermittent hangs about 1 in 7 boots. Real GPUs untested (software compositor via AnathemaAccel + IONDRV; aerial wallpapers can't render, thus the static image config). `kern.bootuuid`, csops, containers, TCC all depend on kernel patch try 3 that has only been booted on this stick.
7. **Security/behaviour trade-offs to disclose:** no Sandbox policy (sandbox_init no-ops, libsecinit skips AppSandbox, libxpc check skipped), AMFI codeless with stand-in answering "match" for launch constraints, csops reports CS_SIGNED for all processes, apple-internal CSR bit set for every process (`anxcsrint=1`), crash reporting/analytics/mediaremote/cryptexd disabled, SIP-style file flags absent, ad-hoc signatures everywhere, autologin with a known password.
8. **Uncommitted state:** m27-aot tree has the recompiler owner's uncommitted sret/RetExt/typed-send/TLV work; the m27-273 worktree has modified `anathema-media`, `anathema-setup/assets/xcp*.bin`, `kernel_files.rs`, README/FAQ. All `fix*` dirs live outside git in `~/aiyansclaude-work/m27` and contain Apple binaries.
9. **Unknown or unverified:** result of the last boot (b273zy, fix273wv) was still running when I looked (no diag file yet), so whether MenuBarAgent works is unknown; whether the 27.3 installer image contains the same arm64e bytes as the host (not checked); portability of m27aot off macOS (not tried); Windows/Rift hardware status for 27.3 (not covered by these notes).
10. **Cleanup the pipeline must do that the current target hasn't:** remove `m27.wtest` + `/usr/local/aot/{wtest.sh,excwatch,exccatch,cs.pl,mbq,mbar}`, `com.anathema.m27diag` + `m27diag.sh` + `winprobe_pl`/`winlist`, WindowServer stderr redirect (fix62), Logging `Enable-Private-Data`, all backup suffix files, `diag.img` plumbing (chain155 reads a raw 16 MiB disk starting "M27DIAGDISK").
