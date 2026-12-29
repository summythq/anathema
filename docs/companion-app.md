# Anathema.app, the companion app

Images built with the companion overlay include `/Applications/Anathema.app`. It shows hardware and build details, shows what works on the PC, lists common problems, prepares reports and logs, and checks for signed system updates. If the app is missing, check [how the image was assembled](#how-it-gets-into-the-image).

## Native only

The interface uses SwiftUI and AppKit. It queries hardware through IOKit and `sysctlbyname` and checks downloads with CryptoKit. The privileged helper is a separate Rust executable in the bundle.

## What it is not

- Not a telemetry client. It sends nothing about the machine unless the user presses a button that opens a page they can read and edit first. Reports and logs are only copied or saved on the PC.
- Not a launcher or a store. No ads, no recommendations.
- Not a daemon. It runs when the user opens it. While "Show Anathema in the menu bar" is on, closing the window leaves it running with only that icon; with the switch off, closing the window quits. While the switch is on it also opens at login, showing only the icon. It turns that on once; a person's own choice for it stays.

## Screens

Same look and rules as the installer: brand kit edition 3 (grey desk, white windows, Piazzolla for everything people read, condensed Garamond for headlines, Pixelify only as decoration), plain words, one obvious action per screen, details behind a "Details" disclosure.

1. **This Mac.** The dashboard. Top: "Anathema 1.2.3, macOS 27.3 (build)". Then a short list of versions: loader, driver set, core files. Below it the hardware, one row per part with the verdict chip and note from the hardware database ("Works", "Partly works", "Untested", "Not yet"), using the same code as the installer's check screen (`AnathemaKit` compat and hwdb). Technical ids sit under each row's Details.
2. **What works.** Each part as macOS drives it right now: "Working", "Working without acceleration" or "Not supported yet". This is observed, not predicted: graphics count as accelerated only with an `IOAccelerator` under the card (not `AnathemaAccel`, which accelerates nothing) and a Metal device, network needs a network interface, sound needs an audio engine.
3. **Known problems.** The most common ones and what to do, from [`known-problems.json`](../apps/companion/Engine/Sources/AnathemaEngine/Companion/Resources/known-problems.json). Keep it in step with the release notes' known issues. Where the app can help, there is a button: copy the time zone command and open Terminal (nothing is run), open a settings page, or go to another page.
4. **Updates.** Shows "You are up to date" or "A system update is available." with the release notes and one button. A switch "Check for updates automatically" is on by default and explained in one plain paragraph (see Privacy). Turning it off shows a warning that they will miss fixes.
5. **Report.** See [reports and logs](#reports-and-logs). Also "Report a problem" (issue in `summythq/anathema`) and "Report my hardware" (issue in `summythq/anathema-hwdb`, parts prefilled from the dashboard). Both open the browser on a prefilled page. GitHub receives the details when the page opens. The user can read and edit them there, and nothing is posted until they submit it.
6. **Links.** Discord, GitHub, release notes, the FAQ. A plain list, each opens the browser.

The pages are one list, `Pane.all` in `Pages.swift`. View > Make Text Bigger (Command +) has two larger sizes. The app looks the same in light and dark mode, like the installer.

## Reports and logs

**Make hardware report** collects board and BIOS, processor, memory, Resize BAR (only what the size of a graphics card's memory window tells), graphics, network, Wi-Fi, sound, storage and USB with PCI and USB ids and the driver that took each, screens, macOS build, Anathema versions and the names of the last seven days' crash reports. The person reads it, then copies it or saves it to the Desktop.

**Collect logs** adds the start log (`anathema/boot.log`), the install log (`anathema-install-log/installer.log`) and the crash reports of the last seven days. The list is shown first, each file can be read, and "Save zip to Desktop" writes exactly what was shown.

Both go through `Scrubber.swift`, which removes serial numbers, UUIDs, the values of an optional Mac identity, user, computer and network names, hardware and IP addresses, email addresses, home paths and drive names. It cuts out the values this PC knows about itself and uses patterns for the rest. Patterns cannot know every private word in a free text log, so the person can read everything first.

The two logs on the boot partition can only be read by root. The app asks the helper (`export-logs`), which **cleans them while they are still root's alone** (`crates/anathema-update/src/clean.rs`, the same rules as `Scrubber.swift`), writes the cleaned copies into `/Library/Anathema/Updates/logs/`, readable by the asking account alone, and the app cleans them once more and removes them. A program of an admin account can so get the cleaned logs without a password. It never gets the raw ones. Cleaning goes by patterns and by this PC's names and serial numbers, so a private word in free text can slip through.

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
- After a good update the `.prev` files stay, and the helper keeps the list of them as `anathema/update-undo`. The loader checks the list of system programs in the kext collection (`crates/anathema-xboot/src/trustlist.rs`) before every start. If it is damaged, missing or empty, the loader goes back to that earlier set at once, when that one has a whole list, or, on a fresh installation, to the spare `xkc.bin.prev` the installer wrote. With neither it says what is wrong and does not start the kernel: macOS would take the password and then hang at the login window.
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

To publish the first list, or to withdraw a version, run [`sign-revoked.sh`](../tools/release/sign-revoked.sh) on the machine that holds the key. It takes the next serial (never one used before), keeps the versions already withdrawn, signs with [`revoke.sh`](../tools/release/revoke.sh), uploads and checks both files. See the [release checklist](release-checklist.md).

## Drivers and new macOS builds

Both leave signed files on the ESP for Anathema Installer, which verifies them again and does the linking. The companion never loads a driver itself. Both are off by default because neither has passed an install test.

An admin turns them on in `/Library/Anathema/features.json`. The app and the root helper read the same file, and nothing writes it automatically. Set only what you want to `true`:

```sh
echo '{"EnableDriverUpdates":true,"EnableMacOSBuildUpdates":false}' | sudo tee /Library/Anathema/features.json
sudo chown root:wheel /Library/Anathema/features.json
sudo chmod 644 /Library/Anathema/features.json
```

The file counts only if it is a plain file (not a link), owned by root, not writable by group or others, smaller than 64 KiB and valid JSON with a boolean `true`. Anything else means off. While a kind is off the helper refuses `stage-drivers` or `want-build`. `unstage-drivers` and `cancel-build` always work. The older `defaults` keys are ignored.

**Drivers.** A release tagged `drivers-vX.Y.Z` holds `manifest.json`, `manifest.json.sig` (same key) and one `<name>.kext.tar` per driver, built by [`drivers-update.sh`](../tools/release/drivers-update.sh) `<version> <out-dir> <key.pem> <spec.json>`. The manifest has `"kind":"drivers"`, and each file has a `match` object: `pci` (vendor, device, optional `vvvv:dddd` subsystem), `acpi` (names), `usb` (vendor, product) and `cpu` (vendor, features). Ids are 4 lower case hex digits, and the script refuses a `match` the app and helper would not accept. Any rule within a kind matches, every kind present must match, and all listed CPU features are needed. The app matches this against the IORegistry and `sysctl` on the Mac, and downloads only the drivers that fit. The hardware list is not sent, but GitHub can see which driver files were downloaded. With the feature off, no drivers request is made.

The helper gets `{"action":"stage-drivers","staged":"<dir>"}`. It checks the signature, the kind, that the version is newer than both `/Library/Anathema/drivers-version` and `/Library/Anathema/drivers-highwater`, each tar against the manifest and the [list of withdrawn updates](#withdrawn-updates) (the `drivers` list), refuses unlisted tars, then writes `anathema/drivers/` (the tars, `manifest.json`, `revoked.json` and both signatures, so the installer can check again), keeping replaced files as `.prev` and removing tars the new set does not include. A failed write puts back what was there. It is refused while a system update waits for a restart. `{"action":"unstage-drivers"}` removes the whole staged set (tars, manifest, list, signatures, `.prev` files and the drivers version record). It does not go back to an earlier set. The root only `drivers-highwater` stays, so after removing drivers only a newer set can be added. The helper raises it before its first write to the partition and lowers it again only when a failed stage has put everything back. If power is lost during a stage, that version is refused afterwards and a newer set is needed. The app keeps its own copy and does not offer a version at or below it. It does not remove drivers the installer has already linked, and the app cannot tell whether that has happened.

**A loader update needs the newer helper first.** An installation beside another system keeps its loader at `EFI/Anathema/BOOTX64.EFI`, not at the removable path, so that the PC does not start macOS by itself. Only an update helper with the change in pull request #442 knows that place; an older one would write `EFI/BOOT/BOOTX64.EFI` again. So the first system update (0.1.1) delivers that helper and no loader, and `system-update.sh` takes no loader below `--min-from 0.1.3` (the floor for every boot file), which covers this.

**A new macOS build.** A system manifest may carry `"macos":{"version":"27.3","build":"26C62"}` ([`system-update.sh`](../tools/release/system-update.sh) `--macos-version` and `--macos-build`). When the build differs from the running one (`kern.osversion`), the helper refuses to apply it as an ordinary update. With the feature on, the app sends `{"action":"want-build","staged":"<dir>"}` with only the signed manifest and list, and the helper checks the `system` list and writes `anathema/wanted-build.txt`. Beside it, `anathema/wanted/` holds `manifest.json`, `manifest.json.sig`, `revoked.json` and `revoked.json.sig` (the exact signed bytes), so the installer can check the request itself. No update can use those names as targets. While a build is wanted the app shows Cancel, which sends `{"action":"cancel-build"}` and removes all of these files.

## Privacy

- Zero telemetry. No analytics SDK, no crash reporter, no identifiers, no machine id, no cookies.
- The only network calls the app makes by itself are the update checks: unauthenticated requests to the GitHub Releases API, one for the system and one for the app (and one for drivers when that feature is on), plus the list of withdrawn updates when there is a newer version. It reveals the user's IP address to GitHub, like any web request, and nothing else. The Updates screen says exactly this in one paragraph.
- The check can be switched off. The switch warns that the user will miss fixes. A manual "Check now" button always works.
- The hardware dashboard is computed on the Mac with the bundled or cached hardware database. It is not sent anywhere.
- The hardware report and the log zip stay on the PC until the person sends them.
- The report buttons only open the browser on a prefilled page. The text includes hardware ids so we can help. GitHub receives it when the page opens, the user sees all of it, and can delete any of it before posting.
- Logs are never read until the user presses "Collect logs".

## How it gets into the image

The companion is a real macOS 27 app: Swift 6, arm64, deployment target 27.0, like every other 27.3 binary on the image. `apps/companion/make-app.sh` builds it on a Mac with Xcode 27 (`Anathema.xcodeproj`, scheme `Anathema`, `ARCHS=arm64`) and checks that `lipo -archs` says `arm64` and `vtool -show-build` says `minos 27.0`. It reaches the PC translated to x86_64 by m27aot, the same as the arm64e programs in `tools/m27/r273/pipeline/aot_targets.txt`.

It is ours end to end: our Swift code, fonts under the OFL, no Apple binaries. Apple's frameworks (SwiftUI, AppKit, IOKit, CryptoKit, the Swift runtime) are linked dynamically from the image like in any app. The finished `Anathema.app` ships in the release bundle, never in git.

### Packaging on the Linux host

1. Build the arm64 app **with** its update helper using [the app build instructions](../apps/companion/README.md). A UI-only build lacks the second executable.
2. After portable step 40, point `COMPANION_APP` at the bundle or put it at `$WORK/companion/Anathema.app`. Run [`45-companion.sh`](../tools/m27/r273/pipeline/45-companion.sh) explicitly. The default [run list](../tools/m27/r273/pipeline/run.sh) skips this step.
3. Step 45 translates both executables, checks imports against the x86 cache and writes `$DEBDIR/$NAME.companion.tar`. The archive contains the app, install metadata, request and log directories and the updater's launch daemon.
4. [Step 81](../tools/m27/r273/pipeline/81-install-host.sh) unpacks the archive if present. A missing app makes step 45 warn and remove the old overlay. A present app missing its helper stops that step.

See the [Linux build guide](m27-linux.md) for the full sequence.
