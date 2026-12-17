# Anathema.app, the companion app

Images built with the companion overlay include `/Applications/Anathema.app`. It shows hardware and build details, prepares reports and checks for signed system updates. If the app is missing, check [how the image was assembled](#how-it-gets-into-the-image).

## Native only

The interface uses SwiftUI and AppKit. It queries hardware through IOKit and `sysctlbyname` and checks downloads with CryptoKit. The privileged helper is a separate Rust executable in the bundle.

## What it is not

- Not a telemetry client. It sends nothing about the machine unless the user presses a button that opens a page they can read and edit first.
- Not a launcher or a store. No ads, no recommendations.
- Not a daemon. It runs when the user opens it, plus one small login item that does the update check if the user left it on.

## Screens

Same look and rules as the installer: brand kit edition 3 (grey desk, white windows, Pixelify for the system voice, condensed Garamond for ours), plain words, one obvious action per screen, details behind a "Details" disclosure.

1. **This Mac.** The dashboard. Top: "Anathema 1.2.3, macOS 27.3 (build)". Then a short list of versions: loader, driver set, core files. Below it the hardware, one row per part with the verdict chip and note from the hardware database ("Works", "Partly works", "Untested", "Not yet"), using the same code as the installer's check screen (`AnathemaKit` compat and hwdb). Technical ids sit under each row's Details.
2. **Updates.** Shows "You are up to date" or "A system update is available." with the release notes and one button. A switch "Check for updates automatically" is on by default and explained in one plain paragraph (see Privacy). Turning it off shows a warning that they will miss fixes.
3. **Report.** Two buttons: "Report a problem" (issue in `summythq/anathema`) and "Report my hardware" (issue in `summythq/anathema-hwdb`, parts prefilled from the dashboard). Both open the browser on a prefilled page. GitHub receives the details when the page opens. The user can read and edit them there, and nothing is posted until they submit it. An optional "Attach logs" step lists the exact files that would be included (name, size, where), lets the user untick each one, and puts them in a folder on the Desktop for the user to drag into the issue. The app never uploads them.
4. **Links.** Discord, GitHub, release notes, the FAQ. A plain list, each opens the browser.

There is no settings sprawl. The only setting is the update check switch.

## Updates

### Release files

[System release tooling](../tools/release/system-update.sh) produces a manifest, its Ed25519 signature and the individual payload files for a `system-vX.Y.Z` release. The [companion](../apps/companion/README.md) verifies the manifest and checks each download's size and SHA-256 before submitting an installation request.

The [helper](../crates/anathema-update/src/lib.rs) handles files on the FAT32 EFI system partition (ESP). The allowed targets are `EFI/BOOT/BOOTX64.EFI` and individual files under `anathema/`. Other files on the APFS system volume are outside that scope; the app itself has [its own update](#app-self-update). Keep Apple binaries out of release assets.

### Staging and confirmation

1. The app submits an apply or rollback request to `/Library/Anathema/Updates/requests/`. An apply is checked against the [list of withdrawn updates](#withdrawn-updates). Step 45 packages the launch daemon for the privileged helper.
2. The [Rust updater](../crates/anathema-update/src/updater.rs) rechecks the signed input and writes the ESP through the FAT filesystem library on the raw partition. The app reads progress from `/Library/Anathema/Updates/status.json`.
3. The helper records the pending update. Another update is refused until the Mac restarts. An undo that is cut short can be run again. On a later boot it confirms the new version and removes the pending marker. [Integration tests](../crates/anathema-update/tests/loader_fallback.rs) cover the interaction with the loader.

### Rollback

- Before the swap nothing has changed, so a failure there leaves the system exactly as it was.
- The helper keeps each replaced file as `<name>.prev` (or a `<name>.prev-absent` marker for a new file) and lists the replaced files in `anathema/update-pending`.
- If macOS never comes up, the loader counts the boots (`crates/anathema-xboot/src/update.rs`): after three unconfirmed ones it renames the `.prev` files back, restarts, and the helper reports "did not start, so Anathema went back". Every step survives power loss, and when anything is in doubt the boot goes on unchanged. It logs to `anathema/update.log`.
- Limit: a new loader that cannot run at all cannot count. Recovery then is the install stick.

### Reboot flow

After a successful install the screen offers "Restart now", which sends the restart Apple event to loginwindow (native, no scripting). If macOS refuses, it says to use the Apple menu. Updates never restart the Mac by themselves.

### Undo and what is installed

`/Library/Anathema/install.json` (written by the image build and the helper, read only for the app) holds the installed system, build, component versions, the `previous` set and the last update time. The dashboard shows it (falling back to the app's `bundle.json`), the update check compares against its `system` version, and "Undo last update" appears whenever `previous` is not null. It asks for confirmation, sends a rollback request and shows the same progress.

## App self-update

The app updates itself through the same root helper, without a new image or a restart.

**Where the helper lives.** `/Applications` is writable by admins, so root never runs anything from it. The launch daemon runs `/Library/Anathema/anathema-update-helper` (root:wheel 0755), installed by step 45 and replaced by app updates. The request folder is root:admin 1770, and the helper only accepts small regular files owned by root or an admin, for requests and for the `.launched` marker alike.

**Release.** A GitHub release tagged `app-vX.Y.Z` with `manifest.json`, `manifest.json.sig` (same Ed25519 key) and `Anathema.app.tar`, built by [`app-update.sh`](../tools/release/app-update.sh) `<version> <out-dir> <key.pem> <Anathema.app>`. The manifest is format 1 with `"kind":"app"` and exactly one file, targeting `app:Anathema.app`. System manifests have no `kind` and cannot name `app:` targets. Give the script the bundle that runs on the installed machines: on a PC that is the translated one from step 45 (`$WORK/companion-aot/Anathema.app`), not the arm64 build, which would fail its self check there.

**Install.** The Updates screen checks for the newest `app-v` release (subject to the same switch) and downloads nothing until Update the app is pressed. The helper gets `{"action":"apply-app","staged":"<dir>"}`, then:

1. Verifies signature, size and SHA-256, checks the [list of withdrawn updates](#withdrawn-updates), and refuses a version that is not newer than the installed app's (or below `min_from`). The installed version is read from the root-only `/Library/Anathema/app-version`, not from the `Info.plist` in `/Applications`, which admins can edit. Step 45 writes it, the helper rewrites it after each confirmed update and fills it in from `Info.plist` when it is missing.
2. Unpacks into the root-only `/Library/Anathema/Updates/work` (0700). Anything outside `Anathema.app/`, hard links, device nodes, escaping symlinks, more than 4000 entries or 512 MiB is rejected.
3. Checks the new bundle id and version there, then runs both new executables with `--self-check`.
4. Records `/Library/Anathema/Updates/app-pending.json` with the version and the boot session, moves the old app to `Updates/work/app-previous` and the new one into `/Applications`. Both are plain renames on the data volume.
5. Reports `relaunch`. The app opens the new copy and quits. Once its first screen has loaded, the new copy writes its version into `requests/.launched`. Only then does the helper replace itself with the new one, via a temporary file and a rename. If that does not happen within 120 seconds, it puts the previous app back and keeps the old helper.

If a swap is cut short and `Anathema.app` is missing, the next helper run restores `work/app-previous`. If the Mac restarts before the new app has said it started, the next helper run puts the previous app back and reports the failure. Until one of these happens, another app update is refused. The helper deletes nothing in `/Applications` itself: a rejected app is moved into the work folder first.

Limit: the daemon plist inside the app also points at `/Library/Anathema`, so registering it with `SMAppService` only works where the helper is already installed there. Images from step 45 preinstall both and do not use `SMAppService`.

## Withdrawn updates

A release tagged `revoked` holds `revoked.json` and `revoked.json.sig`: the versions that must no longer be installed, signed with the same key as the updates.

```
{"format":1,"kind":"revoked","serial":1,"revoked":{"system":[],"app":[],"drivers":[]}}
```

**This release must exist before any update can install**, even while its lists are empty. The app and the helper both fail closed. If the list cannot be fetched, is missing or does not verify, nothing is offered and installing stops with "Anathema could not check whether this update was withdrawn. Try again later." A listed version is not offered (an older newer version that is not listed is offered instead) and installing it stops with "This update was withdrawn." Undo is not affected.

The app fetches the list again right before it asks the helper to install, and puts both files next to the manifest in the staged folder. The helper verifies them itself. The `serial` must go up with every publish. The app and the helper each remember the highest one they accepted (the helper in the root only `/Library/Anathema/revoked-serial`) and refuse a lower one, so an old list cannot be shown again.

To publish the first list, or to withdraw a version:

1. Run [`revoke.sh`](../tools/release/revoke.sh) `<out-dir> <key.pem> --serial N [--system v,v] [--app v,v] [--drivers v,v]` with a serial higher than the last one. Name every version that is still withdrawn, because the new list replaces the old one.
2. Replace both files on the `revoked` release. The app and the installer ask for that release by its tag, so its age does not matter.

## Privacy

- Zero telemetry. No analytics SDK, no crash reporter, no identifiers, no machine id, no cookies.
- The only network calls the app makes by itself are the update checks: unauthenticated requests to the GitHub Releases API, one for the system and one for the app, plus the list of withdrawn updates when there is a newer version. It reveals the user's IP address to GitHub, like any web request, and nothing else. The Updates screen says exactly this in one paragraph.
- The check can be switched off. The switch warns that the user will miss fixes. A manual "Check now" button always works.
- The hardware dashboard is computed on the Mac with the bundled or cached hardware database. It is not sent anywhere.
- The report buttons only open the browser on a prefilled page. The text includes hardware ids so we can help. GitHub receives it when the page opens, the user sees all of it, and can delete any of it before posting.
- Logs are never read until the user opens "Attach logs", and they leave the Mac only by the user dragging them into an issue.

## How it gets into the image

The companion is a real macOS 27 app: Swift 6, arm64, deployment target 27.0, like every other 27.3 binary on the image. `apps/companion/make-app.sh` builds it on a Mac with Xcode 27 (`Anathema.xcodeproj`, scheme `Anathema`, `ARCHS=arm64`) and checks that `lipo -archs` says `arm64` and `vtool -show-build` says `minos 27.0`. It reaches the PC translated to x86_64 by m27aot, the same as the arm64e programs in `tools/m27/r273/pipeline/aot_targets.txt`.

It is ours end to end: our Swift code, fonts under the OFL, no Apple binaries. Apple's frameworks (SwiftUI, AppKit, IOKit, CryptoKit, the Swift runtime) are linked dynamically from the image like in any app. The finished `Anathema.app` ships in the release bundle, never in git.

### Packaging on the Linux host

1. Build the arm64 app **with** its update helper using [the app build instructions](../apps/companion/README.md). A UI-only build lacks the second executable.
2. After portable step 40, point `COMPANION_APP` at the bundle or put it at `$WORK/companion/Anathema.app`. Run [`45-companion.sh`](../tools/m27/r273/pipeline/45-companion.sh) explicitly. The default [run list](../tools/m27/r273/pipeline/run.sh) skips this step.
3. Step 45 translates both executables, checks imports against the x86 cache and writes `$DEBDIR/$NAME.companion.tar`. The archive contains the app, install metadata, request and log directories and the updater's launch daemon.
4. [Step 81](../tools/m27/r273/pipeline/81-install-host.sh) unpacks the archive if present. A missing app makes step 45 warn and remove the old overlay. A present app missing its helper stops that step.

See the [Linux build guide](m27-linux.md) for the full sequence.
