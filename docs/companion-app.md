# Anathema.app, the companion app

Every Anathema install of macOS 27 has `/Applications/Anathema.app` on it. It is the one place to see what this PC is running, to get updates, and to tell us about a problem. It is built like an OEM companion app from a PC maker, with none of the clutter: no bundled offers, no analytics, no tracking, no background services that phone home.

The app is required, because Anathema ships every update itself and Apple Software Update is never used. Everything else in it is opt-in.

## Native only

The companion is fully native: 100% Swift, SwiftUI plus AppKit where needed. No WKWebView or embedded HTML for any screen, no Rust or C bridge, and no shelling out to a command line tool for its core features (no `ioreg`, `sysctl`, `codesign`, `ditto`, `shasum` or `open` run as a process). It reads hardware with IOKit and `sysctlbyname`, talks to the network with URLSession, hashes with CryptoKit, checks signatures with the Security framework, opens links with SwiftUI's `openURL` action, and reveals files with `NSWorkspace.activateFileViewerSelecting`. A test scans the app's sources for the forbidden patterns so the rule stays true.

## What it is not

- Not a telemetry client. It sends nothing about the machine unless the user presses a button that opens a page they can read and edit first.
- Not a launcher or a store. No ads, no recommendations.
- Not a daemon. It runs when the user opens it, plus one small login item that does the update check if the user left it on.

## Screens

Same look and rules as the installer: brand kit edition 3 (grey desk, white windows, Pixelify for the system voice, condensed Garamond for ours), plain words, one obvious action per screen, details behind a "Details" disclosure.

1. **This Mac.** The dashboard. Top: "Anathema 1.2.3, macOS 27.3 (build)". Then a short list of versions: loader, driver set, core files. Below it the hardware, one row per part with the verdict chip and note from the hardware database ("Works", "Partly works", "Untested", "Not yet"), using the same code as the installer's check screen (`AnathemaKit` compat and hwdb). Technical ids sit under each row's Details.
2. **Updates.** Shows "You are up to date" or "A new version of Anathema is available" with the release notes and one button. A switch "Check for updates automatically" is on by default and explained in one plain paragraph (see Privacy). Turning it off shows a warning that they will miss fixes.
3. **Report.** Two buttons: "Report a problem" (issue in `summythq/anathema`) and "Report my hardware" (issue in `summythq/anathema-hwdb`, parts prefilled from the dashboard). Both open the browser on a prefilled page. The user reads and edits all of it there, and nothing is sent by the app. An optional "Attach logs" step lists the exact files that would be included (name, size, where), lets the user untick each one, and puts them in a folder on the Desktop for the user to drag into the issue. The app never uploads them.
4. **Links.** Discord, GitHub, release notes, the FAQ. A plain list, each opens the browser.

There is no settings sprawl. The only setting is the update check switch.

## Updates

### Principles

