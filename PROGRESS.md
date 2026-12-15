# Progress

The one place for Anathema's live status. Keep the status table here so that the [README](README.md) and [website](https://anathema.summyt.net) can refer to the same results.

Anyone, human or agent, may commit changes to this file directly to `main`, with no branch or pull request. Keep it honest: only mark something as working once you have booted it and seen it.

## Where it stands

Updated 2026-12-13.

Target: macOS 27.3 (26C5056a). ✅ works · 🟡 partly or slow · ❌ not working yet · untested · ➖ does not apply

| | QEMU | Dell OptiPlex 9020 (Haswell) | HP ProDesk 400 G5 (Coffee Lake) |
|---|---|---|---|
| Loader and macOS 27 kernel | ✅ | ✅ | ✅ |
| Login window and password unlock | ✅ | ✅ | untested |
| Full desktop (menu bar, Finder, Dock) | ✅ | ✅ | untested |
| USB keyboard and mouse | ✅ | ✅ | ✅ |
| Ethernet and internet | ✅ | untested | ✅ |
| Audio | 🟡 | untested | untested |
| Sleep and wake | 🟡 | untested | untested |
| Graphics acceleration (Metal) | ❌ | untested | 🟡 |
| Multi-core | ❌ | untested | ✅ |
| Wi-Fi | ➖ | ➖ | untested |
| Zero Tahoe (macOS 26) kexts | ✅ | ❌ | ❌ |
| Zero Tahoe userspace | ✅ | ❌ | ❌ |

### Reading the results

