# Anathema product roadmap

The goal is for someone with a supported PC to build a USB installer, boot a macOS 27 desktop and receive Anathema updates on that same machine. The installer retrieves the Apple files directly from Apple. The user should not need a separate Mac or Linux build host.

## Implementation status

December 16, 2026 · [Test results](../PROGRESS.md) · [Tester guide](install.md) · [Branch guide](../ARCHITECTURE.md#work-on-other-branches)

| Goal | Evidence so far | What remains to verify |
| --- | --- | --- |
| Build the system locally | The [Linux host workflow](m27-linux.md) builds from 27 alone using `TAHOE=none`. A four-CPU [26C62 QEMU run](../PROGRESS.md#2026-12-15) reached the desktop. | Repeat the build and boot on physical Intel and AMD systems. Record the runtime, loader and driver selection. |
| Prepare media on the user's PC | The [installer design](installer-spec.md) calls for a shared core. This tree includes the [macOS app](../installers/macos/). Branches add [macOS and Linux changes](https://github.com/summythq/anathema/pull/192) and a [native Windows helper](https://github.com/summythq/anathema/pull/185). | Check each packaged installer from a clean host through a verified USB write and boot. The [online and partition installers](install.md#experimental-installers) have different target requirements. |
| Install and reboot on a PC | The [Dell test](hardware.md#tested-machines) reached the agreement on an older image. | Record a complete 26C62 install, a reboot without the USB and a usable desktop. Check input, storage, networking and graphics on each board. |
| Deliver updates | [Anathema.app](companion-app.md) and the [update helper](../crates/anathema-update/) support signed updates and rollback. The host pipeline needs a separate companion overlay. | Verify a signed update, reboot and recovery on a physical test system. |
| Run arm64 apps | A [26C62 guest test](../PROGRESS.md#2026-12-16) showed a translated AppKit test window. Automatic installation is opt-in. | Test more applications and track [recompiler failures](../tools/m27/aot/KNOWN-ISSUES.md), including missing menu-bar items. |
| Collect reproducible hardware reports | The [boot report guide](boot-report.md) covers early loader logs and persistent snapshots. Use `#hardware-support` for questions and `#hardware-reports` for results. | Include the build, boot arguments and [last stage observed](hardware.md#reporting-your-hardware). Review logs for private data before sharing. |

## Original design decisions

The December 10 draft below records the options and proposed components. The table above tracks implementation separately.

### How users get macOS

Anathema cannot host macOS. The original r273 pipeline required a Mac
(Rosetta cache, `lipo`, `codesign`) and a Linux/KVM box. The team considered three options.

1. **Build on the user's machine.** The installer downloads Apple's own installer from Apple (license shown, the user
   types AGREE, as `10-tahoe.sh` does), then runs the pipeline steps locally. The pipeline has to become
   host-portable: no `lipo`/`codesign`/Rosetta-cache dependency, and no QEMU install step (install from the stick on the
   target PC instead, which the r273 USB installer already does). This is the biggest piece of engineering work.
2. **Ship only anathema's own parts, patch on the target.** The stick carries the loader, the KC, the patches and the
   install agent. On first boot it fetches the macOS payload from Apple and applies the fix passes there. That needs a
   minimal bootable fetch environment.
3. **Mac-only for now.** The macOS app builds the stick, Windows/Linux get the docs. This is the quickest way to real users.

**Decided (aiyan, 2026-12-10): option 1, everything on one device.** The user's own PC (Windows, Linux or macOS) downloads Apple's installer, builds the stick and installs. No second Mac and no separate Linux/KVM box. So the pipeline has to become host-portable first, and the native installers are front ends over that one portable core.

### Proposed components

| # | Piece | Language / stack | Depends on |
|---|---|---|---|
| 1 | macOS installer app: build stick, write USB, hardware check | Swift + SwiftUI | decision above |
| 2 | Windows installer: write stick, hardware check, later build | C# + WinUI 3, MSIX/exe | decision, shared spec |
| 3 | Linux installer: same | Rust + GTK4/libadwaita, .deb/.rpm/Flatpak | decision, shared spec |
| 4 | Cross-platform TUI | Rust + ratatui (grow `crates/anathema-setup`, which is Windows-only today) | shared spec |
| 5 | Updater inside installed systems | menu-bar agent in Swift + a signed update manifest; replaces Apple Software Update, which is blocked | release format |
| 6 | Release format + manifest | signed JSON (version, assets, sha256, min loader), GitHub Releases | — |
| 7 | Docs: FAQ refresh, hardware compatibility list (tested machines, per-device status), install guide | Markdown in repo, rendered on the site | native test results |
| 8 | Site: downloads page, install guide, hardware list, FAQ, status | `anathema-web` (Vite) | 6, 7 |
| 9 | Discord: `#hardware-support` set up properly through the aiyansclaude bot | bot tools (`hwreport-setup.js` etc.) | rift's OK (his server) |

The [installer specification](installer-spec.md) covers hardware checks, disk layout, target selection, erase warnings, licensing and report collection. See the [Linux pipeline](m27-linux.md) for current build dependencies.
