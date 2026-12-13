# Anathema.app, the companion app

Every Anathema install of macOS 27 has `/Applications/Anathema.app` on it. It is the one place to see what this PC is running, to get updates, and to tell us about a problem. It is built like an OEM companion app from a PC maker, with none of the clutter: no bundled offers, no analytics, no tracking, no background services that phone home.

The app is required, because Anathema ships every update itself and Apple Software Update is never used. Everything else in it is opt-in.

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
- The release carries one bundle: `Anathema-system-<ver>.zip` with `manifest.json` (versions of loader, drivers, core files, assets) and `SHA256SUMS`. Every file inside is ours, built on a Mac for x86_64. Apple code is never in it.
- Nothing is installed without a click. v0 is check and notify. "Update now" arrives in v1 behind a confirm.

### What gets replaced where

| Part | Lives in | How it changes |
| --- | --- | --- |
| Loader (`BOOTX64.EFI`) | ESP, `EFI/BOOT/` | file replaced after staging |
| Kernel and kext collection (`xkernel`, `xkc.bin`) | ESP, `anathema/` | rebuilt on the Mac from the new driver set and the user's own macOS 27.3 Kernel Debug Kit, then replaced. The collection contains Apple code, so we ship the drivers and the linker, never the collection |
| Boot arguments (`xargs.txt`) | ESP, `anathema/` | rewritten, keeping the volume uuid |
| Companion app and core files | `/Applications/Anathema.app` | replaced like the installer's self update |
| macOS system files | the APFS volume | only changed by an Anathema release, never by Apple |

### Staging and the root part

The ESP and the collection need root and a reboot. The design:

1. The app (as the user) downloads the bundle to a private folder, verifies sha256 against `SHA256SUMS` and the code signature, and unpacks to `~/Library/Application Support/Anathema/staged/<ver>/`.
2. "Update now" asks for confirmation in plain words: what changes, that the Mac will restart, that the previous version is kept.
3. A small privileged helper (one-shot, run through the system authorization prompt, no resident daemon) does the root work:
   - mounts the ESP (`diskutil mount`) and checks free space,
   - runs the bundled core's `kernel` step to link the new collection (it needs the KDK, which the helper fetches from the pinned source and verifies, the same as at install time),
   - writes the new files to `anathema.next/` on the ESP and verifies them by hash,
   - swaps with renames: `anathema/` becomes `anathema.prev/`, `anathema.next/` becomes `anathema/`, and the loader likewise (`BOOTX64.EFI` keeps a `BOOTX64.EFI.prev`),
   - writes a `pending` marker with the new version and asks for a restart.
4. After the restart the system boots the new set. A login item sees `pending`, confirms the machine reached the desktop, writes `confirmed`, and removes `anathema.prev` only after a second clean boot.

### Rollback

- Before the swap nothing has changed, so a failure there leaves the system exactly as it was.
- After the swap `anathema.prev/` and `BOOTX64.EFI.prev` stay on the ESP. If the new set does not reach the desktop, the loader boots `anathema.prev/` when `pending` is still set after two attempts. This needs a small loader change (count boots while `pending` exists, fall back to `.prev`), owner: the loader. Until that lands, v1 "Update now" is not shipped, and recovery is a one page guide: boot the install stick and run the rollback script, which restores the `.prev` files.
- Every update keeps one previous version. Nothing is deleted before the new one has booted twice.

### Reboot flow

After staging: "Restart now" or "Later". "Later" keeps the staged update and shows a small reminder in the app, never a modal. Updates never restart the Mac by themselves.

## Privacy

- Zero telemetry. No analytics SDK, no crash reporter, no identifiers, no machine id, no cookies.
- The only network call the app makes by itself is the update check: one unauthenticated request to the GitHub Releases API. It reveals the user's IP address to GitHub, like any web request, and nothing else. The Updates screen says exactly this in one paragraph.
- The check can be switched off. The switch warns that the user will miss fixes. A manual "Check now" button always works.
- The hardware dashboard is computed on the Mac with the bundled or cached hardware database. It is not sent anywhere.
- The report buttons only open the browser on a prefilled page. The text includes hardware ids so we can help, the user sees all of it, and can delete any of it before posting.
- Logs are never read until the user opens "Attach logs", and they leave the Mac only by the user dragging them into an issue.

## How it gets into the image

- The core's root step adds `/Applications/Anathema.app` to the macOS tree it assembles, next to the other additions. CI builds the app on a Mac for x86_64 (the same job family as the runtime objects), signs it, and ships it in the release bundle, not in git.
- It is ours end to end: our Swift code, fonts under the OFL, no Apple binaries. Apple's frameworks are linked dynamically from the OS like in any app.
- Owner and mode: root, wheel, 0755, the way system apps are laid down, plus a login item so the update check can run if the user left it on.
- The app's version and the bundled core and assets versions are in `bundle.json` inside it, matching the installer contract.
- This document is the plan. Nothing is wired into core yet, and the v0 app is a separate package.

## v0 scope (apps/companion)

Dashboard, Report (prefilled issues and the attach-logs preview), Links, and an update check that only notifies. No staging, no helper, no root. A `--mock` flag replays canned data so every screen can be shot.

## Later

- Update now (the staging helper above), once the loader fallback exists.
- A first run page that explains the app in three sentences.
- Localisation.

## Open questions

- Who signs release bundles. A project key held offline would make the signature check a real gate and not just a validity check.
- Whether the KDK can be cached from install time so updates do not download it again.
- The loader fallback to `anathema.prev/` and its boot counter need an owner.