- **QEMU** combines results from several runs. The single-CPU `full5` image reached Finder and drew Dock icons with all [1,008 recompiled programs](tools/m27/r273/pipeline/aot_targets.txt) and no Tahoe stand-ins. The last two rows track what the image contains, independently of app stability. Spotlight's `mds` still crashed. Audio can take about two minutes to start.
- **Dell** results come from an older 27.3 image on internal SATA with `cpus=1` and software rendering. A tester entered a password, used a USB keyboard and mouse and saw the installer agreement. This leaves the new 27-only image and a complete native installation unverified.
- **HP** results cover [Coffee Lake recovery (PR #57)](https://github.com/summythq/anathema/pull/57), including partial Metal on UHD 630. Desktop login and the 27-only build were outside that test.
- **Ryzen B550** reached WindowServer on an earlier image. It exited after about 90 seconds. See [hardware reports](docs/hardware.md#tested-machines) for the scope of each test.

## Log

Newest first. One line per milestone, finding or fix, with the date. Link commits or pull requests where you can.

### 2026-12-14

- [Offline boot report export](docs/boot-report.md#export-a-whole-stick-without-mounting-the-efi-partition) reads FAT32 EFI logs and the latest complete userspace snapshot into a new host folder. The Windows release reader passed disposable image tests with fragmented files, damaged chains and a torn save. The source hash stayed unchanged. No physical USB test.

### 2026-12-13

- [Bootlog integration PR #103](https://github.com/summythq/anathema/pull/103) checks 27.3 utility slices, journals loader stages on the ESP and adds an opt-in beta1 Windows build. UEFI release and synthetic staging passed CI. After the Windows bridge copied a 270 MiB image to a 300 MiB file, the reader recovered the previous save during a torn write and the latest after completion. Windows packaging reads the patch from Git to avoid CRLF corruption and hashes via stdin to avoid escaped digests. No 27.3 boot, physical USB write or complete WSL installation.
- Sandbox stand-in (`xcp3`) keeps per-process state: it records processes that sandboxed themselves or carry an embedded profile, answers `sandbox_check(pid, NULL)` from that, and returns a placeholder extension token and handle. This changes sandbox behaviour; nothing is enforced before or after. QEMU: sharingd went from 25 restarts in 5 minutes to none and wifip2pd stayed up for 32 minutes. siriactionsd still exits, since it tests real enforcement.
- 2026-12-13 The public SDK names two platform methods as padding. Resolve them to the IODTPlatformExpert overrides for Anathema ACPI so hw.target succeeds during ignition on 27.3.
- [Single-stick diagnostic logs](docs/boot-report.md#persistent-single-stick-logs) are opt-in for the r273 pipeline. Linux image creation and synthetic Windows recovery passed, including a torn save. Staging now checks the Mach-O header because `file` described the same Intel CI binary in different word orders. Opt-in and opt-out passed with the artifact. No physical USB write or boot test.
- 2026-12-14 Windows EXE release candidate ([PR #139](https://github.com/summythq/anathema/pull/139)): `build.ps1 -Live` passes on rift's Ryzen PC, and the real app ran through check, license, account and a real Apple download, with cancel and resume during the download and the build. The USB write no longer reports "Pipe is broken" after a write that passed readback. The full run and the QEMU boot to the login window wait for the 26C62 core bundle.
- The Windows installer branch connects native PCI checks to hwdb and stages the pinned beta1 core in WSL 2. Ten tests passed, including a real core image written to a larger file and a deliberately invalid package stopped at extraction. License preview returned exit 3. No full build, physical write with this code or boot.
- [Boot log comparison](docs/boot-report.md#compare-saved-boots-offline) now checks selected trial settings against an optional warm-reset report before showing its checkpoint. Seven synthetic tests passed and a Windows CLI check left all three input files unchanged. No hardware boot.
- xboot called UEFI's framebuffer accessor in `BltOnly` mode, which triggers an assertion. It now skips the video handoff and [logs the active mode](docs/boot-report.md). The UEFI release built and 84 xboot host tests passed. No QEMU or hardware boot.
- [Warm-reset reports](docs/boot-report.md) used the next boot's framebuffer and arguments after one-time trials. xboot now records the previous handoff and selected options in the log header. The UEFI release built and 82 host tests passed, including simulated trial boots. No physical reset or QEMU boot tested.
- The Mac and Linux shell pipelines now check only KDK 26C5056a for the target. A synthetic tree passed without a second kit and failed as expected for a missing or empty kernel and a missing extensions directory. Step 10 still expects the older installer. No boot test.
- Windows setup and `anathema-esp` now request only the 26C5056a KDK. The linker already used it alone. All 50 setup and test-runner tests passed on Windows, including 21 kernel-file tests now covered by CI. No Apple downloads or boot test. The separate shell pipeline still has older input dependencies.
- Documentation review. Reconciled the Dell and QEMU reports and documented the two different [stick images](docs/install.md#building-the-stick). The UEFI loader built on Windows. One archive test required symlink privileges. No new boot test.
- QEMU, one CPU, `full5` (hub #593–594, [build notes](https://github.com/summythq/anathema/blob/2460b14d6d2d32d1f767585e772bda568e7f1ffb/PROGRESS.md)). The Dock drew icons and WindowManager ran. System Settings stayed alive but its window was absent from the capture. The later `full6` bridge changes still need a boot test.
- QEMU, `full4` ([driver investigation](https://github.com/summythq/anathema/blob/05e10424b56005ad8664b04f101681c031f9402e/docs/handoff/drivers.md), hub #588). Two and four vCPUs failed to reach the desktop. With four, all CPUs started before recompiled `launchd` crashed. The cause is still open.
- Linux installer experiment (hub #580, #592). Boot 7 reached the desktop with a Mac-built runtime. Boot 8 with the SDK-free runtime stalled before login. The [installer branch](https://github.com/summythq/anathema/tree/3278b2a170e7afa8a0272833c212b701c7f0242b/crates/anathema-core) now requires a runtime manifest.
- 2026-12-13 perf: PerfPowerServices held the one vCPU at 100% from the desktop on (QEMU, 1 CPU; guest stack samples: PowerlogLiteOperators calling objc_msgSend and libSMC, and the kernel logged "caught burning CPU"). Its LaunchDaemon is now `.plist.off` in apply.sh and m27-apply: desktop CPU dropped to 10 to 15% after login settled, time to desktop unchanged (159 s vs 160 s). Root cause in its SMC loop still open.
- 2026-12-13 m27aot: 16 private functions that take a 32-byte audit_token_t by value (TCC, sandbox, responsibility, IOHID, LaunchServices, NetworkExtension, MediaServices, ConfigurationProfiles, SpotlightIndex) had no bridge entry, so recompiled callers passed it the arm64 way (a pointer in a register) and every later argument landed one register off. Each signature was read from 27.3's x86_64 cache (token at 0x10(%rbp)). Seen in QEMU: mds crashed in TCCAccessCheckAuditToken, and with a network card launchd died in sandbox_check_network (pid 1, kernel panic); after the fix the same boot reaches the desktop with en0 up, and mds and AXVisualSupportAgent did not crash in the 90 s logged after it (other crashers remain).

### 2026-12-12

- 2026-12-12 no-tahoe: the translated 27.3 launchd now runs as pid 1 and about 150 processes come up with all translations (WindowServer, loginwindow, logd, configd), and the login window appears. Fixed six m27aot bugs on the way: va_list and variadic bridges, comm page reads, sandbox_check, mach_vm_map int packing, GOT tracking at branch targets, lazy-load linkedit. Plus an xboot patch for the inlined lockdown-mode wait. Not at the desktop yet with the full set (securityd needs the 26C5056a cache exports checked). Main keeps the 20 verified builds, the full list is on agent/no-tahoe.
- Earlier translation milestone. Recompiled `launchd` ran as PID 1 and reached the login window after fixes to variadic calls, commpage reads, `sandbox_check`, `mach_vm_map`, GOT tracking and lazy loading.
- Native Dell 9020: the refreshed 27.3 stick boots from the internal disk to the login window, the password unlocks it, and the full desktop and installer sheet come up. USB keyboard and mouse work. Slow with no graphics acceleration.
- m27aot: the register-argument entry points of the arm64 libobjc and libswiftCore (`objc_release_x8`, `swift_retain_x19` ... 90 builds, 3,518 imports importcheck had to leave NULL) are now translated to the plain x86_64 function, and a rebuilt binary no longer imports them. Checked with small ObjC and Swift programs (translated output equals native under Rosetta) and two rebuilt 27.3 extensions; not booted yet.
- Zero Tahoe userspace: a clean install with all 1,008 m27aot translations (launchd included) and no hand-made fixes boots to the desktop in QEMU (the test harness sends a key every 20 seconds to wake the display). A new pipeline step (`importcheck`) weakens imports and libraries the shipped x86 cache lacks. Open: the Dock draws no app icons, and `mds` crashes.
- Drivers: the ethernet, USB, audio, iGPU, Wi-Fi and laptop branches are merged into main with AnathemaACPIPlatform. The merged zero-Tahoe collection boots in QEMU to WindowServer and loginwindow. AnathemaFB never registered for power management, so its display stayed off: fixed, and in QEMU with `anfb=1` the display comes online (blue desktop and cursor seen, login window not yet). USB ports numbered above 15 do not start, which may matter on the OptiPlex 9020. Install notes: `tools/m27/drivers/OPTIPLEX-9020.md`.
- Drivers: read the stick's report from the native Dell boot (the older stick: no AnathemaFB, USB map or GbE kexts in it, so no createPort or en0 lines to check). It ran with `cpus=1` (one core of four) and software compositing over the firmware framebuffer, which explains the lag. Next: boot the new collection natively with more than one CPU, and check the framebuffer is mapped write-combining. Real Haswell GPU acceleration is a long project (IGPU.md, phase 3), not the quick fix.
- Drivers: more than one CPU hangs the boot in QEMU on the full4 root. With `-smp 2` or `-smp 4` launchd stops logging after 10 to 80 s (with `-smp 1` it keeps going), every vCPU is halted in `machine_idle` with nothing pending, and the TSC syncs between CPUs are fine. Not the cause: tsc-deadline mode, our 60 Hz software VBL timer (`anvbl=0`), the CPU topology numbers. Not testable: `-cpu Haswell` and booting without `xpatch-amd` both stop the kernel silently after the jump. Native Dell keeps `cpus=1` until this is found. Next: a guest-side debugger or kernel-side logging to see which thread everything is blocked on.

### 2026-12-11

- Repo cleanup: main is the trunk again (the 27.3 work merged in), 11 community pull requests landed, the old arm64 translator crates and about 330 stale files are gone, and CI is green on Linux, macOS and Windows.
- Zero-Tahoe kext collection: USB fixed (xHCI was stuck in power state 0), sleep and wake work, and MSI interrupts are set up (NVMe on MSI-X, Ethernet on MSI).
- Zero-Tahoe kext collection: sound plays in QEMU, with HDA output matching the source.
- m27aot: all 1,008 Tahoe stand-ins now translate. launchd translated from 27.3 survives as pid 1. The jobs it spawns do not run yet.
- A clean install with 0 Tahoe kexts and 20 m27aot translations reaches the full 27.3 desktop in QEMU.
- m27aot: variadic logging functions are bridged (fixed the logind and rapportd crashes). mdmclient translated from 27.3.
- Dell stick refreshed: the newest fixes and the Golden Gate wallpaper. Login is with the password, no autologin. Unlocking takes about two minutes the first time.
- Zero-Tahoe kext collection: Ethernet with DHCP, DNS and HTTPS works in QEMU.
- Our own ACPI platform kext (AnathemaACPIPlatform, with ACPICA vendored) replaces Apple's. The kext collection has no Tahoe kexts at all.
- The 27.2 NECP kernel patch is left out of the 27.3 boot path until someone finds its 27.3 address.

### 2026-12-10

- macOS 27.3 boots natively to the desktop on a Dell OptiPlex 9020.

### Earlier

See the git history and [docs/](docs/) for the work before 27.3.
