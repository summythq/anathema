# Anathema product plan (draft, 2026-12-10)

Goal: anyone with a supported PC goes from "found anathema" to a booted macOS 27 desktop without building
anything, and gets updates from anathema afterwards. This covers everything around the OS itself.

## The decision everything hangs on: how a user gets the macOS bits

Anathema cannot host macOS. Today a working stick only comes out of the r273 pipeline, which needs a Mac
(Rosetta cache, `lipo`, `codesign`) and a Linux/KVM box. That leaves three options:

1. **Build on the user's machine.** The installer downloads Apple's own installer from Apple (license shown, the user
   types AGREE, as `10-tahoe.sh` does), then runs the pipeline steps locally. The pipeline has to become
   host-portable: no `lipo`/`codesign`/Rosetta-cache dependency, and no QEMU install step (install from the stick on the
   target PC instead, which the r273 USB installer already does). This is the biggest piece of engineering work.
2. **Ship only anathema's own parts, patch on the target.** The stick carries the loader, the KC, the patches and the
   install agent. On first boot it fetches the macOS payload from Apple and applies the fix passes there. That needs a
   minimal bootable fetch environment.
3. **Mac-only for now.** The macOS app builds the stick, Windows/Linux get the docs. This is the quickest way to real users.

**Decided (aiyan, 2026-12-10): option 1, everything on one device.** The user's own PC (Windows, Linux or macOS) downloads Apple's installer, builds the stick and installs. No second Mac and no separate Linux/KVM box. So the pipeline has to become host-portable first, and the native installers are front ends over that one portable core.

## Pieces (each its own session/branch)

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

The shared spec (to write first, in `docs/installer-spec.md`):
- hardware checks (CPU vendor/model, RAM, SATA mode, GPU, NIC),
- stick layout (ESP + APFS),
- target selection and erase warnings (same wording as M27Installer),
- license flow,
- logging and the hardware report.

## Known issues the docs must state today

- Real PCs: the first native boot (OptiPlex 9020) panics 32 s in, which is under investigation.
- No Ethernet driver on Intel I217, no GPU acceleration on HD 4600. The xHCI 15-port limit applies.
- Spotlight has no UI and `say` is silent.
- Apple Account services don't work.

## Fix now

- The docs say `#hardware-support`, but the bot's report channel is named `hardware-reports`. Pick one name.

## Portable core (from the host-dependency map, 2026-12-10)

Steps 10, 40, 60 and 70 already have portable variants (`*-portable.sh`, `anathema-media`, `m27aot --portable`).
What still ties the pipeline to a Mac or to KVM:

1. **27.3 inputs.** `/System`, the Data template, the Rosetta x86 cache (`gen_cache.py`) and the arm64e cache all come
   from the build Mac. They have to come out of Apple's 27.3 installer download instead. Open question: does the full
   installer carry the Rosetta cryptex and the shared caches? Under research.
2. **The install VM (80/90).** It exists only to create APFS and run `dscl`/`plutil`/`defaults` on the target. The
   replacement has two parts:
   - patch the root tree on the host (plist and dslocal edits in Rust);
   - write a fresh APFS container from that tree with a new **APFS image writer** in `anathema-media`. It only needs
     unencrypted, unsealed, no snapshots, and a single volume plus Data.

   With both, there is no VM: download, extract, patch, write the image, write the stick.
3. **Mac-built artifacts.** The AnathemaAccel kext (kernel SDK link stubs) and the installer app. They get prebuilt by the
   maintainers and shipped, if the licensing call allows it. Otherwise they are rebuilt without the SDK.

Order: settle (1) first, then build the APFS writer and host-side patching (2), then the CLI core
(`anathema build-stick`), then the native front ends over it.