- One source: GitHub Releases of `summythq/anathema`, the same release, `SHA256SUMS` and signature model as the installer (`apps/shared/CONTRACT.md`, "Installer updates"). The companion uses tags `system-vX.Y.Z`, so installer and system updates version independently.
- The release carries one bundle: `Anathema-system-<ver>.zip` with `manifest.json` (versions of loader, drivers, core files, assets) and `SHA256SUMS`. Every file inside is ours. The companion app is built for arm64 and translated to x86_64 by m27aot before it goes into the bundle (see "How it gets into the image"). Apple code is never in it.
- Nothing is installed without a click. "Install update" is real: the app downloads the release's `manifest.json` and `manifest.json.sig`, checks the Ed25519 signature against the project key embedded in the app, downloads each file named in the manifest into `~/Library/Caches/Anathema/updates/<version>/`, checks every size and sha256, and only then asks the root helper to install.
- Testing: the user default `UpdateFeedURL` (the app's own defaults domain) replaces the GitHub releases URL with any http or https address serving the same JSON, and the app allows local network http. Trust comes from the signature, not the transport.

### What gets replaced where

| Part | Lives in | How it changes |
| --- | --- | --- |
| Loader (`BOOTX64.EFI`) | ESP, `EFI/BOOT/` | file replaced after staging |
| Kernel and kext collection (`xkernel`, `xkc.bin`) | ESP, `anathema/` | rebuilt on the Mac from the new driver set and the user's own macOS 27.3 Kernel Debug Kit, then replaced. The collection contains Apple code, so we ship the drivers and the linker, never the collection |
| Boot arguments (`xargs.txt`) | ESP, `anathema/` | rewritten, keeping the volume uuid |
| Companion app and core files | `/Applications/Anathema.app` | replaced like the installer's self update (translated the same way as at install, see "How it gets into the image") |
| macOS system files | the APFS volume | only changed by an Anathema release, never by Apple |

### Staging and the root part

The ESP and the collection need root and a reboot. The design:

1. The app (as the user) downloads the bundle to a private folder, verifies sha256 against `SHA256SUMS` and the code signature, and unpacks to `~/Library/Application Support/Anathema/staged/<ver>/`.
2. "Update now" asks for confirmation in plain words: what changes, that the Mac will restart, that the previous version is kept.
3. A small privileged helper (the Rust `anathema-update-helper`) does the root work. It is a launchd daemon inside the app bundle (`Contents/Library/LaunchDaemons/net.summyt.anathema.updater.plist`, binary `Contents/MacOS/anathema-update-helper`), registered through `SMAppService` only when the first update is installed, and approved by the user in the system's Login Items settings. An image may preinstall `/Library/LaunchDaemons/net.summyt.anathema.updater.plist`, and then the app skips registration. There is no XPC: launchd `QueueDirectories` starts the helper when the app drops a request file into `/Library/Anathema/Updates/requests/` (`{"action":"apply","staged":"<dir>"}` or `{"action":"rollback"}`, written under a dot name and renamed), and the helper reports through `/Library/Anathema/Updates/status.json`, which the app polls every half second (a status older than the request is ignored, and it gives up after 10 minutes). The helper re-verifies everything itself and never trusts the app. It does:
   - mounts the ESP with the DiskArbitration framework (not `diskutil`) and checks free space,
   - links the new collection (see the open question below about how),
   - writes the new files to `anathema.next/` on the ESP and verifies them by hash with CryptoKit,
   - swaps with renames: `anathema/` becomes `anathema.prev/`, `anathema.next/` becomes `anathema/`, and the loader likewise (`BOOTX64.EFI` keeps a `BOOTX64.EFI.prev`),
   - writes a `pending` marker with the new version and asks for a restart.
4. After the restart the helper (launchd `RunAtLoad`) sees `anathema/update-pending` from an earlier boot, confirms it and removes the marker. The `.prev` files stay until the next update.

### Rollback

- Before the swap nothing has changed, so a failure there leaves the system exactly as it was.
- The helper keeps each replaced file as `<name>.prev` (or a `<name>.prev-absent` marker for a new file) and lists the replaced files in `anathema/update-pending`.
- If macOS never comes up, the loader counts the boots (`crates/anathema-xboot/src/update.rs`): after three unconfirmed ones it renames the `.prev` files back, restarts, and the helper reports "did not start, so Anathema went back". Every step survives power loss, and when anything is in doubt the boot goes on unchanged. It logs to `anathema/update.log`.
- Limit: a new loader that cannot run at all cannot count. Recovery then is the install stick.

### Reboot flow

After a successful install the screen offers "Restart now", which sends the restart Apple event to loginwindow (native, no scripting). If macOS refuses, it says to use the Apple menu. Updates never restart the Mac by themselves.

### Undo and what is installed

`/Library/Anathema/install.json` (written by the image build and the helper, read only for the app) holds the installed system, build, component versions, the `previous` set and the last update time. The dashboard shows it (falling back to the app's `bundle.json`), the update check compares against its `system` version, and "Undo last update" appears whenever `previous` is not null. It asks for confirmation, sends a rollback request and shows the same progress.

## Privacy

- Zero telemetry. No analytics SDK, no crash reporter, no identifiers, no machine id, no cookies.
- The only network call the app makes by itself is the update check: one unauthenticated request to the GitHub Releases API. It reveals the user's IP address to GitHub, like any web request, and nothing else. The Updates screen says exactly this in one paragraph.
- The check can be switched off. The switch warns that the user will miss fixes. A manual "Check now" button always works.
- The hardware dashboard is computed on the Mac with the bundled or cached hardware database. It is not sent anywhere.
- The report buttons only open the browser on a prefilled page. The text includes hardware ids so we can help, the user sees all of it, and can delete any of it before posting.
- Logs are never read until the user opens "Attach logs", and they leave the Mac only by the user dragging them into an issue.

## How it gets into the image

The companion is a real macOS 27 app: Swift 6, arm64, deployment target 27.0, like every other 27.3 binary on the image. `apps/companion/make-app.sh` builds it on a Mac with Xcode 27 (`Anathema.xcodeproj`, scheme `Anathema`, `ARCHS=arm64`) and checks that `lipo -archs` says `arm64` and `vtool -show-build` says `minos 27.0`. It reaches the PC translated to x86_64 by m27aot, the same as the arm64e programs in `tools/m27/r273/pipeline/aot_targets.txt`.

It is ours end to end: our Swift code, fonts under the OFL, no Apple binaries. Apple's frameworks (SwiftUI, AppKit, IOKit, CryptoKit, the Swift runtime) are linked dynamically from the image like in any app. The finished `Anathema.app` ships in the release bundle, never in git.

### What core's root step needs to do

Today `root::aot` (crates/anathema-core/src/root.rs) only queues paths that exist in Apple's tree: `all.get(rel).filter(|e| e.kind == 'f')` skips anything else without a word. `Applications/Anathema.app/Contents/MacOS/Anathema` is now listed in `aot_targets.txt` (which is also core's "minimal" set: `aot_list("minimal")` is exactly that file, `--aot all` only adds the stand-ins), but the app is not in Apple's tree, so core must be given it. This is a request for the core owner, no core code was changed:

1. **An extra input root.** Core takes an input directory of our own files laid out like a root (`<dir>/Applications/Anathema.app/...`), taken from the release bundle: `--extra-root DIR` on the root step, or the app unpacked into `ctx.out/inputs/ours/`. It is merged by `layers()` as the last layer, so `all.get("Applications/Anathema.app/Contents/MacOS/Anathema")` is a file with `src` pointing into it. Both `aot()` (the queue) and the tree build below it then see the app with no special case.
2. **Translate the executable.** Same call as every other target (`one()` in root.rs): `m27aot <src> -o <tmp> --work <dir> --jobs N --portable --rt-objs <rt>`, with `--entitlements` only when `m27aot --dump-ents` prints something. The app has no entitlements, so none are passed. The output is `Applications_Anathema.app_Contents_MacOS_Anathema.x86` in the aot folder and a line in `list.tsv`. It goes through `importcheck::run` with the others: its path is in `aot_paths`, so imports the shipped x86 cache lacks get weakened.
3. **Other Mach-O files.** There are none today: the app's code is one executable, the Swift packages are linked in statically, and the two resource bundles (`Anathema_AnathemaKit.bundle`, `Anathema_AnathemaUI.bundle`) hold only JSON and fonts. Core should still test the head of every file in the bundle with `slice_of` and fail the step with the file name if an unlisted arm64 Mach-O turns up (a framework or helper added later), instead of shipping an arm64 file the PC cannot run.
4. **Install.** The translated file replaces `Contents/MacOS/Anathema`. Everything else is copied as is: `Info.plist`, `PkgInfo`, `Resources/` (`bundle.json`, the two resource bundles, the fonts they hold). Owner root:wheel (uid 0, gid 0), directories 0755, `Contents/MacOS/Anathema` 0755, other files 0644, recorded in the manifest like the rest of the root. Destination `/Applications/Anathema.app` on the system's data side, as the table above says.
5. **The signature seal.** The bundle's ad hoc `Contents/_CodeSignature/CodeResources` hashes the arm64 executable, so it is wrong once the file is replaced. m27aot signs the translated executable ad hoc itself. Drop `Contents/_CodeSignature` from the installed copy so no stale seal exists. Not verified on a booted PC yet: check that the app launches from Finder with the seal gone.
6. **Failure policy.** Everything in `aot_targets.txt` counts as required: if m27aot fails on one, `aot()` bails the whole root step ("which the desktop needs"). The desktop does not need the companion, so core should treat this one path as optional: warn, leave the app out and carry on. That needs a second, optional list or a prefix rule. Until then, a failure on it stops the build.
7. **The Mac-side script.** `40-aot.sh` takes every line of the list from `/$rel` on the build Mac and dies with "missing on this Mac" when it is not there, so `Applications/Anathema.app/Contents/MacOS/Anathema` will stop it unless the app is installed at `/Applications/Anathema.app` on that Mac. `40-aot-portable.sh` and `build_root.py` read the same list. Whoever owns those scripts decides: skip paths that do not exist, or read a second list.

A trial run on the M1 (macOS 27.3, m27aot built from this repo at the commit of `tools/m27/aot`, runtime objects from `m27aot --build-rt`, the flags above) translated the built app in under five seconds with no warnings: 1,049 imports, `importcheck` against the 26C5056a x86 cache reported 0 missing dylibs and 0 missing symbols. The translated binary was not run: there is no 27 ABI runtime on the M1 to run an x86_64 27.3 binary.

## v0 scope (apps/companion)

Dashboard, Report (prefilled issues and the attach-logs preview), Links, and an update check. A `--mock` flag replays canned data so every screen can be shot.

The app side of signed updates is done (download, signature and hash checks, helper registration, progress, restart, undo, real install facts on the dashboard). The helper itself and the release tooling are separate work.

## Later

- Update now (the staging helper above), once the loader fallback exists.
- A first run page that explains the app in three sentences.
- Localisation.

## Open questions

- Who signs release bundles. A project key held offline would make the signature check a real gate and not just a validity check.
- Whether the KDK can be cached from install time so updates do not download it again.
- The loader fallback to `anathema.prev/` and its boot counter need an owner.
- How the root helper links the kernel collection. Today that is the Rust `anathema-kc` / core `kernel` step, and "no shelling out to a command line tool" conflicts with the helper running the bundled core. Options: a Swift port of the linker step, or an explicit, documented exception where only the root helper runs the signed bundled core for that one step, never the UI. Not decided: this is for the coordinator.
