# Progress

The one place for Anathema's live status. The README and the website ([anathema.summyt.net](https://anathema.summyt.net)) read their status from this file, so update it here and nowhere else.

Anyone, human or agent, may commit changes to this file directly to `main`, with no branch or pull request. Keep it honest: only mark something as working once you have booted it and seen it.

## Where it stands

Updated 2026-12-12.

Target: macOS 27.3 (26C5056a). ✅ works · 🟡 partly or slow · ❌ not working yet · untested · ➖ does not apply

| | QEMU | Dell OptiPlex 9020 (Haswell) | HP ProDesk 400 G5 (Coffee Lake) |
|---|---|---|---|
| Loader and macOS 27 kernel | ✅ | ✅ | ✅ |
| Login window and password unlock | ✅ | untested | ❌ |
| Full desktop (menu bar, Finder, Dock) | ✅ | ✅ | ❌ |
| USB keyboard and mouse | ✅ | untested | ✅ |
| Ethernet and internet | ✅ | untested | ✅ |
| Audio | 🟡 | untested | untested |
| Sleep and wake | 🟡 | untested | untested |
| Graphics acceleration (Metal) | ❌ | untested | 🟡 |
| Multi-core | untested | untested | ✅ |
| Wi-Fi | ➖ | ➖ | untested |
| Zero Tahoe (macOS 26) kexts | ✅ | ❌ | ❌ |
| Zero Tahoe userspace | 🟡 | ❌ | ❌ |

Notes:

- QEMU audio plays correctly but can take up to about two minutes to start.
- Zero Tahoe userspace: m27aot translates all 1,008 former Tahoe stand-ins, and a clean install with the full set reaches the desktop in QEMU (menu bar, Finder, Dock). The Dock shows no app icons yet and `mds` still crashes.
- The Dell reached the desktop with autologin. Password login and the other rows have not been checked natively yet.
- The Dell boots the 27.3 stick, which still uses the older kext collection. The new zero-Tahoe collection has not been booted on real hardware yet.
- The HP ProDesk results come from the Coffee Lake work (pull request #57): macOS recovery on the 27 kernel with Metal on the UHD 630, not yet the 27.3 desktop.
- A Ryzen B550 desktop (real hardware) starts WindowServer, which runs about 90 seconds and exits before the desktop.

## Log

Newest first. One line per milestone, finding or fix, with the date. Link commits or pull requests where you can.

- 2026-12-12 no-tahoe: the translated 27.3 launchd now runs as pid 1 and about 150 processes come up with all translations (WindowServer, loginwindow, logd, configd), and the login window appears. Fixed six m27aot bugs on the way: va_list and variadic bridges, comm page reads, sandbox_check, mach_vm_map int packing, GOT tracking at branch targets, lazy-load linkedit. Plus an xboot patch for the inlined lockdown-mode wait. Not at the desktop yet with the full set (securityd needs the 26C5056a cache exports checked). Main keeps the 20 verified builds, the full list is on agent/no-tahoe.
### 2026-12-12

- m27aot: the register-argument entry points of the arm64 libobjc and libswiftCore (`objc_release_x8`, `swift_retain_x19` ... 90 builds, 3,518 imports importcheck had to leave NULL) are now translated to the plain x86_64 function, and a rebuilt binary no longer imports them. Checked with small ObjC and Swift programs (translated output equals native under Rosetta) and two rebuilt 27.3 extensions; not booted yet.
- Zero Tahoe userspace: a clean install with all 1,008 m27aot translations (launchd included) and no hand-made fixes boots to the desktop in QEMU (the test harness sends a key every 20 seconds to wake the display). A new pipeline step (`importcheck`) weakens imports and libraries the shipped x86 cache lacks. Open: the Dock draws no app icons, and `mds` crashes.
- Drivers: the ethernet, USB, audio, iGPU, Wi-Fi and laptop branches are merged into main with AnathemaACPIPlatform. The merged zero-Tahoe collection boots in QEMU to WindowServer and loginwindow. AnathemaFB never registered for power management, so its display stayed off: fixed, and in QEMU with `anfb=1` the display comes online (blue desktop and cursor seen, login window not yet). USB ports numbered above 15 do not start, which may matter on the OptiPlex 9020. Install notes: `tools/m27/drivers/OPTIPLEX-9020.md`.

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
