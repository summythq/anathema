# m27 pipeline: macOS 27.3 x86_64 for QEMU, from the user's own Apple media

[run.sh](run.sh) assembles a target disk and a separate EFI image for QEMU. The [USB packaging step](../usb/README.md) creates a whole disk with both partitions. Both the EFI image and the whole disk can be named `stick.img`.

> [!IMPORTANT]
> The 27-only target and the build dependencies are at different stages. The [target list](aot_targets.txt) includes 1,008 programs, including `launchd`, and step 70 links 27.3 kexts. The scripts still check for legacy inputs in [preflight](00-preflight.sh), step 10 and the guest helper. The input list below documents those dependencies for maintainers. Do not introduce Tahoe binaries into new builds. See [current results](../../../../PROGRESS.md) and the [migration notes](../NO_TAHOE.md).

## Inputs

- **This Mac:** Apple Silicon, macOS 27.3 (26C62) exactly, with Rosetta installed. The 27.3 system, its data
  template and the Rosetta x86_64 dyld cache are the source of the root. The recompiler processes the paths in `aot_targets.txt`. The Mac steps use Xcode (clang, ld, codesign, SDK), Rust from rustup with the `x86_64-unknown-uefi` target, python3 and zstd.
- **Legacy extraction.** Step 10 still fills the old stand-in directories using the 25G342 manifests. The root builders skip stand-ins for the paths handled by step 40.
- **Target KDK.** Extract 26C60 under `$KDK_DIR/k_26C60/kdk_files` (`KDK_DIR` defaults to `$WORK/kdk`). There is no
  26C62 KDK, and 26C60 has the same kernel source. Both builds are set in `builds.conf`; `../PORT-26C62.md` lists what
  is ported to 26C62 and what is not yet. Preflight and both step 70 scripts check for a nonempty `System/Library/Kernels/kernel` file and a `System/Library/Extensions` directory. See [KDK preparation](../../../../docs/m27-linux.md#2-apple-inputs).
- **m27aot** (`AOT_DIR`, default `tools/m27/aot` in this repo), the arm64e -> x86_64 recompiler with
  the 27.3 runtime fixes (sret, TLV, typed send, HFA, indirect sret).
- **A QEMU/KVM host** (`DEB`, default `debian-lan`, work dir `DEBDIR`, ~70 GB): qemu-system-x86_64, OVMF, socat,
  pnmtopng, zstd. It also needs the install helper (`~/m27/stick_inst.img` from `mk_helper_stick.sh` + `ws_inst.img` from `mk_helper_mac.sh`, see Gaps).

## Getting Apple's installers (`fetch_apple.py`)

`fetch_apple.py BUILD --dest DIR` finds BUILD in Apple's own software update catalogs (swscan.apple.com, no login:
25G342 is product 142-54128 and 26C62 is product 142-81311, both in the public catalog). It downloads
only the installer app (the pkg's `Payload` member, 13-18 MB), shows that app's `License.html` and asks the user to
type `AGREE`. Anything else stops it before SharedSupport.dmg is downloaded. The license text and an acceptance
record (build, sha256 of the text, UTC time) go to `DIR/license/`. `--license-only` fetches and saves the license
without downloading anything else. `--accept-license` (or `ACCEPT_APPLE_LICENSE=1` for step 10) is for unattended
runs by someone who has already read and accepted it. It needs only python3 and curl.

Note: 26C62 and Tahoe 25G342 come under the normal macOS software license agreement (the release candidate this tree
targeted before, 26C5056a, came under Apple's pre-release seed agreement).

## Step order

The table below follows the Mac workflow. On [Linux](../../../../docs/m27-linux.md), the default `INSTALL=host` path inserts step 05, uses the portable scripts, and replaces 60/80 with 81/82 before building the EFI image in step 70. Step 90 boots the two disks together.

Settings are in `config.sh`, and any of them can be overridden from the environment: `WORK` (host work dir, default
`~/m27pipe`), `NAME` (image names on the QEMU host, default `pipe273`), `M27_USER` (login user, default
`anathema`), `JOBS`. The workflow stores the login password in `$WORK/credentials/password` and prints it when `run.sh` finishes: the installed system stops at the login window and that password is typed there. `M27_AUTOLOGIN=1` (default `0`, test builds only: VM test machines, the USB installer test stick) adds autologin (`autoLoginUser`, `/etc/kcpassword`, no lock screen after an auto-login); step 50 then puts `creds/kcpassword` and the marker `creds/autologin` into the payload, `81-install-host.sh` passes `--autologin` to `m27-apply`, and `guest/apply.sh` (step 80) reads the marker. Keep build logs and autologin images private.

| step | what | output |
|---|---|---|
| 00-preflight | host build, tools, inputs, QEMU host | |
| 10-tahoe | Tahoe stand-ins from the installer's system payload (`pbzx_stream.py` into `aa extract`), sha256 checked | `$WORK/tahoe_x86`, `tahoe_x86b` |
| 20-exports | symbol export list (x86 cache via `dsc_extractor.bundle`, on-disk x86_64 files, the arm64e cache's exports via `dyld_info` as the working target had them, stand-ins) | `$WORK/exports_all.txt` |
| 30-root | `build_root.py` (main root tar), `build_overlay.py` (2nd stand-in batch, no diag daemon), `build_signed.py` (weakened/DSMOS-decrypted stand-ins re-signed), streamed to the QEMU host. Every thin x86_64 slice is checked against the x86 dyld cache the root ships and what it lacks is made weak (`importcheck.py`, logged in `build_root.log`) | `$DEBDIR/$NAME.inst.img`, `.overlay.tar`, `.signed.tar` |
| 40-aot | m27aot builds of every path in `aot_targets.txt` (Dock, Finder, SystemUIServer, WallpaperAgent + its 2 appexes, WindowManager, MenuBarAgent (+ its bundle resources), and the former Tahoe stand-ins converted so far, see `../NO_TAHOE.md`); `build_root.py` puts no stand-in at those paths. The builds get the same cache check (`$WORK/aot/importcheck.log`) | `$WORK/aot` |
| 50-payload | `gen_cache.py` (13 dyld cache patches + 4 KiB re-sign), `gen_credentials.py`, `gen_wallpaper_index.py`, `guest/apply.sh` | `$WORK/payload.tar` |
| 60-target | blank APFS volume `M27` (fresh UUID) -> `$NAME.target.qcow2`; `debian/assemble_inst.sh` lays out the install image | `$WORK/target_uuid` |
| 70-stick | xkernel (`kpatch_csvalid.py`), xkc.bin (kcbuild + 27.3 KDK + AnathemaACPIPlatform + selected drivers), loader, xcp/xmark, xargs with the new boot-uuid | `$WORK/stick/stick.img` |
| 80-install | install helper boots with the install image: untar root + overlays, then `apply.sh` (the folded fix passes) | populated `$NAME.target.qcow2` |
| 90-boot | boots the new stick + target (snapshot=on), screenshots every 20 s | `$WORK/shots/$NAME-boot` |

`guest/apply.sh` is the one ordered apply step. It keeps the order the fix passes went onto the working target and
drops the probes (m27.wtest, m27diag, winprobe/winlist, the WindowServer stderr redirect, private-data logging) and
the backup copies. Inventory sections 2 (KEEP rows), 3 (cache) and 4 (stick) map onto steps 50, 50 and 70.

## Cache patches and the host build

`gen_cache.py` patches the build Mac's own Rosetta x86_64 cache. It finds each patched function by symbol, checks the
bytes there, and takes the 26C62 cache only (`../PORT-26C62.md`).
A host that has moved past 26C62 has no original cache left. Point `CACHE_SRC` at an earlier build of the payload
cache instead (move `$WORK/payload/cache` aside before the rebuild, the step deletes it): patches already present are
skipped, missing ones applied, and every file is re-signed again.

    CACHE_SRC=$WORK/cache-26C62-built NAME=fix273 ./run.sh 50

Use a new `NAME` when other overlays are backed by `$NAME.target.qcow2` on the QEMU host, and copy
`$NAME.{inst.img,main.mb,overlay.tar,signed.tar}` from the old name first when you skip step 30.

## Result (2026-12-10, fix273)

Steps 50 to 90 rebuilt with fix273cs (secure cursor), fix273mb (legacy menu bar), fix273ksa (Keyboard Setup Assistant
parked), fix273cc (ControlCenter stand-in imports) and fix273sa (siriactionsd off for uid 501) folded in. The first
boot reaches the desktop with the Finder menu bar, Wi-Fi, Control Center, the clock and the Dock, no hand fixes.

## Result (2026-12-07)

A target built only by this pipeline (`pipe273`, user `m27user`, fresh credentials) installs cleanly (`apply done`,
every patched cache at full size) and boots in QEMU from the pipeline's own stick to the desktop: Dock and the
Electric Blue wallpaper at ~9 min, stable through 13 min, no panics. Finder isn't checked separately: the public
build has no diag daemon, so only its Dock icon shows. The menu bar is still parked (MenuBarAgent work is separate). A second boot of the same target, from a stick rebuilt with the
sorted `kcbuild.py` walk and the Apple-lib-free AnathemaAccel, also reaches the desktop. That time the wallpaper was
27's default (Golden Gate) instead of Electric Blue. Traced 2026-12-10: WallpaperAgent gives the image extension 30 s,
loses that race under the cpus=1 login load, and falls back to the aerial default. The store now asks for the Golden
Gate still itself, so both paths end on the same picture (4 of 4 cold boots, 165 to 221 s after the agent starts).

## Reproduction checks (2026-12-06, this Mac 26C5056a)

- dyld caches: main and `.06` signatures equal fix273y/fix273m's, and the other 7 equal `fixpay273` (so every page
  hash matches the working target's cache).
- logind, diskarbitrationd: byte-identical to fix74/fix88. WindowServer: same CDHash as fix61 (only the CMS
  padding differs).
- Stick: xkernel, xkc.bin, xcp*, xmark, xargs, xpatch-amd byte-identical. BOOTX64.EFI differs only in the PE
  timestamp and the debug GUID.
- Wallpaper Index.plist and credentials: decode equal to fix273wn's (the password differs, by design).
- Export list: 4,709,002 symbols. The hand-made one differs by ~0.15% (4,666 / 6,933 lines), all from torn lines:
  it piped 8 parallel `nm`/`dyld_info` processes into one stream. Step 20 gives every worker its own file.
- m27aot off a 27.3 host: on an M1 with macOS 27.2 (26B123) and only the Command Line Tools (no Xcode), m27aot
  rebuilt SystemUIServer from the 27.3 binary byte-identical to this Mac's build. Step 40 needs the 27.3 input
  binaries and the CLT, not a 27.3 host.
- m27aot builds: deterministic, but built with the current m27-aot tree, which is newer than the builds on the
  working target (lift.rs / aot_rt.c changed at 20:57 for the indirect-call sret fix).

## Off-Mac pieces

`exports_portable.py` reads export tries with only the Python stdlib: `cache` (a dyld shared cache with its subcaches),
`macho` (files or a NUL list), `scan` (finds x86_64 Mach-Os). Against step 20's Mac-tool lists: arm64e cache identical
except 24 x86-only names that `dyld_info` took from the wrong slice, plus 1,416 re-exports the Mac path drops; Tahoe
stand-ins identical (+4 trie-only); disk identical to live `nm` on the same files. The union differs from
`exports_all.txt` by 645 symtab-only names of a cache bundle (GLEngine) and 278 trie-only Swift/ObjC names, out of 4.7
million. It's the replacement for step 20 once the caches come from installer media instead of this Mac.

## Gaps (not reproducible from user inputs yet)

- **Install helper** (`~/m27/stick_inst.img` + `ws_inst.img`): Apple's stock x86_64 BaseSystem of 25G342 (from the
  installer's update zip, `AssetData/payloadv2/basesystem_patches`) plus 15 anathema edits from `tools/images/patchroot2.sh`
  (the boot hook that runs MiB 0 of the install disk, a pmset stub, `_Conclave` stripped from two plists). The stock
  part is rebuilt from Apple's media by `debian/mk_helper.sh` (`anathema-media basesystem-extract`). The edits sit in
  APFS and there is no Linux APFS writer, so a Linux-built helper can't run inst.sh yet; on a Mac `mk_helper_mac.sh`
  (or `tools/images/patchroot2.sh`) applies them. Step 80 depends on it, and the install copies its dslocal system users and
  groups into the target, because the host can't read 27's template dslocal without root.
  `ws_inst.img` comes from `mk_helper_mac.sh`. The boot stick for it, `stick_inst.img`, comes from
  `mk_helper_stick.sh OUT.img WS_INST.img` (or a BOOT_UUID instead of the disk; it reads the UUID of the helper's
  role-1 volume with `apfs_uuid.py`). It is a Tahoe-era boot: the 26B131 (27.2.1) kernel, a kext collection of 25G342
  and 26B131 kexts, the loader of an older commit that the script pins and takes with `git archive`, and the xcp and xmark blobs kept in `pipeline/helper_xcp`
  (not the 27.3 ones in the working tree). It needs the KDKs 26B131 and 25G342 under `$KDK_DIR`; 26B131
  is not pinned in `anathema-media`, the script's header says where to get it. Against the stick the helper was proven
  on: xkernel, xkc.bin and xcp*.bin are byte-identical, BOOTX64.EFI differs in 14 bytes (build timestamp), xmark.bin
  has 33 of its 34 entries (the `__HIB` #GP trampoline hook is left out), xklog.bin is not made because the loader
  doesn't read it. Booted in QEMU with ws_inst.img the Tahoe recovery comes up to the diag hook (`hook: up`).
- 611 arm-only executables have no stand-in and are dropped (see `../dropped_toplevel_apps.txt`), so most
  /System/Applications apps don't run.
